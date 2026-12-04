# mintfixed：ue4ss/mods 資料夾錯位（2026-12-04）＋ Dwarf Builds 查證

狀態（2026-12-05 01:00 更新）：**編譯、全套測試、隔離副本演練都做完了，全部通過。** 新版還沒換上（由主代理換），分支沒合併。結果見第 8 節。

- mintfixed 分支 `fix/ue4ssl-folder-order`，commit `9277952`（沒併進 `ue4ssl`）
- drg-manager 分支 `modio-url-verify`，commit `f101138`、`7364d34`（沒併進 `main`）
- 工作目錄 omarchy `/mnt/data/drgmod/work/mintfixed-shuffle/`

## 1. 根因

**一句話：mintfixed 命令列版同時下載好幾個 mod，誰先好就先排前面，然後再跟「照 profile 順序的 mod 清單」一對一配對。**

- `src/lib.rs:144`：`resolve_unordered_and_integrate` 呼叫 `state.store.fetch_mods(...)`。
- `src/providers/mod_store.rs` 的 `fetch_mods` 用 `buffer_unordered(5)`，回傳的檔案路徑是**照完成先後**排的。
- `src/lib.rs:174`：`to_integrate.into_iter().zip(paths)`，把照 profile 順序的 mod 清單和照完成順序的路徑逐一配對。
- 本機檔案「下載」是瞬間完成的，所以平常順序剛好一樣，看不出問題。只要中間夾一個真的要從 mod.io 下載的 mod（Dwarf Builds），它會最後才好，排到最後一格。它後面的每個 mod 都往前挪一格。結果是：
  - 資料夾名稱照 mod 名稱（`mod_folder_name(&mod_info.name)`），內容卻是下一個 mod 的檔案。
  - Dwarf Builds 拿到 AntiLag 的 zip，所以多出一個 `Dwarf Builds/` 資料夾，裡面是 AntiLag 的 DLL。
  - 最後一個 DLL mod（DisplayIdentity）拿到 Dwarf Builds 的 pak，裡面沒有 DLL，所以它的資料夾不見了。
  - 這跟主代理 23:14 看到的錯位完全吻合。
- GUI 用的是 `fetch_mods_ordered`（`buffered(5)`，保留順序），所以 GUI 沒有這個 bug。上游 mint 原本就是這樣寫的（`fetch_mods` 2024 年的 commit），不是我們 ue4ssl 那幾個 commit 造成的。只是以前只有 pak 時，順序錯了影響很小（只差在 pak 合併的先後）。加了 DLL/JS 資料夾以後才變成嚴重錯誤。
- 23:23 主代理改用本機 pak（1575）後一切正常，原因也一樣：全部都是本機檔，沒有東西要下載，順序就不會亂。

**`tools/migrate-from-mintcat.py` 沒有問題**：它照 MintCat 的 `sort_order` 輸出，順序是穩定的。錯在 mint 的下載配對。

## 2. 修法（mintfixed `9277952`）

- `fetch_mods` 改成直接呼叫 `fetch_mods_ordered`。一樣同時下載 5 個，但回傳時照請求順序排。CLI 和 lint 兩條路徑都會用到它。
- 新測試 `providers::mod_store::tests::fetch_mods_keeps_request_order`：一個測試專用的假 provider（`delay://<毫秒>/<名稱>`），模擬「本機檔中間夾一個慢的下載」，然後檢查回傳順序。
- README 的 UE4SS.Lite 段落加了一段說明。
- **重現**：在 23:42 被取消之前，這個測試在**修之前**跑過一次，**失敗**，失敗內容跟實際錯位一模一樣：
  ```
  left:  [AntiLag, CDCompat, CarryAssist, DisplayIdentity, CombatAssist, dwarf-builds]
  right: [AntiLag, CDCompat, dwarf-builds, CarryAssist, CombatAssist, DisplayIdentity]
  ```
  修完後**只跑了這一個測試**，結果 `ok`。整套 `cargo test`、`clippy` 還沒跑完就被取消了（clippy 用 `--workspace` 時連帶編到 hook 的 Windows crate 而失敗，那是我下錯指令，不是程式的問題）。`cargo fmt --check` 通過。
