use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;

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
use crate::browsing::contract::BrowsingFacade;
use crate::browsing::domain::{BrowserEngine, ProfileStore};
use crate::browsing::infrastructure::{
    DisabledBrowserEngine, DiskProfileStore, LocalDestinationGuard, MemoryProfileStore,
    PolicyForwardProxy,
};
use crate::event_log::MemoryEventLog;
use crate::kernel::{Clock, DomainError, IdGenerator, Result, SystemClock, UuidV7IdGenerator};
#[cfg(feature = "postgres")]
use crate::postgres::PostgresDatabase;
use crate::reading::application::{AdmitDestination, ReadPageDeps, ReadingApplication};
use crate::reading::domain::{
    BodyStore, DocumentExtractor, DocumentFetcher, FirstOpinionReadHeuristic, HostResolver,
    PageAllowance, PageSource, PageSources, ReadHeuristic, ReadRecordRepository,
    SignalReadHeuristic, SiteMetadataResolver, SiteRules,
};
use crate::reading::infrastructure::{
    DiskBodyStore, EncodingDocumentDecoder, FeedDocumentDecoder, FetchPageSource,
    HtmlDocumentExtractor, HtmlPageInspector, LocalBrowserPageSource, LocalOpenPageReader,
    MemoryBodyStore, MemoryReadRecordRepository, OembedProvider, OembedSiteMetadataResolver,
    PdfDocumentDecoder, ReqwestDocumentFetcher, Sha256RequestFingerprinter, TokioHostResolver,
};
use crate::scripting::application::{ScriptingApplication, ScriptingApplicationDeps};
use crate::scripting::domain::{ProgramRepository, ScriptRuntime, SourceTranslator};
use crate::scripting::infrastructure::{
    DisabledScriptRuntime, DisabledSourceTranslator, LocalProgramHostProvider,
    MemoryProgramRepository, Sha256SourceVersioner,
};
use crate::search::application::SearchWeb;
use crate::search::domain::{MAX_RESULTS, WebSearcher};
use crate::search::infrastructure::{DisabledWebSearcher, SearxngWebSearcher};
use crate::service::{BrowserSettings, DatabaseSettings, Xplory, XplorySettings};
use crate::watching::application::{
    MAX_WATCHES_PER_KEY, WatchingApplication, WatchingApplicationDeps,
};
use crate::watching::domain::{ChangeNotifier, WatchRepository};
use crate::watching::infrastructure::{
    LocalWatchOwnerDirectory, LocalWatchedSourceReader, MemoryWatchRepository, NtfyChangeNotifier,
    NtfySettings, WebhookChangeNotifier, WebhookSettings,
};

pub struct XploryBuilder {
    settings: XplorySettings,
    page_sources: Vec<Arc<dyn PageSource>>,
    site_metadata_resolvers: Vec<Arc<dyn SiteMetadataResolver>>,
    read_heuristics: Vec<Arc<dyn ReadHeuristic>>,
    document_extractor: Option<Arc<dyn DocumentExtractor>>,
    document_fetcher: Option<Arc<dyn DocumentFetcher>>,
    change_notifiers: Vec<Arc<dyn ChangeNotifier>>,
    clock: Option<Arc<dyn Clock>>,
    ids: Option<Arc<dyn IdGenerator>>,
    web_searcher: Option<Arc<dyn WebSearcher>>,
    browser_engine: Option<Arc<dyn BrowserEngine>>,
    key_repository: Option<Arc<dyn KeyRepository>>,
    budget_ledger: Option<Arc<dyn BudgetLedger>>,
    read_records: Option<Arc<dyn ReadRecordRepository>>,
    program_repository: Option<Arc<dyn ProgramRepository>>,
    watch_repository: Option<Arc<dyn WatchRepository>>,
    body_store: Option<Arc<dyn BodyStore>>,
    profile_store: Option<Arc<dyn ProfileStore>>,
    script_engine: Option<(Arc<dyn SourceTranslator>, Arc<dyn ScriptRuntime>)>,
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

impl XploryBuilder {
    pub fn new(settings: XplorySettings) -> Self {
        Self {
            settings,
            page_sources: Vec::new(),
            site_metadata_resolvers: Vec::new(),
            read_heuristics: Vec::new(),
            document_extractor: None,
            document_fetcher: None,
            change_notifiers: Vec::new(),
            clock: None,
            ids: None,
            web_searcher: None,
            browser_engine: None,
            key_repository: None,
            budget_ledger: None,
            read_records: None,
            program_repository: None,
            watch_repository: None,
            body_store: None,
            profile_store: None,
            script_engine: None,
        }
    }

    #[must_use]
    pub fn page_source(mut self, source: Arc<dyn PageSource>) -> Self {
        self.page_sources.push(source);
        self
    }

