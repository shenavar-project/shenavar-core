//! The core on the phone. The Flutter app calls one function, [`shenavar_call`], with a method
//! name and its arguments as JSON, and gets JSON back: `{"ok": <dto>}` or `{"err": <ErrorDto>}`.
//! The methods are the Tauri commands' (`app/src/commands.rs`), with the same names and argument
//! names, calling the same `AppCore` functions, so the phone and the desktop answer alike.
//!
//! `open` starts a session: `{"dir": <app's private folder>, "key": <device key>, "demo": bool}`.
//! - The device key comes from the phone's keystore (Android Keystore, iOS Keychain) and is the
//!   passphrase of the encrypted file the password is kept in; nothing on the phone has an OS
//!   keyring the core can use.
//! - The demo runs `mock-elmosanat` in this process on loopback (sim mode, its fixed "now" of
//!   1405/07/19 14:12), in a folder of its own that is cleared each time, so it never touches a
//!   real account's data and can't reach a real server.
//!
//! Calls block the calling thread: the app makes them from a background isolate.

use std::ffi::{CStr, CString, c_char};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use app_core::{AppCore, AppError, Clock};
use dto::{ErrorCode, ErrorDto};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

static RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
static SESSION: Mutex<Option<Session>> = Mutex::new(None);
static MOCK_URL: OnceLock<String> = OnceLock::new();
static LOG: OnceLock<Option<app_core::logging::WorkerGuard>> = OnceLock::new();
/// The app's own folder (`open`'s `dir`): the logs live in `logs/`, problem reports in `reports/`.
static DIR: OnceLock<PathBuf> = OnceLock::new();

struct Session {
    app: Arc<AppCore>,
    demo: bool,
}

fn runtime() -> &'static tokio::runtime::Runtime {
    RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("tokio runtime")
    })
}

/// Runs `method` with `args` (JSON, may be null) and returns the answer as a JSON string the
/// caller frees with [`shenavar_free`].
///
/// # Safety
/// `method` and `args` are NUL-terminated UTF-8 strings or null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn shenavar_call(method: *const c_char, args: *const c_char) -> *mut c_char {
    let read = |p: *const c_char| -> String {
        if p.is_null() {
            String::new()
        } else {
            // SAFETY: the caller passes a NUL-terminated string.
            unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
        }
    };
    let method = read(method);
    let args = read(args);
    let answer = std::panic::catch_unwind(|| call(&method, &args)).unwrap_or_else(|_| {
        envelope(Err(ErrorDto {
            version: dto::DTO_VERSION,
            code: ErrorCode::Internal,
            message: format!("{method}: the core stopped unexpectedly"),
        }))
    });
    CString::new(answer)
        .unwrap_or_else(|_| {
            CString::new("{\"err\":{\"code\":\"internal\",\"message\":\"nul\"}}").expect("no nul")
        })
        .into_raw()
}

/// Frees a string [`shenavar_call`] returned.
///
/// # Safety
/// `p` is a pointer `shenavar_call` returned, freed once.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn shenavar_free(p: *mut c_char) {
    if !p.is_null() {
        // SAFETY: it came from `CString::into_raw`.
        drop(unsafe { CString::from_raw(p) });
    }
}

/// The same as [`shenavar_call`], for Rust callers and tests.
pub fn call(method: &str, args: &str) -> String {
    let args: Value = if args.trim().is_empty() {
        Value::Null
    } else {
        match serde_json::from_str(args) {
            Ok(v) => v,
            Err(e) => return envelope(Err(bad(format!("{method}: arguments: {e}")))),
        }
    };
    envelope(runtime().block_on(dispatch(method, args)))
}

fn envelope(r: Result<Value, ErrorDto>) -> String {
    match r {
        Ok(v) => json!({ "ok": v }).to_string(),
        Err(e) => json!({ "err": e }).to_string(),
    }
}

fn bad(message: String) -> ErrorDto {
    ErrorDto {
        version: dto::DTO_VERSION,
        code: ErrorCode::BadRequest,
        message,
    }
}

