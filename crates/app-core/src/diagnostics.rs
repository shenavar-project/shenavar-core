//! "Report a problem": a zip of the redacted logs, the attendance behind every number, and
//! (if the user keeps it) a screenshot of the window, addressed by e-mail through the user's
//! own mail client or dragged into a chat or a GitHub issue by them. Shenavar never holds a mail
//! password or a token and sends nothing itself.
//!
//! The zip holds `summary.txt` (the user's note first), `status.json`, `config.toml`,
//! `policy.json`, `attendance.json` (each synced day: inputs, our breakdown, the system's
//! figures, and where they differ), `screenshot.png` and `logs/`. Passwords, cookies, session
//! ids, ViewState and tokens are scrubbed from all text in it.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use domain::{Date, JalaliDate, Minutes};
use dto::{DayDetailDto, DayState, DiagnosticsDto, ReportVia};
use regex::Regex;
use serde::Serialize;

use crate::service::{AppCore, AppError, Result, sync_range};

/// Log bytes kept per file (the newest part).
const LOG_TAIL: usize = 1 << 20;

/// Lines of mismatches listed in the mail body (the rest are in the zip).
const BODY_MISMATCHES: usize = 10;

/// Masks credentials in free text: `key=value`, `key: value` and JSON `"key":"value"`.
pub fn redact(text: &str) -> String {
    static KV: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r#"(?i)\b(password|passwd|pwd|pass|txtPassword|ELMO_PASS|ASP\.NET_SessionId|\.ASPXAUTH|__VIEWSTATE\w*|__EVENTVALIDATION|token|set-cookie|cookie|authorization)(\\?"?\s*[=:]\s*\\?"?)([^\s"\\;,&]+)"#,
        )
        .expect("valid regex")
    });
    // A bearer token, and GitHub's token shapes wherever they stand (the updater's read token).
    static BEARER: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)\b(bearer|token)\s+[A-Za-z0-9._~+/=-]{8,}|\b(github_pat_|gh[pousr]_)[A-Za-z0-9_]{8,}")
            .expect("valid regex")
    });
    let text = BEARER.replace_all(text, |c: &regex::Captures| match c.get(1) {
        Some(word) => format!("{} [redacted]", word.as_str()),
        None => "[redacted]".to_string(),
    });
    KV.replace_all(&text, "$1$2[redacted]").into_owned()
}

#[derive(Debug, Clone, Serialize)]
pub struct Mismatch {
    pub date: Date,
    pub jalali: JalaliDate,
    /// Our result, positive = deficit.
    pub ours: Minutes,
    /// The system's `deficit - overtime` (it reports both gross).
    pub system_net: Minutes,
}

#[derive(Serialize)]
struct Attendance<'a> {
    days: &'a [DayDetailDto],
    mismatches: &'a [Mismatch],
}

/// Days where our net result and the system's differ.
pub fn mismatches(days: &[DayDetailDto]) -> Vec<Mismatch> {
    days.iter()
        .filter_map(|d| {
            let ours = match d.day.state {
                // The day's own figure: the system doesn't charge a late day as absent.
                DayState::Complete { breakdown, .. } => breakdown.result,
                // A whole-day leave's result is 0.
                DayState::DailyLeave => Minutes::ZERO,
                // A past problem day: what the balance counts for it, unless that is the whole day
                // for a late entry, which is no figure of the day's own.
                DayState::Incomplete {
                    counted: Some(b), ..
                } if !d.day.late_absent => b.result,
                _ => return None,
            };
            let s = d.system?;
            let system_net = s.deficit - s.overtime;
            (system_net != ours).then_some(Mismatch {
                date: d.day.date,
                jalali: d.day.jalali,
                ours,
                system_net,
            })
        })
        .collect()
}

fn span(m: Minutes) -> String {
    let sign = if m.0 < 0 { "-" } else { "" };
    format!("{sign}{}:{:02}", m.0.abs() / 60, m.0.abs() % 60)
}

fn local_time(unix: i64) -> String {
    chrono::DateTime::from_timestamp(unix, 0).map_or(unix.to_string(), |t| {
        t.with_timezone(&chrono::Local)
            .format("%Y-%m-%d %H:%M %:z")
            .to_string()
    })
}

