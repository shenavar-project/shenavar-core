//! `AppCore` against an in-process `mock-elmosanat` (sim mode), as the app will run in dev.

use std::sync::Arc;

use app_core::{AppCore, Clock, Parts};
use domain::{Date, DateRange, Minutes};
use dto::{ErrorCode, ExitState};
use mock_elmosanat::{SimConfig, sim_router};
use rules::Policy;
use secrets::MemoryStore;
use store::{Config, Paths, Store};

fn mehr(d: u8) -> Date {
    Date::from_jalali(1405, 7, d).unwrap()
}

async fn spawn_mock() -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, sim_router(SimConfig::default()))
            .await
            .unwrap()
    });
    format!("http://{addr}")
}

async fn core(dir: &tempfile::TempDir, base_url: &str) -> AppCore {
    AppCore::from_parts(Parts {
        paths: Paths::in_dir(dir.path()),
        config: Config {
            base_url: base_url.into(),
            ..Config::default()
        },
        policy: Policy::default(),
        store: Store::in_memory().await.unwrap(),
        secrets: Arc::new(MemoryStore::default()),
        clock: Clock::Fixed(mehr(19), Minutes::hm(14, 12)),
    })
}

#[tokio::test]
async fn login_syncs_and_today_answers_from_the_cache() {
    let dir = tempfile::tempdir().unwrap();
    let app = core(&dir, &spawn_mock().await).await;
    assert_eq!(app.today().await.unwrap().exit, ExitState::NoPunchYet);

    let status = app.login("punctual", "demo").await.unwrap();
    assert!(status.logged_in);
    assert_eq!(status.full_name.as_deref(), Some("کاربر وقت‌شناس"));
    assert!(status.last_sync.is_some());
    assert_eq!(status.last_error, None);

    // 19 Mehr: in at 08:20, so the zero-deficit exit is 17:20.
    let today = app.today().await.unwrap();
    assert_eq!(today.first_in, Some(Minutes::hm(8, 20)));
    assert_eq!(
        today.exit,
        ExitState::LeaveAt {
            at: Minutes::hm(17, 20),
            in_minutes: Minutes::hm(3, 8)
        }
    );

    // The pay period that ends in Mehr, 06/21–07/20 (the default since 1405/09/18).
    let month = app.month(1405, 7).await.unwrap();
    assert_eq!(month.days.len(), 31);
    assert!(month.totals.counted_days > 0);

    // The server's daily result is cached for the cross-check.
    let day = app.day(mehr(12)).await.unwrap();
    assert!(day.system.is_some(), "{day:?}");

    // The username is remembered; the password is not in config.toml.
    let config = std::fs::read_to_string(dir.path().join("config.toml")).unwrap();
    assert!(config.contains("punctual"));
    assert!(!config.contains("demo"));
}

#[tokio::test]
async fn profile_page_is_cached_with_todays_birthdays() {
    let dir = tempfile::tempdir().unwrap();
    let app = core(&dir, &spawn_mock().await).await;
    assert!(!app.profile().await.unwrap().loaded);
    app.login("punctual", "demo").await.unwrap();
    let p = app.profile().await.unwrap();
    assert!(p.loaded);
    assert_eq!(p.full_name.as_deref(), Some("کاربر وقت‌شناس"));
    assert_eq!(p.work_group.as_deref(), Some("عمومی"));
    // The mock's personas `punctual` and `multi` were born on 19 Mehr, the fake today.
    assert_eq!(p.days_to_birthday, Some(0));
    assert_eq!(p.birthdays_today, ["کاربر وقت‌شناس", "کاربر چندترددی"]);
    app.logout().await.unwrap();
    assert!(!app.profile().await.unwrap().loaded);
}

/// Colleagues' birthdays, once on the day, without the user's own; off when turned off.
#[tokio::test]
async fn colleagues_birthdays_are_reminded_once_on_the_day() {
    let dir = tempfile::tempdir().unwrap();
    let app = core(&dir, &spawn_mock().await).await;
    assert!(
        app.birthdays_reminder().await.unwrap().is_empty(),
        "no profile yet"
    );
    // `punctual` and `multi` were born on 19 Mehr, the fake today; the user is `punctual`.
    app.login("punctual", "demo").await.unwrap();
    assert_eq!(app.birthdays_reminder().await.unwrap(), ["کاربر چندترددی"]);
    // Once: also after a restart, as it is kept in config.toml.
    assert!(app.birthdays_reminder().await.unwrap().is_empty());
    let config = std::fs::read_to_string(dir.path().join("config.toml")).unwrap();
    assert!(
        config.contains("birthdays_notified = \"1405/07/19\""),
        "{config}"
    );

    let dir = tempfile::tempdir().unwrap();
    let app = core(&dir, &spawn_mock().await).await;
    app.login("telework", "demo").await.unwrap();
    let status = app.set_notify_birthdays(false).await.unwrap();
    assert!(!status.notify_birthdays);
    assert!(app.birthdays_reminder().await.unwrap().is_empty());
    let status = app.set_notify_birthdays(true).await.unwrap();
    assert!(status.notify_birthdays);
    assert_eq!(
        app.birthdays_reminder().await.unwrap(),
        ["کاربر وقت‌شناس", "کاربر چندترددی"]
    );
}

/// A week ahead: a colleague greeted on an earlier day is reminded once, when the birthday is
/// within `birthday_days_before` days. Nobody is known the first time (the page names only the
/// day's birthdays), so nothing comes ahead until a birthday has been seen once.
#[tokio::test]
async fn colleagues_birthdays_are_reminded_ahead_once() {
    let dir = tempfile::tempdir().unwrap();
    let app = core(&dir, &spawn_mock().await).await;
    assert!(
        app.birthdays_ahead_reminder().await.unwrap().is_empty(),
        "no profile yet"
    );
    app.login("telework", "demo").await.unwrap();
    assert!(
        app.birthdays_ahead_reminder().await.unwrap().is_empty(),
        "only today's greetings are known, and today is not ahead"
    );

    // Seen greeted on 26 Mehr (in 7 days), 20 Mehr (tomorrow) and 27 Mehr (8 days: too far).
    let store = app.store();
    for (day, name) in [(26, "الف"), (20, "ب"), (27, "ج")] {
        store
            .add_seen_birthdays(mehr(day), &[name.to_string()])
            .await
            .unwrap();
    }
    assert_eq!(
        app.birthdays_ahead_reminder().await.unwrap(),
        [(1, "ب".to_string()), (7, "الف".to_string())]
    );
    // Once: the same two are not reminded again, also after a restart (config.toml keeps them).
    assert!(app.birthdays_ahead_reminder().await.unwrap().is_empty());
    let config = std::fs::read_to_string(dir.path().join("config.toml")).unwrap();
    assert!(config.contains("1405/07/26 الف"), "{config}");

    // A longer lead window brings the 8-days-away one, only that one.
    app.set_birthday_options(8, false).await.unwrap();
    assert_eq!(
        app.birthdays_ahead_reminder().await.unwrap(),
        [(8, "ج".to_string())]
    );
    // 0 days, or birthdays off: nothing ahead (the day itself is `birthdays_reminder`'s).
    app.set_birthday_options(0, false).await.unwrap();
    assert!(app.birthdays_ahead_reminder().await.unwrap().is_empty());
    app.set_birthday_options(7, false).await.unwrap();
    app.set_notify_birthdays(false).await.unwrap();
    assert!(app.birthdays_ahead_reminder().await.unwrap().is_empty());
}

#[tokio::test]
async fn work_calendar_and_leave_balance_are_cached() {
    let dir = tempfile::tempdir().unwrap();
    let app = core(&dir, &spawn_mock().await).await;
    app.login("leaves", "demo").await.unwrap();
    let mehr_range = DateRange::jalali_month(1405, 7).unwrap();
    let cal = app.store().calendar(mehr_range).await.unwrap();
    assert_eq!(cal.len(), 30);
    // Thursdays and Fridays are non-workdays in the calendar but weekends, not holidays.
    for h in app.holidays(mehr_range).await.unwrap() {
        assert!(Policy::default().work_days.contains(&h.weekday()));
    }
    let leaves = app.leaves(mehr_range).await.unwrap();
    assert!(leaves.balance.is_some());
    assert!(!leaves.leaves.is_empty());
}