fn err(e: AppError) -> ErrorDto {
    e.to_dto()
}

fn ok<T: serde::Serialize>(v: T) -> Result<Value, ErrorDto> {
    serde_json::to_value(v).map_err(|e| bad(e.to_string()))
}

fn args<T: DeserializeOwned>(method: &str, v: Value) -> Result<T, ErrorDto> {
    let v = if v.is_null() { json!({}) } else { v };
    serde_json::from_value(v).map_err(|e| bad(format!("{method}: arguments: {e}")))
}

fn app() -> Result<Arc<AppCore>, ErrorDto> {
    SESSION
        .lock()
        .expect("poisoned")
        .as_ref()
        .map(|s| s.app.clone())
        .ok_or_else(|| ErrorDto {
            version: dto::DTO_VERSION,
            code: ErrorCode::NotLoggedIn,
            message: "the core isn't open".into(),
        })
}

/// Why today's time can't be noted now, in the tray's words (`app/src/reminder.rs`).
fn cannot_note(kind: domain::PunchKind, t: &dto::TodayDto) -> Option<&'static str> {
    if !matches!(t.kind, dto::DayKind::Work | dto::DayKind::Telework) {
        return Some(text::notice::noted::DAY_OFF);
    }
    if t.punches
        .iter()
        .any(|p| p.status != dto::Approval::Rejected)
    {
        return Some(text::notice::noted::HAS_PUNCHES);
    }
    if kind == domain::PunchKind::Out && t.assumed_in.is_none() {
        return Some(text::errors::phone_note::ENTRY_FIRST);
    }
    // `note` would refuse it in English (a departure must come after the arrival).
    if kind == domain::PunchKind::Out && t.assumed_in.is_some_and(|a| a >= t.now) {
        return Some(text::notice::noted::EXIT_AFTER_ENTRY);
    }
    None
}

/// Keeps the newest `keep` problem reports in `dir` (before a new one is written), so the app's
/// folder doesn't grow with every shake.
fn prune_reports(dir: &Path, keep: usize) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut zips: Vec<PathBuf> = entries
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "zip"))
        .collect();
    // The names carry the time (`shenavar-report-<stamp>.zip`), so they sort oldest first.
    zips.sort();
    let drop = zips.len().saturating_sub(keep);
    for p in &zips[..drop] {
        let _ = std::fs::remove_file(p);
    }
}

fn date(s: &str) -> Result<domain::Date, ErrorDto> {
    app_core::service::parse_date(s).map_err(err)
}

#[derive(Deserialize)]
struct Open {
    dir: PathBuf,
    key: String,
    #[serde(default)]
    demo: bool,
}

#[derive(Deserialize)]
struct On {
    on: bool,
}

#[derive(Deserialize)]
struct Login {
    username: String,
    password: String,
    #[serde(default)]
    force: bool,
}

/// A scanned pairing code (`pair_join`, `pair_peek`): the phone's own, no Tauri twin.
#[derive(Deserialize)]
struct Paired {
    text: String,
    #[serde(default)]
    device: String,
}

#[derive(Deserialize)]
struct YearMonth {
    year: i32,
    month: u8,
}

#[derive(Deserialize)]
struct Range {
    from: Option<String>,
    to: Option<String>,
}

#[derive(Deserialize)]
struct Note {
    date: String,
    arrival: Option<i32>,
    departure: Option<i32>,
}

#[derive(Deserialize)]
struct Remote {
    weekdays: Vec<domain::Weekday>,
    /// Left out: the dates stay as they are.
    dates: Option<Vec<String>>,
    remind: bool,
}

#[derive(Deserialize)]
struct Preview {
    requests: Vec<dto::RequestDto>,
    #[serde(default)]
    strict: bool,
}