fn jalali(j: JalaliDate) -> String {
    format!("{}/{:02}/{:02}", j.year, j.month, j.day)
}

/// A finished report on disk.
pub struct Report {
    pub zip: PathBuf,
    pub subject: String,
    pub body: String,
}

/// What the user adds in the report dialog. Never logged.
#[derive(Debug, Default)]
pub struct Extra {
    /// "What went wrong", in their words.
    pub note: String,
    /// The screen they reported from (a UI route like `/settings`).
    pub screen: Option<String>,
    /// PNG of the window, if they kept it attached.
    pub screenshot: Option<Vec<u8>>,
    /// The app the report comes from when it isn't this desktop build: the phone, which has its own
    /// version (e.g. `Shenavar Android 0.1.0 (1) · …`) and carries this core. None on the desktop.
    pub client: Option<String>,
}

/// Writes the zip under `out_dir` and returns it with a mail subject and plain-text body.
/// Best effort: a part that fails (status, attendance) is noted, and the logs, note and
/// screenshot are written anyway, so a report works before login and with a broken cache.
pub async fn prepare(
    app: &AppCore,
    out_dir: &Path,
    log_dir: &Path,
    extra: &Extra,
) -> Result<Report> {
    let status = app.status().await;
    let config = app.config().await;
    let (today, now) = app.now();
    let range = sync_range(today);
    let mut days = Vec::new();
    let mut attendance_error = None;
    for date in range.days().filter(|d| *d <= today) {
        // Without the user's own note on the day: it is theirs, and explains no number.
        match app.day_figures(date).await {
            Ok(d) => days.push(d),
            Err(e) => {
                attendance_error = Some(e.to_string());
                break;
            }
        }
    }
    let mism = mismatches(&days);
    let username = config.username.clone();

    let stamp = format!(
        "{}-{:02}{:02}",
        jalali(today.jalali()).replace('/', ""),
        now.0 / 60,
        now.0 % 60
    );
    let subject = format!(
        "Shenavar report {} ({})",
        jalali(today.jalali()),
        username.as_deref().unwrap_or("not logged in")
    );
    let mut body = String::new();
    let line = |b: &mut String, s: String| {
        b.push_str(&s);
        b.push('\n');
    };
    line(&mut body, "What went wrong:".into());
    let note = redact(extra.note.trim());
    line(
        &mut body,
        if note.is_empty() {
            "(write here)".into()
        } else {
            note.clone()
        },
    );
    line(&mut body, String::new());
    if let Some(screen) = &extra.screen {
        line(&mut body, format!("Screen: {screen}"));
    }
    if extra.screenshot.is_some() {
        line(&mut body, "Screenshot: screenshot.png in the zip".into());
    }
    if let Some(client) = &extra.client {
        line(&mut body, format!("App: {}", redact(client)));
    }
    line(
        &mut body,
        format!(
            "{}Shenavar {} (dto {}) on {} {}",
            if extra.client.is_some() { "Core: " } else { "" },
            env!("CARGO_PKG_VERSION"),
            dto::DTO_VERSION,
            std::env::consts::OS,
            std::env::consts::ARCH
        ),
    );
    line(&mut body, format!("Server: {}", config.base_url));
    line(
        &mut body,
        format!("User: {}", username.as_deref().unwrap_or("-")),
    );
    match &status {
        Ok(status) => {
            line(&mut body, format!("Logged in: {}", status.logged_in));
            line(
                &mut body,
                format!(
                    "Last sync: {}",
                    status.last_sync.map_or("never".into(), local_time)
                ),
            );
            line(
                &mut body,
                format!(
                    "Last error: {}",
                    status.last_error.as_deref().map_or("none".into(), redact)
                ),
            );
        }
        Err(e) => line(
            &mut body,
            format!("Status unavailable: {}", redact(&e.to_string())),
        ),
    }
    match &attendance_error {
        Some(e) => line(&mut body, format!("Attendance unavailable: {}", redact(e))),
        None => line(
            &mut body,
            format!(
                "Days {}–{}: {} checked, {} differ from the system",
                jalali(range.start.jalali()),
                jalali(today.jalali()),
                days.len(),
                mism.len()
            ),
        ),
    }
    for m in mism.iter().take(BODY_MISMATCHES) {
        line(
            &mut body,
            format!(
                "  {}: ours {} / system {} (positive = deficit)",
                jalali(m.jalali),
                span(m.ours),
                span(m.system_net)
            ),
        );
    }
    if mism.len() > BODY_MISMATCHES {
        line(
            &mut body,
            format!(
                "  … {} more in attendance.json",
                mism.len() - BODY_MISMATCHES
            ),
        );
    }

    std::fs::create_dir_all(out_dir).map_err(io)?;
    let zip_path = out_dir.join(format!("shenavar-report-{stamp}.zip"));
    let files: Vec<(String, Vec<u8>)> = {
        let mut f = vec![
            ("summary.txt".to_owned(), body.clone().into_bytes()),
            (
                "config.toml".to_owned(),
                redact(&toml::to_string_pretty(&config).unwrap_or_default()).into_bytes(),
            ),
            (
                "policy.json".to_owned(),
                json(&crate::convert::policy(app.policy())).into_bytes(),
            ),
            (
                "attendance.json".to_owned(),
                json(&Attendance {
                    days: &days,
                    mismatches: &mism,
                })
                .into_bytes(),
            ),
        ];
        if let Ok(status) = &status {
            f.push(("status.json".to_owned(), json(status).into_bytes()));
        }
        if let Some(png) = &extra.screenshot {
            f.push(("screenshot.png".to_owned(), png.clone()));
        }
        for p in crate::logging::files(log_dir) {
            let Ok(bytes) = std::fs::read(&p) else {
                continue;
            };
            let tail = &bytes[bytes.len().saturating_sub(LOG_TAIL)..];
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("log");
            f.push((
                format!("logs/{name}"),
                redact(&String::from_utf8_lossy(tail)).into_bytes(),
            ));
        }
        f
    };
    write_zip(&zip_path, &files).map_err(io)?;
    tracing::info!(
        zip = %zip_path.display(),
        mismatches = mism.len(),
        screenshot = extra.screenshot.is_some(),
        "report written"
    );
    Ok(Report {
        zip: zip_path,
        subject,
        body,
    })
}