- **還沒做**：整套測試、clippy、release build、隔離副本整合演練。指令列在最後一節。

## 3. drg-manager 的改動（分支 `modio-url-verify`）

1. **`add` 接受 mod.io 網址**：`drg-manager add https://mod.io/g/drg/m/<name>`（`#...` 會被忽略）。內部還是呼叫 `mintcat-cli add <網址>`，會把 metadata 寫進 MintCat，**也會把它在 mod.io 上的依賴一起加進來而且是啟用的**。檔案在接下來的整合步驟才下載。網址格式不對時 exit 3。
2. **防呆**：如果是 mintfixed 管遊戲目錄，而且裝的 mintfixed **不含** `9277952`，就拒絕「啟用中的 mod.io mod」：
   - `add <網址>`（不帶 `--disabled`）會拒絕；
   - `enable <某個 mod.io 條目>`（例如 1574）也會拒絕；
   - 判斷方式是讀 `mintfixed --version` 裡的 git hash，再用 `git merge-base --is-ancestor` 檢查。讀不到 hash 也算拒絕。
   - `--disabled` 一律允許，本機檔一律不受影響。
3. **新的唯讀指令 `drg-manager verify`**：對每個啟用中的本機 zip，比對 `ue4ss/mods/<zip名>/main.dll` 和 `js/main.js` 的 hash。也會檢查資料夾有沒有不見、有沒有「裝著別的 mod 程式碼」的資料夾。**每次 mintfixed 整合完都會自動跑**，有錯就讓指令失敗，並顯示「quit the game and do not play with this install」。
4. `--mint-bin <路徑>`：演練時指定用新 build 的 mintfixed。

**已驗證（隔離副本，沒有整合）**：
- 對**真的遊戲目錄**跑唯讀 `verify`：19 個 DLL/JS 資料夾全部正確（hash 表在下面）。
- 在 `fake-game/`（真目錄 `ue4ss/mods` 的複本）手動做出 23:14 的錯位：多一個 `Dwarf Builds/` 裝 AntiLag 的檔、AntiLag 裝 CDCompat 的 DLL、DisplayIdentity 不見。`verify` 三個都抓到，exit 1。
- 用 MintCat DB 的副本＋mint 設定的副本跑 `--dry-run`：
  - `add https://example.com/x` → exit 3（不是 mod.io 網址）；
  - `add https://mod.io/g/drg/m/dwarf-builds#comments` → 網址正規化、偵測到已在 profile（停用），並且因為目前 mintfixed 太舊 → WOULD REFUSE，exit 3；
  - `add <網址> --disabled` → 通過，exit 0；
  - `enable 1574` → WOULD REFUSE，exit 3；`enable 1544`（本機 zip）→ 通過，exit 0。

**還沒驗證**：會呼叫 mintfixed 整合的部分（真的 add/enable 再整合，以及整合後自動跑 verify）。要等新 mintfixed 編好，用 `rehearse.sh` 跑。

### 真的遊戲目錄目前的 hash（12-05 凌晨，唯讀讀出）

