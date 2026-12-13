use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, bail};
use clap::{Parser, ValueEnum};
use domain::Date;
use mock_elmosanat::{
    FaultMode, Faults, SimConfig, es_replay, personas, replay, serve, sim_router,
};
use provider_elmosanat::wire;

#[derive(Clone, Copy, ValueEnum)]
enum Mode {
    Sim,
    Replay,
    /// The new system's JSON API, from `fixtures/elmosanat-es-json`.
    EsReplay,
}

#[derive(Clone, Copy, ValueEnum)]
enum Fault {
    None,
    #[value(name = "500")]
    ServerError,
    Malformed,
    Expire,
    StuckPager,
}

/// Fake Elm-o-Sanat server for development. Binds to 127.0.0.1 only.
#[derive(Parser)]
struct Args {
    #[arg(long, value_enum, default_value = "sim")]
    mode: Mode,
    #[arg(long, default_value_t = 8787)]
    port: u16,
    /// Directory of captured pages with an `index.json` (replay mode), e.g. `fixtures/elmosanat-html`.
    #[arg(long)]
    fixtures: Option<PathBuf>,
    #[arg(long, default_value_t = 1800)]
    session_ttl_secs: u64,
    #[arg(long, default_value_t = 0)]
    latency_ms: u64,
    /// 0.0–1.0: chance that a page returns 500.
    #[arg(long, default_value_t = 0.0)]
    fail_rate: f64,
    #[arg(long, value_enum, default_value = "none")]
    fault: Fault,
    /// Password every persona accepts.
    #[arg(long, default_value = "demo")]
    password: String,
    /// Fake "now" as `YYYY-MM-DDTHH:MM` (default: 2026-10-11T14:12, i.e. 19 Mehr 1405).
    #[arg(long)]
    now: Option<String>,
    /// Write every persona as a fixture JSON file into this directory and exit.
    #[arg(long)]
    dump_fixtures: Option<PathBuf>,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();
    let args = Args::parse();

    if let Some(dir) = args.dump_fixtures {
        std::fs::create_dir_all(&dir)?;
        for p in personas::all() {
            let path = dir.join(format!("{}.json", p.username));
            std::fs::write(&path, serde_json::to_string_pretty(&p)? + "\n")?;
            println!("wrote {}", path.display());
        }
        return Ok(());
    }

    let router = match args.mode {
        Mode::Sim => {
            let mut cfg = SimConfig {
                session_ttl: Duration::from_secs(args.session_ttl_secs),
                password: args.password,
                faults: Faults {
                    latency_ms: args.latency_ms,
                    fail_rate: args.fail_rate,
                    mode: match args.fault {
                        Fault::None => FaultMode::None,
                        Fault::ServerError => FaultMode::ServerError,
                        Fault::Malformed => FaultMode::Malformed,
                        Fault::Expire => FaultMode::Expire,
                        Fault::StuckPager => FaultMode::StuckPager,
                    },
                    unavailable_next: 0,
                },
                ..SimConfig::default()
            };
            if let Some(now) = args.now {
                let (d, t) = now
                    .split_once('T')
                    .context("--now must be YYYY-MM-DDTHH:MM")?;
                let date: Date = d.parse().map_err(anyhow::Error::msg)?;
                cfg.now = (date, wire::parse_clock(t).map_err(anyhow::Error::msg)?);
            }
            sim_router(cfg)
        }
        Mode::Replay => {
            let Some(dir) = args.fixtures else {
                bail!("--mode replay needs --fixtures <dir>")
            };
            replay::replay_router(replay::load(&dir)?)
        }
        Mode::EsReplay => {
            let Some(dir) = args.fixtures else {
                bail!("--mode es-replay needs --fixtures <dir>, e.g. fixtures/elmosanat-es-json")
            };
            // The real access token lives 30 minutes.
            es_replay::es_replay_router(
                es_replay::load(&dir)?,
                Duration::from_secs(args.session_ttl_secs),
            )
        }
    };
    let addr = SocketAddr::from(([127, 0, 0, 1], args.port));
    tracing::info!("mock-elmosanat listening on http://{addr}");
    serve(router, addr).await?;
    Ok(())
}
