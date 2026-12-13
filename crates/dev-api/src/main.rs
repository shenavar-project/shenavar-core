//! `cargo run -p dev-api` — AppCore over HTTP on 127.0.0.1:8788, for poking at the DTOs with
//! curl. The UI itself runs only in the Tauri app (`cargo tauri dev` in `app/`).
//!
//! Against the mock:   cargo run -p mock-elmosanat -- --mode sim   (then this, defaults suffice)
//! Against the office: cargo run -p dev-api -- --base-url https://eos.example.com --now system

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context;
use app_core::{AppCore, Clock};
use clap::Parser;
use dev_api::{Api, router};
use store::Paths;

#[derive(Parser)]
struct Args {
    /// Data directory (config, cache, logs). Default: target/dev-data, so dev runs never touch
    /// the real app's files. `--system-dirs` uses the platform locations instead.
    #[arg(long)]
    dir: Option<PathBuf>,
    #[arg(long, conflicts_with = "dir")]
    system_dirs: bool,
    /// Elm-o-Sanat server; saved to config.toml (logs out when it changes).
    #[arg(long)]
    base_url: Option<String>,
    /// "now": `system`, `auto` (the mock's clock when talking to a local server, else system),
    /// or a Jalali time like "1405/07/19 14:12".
    #[arg(long, default_value = "auto")]
    now: String,
    #[arg(long, default_value = "127.0.0.1:8788")]
    listen: SocketAddr,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    let paths = if args.system_dirs {
        Paths::discover().context("no home directory")?
    } else {
        Paths::in_dir(&args.dir.clone().unwrap_or_else(|| "target/dev-data".into()))
    };
    let log_dir = app_core::logging::log_dir(&paths);
    let _guard = app_core::logging::init(&log_dir).context("logging")?;

    // Pick the clock after the base URL is known.
    let mut config = store::Config::load_or_default(&paths.config)?;
    if let Some(url) = &args.base_url {
        config.base_url = url.trim_end_matches('/').to_owned();
    }
    let clock = Clock::choose(&args.now, &config.base_url)
        .context("--now: expected system, auto or \"1405/07/19 14:12\"")?;

    let app = Arc::new(AppCore::open(paths.clone(), clock).await?);
    if args.base_url.is_some() && app.config().await.base_url != config.base_url {
        app.set_base_url(&config.base_url).await?;
    }
    let status = app.status().await?;
    tracing::info!(
        base_url = status.base_url,
        user = ?status.username,
        logged_in = status.logged_in,
        ?clock,
        data = %paths.db.parent().unwrap_or(&paths.db).display(),
        "dev-api starting"
    );

    // Background sync, like the app's poller.
    {
        let app = app.clone();
        tokio::spawn(async move {
            loop {
                let minutes = app.config().await.poll_minutes.max(1);
                if app.status().await.is_ok_and(|s| s.logged_in) {
                    let _ = app.sync().await;
                }
                tokio::time::sleep(Duration::from_secs(u64::from(minutes) * 60)).await;
            }
        });
    }

    let routes = router(Api { app, log_dir });
    let listener = tokio::net::TcpListener::bind(args.listen).await?;
    tracing::info!("listening on http://{}", args.listen);
    axum::serve(listener, routes)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    Ok(())
}