| 資料夾 | main.dll | js/main.js |
|---|---|---|
| AntiLag-0.1.0-alpha.5-r16.1-personal-drg1204.zip | 4d9cf3a8 | 223bc0fe |
| BrowserHub-0.1.0-alpha.8.zip | 85597356 | 9a1c75b4 |
| CDCompat-0.2.0-alpha.4-drg0923-drg1022-drg1204.zip | 0b03bdf4 | – |
| CarryAssist-0.1.0-alpha.9-drg0923-drg1022-drg1204.zip | 9d513d70 | – |
| CombatAssist-0.1.0-alpha.21-drg1022-drg1204.zip | 502bbf24 | c75e5569 |
| CrashGuard-0.1.0-alpha.1-drg1022-drg1204.zip | 6fb377a8 | – |
| DisplayIdentity-1.0.0-alpha.20-drg1204.zip | a318c2c9 | a56c7d23 |
| IdentityWatch-0.5.0-alpha.5-drg1022-drg1204.zip | 26e5a754 | 107303f6 |
| LokVolleyFix-0.1.0-alpha.2-drg1022-drg1204.zip | d1e4d123 | – |
| PhysicsToys-0.1.0-alpha.7-drg1022-drg1204.zip | 7e559cc2 | 6964a6b5 |
| SessionRoomsBrowser-0.3.0-alpha.14-drg1204.zip | 56815e6c | a994195e |
| ChatLog / GiftProbe / Impulse / JoinLog / MoveSwitchObserver / ShoutBoardRevival / TwerkBoardRevival / VIPRoom | – | c088a85a / cb19a0a8 / 8a7e429e / e8777e35 / 3927282e / 693479c0 / 8d6c60b7 / 32a0726d |

前 11 列跟主代理 23:38 核對的正確值完全一樣。

## 4. 1574（mod.io 版 Dwarf Builds，`FILE MISSING`）怎麼處理

**建議：留著、保持停用，不要刪。** `[verified]`（讀程式碼和設定）
- 停用時，mint 的 `for_each_enabled_mod` 會跳過它（`src/state/mod.rs:162`），不會下載，也不會進配對清單，所以**不會觸發這個 bug**。23:23 以後的整合結果正確，就是證據。
- `FILE MISSING` 只表示 MintCat 自己的快取（`~/.cache/com.mint.cat/`）沒有這個檔。mint 自己的快取 `~/.cache/mint/blobs/ebcc0e5a…` 有，而且跟 1575 的 `DwarfBuilds-0.8.0.pak` byte 完全一樣（`cmp` 過）。
- **唯一的風險**是有人把它重新啟用，而且用的是舊 mintfixed。新的 drg-manager 會擋：`enable 1574` 會被拒絕（試過，exit 3）。
- **為什麼不要刪**：
  - `mintcat-cli` 沒有刪除指令，只能直接改 SQL 或用 MintCat GUI。
  - 刪了以後，mint 的 `mod_data.json` 裡還有 `https://mod.io/g/drg/m/dwarf-builds`，但 MintCat 已經沒有了，下一次 `drg-manager` 的防丟檢查（drop guard）就會**拒絕所有 add/enable/disable**（exit 3）。這時只能用 `migrate-from-mintcat.py --force` 才能解開，而規則是不准對真設定用 `--force`。
  - MintCat GUI 一按 Save 就會整個重裝，在 mintfixed 管目錄時不能用。
- 如果 Arthur 之後**想改用 mod.io 版**（有新版時自動更新）：先換上新 mintfixed，然後 `drg-manager disable 1575 --yes`，再 `drg-manager enable 1574 --yes`。整合完會自動跑 verify。

## 5. Dwarf Builds 在 Arthur 環境的狀況

檔案：mod.io 0.8.0（modfile 8562278，2026-12-03 19:50 上傳，changelog「Released for the new Deep Rock Galactic season. Nothing else changed.」）。zip 裡只有 `dwarfbuilds.pak`，50 個檔全在 `FSD/Content/_DwarfBuilds/`。