fn json<T: Serialize>(v: &T) -> String {
    serde_json::to_string_pretty(v).unwrap_or_default()
}

fn io(e: std::io::Error) -> AppError {
    AppError::BadRequest(format!("diagnostics: {e}"))
}

fn write_zip(path: &Path, files: &[(String, Vec<u8>)]) -> std::io::Result<()> {
    let mut zip = zip::ZipWriter::new(std::fs::File::create(path)?);
    let opts = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    for (name, bytes) in files {
        zip.start_file(name.as_str(), opts)
            .map_err(std::io::Error::other)?;
        zip.write_all(bytes)?;
    }
    zip.finish().map_err(std::io::Error::other)?;
    Ok(())
}

/// Mail clients that take a file through `xdg-email --attach`. Any other `mailto:` handler
/// (a browser, a webmail wrapper) opens a draft but silently drops the attachment.
const ATTACHING_CLIENTS: [&str; 5] = ["thunderbird", "icedove", "evolution", "kmail", "claws"];

/// How long to wait for the mail launcher. Thunderbird's `-compose` runs in the foreground
/// when Thunderbird isn't open yet, so the launcher may not exit until the user quits it.
const LAUNCH_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

/// Starts `cmd` without waiting for it to finish: `false` only if it fails to start or exits
/// with an error within `LAUNCH_WAIT`.
fn launch(cmd: &mut std::process::Command) -> bool {
    launch_within(cmd, LAUNCH_WAIT)
}

fn launch_within(cmd: &mut std::process::Command, wait: std::time::Duration) -> bool {
    use std::process::Stdio;
    let Ok(mut child) = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };
    let until = std::time::Instant::now() + wait;
    while std::time::Instant::now() < until {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) => std::thread::sleep(std::time::Duration::from_millis(100)),
            Err(_) => return false,
        }
    }
    // Still running: the client is up with the draft. Reap it in the background.
    std::thread::spawn(move || child.wait());
    true
}