/// `missing` has nothing at all on 15 Mehr, one work day ago: its punches may still be on their way,
/// so it costs nothing and is no problem yet. (What such a day costs later: `build`'s
/// `an_empty_office_day_waits_two_work_days_for_its_punches`.)
#[tokio::test]
async fn a_synced_workday_with_no_punches_waits_for_them() {
    let dir = tempfile::tempdir().unwrap();
    let app = core(&dir, &spawn_mock().await).await;
    let day_15 = |m: &dto::MonthDto| m.days.iter().find(|d| d.date == mehr(15)).unwrap().clone();
    let unknown = day_15(&app.month(1405, 7).await.unwrap());
    assert!(matches!(unknown.state, dto::DayState::Incomplete { .. }));

    app.login("missing", "demo").await.unwrap();
    let month = app.month(1405, 7).await.unwrap();
    let d = day_15(&month);
    assert!(d.waiting);
    assert!(
        matches!(d.state, dto::DayState::Incomplete { counted: None, .. }),
        "{d:?}"
    );
    assert!(!d.issues.contains(&dto::IssueKind::NoPunches));
    // The system charges it from the first day.
    let system = app.day(mehr(15)).await.unwrap().system.unwrap();
    assert_eq!(system.deficit - system.overtime, Minutes::hm(9, 0));

    app.logout().await.unwrap();
    let after = day_15(&app.month(1405, 7).await.unwrap());
    assert!(matches!(after.state, dto::DayState::Incomplete { .. }));
}

/// Closing to the tray is a saved switch; the notice that it happened is given once, ever.
#[tokio::test]
async fn close_to_tray_is_saved_and_its_notice_shown_once() {
    let dir = tempfile::tempdir().unwrap();
    let app = core(&dir, &spawn_mock().await).await;
    assert!(app.config().await.close_to_tray);
    app.set_close_to_tray(false).await.unwrap();
    let saved = Config::load_or_default(&dir.path().join("config.toml")).unwrap();
    assert!(!saved.close_to_tray);
    assert!(app.take_close_hint().await.unwrap());
    assert!(!app.take_close_hint().await.unwrap());
    let saved = Config::load_or_default(&dir.path().join("config.toml")).unwrap();
    assert!(saved.close_hint_shown);
}

#[tokio::test]
async fn wrong_password_is_bad_credentials_and_stays_logged_out() {
    let dir = tempfile::tempdir().unwrap();
    let app = core(&dir, &spawn_mock().await).await;
    let err = app.login("punctual", "nope").await.unwrap_err();
    assert_eq!(err.code(), ErrorCode::BadCredentials);
    let status = app.status().await.unwrap();
    assert!(!status.logged_in);
    assert!(status.last_error.is_some());
    assert_eq!(app.sync().await.unwrap_err().code(), ErrorCode::NotLoggedIn);
}

