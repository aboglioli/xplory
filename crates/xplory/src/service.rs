use std::collections::{BTreeMap, HashMap};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use crate::access::application::{AccessApplication, AccessApplicationDeps};
use crate::access::contract::Cost;
use crate::access::domain::{BudgetLedger, KeyRepository};
use crate::access::infrastructure::{
    MemoryBudgetLedger, MemoryKeyRepository, MemoryRequestLimiter, RandomTokenGenerator,
    Sha256TokenHasher,
};
use crate::browsing::application::{
    BrowsingApplication, BrowsingApplicationDeps, BrowsingSettings, MAX_STEPS,
};
use crate::browsing::contract::{BrowserTrafficDto, BrowsingFacade};
use crate::browsing::domain::{BrowserEngine, ProfileStore};
use crate::browsing::infrastructure::{
    DisabledBrowserEngine, DiskProfileStore, LocalDestinationGuard, MemoryProfileStore,
    PolicyForwardProxy, UpstreamProxy,
};
use crate::event_log::MemoryEventLog;
use crate::kernel::{Clock, DomainError, IdGenerator, Result, SystemClock, UuidV7IdGenerator};
#[cfg(feature = "postgres")]
use crate::postgres::PostgresDatabase;
use crate::reading::application::{
    AdmitDestination, ReadPageDeps, ReadSettings, ReadingApplication,
};
use crate::reading::domain::{
    BodyStore, DestinationPolicy, DocumentFetcher, HostResolver, PageRenderer,
    ReadRecordRepository, SiteMetadataResolver, SiteRule, SiteRules,
};
use crate::reading::infrastructure::{
    DisabledPageRenderer, DiskBodyStore, EncodingDocumentDecoder, FeedDocumentDecoder,
    FetchSettings, HtmlDocumentExtractor, LocalOpenPageReader, LocalPageRenderer, MemoryBodyStore,
    MemoryReadRecordRepository, OembedProvider, OembedSiteMetadataResolver, PdfDocumentDecoder,
    ReqwestDocumentFetcher, Sha256RequestFingerprinter, TokioHostResolver,
};
use crate::scripting::application::{
    ScriptingApplication, ScriptingApplicationDeps, ScriptingSettings,
};
use crate::scripting::contract::ScriptingFacade;
use crate::scripting::domain::{ProgramRepository, ScriptRuntime, SourceTranslator};
use crate::scripting::infrastructure::{
    DisabledScriptRuntime, DisabledSourceTranslator, LocalProgramHostProvider,
    MemoryProgramRepository, Sha256SourceVersioner,
};
use crate::search::application::SearchWeb;
use crate::search::domain::{MAX_RESULTS, WebSearcher};
use crate::search::infrastructure::{DisabledWebSearcher, SearxngWebSearcher};
use crate::watching::application::{
    MAX_WATCHES_PER_KEY, WatchingApplication, WatchingApplicationDeps,
};
use crate::watching::domain::{ChangeNotifier, WatchRepository};
use crate::watching::infrastructure::{
    LocalWatchOwnerDirectory, LocalWatchedSourceReader, MemoryWatchRepository, NtfyChangeNotifier,
    NtfySettings, WebhookChangeNotifier, WebhookSettings,
};

#[derive(Debug, Clone)]
pub struct DatabaseSettings {
    pub url: String,
    pub max_connections: u32,
}

#[derive(Debug, Clone)]
pub struct SearchSettings {
    pub searxng_address: String,
    pub timeout: Duration,
    pub cost: Cost,
    pub default_limit: usize,
}

#[derive(Debug, Clone)]
pub struct BrowserSettings {
    pub endpoint: String,
    pub proxy_listen: SocketAddr,
    pub proxy_address: Option<String>,
    pub user_agent: Option<String>,
    pub connect_timeout: Duration,
    pub command_timeout: Duration,
}

#[derive(Clone)]
pub struct XplorySettings {
    pub database: Option<DatabaseSettings>,
    pub data_directory: Option<PathBuf>,
    pub policy: DestinationPolicy,
    pub fetch: FetchSettings,
    pub read: ReadSettings,
    pub retention: Duration,
    pub should_ask_sites_for_metadata: bool,
    pub search: Option<SearchSettings>,
    pub browser: Option<BrowserSettings>,
    pub browsing: BrowsingSettings,
    pub scripting: Option<ScriptingSettings>,
    pub ntfy: Vec<NtfySettings>,
    pub webhooks: Vec<WebhookSettings>,
    pub proxies: Vec<UpstreamProxy>,
    pub sites: Vec<SiteRule>,
}