    #[must_use]
    pub fn site_metadata_resolver(mut self, resolver: Arc<dyn SiteMetadataResolver>) -> Self {
        self.site_metadata_resolvers.push(resolver);
        self
    }

    #[must_use]
    pub fn read_heuristic(mut self, heuristic: Arc<dyn ReadHeuristic>) -> Self {
        self.read_heuristics.push(heuristic);
        self
    }

    #[must_use]
    pub fn document_extractor(mut self, extractor: Arc<dyn DocumentExtractor>) -> Self {
        self.document_extractor = Some(extractor);
        self
    }

    #[must_use]
    pub fn document_fetcher(mut self, fetcher: Arc<dyn DocumentFetcher>) -> Self {
        self.document_fetcher = Some(fetcher);
        self
    }

    #[must_use]
    pub fn change_notifier(mut self, notifier: Arc<dyn ChangeNotifier>) -> Self {
        self.change_notifiers.push(notifier);
        self
    }

    #[must_use]
    pub fn clock(mut self, clock: Arc<dyn Clock>) -> Self {
        self.clock = Some(clock);
        self
    }

    #[must_use]
    pub fn ids(mut self, ids: Arc<dyn IdGenerator>) -> Self {
        self.ids = Some(ids);
        self
    }

    #[must_use]
    pub fn web_searcher(mut self, web_searcher: Arc<dyn WebSearcher>) -> Self {
        self.web_searcher = Some(web_searcher);
        self
    }

    #[must_use]
    pub fn browser_engine(mut self, browser_engine: Arc<dyn BrowserEngine>) -> Self {
        self.browser_engine = Some(browser_engine);
        self
    }

    #[must_use]
    pub fn key_repository(mut self, key_repository: Arc<dyn KeyRepository>) -> Self {
        self.key_repository = Some(key_repository);
        self
    }

    #[must_use]
    pub fn budget_ledger(mut self, budget_ledger: Arc<dyn BudgetLedger>) -> Self {
        self.budget_ledger = Some(budget_ledger);
        self
    }

    #[must_use]
    pub fn read_records(mut self, read_records: Arc<dyn ReadRecordRepository>) -> Self {
        self.read_records = Some(read_records);
        self
    }

    #[must_use]
    pub fn program_repository(mut self, program_repository: Arc<dyn ProgramRepository>) -> Self {
        self.program_repository = Some(program_repository);
        self
    }

    #[must_use]
    pub fn watch_repository(mut self, watch_repository: Arc<dyn WatchRepository>) -> Self {
        self.watch_repository = Some(watch_repository);
        self
    }

    #[must_use]
    pub fn body_store(mut self, body_store: Arc<dyn BodyStore>) -> Self {
        self.body_store = Some(body_store);
        self
    }

    #[must_use]
    pub fn profile_store(mut self, profile_store: Arc<dyn ProfileStore>) -> Self {
        self.profile_store = Some(profile_store);
        self
    }

    #[must_use]
    pub fn script_engine(
        mut self,
        translator: Arc<dyn SourceTranslator>,
        runtime: Arc<dyn ScriptRuntime>,
    ) -> Self {
        self.script_engine = Some((translator, runtime));
        self
    }