### 5a. 缺 Mod Hub 的警告——Unified UI fork 能頂 `[verified 靜態]` / `[needs runtime test]`
- **這個警告不是 Dwarf Builds 造成的。** mod.io 上 Dwarf Builds 的依賴清單是**空的**（mint 快取 `dependencies["6546535"] = []`，Build Inspector 也是空的）。`mod-hub#1792770` 這條警告來自另外 10 個啟用中的 mod.io mod（Aichi's Beer Selector、Customizable HUD + Crosshair、Damage Meter、Health Number、Management Says No、Override Perks、Plasma Charger Helper、Space Rig Hotkeys、Spawn Menu、Temperature Number）。所以只開 Build Inspector 時也一樣有。
- Dwarf Builds 實際用到的 Mod Hub 介面（從 import 表抓的）只有三個：`/Game/_ModHub/IHub`、`IHubMod`、`IHubPageWidget`。`DB_HubPage` 實作 `IHubPageWidget` 的 `GetPageInfo`、`GetContainerMode`、`HubPageOpened`、`HubPageClosed`；`DB_Hub` 實作 `IHubMod` 的 `GetModInfo`、`GetModPages`、`ModRegistered`、`ModHubOpened`、`ModHubClosed`。沒有呼叫 `RegisterKeybinding`、`ShowNotification` 這類 `IHub` 函式，也沒用 `IHubContext` / `IHubDataSource`。
- `UnifiedUI-Arthur-0.0.9-arthur.4` 的 pak 裡有這三個 `_ModHub` 介面。跟原版 Mod Hub 1.2.5 比，三個檔的函式名稱幾乎一樣，`IHub`、`IHubPageWidget` 完全相同。差別只在 `IHubMod` 少了對 `IHubContext` 的引用，而 Dwarf Builds 沒用到它。
- **結論**：Dwarf Builds 的 Mod Hub 頁面（改開啟鍵、開關雷射掃描）應該會出現在 Unified UI 裡。不需要也**不應該**開 Mod Hub 1275（兩個 hub 同時開會崩潰，見記憶 `reference_drg_sandbox_closehub_crash`）。主視窗（B 鍵）和職業選擇畫面不靠 hub。把握：中高。要進遊戲看 Unified UI 有沒有「Dwarf Builds」頁才能確定。

### 5b. Steam Helper Lib——Dwarf Builds 不需要 `[verified 靜態]`
- **它不是 Dwarf Builds 的依賴。** mod.io 上依賴它（4598002）的只有 **Exile/放逐**（1453，啟用中）。警告是 Exile 造成的。
- Dwarf Builds 的 pak 裡完全沒有 `SteamLib` 字樣（0 筆），也沒有引用 `/Game/SteamLib/…`。「Steam overlay」那段只是說明文字，用的是原版 `/Script/FSD.FSDOnlineSystemUtils`。
- Steam Helper Lib 本身（0.3.0，mint 快取 `535bed98…`，2026-04-05 打包）= **UE4SS.Lite native DLL**（`main.dll`，匯出 `start_mod`/`uninstall_mod`，PDB 路徑 `UE4SS-Lite\...\SteamLib.pdb`）**＋** `SteamLib.pak`（`/Game/SteamLib/`，有自己的 Mod Hub 頁面）。
- 第 7 季能不能用：`[needs runtime test]`。它是 4 月編的 native DLL。字串裡沒看到 EXE hash 檢查，所以它不會像 Arthur 自己的 mod 那樣乖乖拒絕載入。如果它靠寫死的位址 hook，新 EXE 上可能出錯。**它跟 Dwarf Builds 無關**，Exile 少了它會怎樣是另一個問題，這次沒查。建議維持停用。

### 5c. 有沒有引用第 7 季拿掉的東西 `[inferred]`
- 第 7 季 EXE 換了。Run Feel 的完整檢查器 `check_stock_refs.py` 會對每個 asset 跑 KismetKompiler（.NET）反編譯，在不准做重工作的規則下**沒跑**。
- 改跑一個輕量版（`light_refs.py`，同一套 import 表解析，單執行緒，約 20 秒）：Dwarf Builds 引用了 449 個 `/Script` 項目，逐一在 萬聖節版 EXE（26107973）和第 7 季 EXE（27111607）裡找名稱字串：
  - **0 個「舊 EXE 有、新 EXE 沒有」**。
  - 361 個在新 EXE 找得到（259 函式、67 類別、31 struct、4 enum）。
  - 36 個兩邊都找不到，都是 `KismetMathLibrary`、`GameplayStatics` 這類一定存在的類別，只是名稱存放方式不是單純字串，不算證據。
  - 用到的原版字型 `Rift_Soft`、`Carbon`、`Acumin_Pro_Condensed` 在第 7 季的 pak 清單裡都還在。
