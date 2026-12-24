use std::sync::Arc;
use std::time::Duration;

use tokio::net::TcpListener;
use tokio::signal::unix::{SignalKind, signal};
use tokio::time::{MissedTickBehavior, interval};
use tracing_subscriber::EnvFilter;
use xplory::Xplory;
use xplory::access::application::{IssueKeyCommand, RevokeKeyCommand};
use xplory::access::contract::{Caller, Capability, Cost};
use xplory::browsing::application::ImportProfileCommand;
use xplory::postgres::PostgresDatabase;

use crate::api::{ApiState, IdempotentAnswers, Metrics, router};
use crate::config::{Config, LogFormat};
use crate::{Command, KeyCommand, ProfileCommand};

const OPERATOR: &str = "operator";
const WATCH_ROUND: Duration = Duration::from_secs(30);

pub(crate) async fn run(command: Command, config: Config) -> Result<(), String> {
    match command {
        Command::Serve => serve(config).await,
        Command::Migrate { status } => migrate(&config, status).await,
        Command::Key(command) => key(command, &config).await,
        Command::Profile(command) => profile(command, &config).await,
        Command::Check => check(&config),
    }
}

async fn serve(config: Config) -> Result<(), String> {
    start_logging(config.server.log_format);
    let settings = config.settings()?;
    let xplory = Arc::new(
        Xplory::start(settings)
            .await
            .map_err(|error| error.to_string())?,
    );
    let state = ApiState {
        xplory: Arc::clone(&xplory),
        is_auth_required: config.auth.required,
        request_timeout: config.request_timeout(),
        session_cost: Cost::new(config.costs.browser),
        metrics: Arc::new(Metrics::default()),
        idempotent: Arc::new(IdempotentAnswers::new(config.server.max_body_bytes)),
    };
    let listener = TcpListener::bind(config.server.listen)
        .await
        .map_err(|error| format!("cannot listen on {}: {error}", config.server.listen))?;
    let address = listener.local_addr().map_err(|error| error.to_string())?;
    if !config.auth.required && !address.ip().is_loopback() {
        tracing::warn!(%address, "keys are not required and the server is reachable from other hosts");
    }
    tracing::info!(
        %address,
        search = xplory.can_search(),
        render = xplory.can_render(),
        run = xplory.can_run(),
        "listening"
    );
    let maintenance = tokio::spawn(maintain(
        Arc::clone(&xplory),
        Duration::from_secs(config.server.maintenance_minutes.max(1) * 60),
    ));
    let watches = tokio::spawn(check_watches(Arc::clone(&xplory)));
    let served = axum::serve(listener, router(state, config.server.max_body_bytes))
        .with_graceful_shutdown(stop_signal())
        .await;
    maintenance.abort();
    watches.abort();
    xplory.stop().await;
    tracing::info!("stopped");
    served.map_err(|error| format!("the server failed: {error}"))
}

async fn maintain(xplory: Arc<Xplory>, every: Duration) {
    let mut ticks = interval(every);
    ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        ticks.tick().await;
        if let Err(error) = xplory.maintain().await {
            tracing::warn!(%error, "maintenance failed");
        }
    }
}

async fn check_watches(xplory: Arc<Xplory>) {
    let mut ticks = interval(WATCH_ROUND);
    ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        ticks.tick().await;
        if let Err(error) = xplory.check_watches().await {
            tracing::warn!(%error, "the watches could not be checked");
        }
    }
}

async fn stop_signal() {
    let (Ok(mut terminate), Ok(mut interrupt)) = (
        signal(SignalKind::terminate()),
        signal(SignalKind::interrupt()),
    ) else {
        return std::future::pending().await;
    };
    tokio::select! {
        _ = terminate.recv() => {}
        _ = interrupt.recv() => {}
    }
}

fn start_logging(format: LogFormat) {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    let builder = tracing_subscriber::fmt().with_env_filter(filter);
    let _ = match format {
        LogFormat::Json => builder.json().try_init(),
        LogFormat::Text => builder.try_init(),
    };
}

async fn migrate(config: &Config, is_status_only: bool) -> Result<(), String> {
    let database = config
        .database
        .as_ref()
        .ok_or("there is no [database] section, so there is nothing to migrate")?;
    let database = PostgresDatabase::connect(&database.url, 2)
        .await
        .map_err(|error| error.to_string())?;
    let pending = database
        .pending_migrations()
        .await
        .map_err(|error| error.to_string())?;
    if is_status_only {
        match pending.is_empty() {
            true => println!("every migration is applied"),
            false => pending.iter().for_each(|name| println!("pending: {name}")),
        }
        return Ok(());
    }
    database
        .migrate()
        .await
        .map_err(|error| error.to_string())?;
    println!("applied {} migrations", pending.len());
    Ok(())
}