async fn dispatch(method: &str, a: Value) -> Result<Value, ErrorDto> {
    macro_rules! with {
        ($t:ty) => {
            args::<$t>(method, a)?
        };
    }
    match method {
        "open" => open(with!(Open)).await,
        "close" => {
            *SESSION.lock().expect("poisoned") = None;
            ok(())
        }
        "is_demo" => ok(SESSION
            .lock()
            .expect("poisoned")
            .as_ref()
            .is_some_and(|s| s.demo)),
        "status" => ok(app()?.status().await.map_err(err)?),
        "login" => {
            let l = with!(Login);
            ok(app()?
                .login_with(&l.username, &l.password, l.force)
                .await
                .map_err(err)?)
        }
        // Signing in from the desktop's QR code. The desktop shows it (`pair_start`, a Tauri
        // command); the phone only joins, so these two exist here alone.
        "pair_join" => {
            let p = with!(Paired);
            ok(app()?.pair_join(&p.text, &p.device).await.map_err(err)?)
        }
        "pair_peek" => {
            let p = with!(Paired);
            let (base_url, username, host_name) =
                app_core::AppCore::pair_peek(&p.text).map_err(err)?;
            ok(
                serde_json::json!({"base_url": base_url, "username": username, "host_name": host_name}),
            )
        }
        // The computer that keeps the same notes (`app-core`'s `links`). The demo has none.
        "links" => ok(app()?.links()),
        "link_join" => {
            let p = with!(Paired);
            if SESSION
                .lock()
                .expect("poisoned")
                .as_ref()
                .is_some_and(|s| s.demo)
            {
                return Err(bad("the demo links with nothing".into()));
            }
            ok(app()?.link_join(&p.text, &p.device).await.map_err(err)?)
        }
        "link_sync" => {
            #[derive(Deserialize)]
            struct A {
                device: String,
            }
            let p = with!(A);
            ok(app()?.link_sync(&p.device).await.map_err(err)?)
        }
        "unlink" => {
            #[derive(Deserialize)]
            struct A {
                id: String,
            }
            let p = with!(A);
            ok(app()?.unlink(&p.id).await.map_err(err)?)
        }
        "logout" => {
            let app = app()?;
            app.logout().await.map_err(err)?;
            ok(app.status().await.map_err(err)?)
        }
        "sync" => {
            // A failed sync is reported in `last_error`; the cache is unchanged.
            let app = app()?;
            let _ = app.sync().await;
            ok(app.status().await.map_err(err)?)
        }
        "take_decisions" => ok(app()?
            .take_decisions()
            .into_iter()
            .map(|d| format!("{d:?}"))
            .collect::<Vec<_>>()),
        "connection_test" => {
            #[derive(Deserialize)]
            struct A {
                base_url: String,
                username: String,
            }
            let x = with!(A);
            ok(app()?.connection_test(&x.base_url, &x.username).await)
        }
        "set_base_url" => {
            #[derive(Deserialize)]
            struct A {
                base_url: String,
            }
            let x = with!(A);
            let app = app()?;
            app.set_base_url(&x.base_url).await.map_err(err)?;
            ok(app.status().await.map_err(err)?)
        }
        "today" => ok(app()?.today().await.map_err(err)?),
        "month" => {
            let x = with!(YearMonth);
            ok(app()?.month(x.year, x.month).await.map_err(err)?)
        }
        "day" => {
            #[derive(Deserialize)]
            struct A {
                date: String,
            }
            let x = with!(A);
            ok(app()?.day(date(&x.date)?).await.map_err(err)?)
        }
        "issues" | "leaves" => {
            let x = with!(Range);
            let app = app()?;
            let range = app
                .range(x.from.as_deref(), x.to.as_deref())
                .await
                .map_err(err)?;
            if method == "issues" {
                ok(app.issues(range).await.map_err(err)?)
            } else {
                ok(app.leaves(range).await.map_err(err)?)
            }
        }
        "profile" => ok(app()?.profile().await.map_err(err)?),
        "help" => ok(app()?.help().await),
        "rules" => ok(app()?.rules().await),
        "set_rules" => {
            #[derive(Deserialize)]
            struct A {
                rules: dto::RuleSetDto,
            }
            let x = with!(A);
            ok(app()?.set_rules(&x.rules).await.map_err(err)?)
        }
        "simulate" => {
            #[derive(Deserialize)]
            struct A {
                arrival: i32,
                departure: i32,
            }
            let x = with!(A);
            ok(app()?
                .simulate(domain::Minutes(x.arrival), domain::Minutes(x.departure))
                .await
                .map_err(err)?)
        }
        "simulate_day" => {
            #[derive(Deserialize)]
            struct A {
                day: dto::SimDayDto,
            }
            ok(app()?.simulate_day(with!(A).day).await.map_err(err)?)
        }
        "note" => {
            let x = with!(Note);
            ok(app()?
                .note(
                    date(&x.date)?,
                    x.arrival.map(domain::Minutes),
                    x.departure.map(domain::Minutes),
                )
                .await
                .map_err(err)?)
        }
        // One time alone, `null` to forget it; the other stays as the core has it, which a linked computer may
        // have changed since the screen was read.
        "note_side" => {
            #[derive(Deserialize)]
            struct A {
                date: String,
                kind: dto::PunchKind,
                at: Option<i32>,
            }
            let x = with!(A);
            let kind = match x.kind {
                dto::PunchKind::In => domain::PunchKind::In,
                dto::PunchKind::Out => domain::PunchKind::Out,
            };
            let at = x.at.map(domain::Minutes);
            ok(app()?
                .note_side(date(&x.date)?, kind, at)
                .await
                .map_err(err)?)
        }
        "preview_note" => {
            let x = with!(Note);
            ok(app()?
                .preview_note(
                    date(&x.date)?,
                    x.arrival.map(domain::Minutes),
                    x.departure.map(domain::Minutes),
                )
                .await
                .map_err(err)?)
        }
        "set_day_note" => {
            #[derive(Deserialize)]
            struct A {
                date: String,
                text: String,
            }
            let x = with!(A);
            ok(app()?
                .set_day_note(date(&x.date)?, &x.text)
                .await
                .map_err(err)?)
        }
        "set_skipped" => {
            #[derive(Deserialize)]
            struct A {
                dates: Vec<String>,
                skipped: bool,
            }
            let x = with!(A);
            let dates: Vec<domain::Date> =
                x.dates.iter().map(|d| date(d)).collect::<Result<_, _>>()?;
            ok(app()?.set_skipped(&dates, x.skipped).await.map_err(err)?)
        }
        "notices" => ok(app()?.notices().await.map_err(err)?),
        "read_notices" => {
            #[derive(Deserialize)]
            struct A {
                id: Option<i64>,
            }
            ok(app()?.read_notices(with!(A).id).await.map_err(err)?)
        }
        "set_typed_arrival" => {
            #[derive(Deserialize)]
            struct A {
                at: Option<i32>,
            }
            let x = with!(A);
            ok(app()?
                .set_typed_arrival(x.at.map(domain::Minutes))
                .await
                .map_err(err)?)
        }
        "quick_fill" => {
            let x = with!(YearMonth);
            ok(app()?.quick_fill(x.year, x.month).await.map_err(err)?)
        }
        "preview_requests" => {
            let x = with!(Preview);
            ok(app()?
                .preview_requests(&x.requests, x.strict)
                .await
                .map_err(err)?)
        }
        // The only path to the system: the app calls it from its confirm sheet, one request at a
        // time, exactly as the user confirmed it.
        "submit" => {
            #[derive(Deserialize)]
            struct A {
                req: dto::RequestDto,
            }
            let x = with!(A);
            ok(app()?.submit_dto(&x.req).await.map_err(err)?)
        }
        "women_day_due" => ok(app()?.women_day_due().await.map_err(err)?),
        "close_women_day" => {
            #[derive(Deserialize)]
            struct A {
                key: String,
            }
            let x = with!(A);
            ok(app()?.close_women_day(&x.key).await.map_err(err)?)
        }
        // «گزارش مشکل» (shake the phone, or Settings): the desktop's own zip (`diagnostics::prepare`:
        // the note, status, config, policy, attendance, the screen's picture, the redacted logs) in the
        // app's folder, for the phone's share sheet. Sends nothing itself. The picture comes as a file
        // Dart wrote (and is removed here); the note and the picture are never logged.
        "report" => {
            #[derive(Deserialize)]
            struct A {
                note: String,
                #[serde(default)]
                screen: Option<String>,
                #[serde(default)]
                screenshot_path: Option<String>,
                /// The phone app and its own version (it isn't the desktop's), for the report's body.
                #[serde(default)]
                client: Option<String>,
            }
            let x = with!(A);
            let app = app()?;
            let base = DIR.get().cloned().ok_or_else(|| bad("not open".into()))?;
            let screenshot = x.screenshot_path.as_deref().and_then(|p| {
                let bytes = std::fs::read(p).ok();
                let _ = std::fs::remove_file(p);
                bytes
            });
            let out = base.join("reports");
            prune_reports(&out, 2);
            let extra = app_core::diagnostics::Extra {
                note: x.note,
                screen: x.screen,
                screenshot,
                client: x.client,
            };
            let report = app_core::diagnostics::prepare(&app, &out, &base.join("logs"), &extra)
                .await
                .map_err(err)?;
            let config = app.config().await;
            ok(json!({
                "path": report.zip.display().to_string(),
                "to": config.diagnostics_email,
                "subject": report.subject,
                "body": report.body,
            }))
        }
        "about" => {
            let app = app()?;
            let config = app.config().await;
            let paths = app.paths();
            ok(dto::AboutDto {
                version: dto::DTO_VERSION,
                app_version: env!("CARGO_PKG_VERSION").into(),
                os: std::env::consts::OS.into(),
                contact_email: config.diagnostics_email,
                contact_github: app_core::diagnostics::AUTHOR_URL.into(),
                config_file: paths.config.display().to_string(),
                data_file: paths.db.display().to_string(),
                log_dir: app_core::logging::log_dir(paths).display().to_string(),
            })
        }
        // Settings: each one the core's own setter, answering with the new status.
        "set_remote" => {
            let x = with!(Remote);
            let dates = x
                .dates
                .map(|all| all.iter().map(|d| date(d)).collect::<Result<Vec<_>, _>>())
                .transpose()?;
            ok(app()?
                .set_remote(x.weekdays, dates, x.remind)
                .await
                .map_err(err)?)
        }
        "set_remote_date" => {
            #[derive(Deserialize)]
            struct A {
                date: String,
                on: bool,
            }
            let x = with!(A);
            ok(app()?
                .set_remote_date(date(&x.date)?, x.on)
                .await
                .map_err(err)?)
        }
        "set_remote_day" => {
            #[derive(Deserialize)]
            struct A {
                date: String,
                remote: bool,
            }
            let x = with!(A);
            ok(app()?
                .set_remote_day(date(&x.date)?, x.remote)
                .await
                .map_err(err)?)
        }
        "set_period_start_day" => {
            #[derive(Deserialize)]
            struct A {
                day: u8,
            }
            let x = with!(A);
            ok(app()?.set_period_start_day(x.day).await.map_err(err)?)
        }
        "set_quick_times" => {
            #[derive(Deserialize)]
            struct A {
                entry: i32,
                exit: i32,
            }
            let x = with!(A);
            ok(app()?
                .set_quick_times(domain::Minutes(x.entry), domain::Minutes(x.exit))
                .await
                .map_err(err)?)
        }
        "set_request_reason" => {
            #[derive(Deserialize)]
            struct A {
                text: String,
            }
            let x = with!(A);
            ok(app()?.set_request_reason(&x.text).await.map_err(err)?)
        }
        "set_utc_offset" => {
            #[derive(Deserialize)]
            struct A {
                minutes: Option<i32>,
            }
            let x = with!(A);
            ok(app()?.set_utc_offset(x.minutes).await.map_err(err)?)
        }
        "set_women_day" => {
            #[derive(Deserialize)]
            struct A {
                on: bool,
                notify: bool,
                days_before: u32,
            }
            let x = with!(A);
            ok(app()?
                .set_women_day(x.on, x.notify, x.days_before)
                .await
                .map_err(err)?)
        }
        "set_birthday_options" => {
            #[derive(Deserialize)]
            struct A {
                days_before: u32,
                own: bool,
            }
            let x = with!(A);
            ok(app()?
                .set_birthday_options(x.days_before, x.own)
                .await
                .map_err(err)?)
        }
        "set_notify_options" => {
            #[derive(Deserialize)]
            struct A {
                before_minutes: u32,
                sync_failure: bool,
            }
            let x = with!(A);
            ok(app()?
                .set_notify_options(x.before_minutes, x.sync_failure)
                .await
                .map_err(err)?)
        }
        "set_poll_minutes" => {
            #[derive(Deserialize)]
            struct A {
                minutes: u32,
            }
            let x = with!(A);
            ok(app()?.set_poll_minutes(x.minutes).await.map_err(err)?)
        }
        "accept_disclaimer" => {
            #[derive(Deserialize)]
            struct A {
                revision: u32,
            }
            let x = with!(A);
            ok(app()?.accept_disclaimer(x.revision).await.map_err(err)?)
        }
        "set_tour_seen" => {
            #[derive(Deserialize)]
            struct A {
                version: String,
            }
            let x = with!(A);
            ok(app()?.set_tour_seen(x.version).await.map_err(err)?)
        }
        "set_remote_as_mission" => ok(app()?
            .set_remote_as_mission(with!(On).on)
            .await
            .map_err(err)?),
        "set_close_other_session" => ok(app()?
            .set_close_other_session(with!(On).on)
            .await
            .map_err(err)?),
        "set_accept_invalid_certs" => ok(app()?
            .set_accept_invalid_certs(with!(On).on)
            .await
            .map_err(err)?),
        "set_notifications" => ok(app()?.set_notifications(with!(On).on).await.map_err(err)?),
        "set_do_not_disturb" => ok(app()?.set_do_not_disturb(with!(On).on).await.map_err(err)?),
        "ping" => ok(app()?.ping().await.map_err(err)?),
        "set_notify_decisions" => ok(app()?
            .set_notify_decisions(with!(On).on)
            .await
            .map_err(err)?),
        "set_notify_birthdays" => ok(app()?
            .set_notify_birthdays(with!(On).on)
            .await
            .map_err(err)?),
        "set_birthday_popup" => ok(app()?.set_birthday_popup(with!(On).on).await.map_err(err)?),
        // The leave-time notification's sound (the desktop's «صدای اعلان»): the phone plays the same
        // built-in sounds from its own copies; a user's own file stays a desktop feature.
        "set_notify_sound" => ok(app()?.set_notify_sound(with!(On).on).await.map_err(err)?),
        "set_sound" => {
            #[derive(Deserialize)]
            struct A {
                id: String,
            }
            ok(app()?.set_sound(&with!(A).id).await.map_err(err)?)
        }
        // Today's arrival or departure noted now (Today, the widget's «یادداشت خروج»): the tray's
        // checks (`app/src/reminder.rs::cannot_note`), so the phone refuses what the tray refuses.
        // Kept on the phone, never sent.
        "note_now" => {
            #[derive(Deserialize)]
            struct A {
                kind: dto::PunchKind,
            }
            let x = with!(A);
            let kind = match x.kind {
                dto::PunchKind::In => domain::PunchKind::In,
                dto::PunchKind::Out => domain::PunchKind::Out,
            };
            let app = app()?;
            let today = app.today().await.map_err(err)?;
            if let Some(why) = cannot_note(kind, &today) {
                return ok(json!({ "today": today, "refused": why }));
            }
            let today = app.note_now(kind).await.map_err(err)?;
            ok(json!({ "today": today, "refused": null }))
        }
        // Dates as the screens name them (the remote days' list, the date picker): each one, ISO or
        // Jalali `1405/07/19`, with its Jalali date and weekday; and a Jalali month's length.
        "dates" => {
            #[derive(Deserialize)]
            struct A {
                dates: Vec<String>,
            }
            let x = with!(A);
            let mut out = Vec::new();
            for d in &x.dates {
                let d = date(d)?;
                out.push(json!({ "date": d, "jalali": d.jalali(), "weekday": d.weekday() }));
            }
            ok(out)
        }
        "month_len" => {
            let x = with!(YearMonth);
            ok(domain::jalali_month_len(x.year, x.month))
        }
        // Reminders the phone shows itself (the desktop's tray asks the same).
        "birthdays_reminder" => ok(app()?.birthdays_reminder().await.map_err(err)?),
        "own_birthday_reminder" => ok(app()?.own_birthday_reminder().await.map_err(err)?),
        "remote_not_entered" => {
            let days = app()?.remote_not_entered().await.map_err(err)?;
            ok(days
                .into_iter()
                .map(|(d, punches)| {
                    json!({
                        "date": d,
                        "times": punches.iter().map(|p| p.at.0).collect::<Vec<_>>(),
                    })
                })
                .collect::<Vec<_>>())
        }
        _ => Err(bad(format!("unknown method {method}"))),
    }
}