- 沒檢查屬性和函式參數有沒有變。作者 12-03 說「為新賽季重新發佈」、mod.io 標了 1.40。把握：中高。完整檢查的指令在最後一節。
- 它不覆蓋任何原版檔（主代理查過），所以就算有問題，最壞是它自己的功能失效，不會改壞原版畫面。

### 5d. 跟 Dwarf Inspector（1445，啟用中）會不會衝突 `[verified 靜態]`
- 功能不同：Dwarf Inspector 是「借看隊友的視角」（觀戰鏡頭、FOV、中心點）；Dwarf Builds 是「看隊友的配裝」（武器、超頻、裝備、perk、build code）。沒有重疊。
- 檔案沒有交集（`/Game/DwarfInspector/` 對 `/Game/_DwarfBuilds/`），兩邊各有自己的 `InitSpacerig`/`InitCave`。
- 按鍵：Dwarf Inspector 兩個鍵預設**都沒綁**；Dwarf Builds 預設 **B**，在 hub 頁面可以改。Arthur 其他 mod 有沒有用 B 沒查。
- 雷射掃描：Dwarf Builds 0.4.0 起，雷射指著隊友會浮出他的裝備。這跟其他用雷射的 mod 可能視覺上重疊。可以在 hub 頁面關掉。`[needs runtime test]`

## 6. Build Inspector → Dwarf Builds：現在的狀態和之後的步驟

**現在已經是 Dwarf Builds 了**（主代理 23:23 做的）：1244 Build Inspector 停用、1575 本機 pak 啟用、1574 mod.io 版停用。**不需要再做什麼。**

想改成 mod.io 版（之後有新版會跟著更新），等換好新 mintfixed（第 7 節）再做：
```bash
drg-manager status --json            # 確認遊戲關了
drg-manager disable 1575 --yes
drg-manager enable 1574 --yes        # 會下載＋整合，最後自動跑 verify
drg-manager verify
```

## 7. 剩下要跑的指令（照順序；**要等 Arthur 說玩完**）

全部在 omarchy。Rust 要用 `~/.cargo/bin/cargo`（mise 的 cargo shim 不吃 `rust-toolchain.toml`，會報 `-Z bindeps`）。