pub struct Xplory {
    pub access: Arc<AccessApplication>,
    pub reading: Arc<ReadingApplication>,
    pub search: Arc<SearchWeb>,
    pub browsing: Arc<BrowsingApplication>,
    pub scripting: Arc<ScriptingApplication>,
    pub watching: WatchingApplication,
    can_search: bool,
    can_render: bool,
    can_run: bool,
    #[cfg(feature = "postgres")]
    database: Option<PostgresDatabase>,
    proxy: Option<PolicyForwardProxy>,
    _named_proxies: Vec<PolicyForwardProxy>,
    proxies: Vec<String>,
    limits: BTreeMap<&'static str, BTreeMap<&'static str, u64>>,
}

struct Stores {
    keys: Arc<dyn KeyRepository>,
    ledger: Arc<dyn BudgetLedger>,
    records: Arc<dyn ReadRecordRepository>,
    programs: Arc<dyn ProgramRepository>,
    watches: Arc<dyn WatchRepository>,
    #[cfg(feature = "postgres")]
    database: Option<PostgresDatabase>,
}

impl Default for XplorySettings {
    fn default() -> Self {
        Self {
            database: None,
            data_directory: None,
            policy: DestinationPolicy::public_only(),
            fetch: FetchSettings::default(),
            read: ReadSettings::default(),
            retention: Duration::from_secs(30 * 24 * 3600),
            should_ask_sites_for_metadata: true,
            search: None,
            browser: None,
            browsing: BrowsingSettings::default(),
            scripting: Some(ScriptingSettings::default()),
            ntfy: Vec::new(),
            webhooks: Vec::new(),
            proxies: Vec::new(),
            sites: Vec::new(),
        }
    }
}

