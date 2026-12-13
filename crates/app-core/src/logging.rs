//! Log files: daily files under `<data dir>/logs`, kept for a week, plus stderr.
//! Nothing secret is ever logged (passwords, cookies and tokens stay out of `Debug` output);
//! `diagnostics` still scrubs the files before they leave the machine.

use std::path::{Path, PathBuf};

use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::{EnvFilter, fmt};

pub use tracing_appender::non_blocking::WorkerGuard;

const PREFIX: &str = "shenavar";
const KEEP_FILES: usize = 7;

/// `<dir of the database>/logs`.
pub fn log_dir(paths: &store::Paths) -> PathBuf {
    paths
        .db
        .parent()
        .map_or_else(|| PathBuf::from("logs"), |d| d.join("logs"))
}

/// Installs the global subscriber. Keep the guard alive for the life of the process, or the
/// last lines are lost. `RUST_LOG` overrides the default level (`info`).
pub fn init(dir: &Path) -> std::io::Result<WorkerGuard> {
    std::fs::create_dir_all(dir)?;
    let file = tracing_appender::rolling::Builder::new()
        .rotation(tracing_appender::rolling::Rotation::DAILY)
        .filename_prefix(PREFIX)
        .filename_suffix("log")
        .max_log_files(KEEP_FILES)
        .build(dir)
        .map_err(std::io::Error::other)?;
    let (file, guard) = tracing_appender::non_blocking(file);
    // html5ever warns about every table quirk of the real server's pages (~50 lines a sync);
    // the readers are checked on those pages by `provider-elmosanat/tests/pages.rs`.
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| {
        EnvFilter::new("info,sqlx=warn,hyper=warn,reqwest=warn,html5ever=error")
    });
    tracing_subscriber::registry()
        .with(filter)
        .with(fmt::layer().with_writer(std::io::stderr))
        .with(fmt::layer().with_ansi(false).with_writer(file))
        .try_init()
        .map_err(std::io::Error::other)?;
    Ok(guard)
}

/// The log files in `dir`, oldest first.
pub fn files(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut v: Vec<PathBuf> = entries
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with(PREFIX) && n.ends_with(".log"))
        })
        .collect();
    v.sort();
    v
}