```bash
# 1. 編譯與測試（mintfixed）
cd ~/Projects/mintfixed && git fetch && git checkout fix/ue4ssl-folder-order && git pull
export PATH=$HOME/.cargo/bin:$PATH
nice -n 19 cargo fmt --all -- --check
nice -n 19 cargo test                                  # 不要加 --workspace（會去編 hook 的 Windows crate）
nice -n 19 cargo clippy --all-features -- -D warnings   # 同上，不加 --workspace
python3 tools/test_migrate_from_mintcat.py              # 8 個，已過
# 一定要加 --target-dir：~/.local/bin/mintfixed 是指向 target/dist/mint 的 symlink，
# 不加的話 build 完那一刻正在用的執行檔就被換掉了
nice -n 19 cargo build --profile dist --target-dir target/fix   # 預設 features（含 hook），不要 --all-features
target/fix/dist/mint --version                                   # 應該顯示 ...-g9277952 之類

# 2. 隔離副本演練（用新 mint，不碰真目錄；會複製約 1.5 GB mods_P.pak）
cd /mnt/data/drgmod/work/mintfixed-shuffle
./rehearse.sh ~/Projects/mintfixed/target/fix/dist/mint   # 副本上：停用 1575、啟用 1574（mod.io）、整合、verify
#   預期：verify 全 ok、沒有 "Dwarf Builds/" 資料夾、DisplayIdentity 資料夾在、
#         mods_P.pak 有 _DwarfBuilds/ 條目、main.dll hash 跟第 3 節的表一樣

# 3. （選用）完整原版引用檢查
uv run ~/20-29-Development/21-Active-Projects/drg-run-feel/tools/check_stock_refs.py \
  --pak ~/Games/drg-mods/DwarfBuilds/DwarfBuilds-0.8.0.pak \
  --new-exe /mnt/data/drgmod/builds/27111607/FSD-Win64-Shipping.exe \
  --old-exe /mnt/data/drgmod/builds/26107973/FSD-Win64-Shipping.exe
#   （omarchy 上沒有 drg-run-feel 的 clone；我放了一份在 /mnt/data/drgmod/work/mintfixed-shuffle/check_stock_refs.py）

# 4. 換上新版（遊戲關著時；主代理做）
drg-manager status --json                                # running 裡沒有 game
readlink -f ~/.local/bin/mintfixed                       # 現在 -> ~/Projects/mintfixed/target/dist/mint（ue4ssl-0.1.1-5-g6e8221c）
ln -sf ~/Projects/mintfixed/target/fix/dist/mint ~/.local/bin/mintfixed
~/.local/bin/mintfixed --version                         # 應該是新的 hash
#   drg-manager 換新版：
cp ~/.local/bin/drg-manager /mnt/data/drgmod/work/mintfixed-shuffle/drg-manager.bak-e9dc580
cp /mnt/data/drgmod/work/mintfixed-shuffle/drg-manager-new.py ~/.local/bin/drg-manager   # 或從 GitHub drg-manager 分支 modio-url-verify 取
drg-manager verify                                        # 應該 19 個 ok

# 還原（舊的 target/dist/mint 沒被動過）
ln -sf ~/Projects/mintfixed/target/dist/mint ~/.local/bin/mintfixed
cp /mnt/data/drgmod/work/mintfixed-shuffle/drg-manager.bak-e9dc580 ~/.local/bin/drg-manager
```

`target/fix` 第一次 build 會從頭編（不共用 `target/` 的快取），會比較久。

最後：兩個分支都還沒合併。驗證過以後，mintfixed `fix/ue4ssl-folder-order` → `ue4ssl`、drg-manager `modio-url-verify` → `main`，要 Arthur 點頭才合。

## 8. 2026-12-05 00:45–01:00 編譯、測試、演練結果

每個重步驟前都跑了 `drg-manager status`，都是 `running nothing`。真的遊戲目錄、正式 MintCat DB、`~/.local/bin/mintfixed`、`~/.local/bin/drg-manager` 都沒動（`target/dist/mint` 的 sha256 編譯前後都是 `858fc146…`）。

**測試（分支 `fix/ue4ssl-folder-order`，HEAD `f219806`）**
- `cargo fmt --all -- --check`：通過
- `cargo test`：lib **23 passed、0 failed、1 ignored**（`download_from_mintcat` 要連網，本來就 ignore）；`tests/tests.rs` **10 passed**。新測試 `fetch_mods_keeps_request_order` ok。
- `cargo clippy --all-features -- -D warnings`：**0 個警告、0 錯誤**（只有相依套件的 future-incompat 提示）
- `tools/test_migrate_from_mintcat.py`：**8 個 OK**
- 不需要再改程式碼，沒有新 commit。

**新 build**：`~/Projects/mintfixed/target/fix/dist/mint`，`mint ue4ssl-0.1.2-3-gf219806`，59,011,072 bytes，預設 features（有內嵌 hook）。編譯 2 分 54 秒。

**演練**（`/mnt/data/drgmod/work/mintfixed-shuffle/rehearse.sh`，00:51 重新複製 MintCat DB＋mint 設定＋mint 快取，含主代理 00:45 加的 1576；從**複製的**快取刪掉 Dwarf Builds 的 blob，讓 mint 真的去 mod.io 下載）：