#[tokio::test]
async fn a_failed_sync_keeps_the_cache() {
    let dir = tempfile::tempdir().unwrap();
    let base = spawn_mock().await;
    let app = core(&dir, &base).await;
    app.login("punctual", "demo").await.unwrap();
    let before = app.month(1405, 7).await.unwrap();

    let r = reqwest::Client::new()
        .post(format!("{base}/__admin/faults"))
        .header("content-type", "application/json")
        .body(r#"{"mode":"malformed"}"#)
        .send()
        .await
        .unwrap();
    assert!(r.status().is_success());
    assert!(app.sync().await.is_err());
    assert!(app.status().await.unwrap().last_error.is_some());
    assert_eq!(app.month(1405, 7).await.unwrap(), before);
}

#[tokio::test]
async fn logout_forgets_everything() {
    let dir = tempfile::tempdir().unwrap();
    let app = core(&dir, &spawn_mock().await).await;
    app.login("punctual", "demo").await.unwrap();
    assert!(app.month(1405, 7).await.unwrap().totals.counted_days > 0);

    app.logout().await.unwrap();
    let status = app.status().await.unwrap();
    assert!(!status.logged_in);
    assert_eq!(status.username, None);
    assert_eq!(status.last_sync, None);
    assert_eq!(app.sync().await.unwrap_err().code(), ErrorCode::NotLoggedIn);
    // The cache isn't per user: the next account must not see this one's punches.
    assert_eq!(app.month(1405, 7).await.unwrap().totals.counted_days, 0);
    let saved = store::Config::load_or_default(&app.paths().config).unwrap();
    assert_eq!(saved.username, None);

    // Logging in again brings it all back from the server.
    app.login("punctual", "demo").await.unwrap();
    assert!(app.month(1405, 7).await.unwrap().totals.counted_days > 0);
}

#[tokio::test]
async fn bad_input_is_a_bad_request() {
    let dir = tempfile::tempdir().unwrap();
    let app = core(&dir, "http://127.0.0.1:9").await;
    assert_eq!(
        app.month(1405, 13).await.unwrap_err().code(),
        ErrorCode::BadRequest
    );
    assert_eq!(
        app.login("", "x").await.unwrap_err().code(),
        ErrorCode::BadRequest
    );
    assert_eq!(
        app.set_base_url("ftp://x").await.unwrap_err().code(),
        ErrorCode::BadRequest
    );
    assert_eq!(
        app.login("punctual", "demo").await.unwrap_err().code(),
        ErrorCode::Network
    );
}

#[tokio::test]
async fn diagnostics_zip_has_attendance_and_no_password() {
    use std::io::Read;
    let dir = tempfile::tempdir().unwrap();
    let app = core(&dir, &spawn_mock().await).await;
    app.login("late", "demo").await.unwrap();
    // A note of the user's own on a day the report has the figures of.
    let (today, _) = app.now();
    let noted = today.add_days(-1);
    let kept = app.set_day_note(noted, "ناهار با سارا").await.unwrap();
    assert_eq!(kept.note.as_deref(), Some("ناهار با سارا"));

    let logs = dir.path().join("logs");
    std::fs::create_dir_all(&logs).unwrap();
    std::fs::write(
        logs.join("shenavar.2026-10-11.log"),
        "INFO login ok\nDEBUG form txtPassword=demo cookie=ASP.NET_SessionId=xyz\n",
    )
    .unwrap();
    let extra = app_core::diagnostics::Extra {
        note: "the balance is wrong; my password=demo".into(),
        screen: Some("/balance".into()),
        screenshot: None,
        client: None,
    };
    let report = app_core::diagnostics::prepare(&app, &dir.path().join("out"), &logs, &extra)
        .await
        .unwrap();
    assert!(
        report
            .body
            .starts_with("What went wrong:\nthe balance is wrong")
    );
    assert!(report.body.contains("Screen: /balance"));
    assert!(!report.body.contains("Screenshot"));
    assert!(report.subject.contains("late"));
    assert!(report.body.contains("differ from the system"));

    let mut zip = zip::ZipArchive::new(std::fs::File::open(&report.zip).unwrap()).unwrap();
    let mut names = Vec::new();
    let mut all = String::new();
    for i in 0..zip.len() {
        let mut f = zip.by_index(i).unwrap();
        names.push(f.name().unwrap().to_string());
        f.read_to_string(&mut all).unwrap();
    }
    for want in [
        "summary.txt",
        "status.json",
        "config.toml",
        "policy.json",
        "attendance.json",
        "logs/shenavar.2026-10-11.log",
    ] {
        assert!(
            names.iter().any(|n| n == want),
            "{want} missing from {names:?}"
        );
    }
    assert!(all.contains("\"mismatches\""));
    assert!(all.contains("diagnostics_email"), "config in the zip");
    assert!(!all.contains("demo"), "password leaked");
    assert!(!all.contains("xyz"), "session id leaked");
    assert!(all.contains(&noted.to_string()), "the noted day is in it");
    assert!(
        !all.contains("سارا") && !report.body.contains("سارا"),
        "the user's own note leaked"
    );
    assert!(!names.iter().any(|n| n == "screenshot.png"));
}

/// The report must work exactly when things are broken: before any login, with no cache.
#[tokio::test]
async fn report_works_before_login_and_carries_the_screenshot() {
    use std::io::Read;
    let dir = tempfile::tempdir().unwrap();
    let app = core(&dir, "http://127.0.0.1:9").await;
    let png = b"\x89PNG\r\n\x1a\nnot really".to_vec();
    let extra = app_core::diagnostics::Extra {
        note: "login does nothing".into(),
        screen: Some("/setup".into()),
        screenshot: Some(png.clone()),
        client: Some("Shenavar Android 0.1.0 (1)".into()),
    };
    let report = app_core::diagnostics::prepare(
        &app,
        &dir.path().join("out"),
        &dir.path().join("no-logs"),
        &extra,
    )
    .await
    .unwrap();
    assert!(report.subject.contains("not logged in"));
    assert!(report.body.contains("Screenshot: screenshot.png"));
    // The phone's report names the phone app and its own version, then the core's.
    assert!(report.body.contains("App: Shenavar Android 0.1.0 (1)"));
    assert!(report.body.contains("Core: Shenavar "));

    let mut zip = zip::ZipArchive::new(std::fs::File::open(&report.zip).unwrap()).unwrap();
    let mut shot = Vec::new();
    zip.by_name("screenshot.png")
        .unwrap()
        .read_to_end(&mut shot)
        .unwrap();
    assert_eq!(shot, png);
    let mut summary = String::new();
    zip.by_name("summary.txt")
        .unwrap()
        .read_to_string(&mut summary)
        .unwrap();
    assert!(summary.contains("login does nothing"));
}

/// «ذخیره…» (1405/09/25): the report lands where the save dialog said, and nothing is left behind.
#[tokio::test]
async fn a_report_is_saved_where_the_user_chose() {
    let dir = tempfile::tempdir().unwrap();
    let app = core(&dir, "http://127.0.0.1:9").await;
    let logs = dir.path().join("data").join("logs");
    let dest = dir.path().join("chosen").join("my report.zip");
    let name = app_core::diagnostics::file_name(&app);
    assert!(
        name.starts_with("shenavar-report-") && name.ends_with(".zip"),
        "{name}"
    );
    let saved = app_core::diagnostics::save_quietly(
        &app,
        &logs,
        app_core::diagnostics::Extra {
            note: "the badge stays red".into(),
            ..Default::default()
        },
        &dest,
    )
    .await
    .unwrap();
    assert_eq!(saved.via, dto::ReportVia::Save);
    assert_eq!(saved.path, dest.display().to_string());
    assert!(!saved.cancelled);
    let mut zip = zip::ZipArchive::new(std::fs::File::open(&dest).unwrap()).unwrap();
    assert!(zip.by_name("summary.txt").is_ok());
    // The draft folder beside the logs is gone.
    assert!(!dir.path().join("data").join("report-draft").exists());
}

/// Today before the device punch reaches the server: the typed arrival gives the exit time,
/// stays local, and goes with a full logout.
#[tokio::test]
async fn typed_arrival_drives_today_until_logout() {
    use dto::ExitState;
    let dir = tempfile::tempdir().unwrap();
    let app = core(&dir, &spawn_mock().await).await;
    app.login("punctual", "demo").await.unwrap();
    // The mock's "now" is 19 Mehr 14:12, and its punches for that day are hidden after "now"
    // only; drop today's so it looks like a device punch that hasn't arrived.
    let (today, _) = app.now();
    let day = domain::DateRange {
        start: today,
        end: today,
    };
    let has_today = !app.store().punches(day).await.unwrap().is_empty();
    if has_today {
        app.store().replace_range(day, &[], &[]).await.unwrap();
    }
    assert_eq!(app.today().await.unwrap().exit, ExitState::NoPunchYet);

    let t = app
        .set_typed_arrival(Some(Minutes::hm(8, 47)))
        .await
        .unwrap();
    assert_eq!(t.assumed_in, Some(Minutes::hm(8, 47)));
    assert!(matches!(t.exit, ExitState::LeaveAt { at, .. } if at == Minutes::hm(17, 47)));
    assert_eq!(
        app.set_typed_arrival(Some(Minutes::hm(25, 0)))
            .await
            .unwrap_err()
            .code(),
        ErrorCode::BadRequest
    );

    // The tray: "I'm leaving now" (14:12) finishes the day; a new arrival after it drops it.
    let t = app.note_now(domain::PunchKind::Out).await.unwrap();
    assert_eq!(t.assumed_out, Some(Minutes::hm(14, 12)));
    assert!(matches!(t.exit, ExitState::Done { .. }));
    assert!(
        t.notes
            .iter()
            .any(|n| matches!(n, dto::TimeNote::EarlyInCore { .. }))
    );
    let t = app
        .set_typed_arrival(Some(Minutes::hm(14, 30)))
        .await
        .unwrap();
    assert_eq!(
        (t.assumed_in, t.assumed_out),
        (Some(Minutes::hm(14, 30)), None)
    );
    let t = app.note_now(domain::PunchKind::In).await.unwrap();
    assert_eq!(t.assumed_in, Some(Minutes::hm(14, 12)));

    app.logout().await.unwrap();
    assert!(app.store().noted(day).await.unwrap().is_empty());
}

/// Remote days: chosen weekdays and one-off dates, times noted for them, and the list of what
/// is still to be entered in the system.
#[tokio::test]
async fn remote_days_are_noted_and_listed_until_entered() {
    use domain::{PunchKind, Weekday};
    let dir = tempfile::tempdir().unwrap();
    let app = core(&dir, &spawn_mock().await).await;
    app.login("punctual", "demo").await.unwrap();
    let status = app.status().await.unwrap();
    assert_eq!(
        status.remote_weekdays,
        vec![Weekday::Tuesday],
        "the policy's"
    );
    assert!(status.notify_remote);

    let status = app
        .set_remote(
            vec![Weekday::Monday, Weekday::Tuesday],
            Some(vec![mehr(18), mehr(18)]),
            false,
        )
        .await
        .unwrap();
    assert_eq!(
        status.remote_weekdays,
        vec![Weekday::Monday, Weekday::Tuesday]
    );
    assert_eq!(status.remote_dates, vec![mehr(18)]);
    assert!(!status.notify_remote);
    let saved = store::Config::load_or_default(&app.paths().config).unwrap();
    assert_eq!(saved.remote_dates, vec!["1405/07/18".to_string()]);
    assert_eq!(
        app.month(1405, 7).await.unwrap().days[17].kind,
        dto::DayKind::Telework
    );
    // One day's own switch: a Tuesday at the office, a Wednesday away, and both back.
    let kind = async |d: u8| app.day(mehr(d)).await.unwrap().day.kind;
    let status = app.set_remote_day(mehr(21), false).await.unwrap();
    assert_eq!(status.office_dates, vec![mehr(21)]);
    assert_eq!(kind(21).await, dto::DayKind::Work);
    let status = app.set_remote_day(mehr(22), true).await.unwrap();
    assert_eq!(status.remote_dates, vec![mehr(18), mehr(22)]);
    assert_eq!(kind(22).await, dto::DayKind::Telework);
    app.set_remote_day(mehr(21), true).await.unwrap();
    let status = app.set_remote_day(mehr(22), false).await.unwrap();
    assert_eq!(status.office_dates, vec![]);
    assert_eq!(status.remote_dates, vec![mehr(18)]);
    assert!(app.set_remote_day(mehr(17), true).await.is_err(), "Friday");
    // Back to the policy's days: the config follows the policy again.
    app.set_remote(vec![Weekday::Tuesday], Some(vec![]), true)
        .await
        .unwrap();
    let saved = store::Config::load_or_default(&app.paths().config).unwrap();
    assert_eq!(saved.remote_weekdays, None);

    // Tuesday 14 Mehr, away from the office: nothing in the system.
    let tuesday = DateRange {
        start: mehr(14),
        end: mehr(14),
    };
    app.store().replace_range(tuesday, &[], &[]).await.unwrap();
    let bad = |r: Result<dto::DayDetailDto, app_core::AppError>| r.unwrap_err().code();
    let hm = Minutes::hm;
    assert_eq!(
        bad(app.note(mehr(14), None, Some(hm(17, 0))).await),
        ErrorCode::BadRequest
    );
    assert_eq!(
        bad(app.note(mehr(14), Some(hm(9, 0)), Some(hm(9, 0))).await),
        ErrorCode::BadRequest
    );
    // A past office day can be noted too; with the system's own punches there, the note is a
    // record only (`note_readonly`).
    let office = app.note(mehr(13), Some(hm(9, 0)), None).await.unwrap();
    assert!(office.can_note && office.note_readonly);
    assert!(!office.day.noted, "the system's punches count");
    app.note(mehr(13), None, None).await.unwrap();
    assert_eq!(
        bad(app.note(mehr(21), Some(hm(9, 0)), None).await),
        ErrorCode::BadRequest,
        "ahead"
    );
    assert_eq!(
        bad(app.note(mehr(19), Some(hm(9, 0)), Some(hm(15, 0))).await),
        ErrorCode::BadRequest,
        "after now"
    );

    let d = app
        .note(mehr(14), Some(hm(8, 30)), Some(hm(17, 30)))
        .await
        .unwrap();
    assert!(d.day.noted && d.can_note);
    assert!(
        matches!(d.day.state, dto::DayState::Complete { breakdown, .. } if breakdown.result == Minutes::ZERO)
    );
    let todo = app.remote_not_entered().await.unwrap();
    assert_eq!(todo.len(), 1);
    assert_eq!(todo[0].0, mehr(14));
    assert_eq!(
        todo[0].1.iter().map(|p| (p.at, p.kind)).collect::<Vec<_>>(),
        vec![(hm(8, 30), PunchKind::In), (hm(17, 30), PunchKind::Out)]
    );
    let issues = app
        .issues(app.range(None, None).await.unwrap())
        .await
        .unwrap();
    assert!(
        issues
            .issues
            .iter()
            .any(|i| i.date == mehr(14) && i.kind == dto::IssueKind::RemoteNotEntered)
    );

    // Forgetting works on any day.
    app.note(mehr(14), None, None).await.unwrap();
    // The window that asks for a time shows what it brings before keeping it.
    let p = app
        .preview_note(mehr(14), Some(hm(8, 30)), Some(hm(17, 0)))
        .await
        .unwrap();
    assert_eq!((p.leave_at, p.result), (None, Some(Minutes(30))));
    let p = app
        .preview_note(mehr(14), Some(hm(8, 30)), None)
        .await
        .unwrap();
    assert_eq!(
        (p.leave_at, p.result),
        (None, None),
        "half a day says nothing"
    );
    let today = DateRange {
        start: mehr(19),
        end: mehr(19),
    };
    app.store().replace_range(today, &[], &[]).await.unwrap();
    let p = app
        .preview_note(mehr(19), Some(hm(8, 12)), None)
        .await
        .unwrap();
    assert_eq!((p.leave_at, p.result), (Some(hm(17, 12)), None), "today");
    assert_eq!(
        app.preview_note(mehr(19), Some(hm(9, 0)), Some(hm(15, 0)))
            .await
            .unwrap_err()
            .code(),
        ErrorCode::BadRequest,
        "after now"
    );
    assert!(
        app.day(mehr(14)).await.unwrap().noted.is_empty(),
        "a preview keeps nothing"
    );
    assert!(app.remote_not_entered().await.unwrap().is_empty());
}

/// A sheet of times imports as noted times where they could be noted by hand, and nowhere else.
#[tokio::test]
async fn imports_a_sheet_of_times_as_noted_times() {
    use dto::ImportCheck as C;
    let dir = tempfile::tempdir().unwrap();
    let app = core(&dir, &spawn_mock().await).await;
    app.login("punctual", "demo").await.unwrap();
    // Away from the office on Monday 13 and Tuesday 14 Mehr: nothing in the system.
    let away = DateRange {
        start: mehr(13),
        end: mehr(14),
    };
    app.store().replace_range(away, &[], &[]).await.unwrap();

    let path = dir.path().join("mine.xlsx");
    let mut wb = rust_xlsxwriter::Workbook::new();
    let s = wb.add_worksheet();
    let rows: [[&str; 4]; 11] = [
        ["Date", "Time In", "Time Out", "Kind"],
        ["1405/07/14", "8:30", "17:30", "دورکاری"], // a remote Tuesday
        ["1405/07/14", "9:00", "18:00", "دورکاری"], // the same day again
        ["1405/07/13", "8:00", "17:00", "دورکاری"], // Monday, made remote by the row
        ["1405/07/12", "8:00", "17:00", "حضوری"],   // an office day
        ["1405/07/11", "8:00", "17:00", "دورکاری"], // the system has it
        ["1405/07/16", "8:00", "17:00", "دورکاری"], // Thursday
        ["1405/07/20", "8:00", "17:00", "دورکاری"], // ahead
        ["1405/07/15", "8:10", "", "دورکاری"],
        ["1405/07/15", "صبح", "17:00", "دورکاری"],
        ["1405/04/01", "8:00", "17:00", "دورکاری"], // never synced
    ];
    for (r, row) in rows.iter().enumerate() {
        for (c, v) in row.iter().enumerate() {
            s.write_string(r as u32, c as u16, *v).unwrap();
        }
    }
    wb.save(&path).unwrap();
    let bytes = std::fs::read(&path).unwrap();

    let p = app.import_preview(&bytes, None, None).await.unwrap();
    assert_eq!(p.sheet, "Sheet1");
    assert_eq!(p.mapping.kind, Some(3));
    let checks: Vec<C> = p.rows.iter().map(|r| r.check).collect();
    assert_eq!(
        checks,
        [
            C::Ok,
            C::Duplicate,
            C::Ok,
            C::OfficeDay,
            C::InSystem,
            C::DayOff,
            C::Future,
            C::NoDeparture,
            C::BadTime,
            C::NotSynced
        ]
    );
    assert!(p.rows[2].adds_remote && !p.rows[0].adds_remote);
    assert!(
        app.remote_not_entered().await.unwrap().is_empty(),
        "nothing stored yet"
    );

    let done = app.import_apply(&bytes, None, None).await.unwrap();
    assert_eq!((done.noted, done.remote_added), (2, 1));
    let status = app.status().await.unwrap();
    assert_eq!(status.remote_dates, vec![mehr(13)]);
    assert_eq!(
        status.remote_weekdays,
        vec![domain::Weekday::Tuesday],
        "kept"
    );
    let todo: Vec<Date> = app
        .remote_not_entered()
        .await
        .unwrap()
        .into_iter()
        .map(|(d, _)| d)
        .collect();
    assert_eq!(todo, vec![mehr(13), mehr(14)]);
    let day = app.day(mehr(14)).await.unwrap();
    assert!(day.day.noted);
    assert_eq!(day.day.first_in, Some(Minutes::hm(8, 30)));

    // Importing again changes nothing; other times for a day replace the noted ones.
    let again = app.import_preview(&bytes, None, None).await.unwrap();
    assert_eq!(again.rows[0].check, C::Ok);
    let only_date = dto::ImportMapping {
        date: Some(0),
        arrival: Some(2),
        departure: None,
        kind: None,
    };
    let p = app
        .import_preview(&bytes, None, Some(only_date))
        .await
        .unwrap();
    assert_eq!(p.rows[0].check, C::NoDeparture, "a past day needs its exit");
}

/// The same sheet can go to the system instead, as manual punch requests: each time only where
/// the system has nothing of that kind that day, on work days up to now, within what was synced.
/// Never over an approved punch or the device's; a request waiting at the same time isn't sent
/// again, and one waiting at another time is reported (updating it isn't possible yet).
#[tokio::test]
async fn a_sheet_of_times_can_be_sent_where_the_system_lacks_them() {
    use domain::{ApprovalStatus as A, Punch, PunchKind as K, PunchSource as S};
    use dto::ImportCheck as C;
    let dir = tempfile::tempdir().unwrap();
    let app = core(&dir, &spawn_mock().await).await;
    app.login("punctual", "demo").await.unwrap();
    let punch = |day, h, m, kind, status, source| Punch {
        date: mehr(day),
        at: Minutes::hm(h, m),
        kind,
        status,
        source,
    };
    // 13 Mehr: only the entry, approved. 14: nothing. 15: an entry request waiting at 08:30
    // and an exit request at 17:00. 18: the device's entry, not yet transferred.
    app.store()
        .replace_range(
            DateRange {
                start: mehr(13),
                end: mehr(18),
            },
            &[
                punch(13, 8, 5, K::In, A::Approved, S::Device),
                punch(15, 8, 30, K::In, A::Pending, S::Manual),
                punch(15, 17, 0, K::Out, A::Pending, S::Manual),
                punch(18, 8, 10, K::In, A::Pending, S::Device),
            ],
            &[],
        )
        .await
        .unwrap();
    let path = dir.path().join("mine.xlsx");
    let mut wb = rust_xlsxwriter::Workbook::new();
    let s = wb.add_worksheet();
    let rows: [[&str; 3]; 11] = [
        ["Date", "Time In", "Time Out"],
        ["1405/07/14", "8:30", "17:30"], // nothing there: both
        ["1405/07/14", "9:00", "18:00"], // the same day again
        ["1405/07/13", "8:00", "17:00"], // the entry is approved: the exit alone
        ["1405/07/15", "8:30", "17:30"], // the entry waits as is; the exit waits at 17:00
        ["1405/07/18", "8:00", ""],      // the device's entry
        ["1405/07/12", "8:00", "17:00"], // an office day the system has, approved
        ["1405/07/16", "8:00", "17:00"], // Thursday
        ["1405/07/19", "8:00", "17:00"], // today, the exit is after now: it may go (1405/09/18)
        ["1405/07/20", "8:00", "17:00"], // ahead
        ["1405/04/01", "8:00", "17:00"], // never synced
    ];
    for (r, row) in rows.iter().enumerate() {
        for (c, v) in row.iter().enumerate() {
            s.write_string(r as u32, c as u16, *v).unwrap();
        }
    }
    wb.save(&path).unwrap();
    let p = app
        .import_preview(&std::fs::read(&path).unwrap(), None, None)
        .await
        .unwrap();
    let sends: Vec<(C, C, C)> = p
        .rows
        .iter()
        .map(|r| (r.send, r.send_in_why, r.send_out_why))
        .collect();
    assert_eq!(
        sends,
        [
            (C::Ok, C::Ok, C::Ok),
            (C::Duplicate, C::Unknown, C::Unknown),
            (C::Ok, C::Approved, C::Ok),
            (C::Ok, C::PendingSame, C::PendingOther),
            (C::InSystem, C::InSystem, C::Unknown),
            (C::Approved, C::Approved, C::Approved),
            (C::DayOff, C::Unknown, C::Unknown),
            // Today: its entry is approved already, its exit (still to come) goes.
            (C::Ok, C::Approved, C::Ok),
            (C::Future, C::Unknown, C::Unknown),
            (C::NotSynced, C::Unknown, C::Unknown),
        ]
    );
    assert_eq!((p.rows[0].send_in, p.rows[0].send_out), (true, true));
    assert_eq!((p.rows[2].send_in, p.rows[2].send_out), (false, true));
    // The exit waiting at 17:00 is replaced (sent as an edit); the same entry isn't sent again.
    assert_eq!(p.rows[3].pending_out, Some(Minutes::hm(17, 0)));
    assert!(!p.rows[3].send_in && p.rows[3].send_out);
    // Office days aren't noted, but they can be sent.
    assert_eq!(p.rows[2].check, C::OfficeDay);
}

/// The month goes to Excel with the punches, and the workbook reads back.
#[tokio::test]
async fn exports_the_month_to_excel() {
    let dir = tempfile::tempdir().unwrap();
    let app = core(&dir, &spawn_mock().await).await;
    app.login("multi", "demo").await.unwrap();
    let out = dir.path().join("exports");
    let path = app.export_month(1405, 7, &out).await.unwrap();
    assert_eq!(path, out.join("shenavar-1405-07.xlsx"));
    let punches = xlsx::import_punches(&path).unwrap();
    let cached = app
        .store()
        .punches(DateRange::jalali_month(1405, 7).unwrap())
        .await
        .unwrap();
    assert!(!punches.is_empty());
    assert_eq!(punches.len(), cached.len());
    assert_eq!(
        app.export_month(1405, 13, &out).await.unwrap_err().code(),
        ErrorCode::BadRequest
    );

    // A pay period's title doesn't fit a sheet name; it goes in the summary.
    app.set_period_start_day(21).await.unwrap();
    app.export_month(1405, 7, &out).await.unwrap();
    let range = app
        .range(Some("1405/07/01"), Some("1405/07/19"))
        .await
        .unwrap();
    let sheets = dto::ExportSheets {
        days: false,
        punches: false,
        requests: true,
        chart: true,
    };
    let path = app.export_range(range, sheets, &out).await.unwrap();
    assert_eq!(path, out.join("shenavar-14050701-14050719.xlsx"));
    let t = xlsx::table::read(&std::fs::read(&path).unwrap(), None).unwrap();
    assert_eq!(t.sheets, ["خلاصه", "درخواست‌ها", "نمودار"]);

    // The save dialog's name and folder: the user's own, the folder made if it is missing.
    assert_eq!(
        app_core::service::range_file(range),
        "shenavar-14050701-14050719.xlsx"
    );
    assert_eq!(
        app_core::service::month_file(1405, 7),
        "shenavar-1405-07.xlsx"
    );
    let mine = out.join("mine").join("حضور مهر.xlsx");
    assert_eq!(
        app.export_range_to(range, sheets, &mine).await.unwrap(),
        mine
    );
    assert!(xlsx::table::read(&std::fs::read(&mine).unwrap(), None).is_ok());
    let month = out.join("month.xlsx");
    assert_eq!(app.export_month_to(1405, 7, &month).await.unwrap(), month);
    assert!(month.exists());
}

/// The system's own report of a pay period: the file's bytes, and a name for it.
#[tokio::test]
async fn the_systems_period_report_is_fetched_as_a_file() {
    use dto::ReportFormat::{Pdf, Word};
    let dir = tempfile::tempdir().unwrap();
    let app = core(&dir, &spawn_mock().await).await;
    assert_eq!(
        app.period_report(1405, 7, Pdf).await.unwrap_err().code(),
        ErrorCode::NotLoggedIn
    );
    app.login("punctual", "demo").await.unwrap();
    let pdf = app.period_report(1405, 7, Pdf).await.unwrap();
    assert!(pdf.starts_with(b"%PDF-"));
    assert!(
        app.period_report(1405, 7, Word)
            .await
            .unwrap()
            .starts_with(b"PK")
    );
    // A period the system has none of, and one that can't be.
    assert_eq!(
        app.period_report(1405, 13, Pdf).await.unwrap_err().code(),
        ErrorCode::BadRequest
    );
    assert_eq!(
        app.period_report(1500, 1, Pdf).await.unwrap_err().code(),
        ErrorCode::Server
    );
    assert_eq!(
        app_core::service::report_file(1405, 7, Pdf),
        "shenavar-report-1405-07.pdf"
    );
    assert_eq!(
        app_core::service::report_file(1405, 12, Word),
        "shenavar-report-1405-12.docx"
    );
}

#[tokio::test]
async fn periods_follow_the_start_day_setting() {
    let dir = tempfile::tempdir().unwrap();
    let app = core(&dir, &spawn_mock().await).await;
    app.login("late", "demo").await.unwrap();
    // The system's pay period is the default (asked 1405/09/18).
    let status = app.status().await.unwrap();
    assert_eq!(status.period_start_day, 21);
    // The Jalali month, when picked.
    app.set_period_start_day(1).await.unwrap();
    let jalali_month = app.month(1405, 7).await.unwrap();
    assert_eq!(
        jalali_month.range,
        DateRange::jalali_month(1405, 7).unwrap()
    );

    // Back to the pay period: Mehr's runs 06/21–07/20, and 07/19 is in it.
    let status = app.set_period_start_day(21).await.unwrap();
    assert_eq!(status.period_start_day, 21);
    assert_eq!(status.period.map(|p| (p.year, p.month)), Some((1405, 7)));
    let period = app.month(1405, 7).await.unwrap();
    assert_eq!(period.range.start, Date::from_jalali(1405, 6, 21).unwrap());
    assert_eq!(period.range.end, Date::from_jalali(1405, 7, 20).unwrap());
    assert_eq!((period.month.year, period.month.month), (1405, 7));
    assert_eq!(app.range(None, None).await.unwrap(), period.range);

    // Today's balance sums the period so far: Shahrivar's last ten days count too.
    let today = app.today().await.unwrap();
    let before_today = DateRange {
        start: period.range.start,
        end: mehr(18),
    };
    let expected: Minutes = period
        .days
        .iter()
        .filter(|d| before_today.contains(d.date))
        .filter_map(|d| match d.state {
            // The late-comer's days after 10:00 count whole until a leave is filed (1405/09/25).
            dto::DayState::Complete {
                counted: Some(b), ..
            } => Some(b.result),
            dto::DayState::Complete { breakdown, .. } => Some(breakdown.result),
            _ => None,
        })
        .sum();
    assert_eq!(today.month_balance, expected);

    let saved = store::Config::load_or_default(&app.paths().config).unwrap();
    assert_eq!(saved.period_start_day, 21);
    for bad in [0, 30] {
        assert_eq!(
            app.set_period_start_day(bad).await.unwrap_err().code(),
            ErrorCode::BadRequest
        );
    }
}

/// Requests go to the system only through `submit`, are listed once synced, and are never
/// filed twice.
#[tokio::test]
async fn requests_are_sent_listed_and_never_doubled() {
    use dto::{Approval, PunchKind, RequestDto};
    let dir = tempfile::tempdir().unwrap();
    let app = core(&dir, &spawn_mock().await).await;
    app.login("punctual", "demo").await.unwrap();
    let hm = Minutes::hm;
    let punch = |at, kind| RequestDto::ManualPunch {
        date: mehr(14),
        at,
        kind,
        note: "دورکاری".into(),
    };
    let first = app
        .submit_dto(&punch(hm(6, 15), PunchKind::In))
        .await
        .unwrap();
    app.submit_dto(&punch(hm(6, 20), PunchKind::Out))
        .await
        .unwrap();
    let again = app
        .submit_dto(&punch(hm(6, 15), PunchKind::In))
        .await
        .unwrap();
    assert_eq!(
        first.id, again.id,
        "an identical pending request is not sent again"
    );

    let range = app.range(None, None).await.unwrap();
    let listed = app.leaves(range).await.unwrap();
    let mine: Vec<_> = listed
        .punch_requests
        .iter()
        .filter(|p| p.date == mehr(14) && p.at < hm(7, 0))
        .collect();
    assert_eq!(mine.len(), 2, "{:?}", listed.punch_requests);
    assert!(mine.iter().all(|p| p.status == Approval::Pending));

    // Ahead of "now" (19 Mehr 14:12): refused before anything is sent.
    let ahead = RequestDto::ManualPunch {
        date: mehr(19),
        at: hm(15, 0),
        kind: PunchKind::Out,
        note: String::new(),
    };
    assert_eq!(
        app.submit_dto(&ahead).await.unwrap_err().code(),
        ErrorCode::BadRequest
    );

    // Sick leave: listed, no quota used.
    let used_before = app.leaves(range).await.unwrap().used;
    app.submit_dto(&RequestDto::SickLeave {
        date: mehr(20),
        until: None,
        note: String::new(),
    })
    .await
    .unwrap();
    let l = app.leaves(range).await.unwrap();
    assert!(
        l.leaves
            .iter()
            .any(|x| x.kind == dto::LeaveKind::Sick && x.date == mehr(20))
    );
    assert_eq!(l.used, used_before);

    app.submit_dto(&RequestDto::OvertimePermit {
        date: mehr(20),
        start: hm(17, 0),
        end: hm(19, 0),
        note: String::new(),
    })
    .await
    .unwrap();
    let l = app.leaves(range).await.unwrap();
    assert_eq!(l.overtime.len(), 1);
    assert_eq!(l.overtime[0].status, Approval::Pending);
    assert_eq!(
        app.submit_dto(&RequestDto::Unknown)
            .await
            .unwrap_err()
            .code(),
        ErrorCode::BadRequest
    );
}

/// The device's punches come late, with other times than the user's own note: the day is told once.
#[tokio::test]
async fn punches_that_differ_from_the_note_are_reported_once() {
    let dir = tempfile::tempdir().unwrap();
    let base = spawn_mock().await;
    let http = reqwest::Client::new();
    let clock = |day: domain::Date, time: &'static str| {
        http.post(format!("{base}/__admin/clock"))
            .json(&serde_json::json!({ "date": day, "time": time }))
            .send()
    };
    // The system is behind: nothing from the 15th on.
    clock(mehr(15), "06:00").await.unwrap();
    let app = core(&dir, &base).await;
    app.login("punctual", "demo").await.unwrap();
    app.note(mehr(15), Some(Minutes::hm(5, 1)), Some(Minutes::hm(17, 0)))
        .await
        .unwrap();
    app.sync().await.unwrap();
    assert!(app.take_note_differs().is_empty(), "nothing came yet");
    // Then they come.
    clock(mehr(19), "14:12").await.unwrap();
    app.sync().await.unwrap();
    let told = app.take_note_differs();
    assert_eq!(told.len(), 1, "{told:?}");
    assert_eq!(told[0].date, mehr(15));
    let (kind, noted, system) = told[0].sides[0];
    assert_eq!((kind, noted), (domain::PunchKind::In, Minutes::hm(5, 1)));
    assert_ne!(system, noted);
    assert!(told[0].result.is_some());
    app.sync().await.unwrap();
    assert!(app.take_note_differs().is_empty(), "told once");
}

