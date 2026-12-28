mod api;
mod commands;
mod config;
mod telemetry;

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};

use crate::config::Config;

const DEFAULT_CONFIG: &str = "config/xplory.toml";

#[derive(Debug, Parser)]
#[command(name = "xplory", version, about = "Reads the web for programs")]
struct Cli {
    /// The configuration file; without it config/xplory.toml is used when it exists.
    #[arg(long, global = true, env = "XPLORY_CONFIG")]
    config: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Serve the HTTP API.
    Serve,
    /// Apply the database migrations.
    Migrate {
        /// Only list the migrations that are not applied yet.
        #[arg(long)]
        status: bool,
    },
    /// Manage the keys clients authenticate with.
    #[command(subcommand)]
    Key(KeyCommand),
    /// Manage the browser profiles (stored cookies).
    #[command(subcommand)]
    Profile(ProfileCommand),
    /// Validate the configuration and print what is enabled.
    Check,
}

#[derive(Debug, Subcommand)]
enum KeyCommand {
    /// Issue a key and print its token, which cannot be shown again.
    Create {
        #[arg(long)]
        name: String,
        /// read, search, run, render, programs, saved, profile, ignore_robots, admin.
        #[arg(long = "capability", value_delimiter = ',', required = true)]
        capabilities: Vec<String>,
        #[arg(long = "profile", value_delimiter = ',')]
        profiles: Vec<String>,
        #[arg(long, default_value_t = 60)]
        requests_per_minute: u32,
        #[arg(long, default_value_t = 4)]
        concurrent_requests: u32,
        /// Cost units a day; 0 means no limit.
        #[arg(long, default_value_t = 0)]
        daily_cost: u64,
        /// An RFC 3339 instant after which the key stops working.
        #[arg(long)]
        expires_at: Option<String>,
    },
    List,
    Revoke {
        id: String,
    },
}

#[derive(Debug, Subcommand)]
enum ProfileCommand {
    /// Store the cookies of a JSON file (a cookie list or a storage state) as a profile.
    Import {
        name: String,
        /// `-` reads it from the standard input, so it can come from another machine.
        file: PathBuf,
    },
    List,
    Remove {
        name: String,
    },
}

#[tokio::main]
async fn main() -> ExitCode {
    let cli = Cli::parse();
    let path = cli.config.or_else(|| {
        let default = PathBuf::from(DEFAULT_CONFIG);
        default.is_file().then_some(default)
    });
    let outcome = match Config::load(path.as_deref()) {
        Ok(config) => commands::run(cli.command, config).await,
        Err(error) => Err(error),
    };
    match outcome {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("xplory: {error}");
            ExitCode::FAILURE
        }
    }
}