/// The `mailto:` handler can take an attachment (Linux only; asks `xdg-mime`).
fn handler_attaches() -> bool {
    std::process::Command::new("xdg-mime")
        .args(["query", "default", "x-scheme-handler/mailto"])
        .output()
        .is_ok_and(|o| {
            let h = String::from_utf8_lossy(&o.stdout).to_lowercase();
            ATTACHING_CLIENTS.iter().any(|c| h.contains(c))
        })
}

/// Opens the user's mail client with a message to `to`. On Linux with a client that attaches
/// (Thunderbird, Evolution, …) the zip goes in through `xdg-email --attach`. Otherwise a
/// `mailto:` draft opens and the zip's folder is shown so it can be attached by hand.
/// Returns whether the zip was handed to the client as an attachment.
pub fn open_mail(to: &str, report: &Report) -> bool {
    use std::process::Command;
    let zip = report.zip.as_os_str();

    if cfg!(target_os = "linux") && handler_attaches() {
        let mut cmd = Command::new("xdg-email");
        cmd.arg("--utf8")
            .arg("--subject")
            .arg(&report.subject)
            .arg("--body")
            .arg(&report.body)
            .arg("--attach")
            .arg(zip);
        // No address (none built in): the mail client asks for one.
        if !to.is_empty() {
            cmd.arg(to);
        }
        let opened = launch(&mut cmd);
        if opened {
            tracing::info!("mail client opened with the zip attached");
            return true;
        }
        tracing::warn!("xdg-email failed; falling back to mailto");
    }

    let mailto = format!(
        "mailto:{to}?subject={}&body={}",
        percent(&report.subject),
        percent(&format!(
            "{}\nAttach: {}\n",
            report.body,
            report.zip.display()
        ))
    );
    let open = open_url(&mailto);
    let folder = reveal(&report.zip);
    tracing::info!(mail = open, folder, "opened mail draft without attachment");
    false
}

/// The developer's GitHub page («درباره» points there, not to a personal address).
pub const AUTHOR_URL: &str = "https://github.com/dozheiny";

/// A new issue on the app's GitHub. Issues are public: the report's zip holds the user's punches,
/// so it is attached by hand, only if they want.
pub const ISSUES_URL: &str = "https://github.com/shenavar-project/shenavar-desktop/issues/new";

/// Opens the GitHub issue page at `url` in the browser and shows the zip in its folder, to be
/// dragged in. Posting it for the user would need their token, which Shenavar never holds.
/// Returns whether the page opened.
pub fn open_issue(url: &str, report: &Report) -> bool {
    let open = open_url(url);
    let folder = reveal(&report.zip);
    tracing::info!(page = open, folder, "opened the issue page");
    open
}

/// Opens a URL with the system's handler. On Windows not through `cmd /C start`, which
/// cuts a `mailto:` at its first `&`.
pub fn open_url(url: &str) -> bool {
    use std::process::Command;
    if cfg!(target_os = "macos") {
        launch(Command::new("open").arg(url))
    } else if cfg!(target_os = "windows") {
        launch(
            Command::new("rundll32")
                .arg("url.dll,FileProtocolHandler")
                .arg(url),
        )
    } else {
        launch(Command::new("xdg-open").arg(url))
    }
}

/// Shows `file` in the file manager (selected, where the OS can).
pub fn reveal(file: &Path) -> bool {
    use std::process::Command;
    let folder = file.parent().unwrap_or(Path::new("."));
    if cfg!(target_os = "macos") {
        launch(Command::new("open").arg("-R").arg(file))
    } else if cfg!(target_os = "windows") {
        // explorer exits with 1 even when it worked; only a failure to start counts.
        let mut select = std::ffi::OsString::from("/select,");
        select.push(file);
        Command::new("explorer").arg(select).spawn().is_ok()
    } else {
        launch(Command::new("xdg-open").arg(folder))
    }
}