impl Xplory {
    pub async fn start(settings: XplorySettings) -> Result<Self> {
        let clock: Arc<dyn Clock> = Arc::new(SystemClock);
        let ids: Arc<dyn IdGenerator> = Arc::new(UuidV7IdGenerator);
        let stores = Stores::open(settings.database.as_ref()).await?;
        let (bodies, profiles): (Arc<dyn BodyStore>, Arc<dyn ProfileStore>) =
            match &settings.data_directory {
                Some(directory) => (
                    Arc::new(DiskBodyStore::new(directory.join("bodies"))),
                    Arc::new(DiskProfileStore::new(directory.join("profiles"))),
                ),
                None => (
                    Arc::new(MemoryBodyStore::new()),
                    Arc::new(MemoryProfileStore::new()),
                ),
            };

        let access = Arc::new(AccessApplication::new(AccessApplicationDeps {
            keys: stores.keys,
            tokens: Arc::new(RandomTokenGenerator),
            hasher: Arc::new(Sha256TokenHasher),
            limiter: Arc::new(MemoryRequestLimiter::new()),
            ledger: stores.ledger,
            ids: Arc::clone(&ids),
            clock: Arc::clone(&clock),
        }));

        let policy = Arc::new(settings.policy);
        let resolver: Arc<dyn HostResolver> = Arc::new(TokioHostResolver);
        let most_sessions = settings.browsing.max_sessions_per_key;
        let max_dns_answers = settings.fetch.max_dns_answers;
        let sites = SiteRules::new(settings.sites);
        let max_bytes = settings.fetch.max_bytes;
        let mut fetch = settings.fetch;
        fetch.sites = sites.clone();
        let admission = Arc::new(AdmitDestination::new(
            Arc::clone(&policy),
            Arc::clone(&resolver),
            Arc::new(ReqwestDocumentFetcher::new(
                Arc::clone(&policy),
                Arc::clone(&resolver),
                fetch.clone(),
            )?),
            max_dns_answers,
        ));
        let guard = Arc::new(LocalDestinationGuard::new(admission));
        let mut named_proxies = Vec::new();
        for (index, upstream) in settings.proxies.iter().enumerate() {
            let listen = proxy_listen(settings.browser.as_ref(), index + 1);
            let proxy =
                PolicyForwardProxy::start(listen, Arc::clone(&guard) as _, Some(upstream.clone()))
                    .await?;
            fetch
                .proxies
                .insert(upstream.name().to_owned(), proxy.local_address());
            named_proxies.push(proxy);
        }
        let fetcher: Arc<dyn DocumentFetcher> =
            Arc::new(ReqwestDocumentFetcher::new(policy, resolver, fetch)?);
        let mut read_settings = settings.read;
        read_settings.sites = sites;
        let proxy_names: Vec<String> = settings
            .proxies
            .iter()
            .map(|upstream| upstream.name().to_owned())
            .collect();
        read_settings.proxies.clone_from(&proxy_names);

        let (engine, proxy) = match &settings.browser {
            Some(browser) => {
                let proxy =
                    PolicyForwardProxy::start(browser.proxy_listen, Arc::clone(&guard) as _, None)
                        .await?;
                let address = browser
                    .proxy_address
                    .clone()
                    .unwrap_or_else(|| proxy.local_address().to_string());
                let host = address
                    .rsplit_once(':')
                    .map_or(address.as_str(), |(host, _)| host);
                let named_addresses = settings
                    .proxies
                    .iter()
                    .zip(&named_proxies)
                    .map(|(upstream, proxy)| {
                        let port = proxy.local_address().port();
                        (upstream.name().to_owned(), format!("http://{host}:{port}"))
                    })
                    .collect();
                (
                    browser_engine(browser, format!("http://{address}"), &named_addresses)?,
                    Some(proxy),
                )
            }
            None => (
                Arc::new(DisabledBrowserEngine) as Arc<dyn BrowserEngine>,
                None,
            ),
        };
        let can_render = engine.is_available();
        let browsing = Arc::new(BrowsingApplication::new(BrowsingApplicationDeps {
            engine,
            profiles,
            guard,
            ids: Arc::clone(&ids),
            clock: Arc::clone(&clock),
            budget: access.budget.clone(),
            settings: BrowsingSettings {
                session_cost: read_settings.browser_cost,
                ..settings.browsing
            },
        }));
        let renderer: Arc<dyn PageRenderer> = if can_render {
            Arc::new(LocalPageRenderer::new(
                Arc::clone(&browsing) as Arc<dyn BrowsingFacade>
            ))
        } else {
            Arc::new(DisabledPageRenderer)
        };

        let reading = Arc::new(ReadingApplication::new(
            ReadPageDeps {
                fetcher: Arc::clone(&fetcher),
                decoder: Arc::new(PdfDocumentDecoder::new(Arc::new(FeedDocumentDecoder::new(
                    Arc::new(EncodingDocumentDecoder),
                )))),
                extractor: Arc::new(HtmlDocumentExtractor),
                picker: Arc::new(HtmlDocumentExtractor),
                renderer,
                budget: access.budget.clone(),
                site_resolvers: site_resolvers(settings.should_ask_sites_for_metadata, &fetcher),
                records: stores.records,
                bodies,
                fingerprinter: Arc::new(Sha256RequestFingerprinter),
                open_pages: Arc::new(LocalOpenPageReader::new(
                    Arc::clone(&browsing) as Arc<dyn BrowsingFacade>
                )),
                ids: Arc::clone(&ids),
                clock: Arc::clone(&clock),
                settings: read_settings,
            },
            settings.retention,
        ));

        let (searcher, search_cost, search_limit): (Arc<dyn WebSearcher>, Cost, usize) =
            match &settings.search {
                Some(search) => (
                    Arc::new(SearxngWebSearcher::new(
                        &search.searxng_address,
                        search.timeout,
                    )?),
                    search.cost,
                    search.default_limit,
                ),
                None => (Arc::new(DisabledWebSearcher), Cost::new(1), 10),
            };
        let can_search = searcher.can_search();
        let search = Arc::new(SearchWeb::new(
            searcher,
            access.budget.clone(),
            search_cost,
            search_limit,
        ));

        let scripting_settings = settings.scripting.unwrap_or_default();
        let longest_run = scripting_settings.max_timeout;
        let (translator, runtime) = script_engine(settings.scripting.is_some());
        let can_run = settings.scripting.is_some() && cfg!(feature = "scripting");
        let scripting = Arc::new(ScriptingApplication::new(ScriptingApplicationDeps {
            programs: stores.programs,
            translator,
            versioner: Arc::new(Sha256SourceVersioner),
            runtime,
            hosts: Arc::new(LocalProgramHostProvider::new(
                Arc::clone(&reading.read_page),
                Arc::clone(&search),
                Arc::clone(&browsing),
            )),
            budget: access.budget.clone(),
            ids: Arc::clone(&ids),
            clock: Arc::clone(&clock),
            settings: scripting_settings,
        }));

        let mut of_a_read = reading.describe_limits.of_a_read();
        of_a_read.push(("limits.max_bytes", max_bytes));
        let of_a_run = u64::try_from(longest_run.as_millis()).unwrap_or(u64::MAX);
        let limits = [
            ("batch", reading.describe_limits.of_a_batch()),
            ("read", of_a_read),
            ("run", vec![("timeout_ms", of_a_run)]),
            ("search", vec![("limit", MAX_RESULTS as u64)]),
            (
                "session",
                vec![("open", most_sessions as u64), ("steps", MAX_STEPS as u64)],
            ),
            ("watch", vec![("open", MAX_WATCHES_PER_KEY as u64)]),
        ]
        .into_iter()
        .map(|(request, limits)| (request, limits.into_iter().collect()))
        .collect();

        let watching = WatchingApplication::new(WatchingApplicationDeps {
            watches: stores.watches,
            sources: Arc::new(LocalWatchedSourceReader::new(
                Arc::clone(&reading.read_page),
                Arc::clone(&scripting) as Arc<dyn ScriptingFacade>,
            )),
            owners: Arc::new(LocalWatchOwnerDirectory::new(Arc::clone(&access))),
            notifiers: notifiers(settings.ntfy, settings.webhooks)?,
            ids,
            clock,
        });

        Ok(Self {
            access,
            reading,
            search,
            browsing,
            scripting,
            watching,
            can_search,
            can_render,
            can_run,
            #[cfg(feature = "postgres")]
            database: stores.database,
            proxy,
            _named_proxies: named_proxies,
            proxies: proxy_names,
            limits,
        })
    }

