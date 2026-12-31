use std::collections::HashSet;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use figment::Figment;
use figment::providers::{Env, Format, Toml};
use serde::Deserialize;
use xplory::access::contract::Cost;
use xplory::browsing::application::BrowsingSettings;
use xplory::browsing::infrastructure::UpstreamProxy;
use xplory::kernel::DomainError;
use xplory::reading::domain::{DestinationPolicy, PrivateAllowance};
use xplory::reading::domain::{RenderPolicy, SiteRule};
use xplory::scripting::application::ScriptingSettings;
use xplory::watching::domain::DestinationName;
use xplory::watching::infrastructure::{NtfySettings, WebhookSettings};
use xplory::{BrowserSettings, DatabaseSettings, SearchSettings, XplorySettings};

const ENVIRONMENT_PREFIX: &str = "XPLORY_";

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Config {
    pub(crate) server: ServerConfig,
    pub(crate) auth: AuthConfig,
    pub(crate) database: Option<DatabaseConfig>,
    pub(crate) storage: StorageConfig,
    pub(crate) fetch: FetchConfig,
    pub(crate) read: ReadConfig,
    pub(crate) costs: CostsConfig,
    pub(crate) search: Option<SearchConfig>,
    pub(crate) browser: Option<BrowserConfig>,
    pub(crate) scripting: ScriptingConfig,
    pub(crate) notices: NoticesConfig,
    pub(crate) proxies: Vec<ProxyConfig>,
    pub(crate) sites: Vec<SiteConfig>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct ServerConfig {
    pub(crate) listen: SocketAddr,
    pub(crate) request_timeout_seconds: u64,
    pub(crate) max_body_bytes: usize,
    pub(crate) log_format: LogFormat,
    pub(crate) maintenance_minutes: u64,
    pub(crate) web_interface: bool,
    pub(crate) otlp_endpoint: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum LogFormat {
    Json,
    Text,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct AuthConfig {
    pub(crate) required: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct DatabaseConfig {
    pub(crate) url: String,
    #[serde(default = "default_connections")]
    pub(crate) max_connections: u32,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct StorageConfig {
    pub(crate) data_directory: Option<PathBuf>,
    pub(crate) retention_days: u64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct FetchConfig {
    pub(crate) user_agent: Option<String>,
    pub(crate) robots_product: Option<String>,
    pub(crate) respect_robots: bool,
    pub(crate) timeout_ms: u64,
    pub(crate) max_bytes: u64,
    pub(crate) max_redirects: u32,
    pub(crate) per_host_concurrency: usize,
    pub(crate) per_host_pause_ms: u64,
    pub(crate) allowed_ports: Vec<u16>,
    pub(crate) allow_private: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct ReadConfig {
    pub(crate) cache_seconds: u64,
    pub(crate) ask_sites_for_metadata: bool,
    pub(crate) max_part_chars: usize,
    pub(crate) max_batch_bytes: u64,
    pub(crate) history_page_size: usize,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct CostsConfig {
    pub(crate) partial: u64,
    pub(crate) fetch: u64,
    pub(crate) browser: u64,
    pub(crate) search: u64,
    pub(crate) run: u64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SearchConfig {
    pub(crate) searxng_url: String,
    #[serde(default = "default_search_timeout")]
    pub(crate) timeout_ms: u64,
    #[serde(default = "default_search_limit")]
    pub(crate) default_limit: usize,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct BrowserConfig {
    pub(crate) endpoint: String,
    #[serde(default = "default_proxy_listen")]
    pub(crate) proxy_listen: SocketAddr,
    pub(crate) proxy_address: Option<String>,
    pub(crate) user_agent: Option<String>,
    #[serde(default = "default_pages")]
    pub(crate) max_pages: usize,
    #[serde(default = "default_page_timeout")]
    pub(crate) page_timeout_ms: u64,
    #[serde(default = "default_idle_minutes")]
    pub(crate) session_idle_minutes: u64,
    #[serde(default = "default_pages")]
    pub(crate) max_sessions_per_key: usize,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct ScriptingConfig {
    pub(crate) enabled: bool,
    pub(crate) timeout_ms: u64,
    pub(crate) max_timeout_ms: u64,
    pub(crate) memory_mb: usize,
    pub(crate) max_calls: usize,
    pub(crate) max_output_kb: usize,
    pub(crate) max_log_lines: usize,
    pub(crate) max_concurrent_runs: usize,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct NoticesConfig {
    pub(crate) ntfy: Vec<NtfyConfig>,
    pub(crate) webhook: Vec<WebhookConfig>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct NtfyConfig {
    pub(crate) name: String,
    #[serde(default = "default_ntfy_server")]
    pub(crate) server: String,
    pub(crate) topic: String,
    pub(crate) token_env: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct WebhookConfig {
    pub(crate) name: String,
    pub(crate) url: String,
    pub(crate) secret_env: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ProxyConfig {
    pub(crate) name: String,
    pub(crate) url_env: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SiteConfig {
    pub(crate) host: String,
    pub(crate) pause_ms: Option<u64>,
    pub(crate) concurrency: Option<usize>,
    pub(crate) proxy: Option<String>,
    pub(crate) render: Option<bool>,
}

impl SiteConfig {
    fn rule(&self) -> Result<SiteRule, String> {
        let fail = |error: DomainError| format!("sites: {}: {error}", self.host);
        let mut rule = SiteRule::new(&self.host).map_err(fail)?;
        rule.pause = self.pause_ms.map(Duration::from_millis);
        rule.concurrency = self.concurrency;
        rule.proxy.clone_from(&self.proxy);
        rule.render = RenderPolicy::asked(self.render);
        Ok(rule)
    }
}

impl NoticesConfig {
    fn destinations(&self) -> Result<(Vec<NtfySettings>, Vec<WebhookSettings>), String> {
        let mut names = HashSet::new();
        let mut name = |text: &str| {
            if !names.insert(text.to_owned()) {
                return Err(format!("notices: {text} is declared twice"));
            }
            DestinationName::new(text).map_err(|error| format!("notices: {error}"))
        };
        let secret = |variable: &str| {
            std::env::var(variable)
                .map_err(|_| format!("notices: the environment variable {variable} is not set"))
        };
        let ntfy = self
            .ntfy
            .iter()
            .map(|ntfy| {
                Ok(NtfySettings {
                    name: name(&ntfy.name)?,
                    server: ntfy.server.clone(),
                    topic: ntfy.topic.clone(),
                    token: ntfy.token_env.as_deref().map(secret).transpose()?,
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        let webhooks = self
            .webhook
            .iter()
            .map(|webhook| {
                Ok(WebhookSettings {
                    name: name(&webhook.name)?,
                    address: webhook.url.clone(),
                    secret: secret(&webhook.secret_env)?,
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        Ok((ntfy, webhooks))
    }
}

impl Config {
    pub(crate) fn load(path: Option<&Path>) -> Result<Self, String> {
        let mut figment = Figment::new();
        if let Some(path) = path {
            if !path.is_file() {
                return Err(format!(
                    "the configuration file {} does not exist",
                    path.display()
                ));
            }
            figment = figment.merge(Toml::file(path));
        }
        let config: Self = figment
            .merge(
                Env::prefixed(ENVIRONMENT_PREFIX)
                    .map(|key| key.as_str().replacen('_', ".", 1).into())
                    .ignore(&["config", "url", "key"]),
            )
            .extract()
            .map_err(|error| format!("the configuration is not valid: {error}"))?;
        config.settings()?;
        Ok(config)
    }

    pub(crate) fn settings(&self) -> Result<XplorySettings, String> {
        let defaults = XplorySettings::default();
        let allowances = self
            .fetch
            .allow_private
            .iter()
            .map(|text| PrivateAllowance::new(text))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| format!("fetch.allow_private: {error}"))?;
        let policy = DestinationPolicy::new(allowances, self.fetch.allowed_ports.clone())
            .map_err(|error| format!("fetch.allowed_ports: {error}"))?;
        let mut fetch = defaults.fetch;
        if let Some(user_agent) = &self.fetch.user_agent {
            fetch.user_agent.clone_from(user_agent);
        }
        if let Some(product) = &self.fetch.robots_product {
            fetch.robots_product.clone_from(product);
        }
        fetch.should_respect_robots = self.fetch.respect_robots;
        fetch.timeout = positive_millis("fetch.timeout_ms", self.fetch.timeout_ms)?;
        if self.fetch.max_bytes == 0 {
            return Err("fetch.max_bytes: must be greater than zero".to_owned());
        }
        fetch.max_bytes = self.fetch.max_bytes;
        fetch.max_redirects = self.fetch.max_redirects;
        fetch.per_host_concurrency = self.fetch.per_host_concurrency.max(1);
        fetch.per_host_pause = Duration::from_millis(self.fetch.per_host_pause_ms);
        let mut read = defaults.read;
        read.default_max_age = Duration::from_secs(self.read.cache_seconds);
        read.max_part_chars = self.read.max_part_chars;
        read.max_batch_bytes = self.read.max_batch_bytes.max(1);
        read.history_page_size = self.read.history_page_size.max(1);
        read.partial_cost = Cost::new(self.costs.partial);
        read.fetch_cost = Cost::new(self.costs.fetch);
        read.browser_cost = Cost::new(self.costs.browser);
        let mut browsing = BrowsingSettings::default();
        let browser = match &self.browser {
            Some(browser) => {
                browsing.max_pages = browser.max_pages.max(1);
                browsing.page_timeout =
                    positive_millis("browser.page_timeout_ms", browser.page_timeout_ms)?;
                browsing.session_idle_time =
                    Duration::from_secs(browser.session_idle_minutes.max(1) * 60);
                browsing.max_sessions_per_key = browser.max_sessions_per_key.max(1);
                read.render_timeout = browsing.page_timeout;
                Some(BrowserSettings {
                    endpoint: browser.endpoint.clone(),
                    proxy_listen: browser.proxy_listen,
                    proxy_address: browser.proxy_address.clone(),
                    user_agent: browser.user_agent.clone(),
                    connect_timeout: Duration::from_secs(10),
                    command_timeout: browsing.page_timeout + Duration::from_secs(5),
                })
            }
            None => None,
        };
        let scripting = if self.scripting.enabled {
            Some(ScriptingSettings {
                timeout: positive_millis("scripting.timeout_ms", self.scripting.timeout_ms)?,
                max_timeout: positive_millis(
                    "scripting.max_timeout_ms",
                    self.scripting.max_timeout_ms,
                )?,
                memory_bytes: self.scripting.memory_mb.max(4) * 1024 * 1024,
                max_host_calls: self.scripting.max_calls.max(1),
                max_output_bytes: self.scripting.max_output_kb.max(1) * 1024,
                max_log_lines: self.scripting.max_log_lines,
                max_concurrent_runs: self.scripting.max_concurrent_runs.max(1),
                run_cost: Cost::new(self.costs.run),
            })
        } else {
            None
        };
        let proxies = self
            .proxies
            .iter()
            .map(|proxy| {
                let address = std::env::var(&proxy.url_env).map_err(|_| {
                    format!(
                        "proxies: the environment variable {} is not set",
                        proxy.url_env
                    )
                })?;
                UpstreamProxy::new(&proxy.name, &address).map_err(|error| error.to_string())
            })
            .collect::<Result<Vec<_>, String>>()?;
        let sites = self
            .sites
            .iter()
            .map(SiteConfig::rule)
            .collect::<Result<Vec<_>, String>>()?;
        for (index, proxy) in self.proxies.iter().enumerate() {
            if self.proxies[..index]
                .iter()
                .any(|other| other.name == proxy.name)
            {
                return Err(format!("proxies: {} is declared twice", proxy.name));
            }
        }
        for site in &self.sites {
            if let Some(name) = &site.proxy
                && !self.proxies.iter().any(|proxy| proxy.name == *name)
            {
                return Err(format!(
                    "sites: {} names an unknown proxy {name}",
                    site.host
                ));
            }
        }
        let (ntfy, webhooks) = self.notices.destinations()?;
        Ok(XplorySettings {
            database: self.database.as_ref().map(|database| DatabaseSettings {
                url: database.url.clone(),
                max_connections: database.max_connections.max(1),
            }),
            data_directory: self.storage.data_directory.clone(),
            policy,
            fetch,
            read,
            retention: Duration::from_secs(self.storage.retention_days.max(1) * 24 * 3600),
            should_ask_sites_for_metadata: self.read.ask_sites_for_metadata,
            search: match &self.search {
                Some(search) => Some(SearchSettings {
                    searxng_address: search.searxng_url.clone(),
                    timeout: positive_millis("search.timeout_ms", search.timeout_ms)?,
                    cost: Cost::new(self.costs.search),
                    default_limit: search.default_limit.max(1),
                }),
                None => None,
            },
            browser,
            browsing,
            scripting,
            ntfy,
            webhooks,
            proxies,
            sites,
        })
    }

    pub(crate) fn request_timeout(&self) -> Duration {
        Duration::from_secs(self.server.request_timeout_seconds.max(1))
    }
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            listen: SocketAddr::from(([127, 0, 0, 1], 8787)),
            request_timeout_seconds: 660,
            max_body_bytes: 2 * 1024 * 1024,
            log_format: LogFormat::Json,
            maintenance_minutes: 10,
            web_interface: true,
            otlp_endpoint: None,
        }
    }
}

impl Default for AuthConfig {
    fn default() -> Self {
        Self { required: true }
    }
}

impl Default for StorageConfig {
    fn default() -> Self {
        Self {
            data_directory: None,
            retention_days: 30,
        }
    }
}

impl Default for FetchConfig {
    fn default() -> Self {
        Self {
            user_agent: None,
            robots_product: None,
            respect_robots: false,
            timeout_ms: 10_000,
            max_bytes: 10 * 1024 * 1024,
            max_redirects: 5,
            per_host_concurrency: 2,
            per_host_pause_ms: 500,
            allowed_ports: vec![80, 443],
            allow_private: Vec::new(),
        }
    }
}

impl Default for ReadConfig {
    fn default() -> Self {
        Self {
            cache_seconds: 300,
            ask_sites_for_metadata: true,
            max_part_chars: 200_000,
            max_batch_bytes: 16 * 1024 * 1024,
            history_page_size: 50,
        }
    }
}

impl Default for CostsConfig {
    fn default() -> Self {
        Self {
            partial: 1,
            fetch: 1,
            browser: 5,
            search: 1,
            run: 1,
        }
    }
}

impl Default for ScriptingConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            timeout_ms: 60_000,
            max_timeout_ms: 600_000,
            memory_mb: 64,
            max_calls: 200,
            max_output_kb: 1024,
            max_log_lines: 200,
            max_concurrent_runs: 4,
        }
    }
}

fn positive_millis(name: &str, milliseconds: u64) -> Result<Duration, String> {
    if milliseconds == 0 {
        return Err(format!("{name}: must be greater than zero"));
    }
    Ok(Duration::from_millis(milliseconds))
}

fn default_ntfy_server() -> String {
    "https://ntfy.sh".to_owned()
}

fn default_connections() -> u32 {
    10
}

fn default_search_timeout() -> u64 {
    10_000
}

fn default_search_limit() -> usize {
    10
}

fn default_proxy_listen() -> SocketAddr {
    SocketAddr::from(([127, 0, 0, 1], 8788))
}

fn default_pages() -> usize {
    4
}

fn default_page_timeout() -> u64 {
    30_000
}

fn default_idle_minutes() -> u64 {
    30
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_defaults_are_a_working_private_by_default_configuration() {
        let config = Config::default();
        let settings = config.settings().unwrap();
        assert!(config.auth.required);
        assert!(settings.database.is_none());
        assert!(settings.browser.is_none());
        assert!(settings.search.is_none());
        assert!(settings.scripting.is_some());
        assert!(!settings.fetch.should_respect_robots);
        assert_eq!(settings.retention, Duration::from_secs(30 * 24 * 3600));
    }

    #[test]
    fn the_example_file_is_valid_and_unknown_or_impossible_values_are_refused() {
        let example = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../config/xplory.example.toml"
        );
        let config: Config = Figment::new().merge(Toml::file(example)).extract().unwrap();
        let settings = config.settings().unwrap();
        assert!(settings.database.is_some());
        assert!(settings.browser.is_some());
        assert!(settings.search.is_some());

        let parse = |text: &str| -> Result<XplorySettings, String> {
            let config: Config = Figment::new()
                .merge(Toml::string(text))
                .extract()
                .map_err(|error| error.to_string())?;
            config.settings()
        };
        assert!(parse("[server]\nlisten = \"0.0.0.0:1\"\n").is_ok());
        assert!(parse("[server]\nlistne = \"0.0.0.0:1\"\n").is_err());
        assert!(parse("[fetch]\nallowed_ports = []\n").is_err());
        assert!(parse("[fetch]\nallow_private = [\"10.0.0.0/99\"]\n").is_err());
        assert!(parse("[fetch]\ntimeout_ms = 0\n").is_err());
        assert!(parse("[fetch]\nmax_bytes = 0\n").is_err());
        let site = "[[sites]]\nhost = \"example.com\"\npause_ms = 2000\nrender = true\n";
        assert_eq!(parse(site).unwrap().sites.len(), 1);
        assert!(parse(&format!("{site}proxy = \"nowhere\"\n")).is_err());
        assert!(parse("[[sites]]\nhost = \"example.com\"\nrender = \"maybe\"\n").is_err());
        assert!(parse("[[proxies]]\nname = \"eu\"\nurl_env = \"XPLORY_TEST_UNSET\"\n").is_err());
        let ntfy = "[[notices.ntfy]]\nname = \"phone\"\ntopic = \"alerts\"\n";
        assert_eq!(parse(ntfy).unwrap().ntfy[0].server, "https://ntfy.sh");
        assert!(parse(&ntfy.repeat(2)).is_err());
        assert!(
            parse("[[notices.webhook]]\nname = \"hook\"\nurl = \"https://example.com\"\nsecret_env = \"XPLORY_TEST_UNSET\"\n")
                .is_err()
        );
        assert!(
            parse("[scripting]\nenabled = false\n")
                .unwrap()
                .scripting
                .is_none()
        );
    }
}