/// Where the zip goes: a visible folder the user (and a sandboxed mail client, e.g. snap
/// Thunderbird, which can't read hidden directories) can reach. Downloads, else Documents,
/// else home, else next to the logs.
pub fn out_dir(log_dir: &Path) -> PathBuf {
    directories::UserDirs::new()
        .and_then(|u| {
            u.download_dir()
                .or(u.document_dir())
                .map(Path::to_path_buf)
                .or_else(|| Some(u.home_dir().to_path_buf()))
        })
        .unwrap_or_else(|| log_dir.with_file_name("diagnostics"))
}

fn percent(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 3);
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// The name a save dialog offers for the report: `shenavar-report-<Jalali date>-<hhmm>.zip`, as
/// [`prepare`] names it.
pub fn file_name(app: &AppCore) -> String {
    let (today, now) = app.now();
    format!(
        "shenavar-report-{}-{:02}{:02}.zip",
        jalali(today.jalali()).replace('/', ""),
        now.0 / 60,
        now.0 % 60
    )
}

/// Prepares the report and saves it at `dest` (a save dialog's answer), then shows it in the file
/// manager: the user sends it themselves, by mail, a messenger or anything else. `to` is the
/// address to send it to, when this build has one.
pub async fn save(
    app: &AppCore,
    log_dir: &Path,
    extra: Extra,
    dest: &Path,
) -> Result<DiagnosticsDto> {
    let mut saved = save_quietly(app, log_dir, extra, dest).await?;
    let shown_at = dest.to_path_buf();
    saved.shown = tokio::task::spawn_blocking(move || reveal(&shown_at))
        .await
        .unwrap_or(false);
    Ok(saved)
}

/// [`save`] without opening the file manager.
pub async fn save_quietly(
    app: &AppCore,
    log_dir: &Path,
    extra: Extra,
    dest: &Path,
) -> Result<DiagnosticsDto> {
    let config = app.config().await;
    let screenshot = extra.screenshot.is_some();
    // Made beside the logs, then moved: a file already in the chosen folder with the made name
    // is never overwritten on the way.
    let draft = log_dir.with_file_name("report-draft");
    let report = prepare(app, &draft, log_dir, &extra).await?;
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent).map_err(io)?;
    }
    if std::fs::rename(&report.zip, dest).is_err() {
        // Another disk: copy, then drop the draft.
        std::fs::copy(&report.zip, dest).map_err(io)?;
        let _ = std::fs::remove_file(&report.zip);
    }
    let _ = std::fs::remove_dir(&draft);
    Ok(DiagnosticsDto {
        version: dto::DTO_VERSION,
        path: dest.display().to_string(),
        to: config.diagnostics_email,
        mail_opened: false,
        screenshot,
        via: ReportVia::Save,
        chat_opened: false,
        shown: false,
        cancelled: false,
    })
}

