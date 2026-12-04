use std::collections::HashSet;
use std::path::{Path, PathBuf};

use snafu::prelude::*;
use tracing::*;

use crate::providers::*;
use crate::state::config::ConfigWrapper;

pub struct ModStore {
    providers: Providers,
    cache: ProviderCache,
    blob_cache: BlobCache,
}

impl ModStore {
    pub fn new<P: AsRef<Path>>(
        cache_path: P,
        parameters: &HashMap<String, HashMap<String, String>>,
    ) -> Result<Self, ProviderError> {
        let mut providers = HashMap::new();
        for prov in Self::get_provider_factories() {
            let params = parameters.get(prov.id).cloned().unwrap_or_default();
            if prov.parameters.iter().all(|p| params.contains_key(p.id)) {
                let Ok(provider) = (prov.new)(&params) else {
                    return Err(ProviderError::InitProviderFailed {
                        id: prov.id,
                        parameters: params.to_owned(),
                    });
                };
                providers.insert(prov.id, provider);
            }
        }

        let cache_metadata_path = cache_path.as_ref().join("cache.json");

        let cache = read_cache_metadata_or_default(&cache_metadata_path)?;
        let cache = ConfigWrapper::new(&cache_metadata_path, cache);
        cache.save().unwrap();

        Ok(Self {
            providers: RwLock::new(providers),
            cache: Arc::new(RwLock::new(cache)),
            blob_cache: BlobCache::new(cache_path.as_ref().join("blobs")),
        })
    }