    pub async fn start(self) -> Result<Xplory> {
        let settings = self.settings;
        let clock = self.clock.unwrap_or_else(|| Arc::new(SystemClock));
        let ids = self.ids.unwrap_or_else(|| Arc::new(UuidV7IdGenerator));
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
        let bodies = self.body_store.unwrap_or(bodies);
        let profiles = self.profile_store.unwrap_or(profiles);

        let access = Arc::new(AccessApplication::new(AccessApplicationDeps {
            keys: self.key_repository.unwrap_or(stores.keys),
            tokens: Arc::new(RandomTokenGenerator),
            hasher: Arc::new(Sha256TokenHasher),
            limiter: Arc::new(MemoryRequestLimiter::new()),
            ledger: self.budget_ledger.unwrap_or(stores.ledger),
            ids: Arc::clone(&ids),
            clock: Arc::clone(&clock),
        }));

        let policy = Arc::new(settings.policy);
        let resolver: Arc<dyn HostResolver> = Arc::new(TokioHostResolver);
        let most_sessions = settings.browsing.max_sessions_per_key;
        let max_dns_answers = settings.fetch.max_dns_answers;
        let sites = SiteRules::new(settings.sites);
        let allowance = PageAllowance::up_to(settings.fetch.max_bytes)?;
        let mut fetch = settings.fetch;
        fetch.sites = sites.clone();
        let admission = Arc::new(AdmitDestination::new(
            Arc::clone(&policy),
            Arc::clone(&resolver),
            match &self.document_fetcher {
                Some(fetcher) => Arc::clone(fetcher),
                None => Arc::new(ReqwestDocumentFetcher::new(
                    Arc::clone(&policy),
                    Arc::clone(&resolver),
                    fetch.clone(),
                )?),
            },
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
        let fetcher = match self.document_fetcher {
            Some(fetcher) => fetcher,
            None => Arc::new(ReqwestDocumentFetcher::new(policy, resolver, fetch)?),
        };
        let mut read_settings = settings.read;
        read_settings.sites = sites;
        let proxy_names: Vec<String> = settings
            .proxies
            .iter()
            .map(|upstream| upstream.name().to_owned())
            .collect();
        read_settings.proxies.clone_from(&proxy_names);

        let own_engine = self.browser_engine;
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
                let engine = match own_engine {
                    Some(engine) => engine,
                    None => browser_engine(browser, format!("http://{address}"), &named_addresses)?,
                };
                (engine, Some(proxy))
            }
            None => (
                own_engine.unwrap_or_else(|| Arc::new(DisabledBrowserEngine)),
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
        let mut page_sources = self.page_sources;
        page_sources.push(Arc::new(FetchPageSource::new(
            Arc::clone(&fetcher),
            Arc::new(PdfDocumentDecoder::new(Arc::new(FeedDocumentDecoder::new(
                Arc::new(EncodingDocumentDecoder),
            )))),
        )));
        page_sources.push(Arc::new(LocalBrowserPageSource::new(
            Arc::clone(&browsing) as Arc<dyn BrowsingFacade>,
            read_settings.render_timeout,
        )));
        let sources = PageSources::new(page_sources);
        let mut heuristics = self.read_heuristics;
        heuristics.push(Arc::new(read_settings.sites.clone()));
        heuristics.push(Arc::new(SignalReadHeuristic));
        let mut resolvers = self.site_metadata_resolvers;
        resolvers.extend(site_resolvers(
            settings.should_ask_sites_for_metadata,
            &fetcher,
        ));

        let reading = Arc::new(ReadingApplication::new(
            ReadPageDeps {
                sources,
                extractor: self
                    .document_extractor
                    .unwrap_or_else(|| Arc::new(HtmlDocumentExtractor)),
                inspector: Arc::new(HtmlPageInspector),
                picker: Arc::new(HtmlDocumentExtractor),
                heuristic: Arc::new(FirstOpinionReadHeuristic::new(heuristics)),
                budget: access.budget.clone(),
                site_resolvers: resolvers,
                records: self.read_records.unwrap_or(stores.records),
                bodies,
                fingerprinter: Arc::new(Sha256RequestFingerprinter),
                open_pages: Arc::new(LocalOpenPageReader::new(
                    Arc::clone(&browsing) as Arc<dyn BrowsingFacade>
                )),
                ids: Arc::clone(&ids),
                clock: Arc::clone(&clock),
                allowance,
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
        let searcher = self.web_searcher.unwrap_or(searcher);
        let can_search = searcher.can_search();
        let search = Arc::new(SearchWeb::new(
            searcher,
            access.budget.clone(),
            search_cost,
            search_limit,
        ));

        let has_scripting = settings.scripting.is_some();
        let scripting_settings = settings.scripting.unwrap_or_default();
        let longest_run = scripting_settings.max_timeout;
        let can_run =
            self.script_engine.is_some() || (has_scripting && cfg!(feature = "scripting"));
        let (translator, runtime) = self
            .script_engine
            .unwrap_or_else(|| script_engine(has_scripting));
        let scripting = Arc::new(ScriptingApplication::new(ScriptingApplicationDeps {
            programs: self.program_repository.unwrap_or(stores.programs),
            translator,
            versioner: Arc::new(Sha256SourceVersioner),
            runtime,
            hosts: Arc::new(LocalProgramHostProvider::new(
                Arc::clone(&reading) as _,
                Arc::clone(&search) as _,
                Arc::clone(&browsing) as _,
            )),
            budget: access.budget.clone(),
            ids: Arc::clone(&ids),
            clock: Arc::clone(&clock),
            settings: scripting_settings,
        }));

        let mut of_a_read = reading.describe_limits.of_a_read();
        of_a_read.push(("limits.max_bytes", allowance.page_bytes()));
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

        let mut notifiers = notifiers(settings.ntfy, settings.webhooks)?;
        notifiers.extend(self.change_notifiers);
        let watching = WatchingApplication::new(WatchingApplicationDeps {
            watches: self.watch_repository.unwrap_or(stores.watches),
            sources: Arc::new(LocalWatchedSourceReader::new(
                Arc::clone(&reading) as _,
                Arc::clone(&scripting) as _,
            )),
            owners: Arc::new(LocalWatchOwnerDirectory::new(Arc::clone(&access))),
            notifiers,
            ids,
            clock,
        });

        Ok(Xplory {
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
