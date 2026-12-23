//! CLI entrypoint for lolz-bot.
#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::todo,
    clippy::unimplemented,
    clippy::indexing_slicing,
    clippy::string_slice,
    clippy::print_stdout,
    clippy::print_stderr
)]

use std::io::Write as _;
use std::path::PathBuf;

use anyhow::{bail, Context as _};
use tracing_subscriber::EnvFilter;

use lolz_bot::app;
use lolz_bot::config::Config;

const HELP: &str = "Usage: lolz-bot [serve|check] [--env-file PATH]\n\n\
Commands:\n  serve   Run the Telegram bot and background jobs (default)\n  \
check   Validate configuration and both API tokens\n";

fn parse_args() -> anyhow::Result<(String, Option<PathBuf>)> {
    let mut command = String::from("serve");
    let mut env_file: Option<PathBuf> = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "serve" | "check" => command = arg,
            "--env-file" => {
                let path = args.next().context("--env-file requires a path argument")?;
                env_file = Some(PathBuf::from(path));
            }
            "--help" | "-h" => {
                let mut stdout = std::io::stdout();
                stdout.write_all(HELP.as_bytes())?;
                std::process::exit(0);
            }
            other => bail!("unknown argument: {other}"),
        }
    }
    Ok((command, env_file))
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let (command, env_file) = parse_args()?;
    let config = Config::load(env_file.as_deref())?;
    let filter = EnvFilter::try_new(&config.log_level).context("invalid LOG_LEVEL filter")?;
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(false)
        .init();

    match command.as_str() {
        "serve" => app::run(config).await?,
        "check" => app::check(config).await?,
        other => bail!("unknown command: {other}"),
    }
    Ok(())
}