/// Prepares the report and hands it to the mail client, or opens a new GitHub issue. (`Save` has
/// a place to go: [`save`].)
pub async fn send(
    app: &AppCore,
    log_dir: &Path,
    extra: Extra,
    via: ReportVia,
) -> Result<DiagnosticsDto> {
    let config = app.config().await;
    let (to, via) = match via {
        ReportVia::GitHub => (ISSUES_URL.to_string(), ReportVia::GitHub),
        _ => (config.diagnostics_email, ReportVia::Email),
    };
    let screenshot = extra.screenshot.is_some();
    let report = prepare(app, &out_dir(log_dir), log_dir, &extra).await?;
    let to2 = to.clone();
    let path = report.zip.clone();
    let (mail_opened, chat_opened) = tokio::task::spawn_blocking(move || match via {
        ReportVia::GitHub => (false, open_issue(&to2, &report)),
        _ => (open_mail(&to2, &report), false),
    })
    .await
    .unwrap_or((false, false));
    Ok(DiagnosticsDto {
        version: dto::DTO_VERSION,
        path: path.display().to_string(),
        to,
        mail_opened,
        screenshot,
        via,
        chat_opened,
        shown: false,
        cancelled: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_credentials_in_every_shape() {
        let cases = [
            ("password=hunter2 next", "password=[redacted] next"),
            ("txtPassword: s3cr3t", "txtPassword: [redacted]"),
            (
                r#"{"password":"p@ss","user":"1"}"#,
                r#"{"password":"[redacted]","user":"1"}"#,
            ),
            (
                "Cookie: ASP.NET_SessionId=abc123; x",
                "Cookie: [redacted]; x",
            ),
            ("ASP.NET_SessionId=abc123;", "ASP.NET_SessionId=[redacted];"),
            (
                "__VIEWSTATE=dDwtMTA4&next=1",
                "__VIEWSTATE=[redacted]&next=1",
            ),
            ("token=eyJhbGci", "token=[redacted]"),
            // The header's value goes whole (the scheme word too).
            (
                "authorization: Bearer github_pat_11ABCDEFG0123456789_xyz",
                "authorization: [redacted] [redacted]",
            ),
            ("Bearer eyJhbGciOiJIUzI1 next", "Bearer [redacted] next"),
            ("sent ghp_abcdefghijklmnop0123 to", "sent [redacted] to"),
            (
                "Authorization: token abcdef0123456789",
                "Authorization: [redacted] [redacted]",
            ),
        ];
        for (input, want) in cases {
            assert_eq!(redact(input), want, "{input}");
        }
        assert_eq!(
            redact("user=1234 synced 3 changes"),
            "user=1234 synced 3 changes"
        );
    }

    #[cfg(unix)]
    #[test]
    fn launch_does_not_wait_for_a_long_running_client() {
        use std::process::Command;
        use std::time::{Duration, Instant};
        let wait = Duration::from_millis(300);
        let t = Instant::now();
        assert!(launch_within(Command::new("sleep").arg("30"), wait));
        assert!(t.elapsed() < Duration::from_secs(5));
        assert!(launch_within(Command::new("true").arg(""), wait));
        assert!(!launch_within(Command::new("false").arg(""), wait));
        assert!(!launch_within(
            &mut Command::new("/nonexistent/mailer"),
            wait
        ));
    }

    /// A whole-day leave is Shenavar's 0, so it is checked against the system like any day.
    #[test]
    fn leave_days_are_compared_with_the_system() {
        let day = |d: u8, state: DayState, deficit: i32| DayDetailDto {
            version: 1,
            day: dto::DaySummary {
                date: Date::from_jalali(1405, 8, d).unwrap(),
                jalali: Date::from_jalali(1405, 8, d).unwrap().jalali(),
                weekday: Date::from_jalali(1405, 8, d).unwrap().weekday(),
                kind: dto::DayKind::Work,
                state,
                is_today: false,
                provisional: false,
                issues: Vec::new(),
                noted: false,
                first_in: None,
                last_out: None,
                unpaired: Vec::new(),
                holiday: None,
                leave: Some(dto::LeaveKind::Women),
                late_absent: false,
                skipped: false,
                has_note: false,
                waiting: false,
                running: None,
            },
            punches: Vec::new(),
            leaves: Vec::new(),
            policy: crate::convert::policy(&rules::Policy::default()),
            system: Some(dto::SystemDay {
                presence: Minutes::ZERO,
                leave: Minutes(540),
                mission: Minutes::ZERO,
                overtime: Minutes::ZERO,
                deficit: Minutes(deficit),
            }),
            noted: Vec::new(),
            note: None,
            note_late: false,
            left_out: None,
            can_note: false,
            note_readonly: false,
        };
        let days = [
            day(23, DayState::DailyLeave, 0),
            day(24, DayState::DailyLeave, 540),
            day(
                25,
                DayState::Incomplete {
                    reason: dto::IncompleteReason::UnpairedPunch,
                    counted: None,
                },
                540,
            ),
        ];
        let found: Vec<(u8, Minutes, Minutes)> = mismatches(&days)
            .iter()
            .map(|m| (m.jalali.day, m.ours, m.system_net))
            .collect();
        assert_eq!(found, [(24, Minutes::ZERO, Minutes(540))]);
    }

    #[test]
    fn percent_encodes_utf8() {
        assert_eq!(percent("a b/ش"), "a%20b%2F%D8%B4");
    }
}