/// After the system decides on a request, the next sync reports it once.
#[tokio::test]
async fn decisions_are_reported_once_after_a_sync() {
    use app_core::service::Decided;
    let dir = tempfile::tempdir().unwrap();
    let base = spawn_mock().await;
    let app = core(&dir, &base).await;
    app.login("punctual", "demo").await.unwrap();
    assert!(
        app.take_decisions().is_empty(),
        "a first sync decides nothing"
    );
    let id = app
        .submit_dto(&dto::RequestDto::OvertimePermit {
            date: mehr(20),
            start: Minutes::hm(17, 0),
            end: Minutes::hm(19, 0),
            note: String::new(),
        })
        .await
        .unwrap()
        .id;
    let leave = app
        .submit_dto(&dto::RequestDto::DailyLeave {
            date: mehr(22),
            until: None,
            note: String::new(),
        })
        .await
        .unwrap()
        .id;
    assert!(app.take_decisions().is_empty(), "still pending");
    let http = reqwest::Client::new();
    for (path, id) in [("approve", &id), ("reject", &leave)] {
        http.post(format!("{base}/__admin/{path}/{id}"))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap();
    }
    app.sync().await.unwrap();
    let mut d = app.take_decisions();
    d.sort_by_key(|x| x.date);
    assert_eq!(d.len(), 2, "{d:?}");
    assert!(matches!(d[0].what, Decided::Overtime { .. }) && d[0].approved);
    assert!(matches!(d[1].what, Decided::Leave(domain::LeaveKind::Daily)) && !d[1].approved);
    app.sync().await.unwrap();
    assert!(app.take_decisions().is_empty(), "reported once");
}