    pub fn browser_traffic(&self) -> Option<BrowserTrafficDto> {
        self.proxy.as_ref().map(PolicyForwardProxy::traffic)
    }

    pub fn can_search(&self) -> bool {
        self.can_search
    }

    pub fn can_render(&self) -> bool {
        self.can_render
    }

    pub fn can_run(&self) -> bool {
        self.can_run
    }

    pub async fn is_ready(&self) -> bool {
        #[cfg(feature = "postgres")]
        if let Some(database) = &self.database {
            return database.is_reachable().await;
        }
        true
    }

    pub async fn maintain(&self) -> Result<()> {
        let expired = self.reading.expire_reads.execute().await;
        let closed = self.browsing.close_idle_sessions.execute().await;
        expired?;
        closed?;
        Ok(())
    }

    pub fn proxies(&self) -> &[String] {
        &self.proxies
    }

    pub fn limits(&self) -> &BTreeMap<&'static str, BTreeMap<&'static str, u64>> {
        &self.limits
    }

    pub async fn check_watches(&self) -> Result<usize> {
        self.watching.check_watches.check_due().await
    }

    pub async fn stop(&self) {
        self.browsing.close_idle_sessions.close_all().await;
    }
}

impl Stores {
    async fn open(database: Option<&DatabaseSettings>) -> Result<Self> {
        let Some(settings) = database else {
            let events = Arc::new(MemoryEventLog::new());
            return Ok(Self {
                keys: Arc::new(MemoryKeyRepository::new(Arc::clone(&events))),
                ledger: Arc::new(MemoryBudgetLedger::new()),
                records: Arc::new(MemoryReadRecordRepository::new(Arc::clone(&events))),
                programs: Arc::new(MemoryProgramRepository::new(Arc::clone(&events))),
                watches: Arc::new(MemoryWatchRepository::new(events)),
                #[cfg(feature = "postgres")]
                database: None,
            });
        };
        Self::postgres(settings).await
    }