async fn offline(config: &Config) -> Result<Xplory, String> {
    let mut settings = config.settings()?;
    settings.browser = None;
    settings.search = None;
    Xplory::start(settings)
        .await
        .map_err(|error| error.to_string())
}

async fn key(command: KeyCommand, config: &Config) -> Result<(), String> {
    if config.database.is_none() {
        return Err(
            "keys need a [database] section: without one they are lost when the command ends"
                .to_owned(),
        );
    }
    let xplory = offline(config).await?;
    match command {
        KeyCommand::Create {
            name,
            capabilities,
            profiles,
            requests_per_minute,
            concurrent_requests,
            daily_cost,
            expires_at,
        } => {
            let issued = xplory
                .access
                .issue_key
                .execute(IssueKeyCommand {
                    name,
                    capabilities,
                    profiles,
                    requests_per_minute,
                    concurrent_requests,
                    daily_cost,
                    expires_at,
                })
                .await
                .map_err(|error| error.to_string())?;
            println!("id: {}", issued.key.id);
            println!("name: {}", issued.key.name);
            println!(
                "capabilities: {}",
                named(&issued.key.capabilities).join(", ")
            );
            println!("token: {}", issued.token);
            eprintln!("Keep the token now: it is stored only as a hash and cannot be shown again.");
        }
        KeyCommand::List => {
            let keys = xplory
                .access
                .list_keys
                .execute()
                .await
                .map_err(|error| error.to_string())?;
            for key in keys {
                let state = match (&key.revoked_at, &key.expires_at) {
                    (Some(revoked), _) => format!("revoked {revoked}"),
                    (None, Some(expires)) => format!("expires {expires}"),
                    (None, None) => "active".to_owned(),
                };
                println!(
                    "{}  {}  xpl_{}_…  [{}]  {}",
                    key.id,
                    key.name,
                    key.prefix,
                    named(&key.capabilities).join(","),
                    state
                );
            }
        }
        KeyCommand::Revoke { id } => {
            let key = xplory
                .access
                .revoke_key
                .execute(RevokeKeyCommand { key_id: id })
                .await
                .map_err(|error| error.to_string())?;
            println!("revoked {} ({})", key.id, key.name);
        }
    }
    Ok(())
}

async fn profile(command: ProfileCommand, config: &Config) -> Result<(), String> {
    if config.storage.data_directory.is_none() {
        return Err(
            "profiles need storage.data_directory: without it they are lost when the command ends"
                .to_owned(),
        );
    }
    let xplory = offline(config).await?;
    let caller = Caller::trusted(OPERATOR);
    match command {
        ProfileCommand::Import { name, file } => {
            let cookies_json = std::fs::read_to_string(&file)
                .map_err(|error| format!("cannot read {}: {error}", file.display()))?;
            let imported = xplory
                .browsing
                .import_profile
                .execute(ImportProfileCommand {
                    caller,
                    name: name.clone(),
                    cookies_json,
                })
                .await
                .map_err(|error| error.to_string())?;
            println!("stored {imported} cookies as profile {name}");
        }
        ProfileCommand::List => {
            let profiles = xplory
                .browsing
                .list_profiles
                .execute(caller)
                .await
                .map_err(|error| error.to_string())?;
            profiles.iter().for_each(|name| println!("{name}"));
        }
        ProfileCommand::Remove { name } => {
            xplory
                .browsing
                .remove_profile
                .execute(caller, name.clone())
                .await
                .map_err(|error| error.to_string())?;
            println!("removed profile {name}");
        }
    }
    Ok(())
}

fn check(config: &Config) -> Result<(), String> {
    let settings = config.settings()?;
    let state = |is_enabled: bool| if is_enabled { "enabled" } else { "disabled" };
    println!("listen: {}", config.server.listen);
    println!(
        "keys: {}",
        if config.auth.required {
            "required"
        } else {
            "NOT required"
        }
    );
    println!(
        "database: {}",
        if settings.database.is_some() {
            "postgresql"
        } else {
            "memory (lost on restart)"
        }
    );
    println!(
        "storage: {}",
        settings
            .data_directory
            .as_ref()
            .map_or("memory (lost on restart)".to_owned(), |directory| directory
                .display()
                .to_string())
    );
    println!("search: {}", state(settings.search.is_some()));
    println!("browser: {}", state(settings.browser.is_some()));
    println!("scripts: {}", state(settings.scripting.is_some()));
    println!(
        "robots.txt: {}",
        if settings.fetch.should_respect_robots {
            "obeyed"
        } else {
            "ignored"
        }
    );
    Ok(())
}

fn named(capabilities: &[Capability]) -> Vec<&'static str> {
    capabilities.iter().map(Capability::as_str).collect()
}