#[tokio::test]
async fn unchecked_certificates_are_a_saved_switch_that_keeps_the_login() {
    let dir = tempfile::tempdir().unwrap();
    let base = spawn_mock().await;
    let app = core(&dir, &base).await;
    assert!(!app.status().await.unwrap().accept_invalid_certs);
    app.login("punctual", "demo").await.unwrap();

    let status = app.set_accept_invalid_certs(true).await.unwrap();
    assert!(status.accept_invalid_certs);
    assert!(status.logged_in);
    let config = std::fs::read_to_string(dir.path().join("config.toml")).unwrap();
    assert!(config.contains("accept_invalid_certs = true"), "{config}");
    let test = app.connection_test(&base, "punctual").await;
    assert!(test.reachable && test.tls_unchecked, "{test:?}");
    // The rebuilt connection logs in again with the stored password; the cache stays.
    app.sync().await.unwrap();
    assert_eq!(
        app.today().await.unwrap().first_in,
        Some(Minutes::hm(8, 20))
    );

    assert!(
        !app.set_accept_invalid_certs(false)
            .await
            .unwrap()
            .accept_invalid_certs
    );
    assert!(!app.connection_test(&base, "punctual").await.tls_unchecked);
}

/// Rules changed in Settings: stored as the difference from policy.toml, used by every figure,
/// refused out of order, and back to the default by sending it.
#[tokio::test]
async fn rules_set_in_settings_change_today_and_go_back() {
    let dir = tempfile::tempdir().unwrap();
    let app = core(&dir, &spawn_mock().await).await;
    app.login("punctual", "demo").await.unwrap();
    let r = app.rules().await;
    assert_eq!(r.rules, r.defaults);

    // A 08:00 required day: in at 08:20, out at 16:20 is zero.
    let mut shorter = r.rules.clone();
    shorter.required = Minutes::hm(8, 0);
    let r2 = app.set_rules(&shorter).await.unwrap();
    assert_eq!(r2.rules.required, Minutes::hm(8, 0));
    assert_eq!(r2.defaults.required, Minutes::hm(9, 0));
    let today = app.today().await.unwrap();
    assert!(matches!(today.exit, ExitState::LeaveAt { at, .. } if at == Minutes::hm(16, 20)));
    let saved = std::fs::read_to_string(&app.paths().config).unwrap();
    assert!(saved.contains("[policy]") && saved.contains("required = 480"));
    assert!(!saved.contains("core_start"), "only what changed");

    // Out of order: refused, nothing changes.
    let mut bad = shorter.clone();
    bad.count_from = Minutes::hm(9, 0);
    let e = app.set_rules(&bad).await.unwrap_err();
    assert_eq!(e.code(), ErrorCode::BadRequest);
    assert_eq!(app.rules().await.rules, shorter);

    // Back to every default: the table goes away.
    app.set_rules(&r.defaults).await.unwrap();
    let saved = std::fs::read_to_string(&app.paths().config).unwrap();
    assert!(!saved.contains("[policy]"));
}