async fn open(o: Open) -> Result<Value, ErrorDto> {
    LOG.get_or_init(|| app_core::logging::init(&o.dir.join("logs")).ok());
    log_panics();
    let _ = DIR.set(o.dir.clone());
    let (paths, clock) = if o.demo {
        let dir = o.dir.join("demo");
        // A fresh demo each time: the mock's state lives in this process only.
        let _ = std::fs::remove_dir_all(&dir);
        (store::Paths::in_dir(&dir), demo_clock())
    } else {
        (store::Paths::in_dir(&o.dir.join("core")), Clock::System)
    };
    std::fs::create_dir_all(paths.db.parent().unwrap_or(Path::new(".")))
        .map_err(|e| bad(format!("data folder: {e}")))?;
    let secrets: Arc<dyn secrets::SecretStore> = Arc::new(secrets::EncryptedFileStore::new(
        paths.secrets_fallback.clone(),
        &o.key,
    ));
    // Drop the old session first, so its database is closed before a new one opens.
    *SESSION.lock().expect("poisoned") = None;
    if o.demo {
        // Point the demo's config at the mock before the core reads it.
        let url = mock_url().await?;
        let mut config =
            store::Config::load_or_default(&paths.config).map_err(|e| bad(e.to_string()))?;
        config.base_url = url;
        // The mock's people have Mehr 1405's days only, so the demo's periods are Jalali months:
        // the default pay period (from the 21st) would start with ten empty Shahrivar days, a
        // 90-hour deficit no one has. Settings can still change it for the demo's session.
        config.period_start_day = 1;
        config.save(&paths.config).map_err(|e| bad(e.to_string()))?;
    }
    let app = AppCore::open_with_secrets(paths, clock, secrets)
        .await
        .map_err(err)?;
    let app = Arc::new(app);
    if !o.demo {
        app.links_open(false).await;
    }
    let status = app.status().await.map_err(err)?;
    *SESSION.lock().expect("poisoned") = Some(Session { app, demo: o.demo });
    ok(status)
}