| 情境 | mint | 結果 |
|---|---|---|
| 1. 停用 1575、啟用 mod.io 版 1574（`rehearse.sh`） | 新 | mint log 有 `downloading mod …dwarf-builds#6546535/8562278`；verify 19 個全 ok；沒有 `Dwarf Builds/`；DisplayIdentity 在；`mods_P.pak` 有 50 個 `_DwarfBuilds/` 條目；11 個 main.dll hash 跟表完全一樣 |
| 2. 同一份副本、同樣條件，直接跑 `mintfixed profile`（反面對照） | **舊** | **重現 bug**：9 個資料夾裝錯、DisplayIdentity 消失、多出 `Dwarf Builds/` 裝 AntiLag 的檔，跟 12-04 23:14 一模一樣。verify 抓到 17 項錯誤 |
| 3. `drg-manager add https://mod.io/g/drg/m/dwarf-builds`（副本 DB 先刪掉 1574） | 舊 | **拒絕**（exit 3），DB 沒被改（dwarf-builds 0 筆） |
| 4. 同上 | 新 | 放行：MintCat 副本新增 1577（資料夾 mod.io、啟用、「no mod.io dependencies」）→ 防丟檢查 ok → 下載 → 整合 → **自動 verify 19 個全 ok** |
| 5. `drg-manager disable 1576`（本機 pak；有一個沒快取的 mod.io mod 啟用中） | 舊 | 整合後**自動 verify 抓到錯位**，指令 exit 1，並顯示「do not play with this install」 |
| 6. `drg-manager enable 1576`，在情境 5 弄壞的副本上 | 新 | 修回來：verify 19 個全 ok，`Dwarf Builds/` 被移除，DisplayIdentity 回來，AntiLag 的 `AntiLag.log` 保留 |

**情境 5 的意思（新發現）**：防呆只擋「加入／啟用 mod.io mod」。換新版之前，如果 profile 裡已經有一個啟用中、但 mint 快取裡沒有檔案的 mod.io mod（例如 mod.io 出了新版、或快取被清掉），用**舊** mint 對**任何** mod 做 enable/disable 都會錯位。新的 drg-manager 至少會在整合後馬上偵測到、讓指令失敗。換上新 mint 以後就不會發生。現在 Arthur 的 78 個啟用中 mod.io mod 都在快取裡，所以目前沒事。

**換上新版的指令**（跟第 7 節相同，順序：先 mint 後 drg-manager）：
```bash
drg-manager status --json                                    # processes 裡沒有 game
ln -sf ~/Projects/mintfixed/target/fix/dist/mint ~/.local/bin/mintfixed
~/.local/bin/mintfixed --version                             # mint ue4ssl-0.1.2-3-gf219806
cp ~/.local/bin/drg-manager /mnt/data/drgmod/work/mintfixed-shuffle/drg-manager.bak-e9dc580
cp /mnt/data/drgmod/work/mintfixed-shuffle/drg-manager-new.py ~/.local/bin/drg-manager
drg-manager verify                                           # 唯讀，應該 19 個 ok
# 還原
ln -sf ~/Projects/mintfixed/target/dist/mint ~/.local/bin/mintfixed
cp /mnt/data/drgmod/work/mintfixed-shuffle/drg-manager.bak-e9dc580 ~/.local/bin/drg-manager
```
`drg-manager-new.py` = drg-manager 分支 `modio-url-verify` HEAD `7364d34`（sha256 `ee23efa6…`，兩邊比對過）。新版判斷 mint 有沒有修正，靠 `git -C ~/Projects/mintfixed merge-base --is-ancestor 9277952 <版本裡的 hash>`，所以 `~/Projects/mintfixed` 要保留這個 commit（切到別的分支沒關係，不要刪 repo）。