/// The doubling switches saved in Settings are the simulator's too, at once and after a restart.
#[tokio::test]
async fn the_simulator_follows_the_rules_set_in_settings() {
    let dir = tempfile::tempdir().unwrap();
    let base = spawn_mock().await;
    let app = core(&dir, &base).await;
    app.login("punctual", "demo").await.unwrap();
    let day = dto::SimDayDto {
        stays: vec![dto::SimStayDto {
            start: Minutes::hm(10, 3),
            end: Some(Minutes::hm(17, 0)),
        }],
        ..dto::SimDayDto::default()
    };
    let result = |s: dto::SimulationDto| match s.state {
        dto::DayState::Complete { breakdown, .. } => breakdown.result,
        other => panic!("{other:?}"),
    };
    let on = app.rules().await.rules;
    assert!(on.fixed_shortage_double, "on by default");
    assert_eq!(
        result(app.simulate_day(day.clone()).await.unwrap()),
        Minutes::hm(4, 6)
    );
    let mut off = on.clone();
    off.fixed_shortage_double = false;
    app.set_rules(&off).await.unwrap();
    assert_eq!(
        result(app.simulate_day(day.clone()).await.unwrap()),
        Minutes::hm(2, 6)
    );
    // Started again, from the saved config.
    let config = Config::load_or_default(&app.paths().config).unwrap();
    drop(app);
    let app = AppCore::from_parts(Parts {
        paths: Paths::in_dir(dir.path()),
        config,
        policy: Policy::default(),
        store: Store::in_memory().await.unwrap(),
        secrets: Arc::new(MemoryStore::default()),
        clock: Clock::Fixed(mehr(19), Minutes::hm(14, 12)),
    });
    assert_eq!(
        result(app.simulate_day(day.clone()).await.unwrap()),
        Minutes::hm(2, 6)
    );
    app.set_rules(&on).await.unwrap();
    assert_eq!(
        result(app.simulate_day(day).await.unwrap()),
        Minutes::hm(4, 6)
    );
}