    pub fn get_provider_factories() -> impl Iterator<Item = &'static ProviderFactory> {
        inventory::iter::<ProviderFactory>()
    }

    pub fn add_provider(
        &self,
        provider_factory: &ProviderFactory,
        parameters: &HashMap<String, String>,
    ) -> Result<(), ProviderError> {
        let provider = (provider_factory.new)(parameters)?;
        self.providers
            .write()
            .unwrap()
            .insert(provider_factory.id, provider);
        Ok(())
    }

    pub async fn add_provider_checked(
        &self,
        provider_factory: &ProviderFactory,
        parameters: &HashMap<String, String>,
    ) -> Result<(), ProviderError> {
        let provider = (provider_factory.new)(parameters)?;
        provider.check().await?;
        self.providers
            .write()
            .unwrap()
            .insert(provider_factory.id, provider);
        Ok(())
    }

    pub fn get_provider(&self, url: &str) -> Result<Arc<dyn ModProvider>, ProviderError> {
        let factory = Self::get_provider_factories()
            .find(|f| (f.can_provide)(url))
            .context(ProviderNotFoundSnafu {
                url: url.to_string(),
            })?;
        let lock = self.providers.read().unwrap();
        Ok(match lock.get(factory.id) {
            Some(e) => e.clone(),
            None => NoProviderSnafu {
                url: url.to_string(),
                factory,
            }
            .fail()?,
        })
    }

    pub async fn resolve_mods(
        &self,
        mods: &[ModSpecification],
        update: bool,
    ) -> Result<HashMap<ModSpecification, ModInfo>, ProviderError> {
        use futures::stream::{self, StreamExt, TryStreamExt};

        let mut to_resolve = mods.iter().cloned().collect::<HashSet<ModSpecification>>();
        let mut mods_map = HashMap::new();

        // used to deduplicate dependencies from mods already present in the mod list
        let mut precise_mod_specs = HashSet::new();

        while !to_resolve.is_empty() {
            for (u, m) in stream::iter(
                to_resolve
                    .iter()
                    .map(|u| self.resolve_mod(u.to_owned(), update)),
            )
            .boxed()
            .buffer_unordered(5)
            .try_collect::<Vec<_>>()
            .await?
            {
                precise_mod_specs.insert(m.spec.clone());
                mods_map.insert(u, m);
                to_resolve.clear();
                for m in mods_map.values() {
                    for d in &m.suggested_dependencies {
                        if !precise_mod_specs.contains(d) {
                            to_resolve.insert(d.clone());
                        }
                    }
                }
            }
        }

        Ok(mods_map)
    }

    pub async fn resolve_mod(
        &self,
        original_spec: ModSpecification,
        update: bool,
    ) -> Result<(ModSpecification, ModInfo), ProviderError> {
        let mut spec = original_spec.clone();
        loop {
            match self
                .get_provider(&spec.url)?
                .resolve_mod(&spec, update, self.cache.clone())
                .await?
            {
                ModResponse::Resolve(m) => {
                    return Ok((original_spec, m));
                }
                ModResponse::Redirect(redirected_spec) => spec = redirected_spec,
            };
        }
    }

    /// Fetches up to 5 mods at a time. The paths come back in the order of `mods`, so callers can
    /// zip them with their mod list. (This used `buffer_unordered`, which returns them in the order
    /// the downloads finished: one mod.io download among local files shifted every later path by
    /// one, and `integrate` installed each UE4SSL mod's DLL/JS into the next mod's folder.)
    pub async fn fetch_mods(
        &self,
        mods: &[&ModResolution],
        update: bool,
        tx: Option<Sender<FetchProgress>>,
    ) -> Result<Vec<PathBuf>, ProviderError> {
        self.fetch_mods_ordered(mods, update, tx).await
    }

    pub async fn fetch_mods_ordered(
        &self,
        mods: &[&ModResolution],
        update: bool,
        tx: Option<Sender<FetchProgress>>,
    ) -> Result<Vec<PathBuf>, ProviderError> {
        use futures::stream::{self, StreamExt, TryStreamExt};

        stream::iter(
            mods.iter()
                .map(|res| self.fetch_mod(res, update, tx.clone())),
        )
        .boxed() // without this the future becomes !Send https://github.com/rust-lang/rust/issues/104382
        .buffered(5)
        .try_collect::<Vec<_>>()
        .await
    }

    pub async fn fetch_mod(
        &self,
        res: &ModResolution,
        update: bool,
        tx: Option<Sender<FetchProgress>>,
    ) -> Result<PathBuf, ProviderError> {
        self.get_provider(&res.url.0)?
            .fetch_mod(
                res,
                update,
                self.cache.clone(),
                &self.blob_cache.clone(),
                tx,
            )
            .await
    }

    pub async fn update_cache(&self) -> Result<(), ProviderError> {
        let providers = self.providers.read().unwrap().clone();
        for (name, provider) in providers.iter() {
            info!("updating cache for {name} provider");
            provider.update_cache(self.cache.clone()).await?;
        }
        Ok(())
    }

    pub fn get_mod_info(&self, spec: &ModSpecification) -> Option<ModInfo> {
        self.get_provider(&spec.url)
            .ok()?
            .get_mod_info(spec, self.cache.clone())
    }

    pub fn is_pinned(&self, spec: &ModSpecification) -> bool {
        self.get_provider(&spec.url)
            .unwrap()
            .is_pinned(spec, self.cache.clone())
    }

    /// Local path of the mod file for `spec` if it is already available (no network access).
    pub fn cached_mod_path(&self, spec: &ModSpecification) -> Option<PathBuf> {
        let info = self.get_mod_info(spec)?;
        self.get_provider(&info.resolution.url.0).ok()?.cached_path(
            &info.resolution,
            self.cache.clone(),
            &self.blob_cache,
        )
    }

    pub fn get_version_name(&self, spec: &ModSpecification) -> Option<String> {
        self.get_provider(&spec.url)
            .unwrap()
            .get_version_name(spec, self.cache.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// Test-only provider for `delay://<ms>/<name>` URLs: `fetch_mod` sleeps `<ms>` and returns
    /// `/fetched/<name>`, so mods finish downloading in a different order than they were asked for
    /// (like a mod.io download among local files).
    #[derive(Debug)]
    struct DelayProvider;

    const DELAY_PROVIDER_ID: &str = "test-delay";

    inventory::submit! {
        super::super::ProviderFactory {
            id: DELAY_PROVIDER_ID,
            new: |_| Ok(Arc::new(DelayProvider)),
            can_provide: |url| url.starts_with("delay://"),
            parameters: &[],
        }
    }

    fn parse(url: &str) -> (u64, &str) {
        let (ms, name) = url
            .strip_prefix("delay://")
            .unwrap()
            .split_once('/')
            .unwrap();
        (ms.parse().unwrap(), name)
    }

    #[async_trait::async_trait]
    impl ModProvider for DelayProvider {
        async fn resolve_mod(
            &self,
            spec: &ModSpecification,
            _update: bool,
            _cache: ProviderCache,
        ) -> Result<ModResponse, ProviderError> {
            Ok(ModResponse::Resolve(info(spec)))
        }
        async fn fetch_mod(
            &self,
            res: &ModResolution,
            _update: bool,
            _cache: ProviderCache,
            _blob_cache: &BlobCache,
            _tx: Option<Sender<FetchProgress>>,
        ) -> Result<PathBuf, ProviderError> {
            let (ms, name) = parse(&res.url.0);
            tokio::time::sleep(Duration::from_millis(ms)).await;
            Ok(PathBuf::from("/fetched").join(name))
        }
        async fn update_cache(&self, _cache: ProviderCache) -> Result<(), ProviderError> {
            Ok(())
        }
        async fn check(&self) -> Result<(), ProviderError> {
            Ok(())
        }
        fn get_mod_info(&self, spec: &ModSpecification, _cache: ProviderCache) -> Option<ModInfo> {
            Some(info(spec))
        }
        fn is_pinned(&self, _spec: &ModSpecification, _cache: ProviderCache) -> bool {
            true
        }
        fn get_version_name(
            &self,
            _spec: &ModSpecification,
            _cache: ProviderCache,
        ) -> Option<String> {
            None
        }
    }

    fn info(spec: &ModSpecification) -> ModInfo {
        let (_, name) = parse(&spec.url);
        ModInfo {
            provider: DELAY_PROVIDER_ID,
            name: name.to_string(),
            spec: spec.clone(),
            versions: vec![],
            resolution: ModResolution::resolvable(spec.url.clone().into()),
            suggested_require: false,
            suggested_dependencies: vec![],
            modio_tags: None,
            modio_id: None,
        }
    }

    /// Profile order: native mods around one mod that has to be downloaded first. Callers zip the
    /// returned paths with the mod list (`integrate` names `ue4ss/mods/<folder>` after the mod and
    /// fills it from the path), so the paths must come back in the order they were asked for.
    #[tokio::test]
    async fn fetch_mods_keeps_request_order() {
        let tmp = tempfile::tempdir().unwrap();
        let store = ModStore::new(tmp.path(), &HashMap::new()).unwrap();
        let urls = [
            "delay://0/AntiLag.zip",
            "delay://0/CDCompat.zip",
            "delay://200/dwarf-builds",
            "delay://0/CarryAssist.zip",
            "delay://50/CombatAssist.zip",
            "delay://0/DisplayIdentity.zip",
        ];
        let res = urls
            .iter()
            .map(|u| ModResolution::resolvable(u.to_string().into()))
            .collect::<Vec<_>>();
        let res = res.iter().collect::<Vec<_>>();
        let expected = urls
            .iter()
            .map(|u| PathBuf::from("/fetched").join(parse(u).1))
            .collect::<Vec<_>>();

        assert_eq!(store.fetch_mods(&res, false, None).await.unwrap(), expected);
        assert_eq!(
            store.fetch_mods_ordered(&res, false, None).await.unwrap(),
            expected
        );
    }
}