/// Writes a panic's message and place to the log. [`shenavar_call`] turns a panic into "the core
/// stopped unexpectedly", and a phone throws stderr away, so without this a problem report says
/// nothing of what went wrong (a login over TLS once panicked so on Android, with "Last error: none").
fn log_panics() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let default = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            tracing::error!(panic = %info, "the core panicked");
            default(info);
        }));
    });
}

fn demo_clock() -> Clock {
    Clock::parse_fixed(app_core::clock::MOCK_NOW).unwrap_or(Clock::System)
}

/// The in-process mock's address, started on first use (loopback, a port the OS picks).
async fn mock_url() -> Result<String, ErrorDto> {
    if let Some(u) = MOCK_URL.get() {
        return Ok(u.clone());
    }
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|e| bad(format!("demo server: {e}")))?;
    let addr = listener.local_addr().map_err(|e| bad(e.to_string()))?;
    let router = mock_elmosanat::sim_router(mock_elmosanat::SimConfig::default());
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    let url = format!("http://{addr}");
    Ok(MOCK_URL.get_or_init(|| url).clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok_of(s: &str) -> Value {
        let v: Value = serde_json::from_str(s).expect("json");
        assert!(v.get("err").is_none(), "error: {s}");
        v["ok"].clone()
    }

    #[test]
    fn demo_signs_in_syncs_and_answers_today() {
        let dir = tempfile::tempdir().expect("tempdir");
        let open = json!({"dir": dir.path(), "key": "test-key", "demo": true}).to_string();
        ok_of(&call("open", &open));
        // Signed out (a shake on the login page): the report still comes.
        let signed_out = ok_of(&call("report", r#"{"note":"login","screen":"login"}"#));
        assert!(std::path::Path::new(signed_out["path"].as_str().expect("path")).exists());
        let status = ok_of(&call("login", r#"{"username":"leaves","password":"demo"}"#));
        assert_eq!(status["logged_in"], true);
        ok_of(&call("sync", ""));
        let today = ok_of(&call("today", ""));
        assert!(today.get("date").is_some(), "{today}");
        let month = ok_of(&call("month", r#"{"year":1405,"month":7}"#));
        assert!(month["days"].as_array().is_some_and(|d| d.len() >= 29));
        // The demo's period is the mock's month: only the rejected leave (11 Mehr) is short.
        assert_eq!(status["period_start_day"], 1, "{status}");
        assert_eq!(month["totals"]["balance"], 9 * 60, "{}", month["totals"]);
        // The demo keeps its notes to itself.
        assert_eq!(ok_of(&call("links", ""))["links"], json!([]));
        let joined = call("link_join", r#"{"text":"shenavar://pair","device":"x"}"#);
        assert!(joined.contains("bad_request"), "{joined}");
        assert_eq!(
            ok_of(&call("link_sync", r#"{"device":"x"}"#))["links"],
            json!([])
        );
        // A setting changes the answer: the core recomputes.
        ok_of(&call("set_period_start_day", r#"{"day":21}"#));
        // «گزارش مشکل»: the desktop's zip, in the app's own folder, the picture file taken in.
        let shot = dir.path().join("shot.png");
        std::fs::write(&shot, b"\x89PNG").expect("shot");
        let args = json!({"note": "test", "screen": "today", "screenshot_path": shot, "client": "Shenavar Android 0.1.0 (1)"})
            .to_string();
        let report = ok_of(&call("report", &args));
        let zip = std::path::PathBuf::from(report["path"].as_str().expect("path"));
        assert!(
            zip.starts_with(dir.path().join("reports")) && zip.exists(),
            "{zip:?}"
        );
        assert!(!shot.exists(), "the picture file is taken in");
        assert!(report["subject"].as_str().is_some_and(|s| !s.is_empty()));
        for i in 0..4 {
            std::fs::write(
                dir.path().join(format!("reports/shenavar-report-0{i}.zip")),
                b"",
            )
            .unwrap();
        }
        prune_reports(&dir.path().join("reports"), 2);
        let left = std::fs::read_dir(dir.path().join("reports"))
            .unwrap()
            .count();
        assert_eq!(left, 2);
        let err: Value = serde_json::from_str(&call("nope", "")).expect("json");
        assert_eq!(err["err"]["code"], "bad_request");
        // The password is never in the config or the database.
        let config =
            std::fs::read_to_string(dir.path().join("demo/config.toml")).unwrap_or_default();
        assert!(!config.contains("demo\""), "{config}");
    }
}