    #[cfg(feature = "postgres")]
    async fn postgres(settings: &DatabaseSettings) -> Result<Self> {
        use crate::access::infrastructure::{PostgresBudgetLedger, PostgresKeyRepository};
        use crate::reading::infrastructure::PostgresReadRecordRepository;
        use crate::scripting::infrastructure::PostgresProgramRepository;
        use crate::watching::infrastructure::PostgresWatchRepository;

        let database = PostgresDatabase::connect(&settings.url, settings.max_connections).await?;
        let pending = database.pending_migrations().await?;
        if !pending.is_empty() {
            return Err(DomainError::unavailable(format!(
                "the database is missing migrations ({}); run the migrate command first",
                pending.join(", ")
            )));
        }
        Ok(Self {
            keys: Arc::new(PostgresKeyRepository::new(&database)),
            ledger: Arc::new(PostgresBudgetLedger::new(&database)),
            records: Arc::new(PostgresReadRecordRepository::new(&database)),
            programs: Arc::new(PostgresProgramRepository::new(&database)),
            watches: Arc::new(PostgresWatchRepository::new(&database)),
            database: Some(database),
        })
    }

    #[cfg(not(feature = "postgres"))]
    async fn postgres(_settings: &DatabaseSettings) -> Result<Self> {
        Err(DomainError::unavailable(
            "this build has no PostgreSQL support",
        ))
    }
}

fn proxy_listen(browser: Option<&BrowserSettings>, offset: usize) -> SocketAddr {
    let Some(listen) = browser.map(|browser| browser.proxy_listen) else {
        return SocketAddr::from(([127, 0, 0, 1], 0));
    };
    let port = match listen.port() {
        0 => 0,
        port => port.saturating_add(u16::try_from(offset).unwrap_or(u16::MAX)),
    };
    SocketAddr::new(listen.ip(), port)
}

fn notifiers(
    ntfy: Vec<NtfySettings>,
    webhooks: Vec<WebhookSettings>,
) -> Result<Vec<Arc<dyn ChangeNotifier>>> {
    let ntfy = ntfy.into_iter().map(|settings| {
        Ok(Arc::new(NtfyChangeNotifier::new(settings)?) as Arc<dyn ChangeNotifier>)
    });
    let webhooks = webhooks.into_iter().map(|settings| {
        Ok(Arc::new(WebhookChangeNotifier::new(settings)?) as Arc<dyn ChangeNotifier>)
    });
    ntfy.chain(webhooks).collect()
}

fn site_resolvers(
    is_enabled: bool,
    fetcher: &Arc<dyn DocumentFetcher>,
) -> Vec<Arc<dyn SiteMetadataResolver>> {
    if !is_enabled {
        return Vec::new();
    }
    vec![Arc::new(OembedSiteMetadataResolver::new(
        Arc::clone(fetcher),
        OembedProvider::well_known(),
    ))]
}

#[cfg(feature = "browser")]
fn browser_engine(
    settings: &BrowserSettings,
    proxy: String,
    named_proxies: &HashMap<String, String>,
) -> Result<Arc<dyn BrowserEngine>> {
    use crate::browsing::infrastructure::{CdpBrowserEngine, CdpSettings};

    Ok(Arc::new(CdpBrowserEngine::new(CdpSettings {
        endpoint: settings.endpoint.clone(),
        proxy: Some(proxy),
        named_proxies: named_proxies.clone(),
        user_agent: settings.user_agent.clone(),
        connect_timeout: settings.connect_timeout,
        command_timeout: settings.command_timeout,
    })))
}

#[cfg(not(feature = "browser"))]
fn browser_engine(
    _settings: &BrowserSettings,
    _proxy: String,
    _named_proxies: &HashMap<String, String>,
) -> Result<Arc<dyn BrowserEngine>> {
    Err(DomainError::unavailable(
        "this build has no browser support",
    ))
}

#[cfg(feature = "scripting")]
fn script_engine(is_enabled: bool) -> (Arc<dyn SourceTranslator>, Arc<dyn ScriptRuntime>) {
    use crate::scripting::infrastructure::{QuickJsScriptRuntime, SwcSourceTranslator};

    if is_enabled {
        return (
            Arc::new(SwcSourceTranslator),
            Arc::new(QuickJsScriptRuntime),
        );
    }
    (
        Arc::new(DisabledSourceTranslator),
        Arc::new(DisabledScriptRuntime),
    )
}

#[cfg(not(feature = "scripting"))]
fn script_engine(_is_enabled: bool) -> (Arc<dyn SourceTranslator>, Arc<dyn ScriptRuntime>) {
    (
        Arc::new(DisabledSourceTranslator),
        Arc::new(DisabledScriptRuntime),
    )
}