/// A big workbook (three sheets, 20,000 rows on one): its sheets are listed without reading
/// rows, and the preview of the big sheet answers with a bounded number of rows (the rest only
/// counted), so the window never receives or renders the whole sheet.
#[tokio::test]
async fn a_big_workbooks_preview_stays_small() {
    let dir = tempfile::tempdir().unwrap();
    let app = core(&dir, &spawn_mock().await).await;
    app.login("punctual", "demo").await.unwrap();

    let mut wb = rust_xlsxwriter::Workbook::new();
    let cover = wb.add_worksheet().set_name("خلاصه").unwrap();
    cover.write_string(0, 0, "گزارش").unwrap();
    let times = wb.add_worksheet().set_name("ترددها").unwrap();
    for (c, h) in ["تاریخ", "ورود", "خروج"].iter().enumerate() {
        times.write_string(0, c as u16, *h).unwrap();
    }
    let rows = 20_000u32;
    for r in 1..=rows {
        let d = Date::from_jalali(1399, 1, 1)
            .unwrap()
            .add_days((r % 2500) as i32)
            .jalali();
        times
            .write_string(r, 0, format!("{}/{:02}/{:02}", d.year, d.month, d.day))
            .unwrap();
        times.write_string(r, 1, "08:00").unwrap();
        times.write_string(r, 2, "17:00").unwrap();
    }
    wb.add_worksheet().set_name("یادداشت").unwrap();
    let bytes = wb.save_to_buffer().unwrap();

    assert_eq!(
        app.import_sheets(&bytes).unwrap(),
        ["خلاصه", "ترددها", "یادداشت"]
    );
    let p = app
        .import_preview(&bytes, Some("ترددها"), None)
        .await
        .unwrap();
    assert_eq!(p.total_rows, rows);
    let hidden: u32 = p.hidden.iter().map(|h| h.count).sum();
    assert_eq!(
        p.rows.len() as u32 + hidden,
        rows,
        "every row shown or counted"
    );
    assert!(
        p.rows.len() <= dto::IMPORT_SHOWN_SKIPPED + 400,
        "{} rows in the answer",
        p.rows.len()
    );
    let size = serde_json::to_vec(&p).unwrap().len();
    assert!(size < 200_000, "the answer is {size} bytes");
}

/// A sheet that repeats each synced day (a whole team's times, one row each) says «already in
/// the system» on every row; only a few hundred of those are in the answer, the rest counted.
/// 60,000 of them used to reach the window and freeze it.
#[tokio::test]
async fn a_sheet_repeating_synced_days_stays_small() {
    let dir = tempfile::tempdir().unwrap();
    let app = core(&dir, &spawn_mock().await).await;
    app.login("punctual", "demo").await.unwrap();
    let mut wb = rust_xlsxwriter::Workbook::new();
    let s = wb.add_worksheet();
    for (c, h) in ["تاریخ", "ورود", "خروج"].iter().enumerate() {
        s.write_string(0, c as u16, *h).unwrap();
    }
    let rows = 30_000u32;
    for r in 1..=rows {
        s.write_string(r, 0, format!("1405/07/{:02}", 1 + r % 18))
            .unwrap();
        s.write_string(r, 1, "08:00").unwrap();
        s.write_string(r, 2, "17:00").unwrap();
    }
    let bytes = wb.save_to_buffer().unwrap();
    let p = app.import_preview(&bytes, None, None).await.unwrap();
    assert_eq!(p.total_rows, rows);
    let hidden: u32 = p.hidden.iter().map(|h| h.count).sum();
    assert_eq!(
        p.rows.len() as u32 + hidden,
        rows,
        "every row shown or counted"
    );
    assert!(
        p.rows.len() <= 2 * dto::IMPORT_SHOWN_SKIPPED + 40,
        "{} rows in the answer",
        p.rows.len()
    );
    assert!(p.approved_times > 0, "counted over every row");
    assert!(
        p.approved_times <= 2 * 18,
        "each approved entry or exit once, not once a row: {}",
        p.approved_times
    );
    let size = serde_json::to_vec(&p).unwrap().len();
    assert!(size < 300_000, "the answer is {size} bytes");
}

/// The lotus popup shows while the period's women's day is still to take and its end is near;
/// asking marks nothing (the notification is its own), and closing it holds for the period.
#[tokio::test]
async fn the_lotus_popup_is_due_until_closed() {
    let dir = tempfile::tempdir().unwrap();
    let app = core(&dir, &spawn_mock().await).await;
    app.login("punctual", "demo").await.unwrap();
    assert_eq!(app.women_day_due().await.unwrap(), None, "off by default");
    // Counted by the Jalali month here (the default is the pay period, which ends tomorrow).
    app.set_period_start_day(1).await.unwrap();
    // 19 Mehr: the Jalali month ends in 11 days.
    app.set_women_day(true, true, 3).await.unwrap();
    assert_eq!(app.women_day_due().await.unwrap(), None, "not near enough");
    app.set_women_day(true, true, 15).await.unwrap();
    let due = app.women_day_due().await.unwrap().expect("due");
    assert_eq!((due.left, due.key.as_str()), (11, "1405/07"));
    assert_eq!(due.end, mehr(30));
    assert!(
        app.women_day_due().await.unwrap().is_some(),
        "asking marks nothing"
    );
    assert!(
        app.women_day_reminder().await.unwrap().is_some(),
        "the notification still comes"
    );
    assert!(
        app.women_day_due().await.unwrap().is_some(),
        "…and leaves the popup"
    );
    app.close_women_day(&due.key).await.unwrap();
    assert_eq!(
        app.women_day_due().await.unwrap(),
        None,
        "closed for the period"
    );
    app.set_women_day(true, false, 15).await.unwrap();
    assert_eq!(app.women_day_due().await.unwrap(), None, "reminder off");
}

/// A mission the system decided on is one decision (its start and end), not an entry and an exit.
#[test]
fn a_decided_mission_is_one_decision() {
    use app_core::service::{Decided, decisions};
    use domain::{ApprovalStatus, Punch, PunchKind, PunchSource};
    let p = |h: i32, kind: PunchKind, source: PunchSource| Punch {
        date: mehr(14),
        at: Minutes::hm(h, 0),
        kind,
        status: ApprovalStatus::Rejected,
        source,
    };
    let changed = |punch| sync::ChangeEvent::PunchStatusChanged {
        punch,
        from: ApprovalStatus::Pending,
    };
    let changes = [
        changed(p(8, PunchKind::In, PunchSource::Mission)),
        changed(p(17, PunchKind::Out, PunchSource::Mission)),
        changed(p(18, PunchKind::Out, PunchSource::Manual)),
    ];
    let d = decisions(&changes);
    assert_eq!(d.len(), 2, "{d:?}");
    assert_eq!(
        d[0].what,
        Decided::Mission {
            start: Minutes::hm(8, 0),
            end: Minutes::hm(17, 0)
        }
    );
    assert!(!d[0].approved);
    assert!(matches!(d[1].what, Decided::Punch { .. }));
}

#[tokio::test]
async fn a_build_without_a_default_server_starts_and_answers() {
    // A public build carries no server (SHENAVAR_DEFAULT_SERVER unset): the first run has an
    // empty address until the setup page sets one. Everything the window asks first still answers.
    let dir = tempfile::tempdir().unwrap();
    let app = core(&dir, "").await;
    let status = app.status().await.unwrap();
    assert!(!status.logged_in);
    assert!(app.today().await.is_ok());
    assert!(app.login("punctual", "demo").await.is_err());
}

