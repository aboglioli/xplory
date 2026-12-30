use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use crate::access::application::AccessApplication;
use crate::access::contract::Cost;
use crate::browsing::application::{BrowsingApplication, BrowsingSettings};
use crate::browsing::contract::BrowserTrafficDto;
use crate::browsing::infrastructure::{PolicyForwardProxy, UpstreamProxy};
use crate::kernel::Result;
#[cfg(feature = "postgres")]
use crate::postgres::PostgresDatabase;
use crate::reading::application::{ReadSettings, ReadingApplication};
use crate::reading::domain::{DestinationPolicy, SiteRule};
use crate::reading::infrastructure::FetchSettings;
use crate::scripting::application::{ScriptingApplication, ScriptingSettings};
use crate::search::application::SearchWeb;
use crate::watching::application::WatchingApplication;
use crate::watching::infrastructure::{NtfySettings, WebhookSettings};
use crate::xplory_builder::XploryBuilder;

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
    pub(crate) can_search: bool,
    pub(crate) can_render: bool,
    pub(crate) can_run: bool,
    #[cfg(feature = "postgres")]
    pub(crate) database: Option<PostgresDatabase>,
    pub(crate) proxy: Option<PolicyForwardProxy>,
    pub(crate) _named_proxies: Vec<PolicyForwardProxy>,
    pub(crate) proxies: Vec<String>,
    pub(crate) limits: BTreeMap<&'static str, BTreeMap<&'static str, u64>>,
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
    pub fn builder(settings: XplorySettings) -> XploryBuilder {
        XploryBuilder::new(settings)
    }

    pub async fn start(settings: XplorySettings) -> Result<Self> {
        Self::builder(settings).start().await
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