/// The profile's dot (1405/09/28): `reachable` follows the last call that went to the system,
/// `ping` included, and is forgotten at logout; «مزاحم نشو» is a saved switch.
#[tokio::test]
async fn reachable_follows_the_last_call_and_do_not_disturb_is_kept() {
    let dir = tempfile::tempdir().unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let server = tokio::spawn(async move {
        axum::serve(listener, sim_router(SimConfig::default()))
            .with_graceful_shutdown(async {
                let _ = stopped.await;
            })
            .await
            .unwrap()
    });
    let app = core(&dir, &base).await;
    assert_eq!(app.status().await.unwrap().reachable, None, "not tried yet");
    app.login("punctual", "demo").await.unwrap();
    assert_eq!(app.status().await.unwrap().reachable, Some(true));
    assert_eq!(app.ping().await.unwrap().reachable, Some(true));

    // The system goes away (outside the office): the ping says so, and so does a sync.
    stop.send(()).unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(10), server)
        .await
        .expect("the mock stops")
        .unwrap();
    assert_eq!(app.ping().await.unwrap().reachable, Some(false));
    assert!(app.sync().await.is_err());
    assert_eq!(app.status().await.unwrap().reachable, Some(false));

    // «مزاحم نشو»: off at first, saved on and off.
    assert!(!app.status().await.unwrap().do_not_disturb);
    assert!(app.set_do_not_disturb(true).await.unwrap().do_not_disturb);
    let config = std::fs::read_to_string(dir.path().join("config.toml")).unwrap();
    assert!(config.contains("do_not_disturb = true"), "{config}");
    assert!(!app.set_do_not_disturb(false).await.unwrap().do_not_disturb);

    app.logout().await.unwrap();
    assert_eq!(
        app.status().await.unwrap().reachable,
        None,
        "forgotten at logout"
    );
}

/// A day left out of the balance: its deficit goes from the total, its figures and its problem
/// stay, and putting it back restores the total. The day's own note is kept beside it, and never
/// in a problem report's figures.
#[tokio::test]
async fn a_day_left_out_of_the_balance() {
    let dir = tempfile::tempdir().unwrap();
    let app = core(&dir, &spawn_mock().await).await;
    app.login("punctual", "demo").await.unwrap();
    app.sync().await.unwrap();
    let before = app.month(1405, 7).await.unwrap();
    let result = |d: &dto::DaySummary| match d.state {
        dto::DayState::Complete { breakdown, counted } => Some(counted.unwrap_or(breakdown).result),
        dto::DayState::Incomplete { counted, .. } => counted.map(|b| b.result),
        _ => None,
    };
    let day = before
        .days
        .iter()
        .find(|d| result(d).is_some_and(|r| r != Minutes::ZERO))
        .expect("a day with a result")
        .clone();

    app.set_skipped(&[day.date], true).await.unwrap();
    let after = app.month(1405, 7).await.unwrap();
    let there = after.days.iter().find(|d| d.date == day.date).unwrap();
    assert!(there.skipped);
    assert_eq!((there.state, &there.issues), (day.state, &day.issues));
    assert_eq!(
        after.totals.balance,
        before.totals.balance - result(&day).unwrap()
    );
    assert_eq!(after.totals.counted_days, before.totals.counted_days - 1);
    assert_eq!(after.totals.leave_used, before.totals.leave_used);
    let either = app.day(day.date).await.unwrap().left_out.unwrap();
    assert_eq!(
        (either.with, either.without),
        (before.totals.balance, after.totals.balance)
    );
    app.set_skipped(&[day.date], false).await.unwrap();
    assert_eq!(app.day(day.date).await.unwrap().left_out, None);
    assert_eq!(app.month(1405, 7).await.unwrap(), before);

    // A note on a day still ahead.
    let ahead = before.days.last().unwrap().date;
    assert!(ahead > before.today);
    let marked = async || {
        app.month(1405, 7)
            .await
            .unwrap()
            .days
            .last()
            .unwrap()
            .has_note
    };
    let noted = app
        .set_day_note(ahead, "  جلسه‌ی فصل، ساعت ۱۰ ")
        .await
        .unwrap();
    assert_eq!(noted.note.as_deref(), Some("جلسه‌ی فصل، ساعت ۱۰"));
    assert!(noted.day.has_note);
    assert!(marked().await);
    assert!(
        app.set_day_note(ahead, &"x".repeat(dto::DAY_NOTE_MAX + 1))
            .await
            .is_err()
    );
    assert_eq!(app.set_day_note(ahead, " ").await.unwrap().note, None);
    assert!(!marked().await);
}

/// The bell's list: what was given, when, and whether it was read.
#[tokio::test]
async fn notices_are_listed_and_read() {
    use dto::NoticeKind;
    let dir = tempfile::tempdir().unwrap();
    let app = core(&dir, &spawn_mock().await).await;
    app.login("punctual", "demo").await.unwrap();
    app.add_notice(NoticeKind::SyncFailed, "a", "", None)
        .await
        .unwrap();
    app.add_notice(NoticeKind::Rejected, "b", "c", Some(mehr(11)))
        .await
        .unwrap();
    let list = app.notices().await.unwrap();
    let got: Vec<_> = list
        .items
        .iter()
        .map(|n| (n.kind, n.about, n.read))
        .collect();
    assert_eq!(
        got,
        [
            (NoticeKind::Rejected, Some(mehr(11)), false),
            (NoticeKind::SyncFailed, None, false)
        ]
    );
    assert_eq!(list.items[0].date, list.today);
    let list = app.read_notices(Some(list.items[0].id)).await.unwrap();
    assert_eq!((list.items[0].read, list.items[1].read), (true, false));
    assert!(app.read_notices(None).await.unwrap().items[1].read);
    app.logout().await.unwrap();
    assert!(app.notices().await.unwrap().items.is_empty());
}

/// One time noted alone: the other stays as it is kept.
#[tokio::test]
async fn one_side_is_noted_without_the_other() {
    use domain::PunchKind::{In, Out};
    let dir = tempfile::tempdir().unwrap();
    let app = core(&dir, &spawn_mock().await).await;
    app.login("punctual", "demo").await.unwrap();
    let date = mehr(14);
    let day = DateRange {
        start: date,
        end: date,
    };
    let hm = |h, m| Some(Minutes::hm(h, m));
    app.store().replace_range(day, &[], &[]).await.unwrap();
    let side = async |kind, at| {
        app.note_side(date, kind, at).await.map(|d| {
            let of = |k| d.noted.iter().find(|p| p.kind == k).map(|p| p.at);
            (of(dto::PunchKind::In), of(dto::PunchKind::Out))
        })
    };
    let why = |r: Result<_, app_core::AppError>| r.map(|_: (_, _)| ()).unwrap_err().to_string();
    // The phone tells these refusals apart by their words (`noteRefusal`).
    assert!(why(side(Out, hm(17, 0)).await).contains("a departure needs an arrival"));
    assert_eq!(side(In, hm(8, 0)).await.unwrap(), (hm(8, 0), None));
    assert_eq!(side(Out, hm(17, 0)).await.unwrap(), (hm(8, 0), hm(17, 0)));
    assert_eq!(side(In, hm(9, 0)).await.unwrap(), (hm(9, 0), hm(17, 0)));
    assert!(why(side(Out, hm(8, 0)).await).contains("must be after the arrival"));
    assert_eq!(side(Out, None).await.unwrap(), (hm(9, 0), None));
    assert_eq!(side(Out, hm(17, 0)).await.unwrap(), (hm(9, 0), hm(17, 0)));
    // A new arrival drops only a departure before it; without its arrival a departure can't stay.
    assert_eq!(side(In, hm(18, 0)).await.unwrap(), (hm(18, 0), None));
    side(Out, hm(19, 0)).await.unwrap();
    assert_eq!(side(In, None).await.unwrap(), (None, None));

    // Only the system has the arrival: the departure goes with that one.
    let arrival = domain::Punch {
        date,
        at: Minutes::hm(8, 47),
        kind: In,
        status: domain::ApprovalStatus::Approved,
        source: domain::PunchSource::Device,
    };
    app.store()
        .replace_range(day, &[arrival], &[])
        .await
        .unwrap();
    assert_eq!(side(Out, hm(17, 0)).await.unwrap(), (hm(8, 47), hm(17, 0)));
    assert!(
        why(app
            .note_side(mehr(21), In, hm(9, 0))
            .await
            .map(|_| (None::<Minutes>, None::<Minutes>)))
        .contains("only for a day up to today")
    );
}
