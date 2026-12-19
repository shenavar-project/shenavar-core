//! `AppCore` against the new system (`es-replay`: the answers captured at the office), so the
//! whole stack runs on its real data: sync, the rules, the day screen, and what it can't do.

use std::sync::Arc;
use std::time::Duration;

use app_core::{AppCore, Clock, Parts};
use domain::{Date, Minutes};
use dto::{Approval, DayState, ErrorCode, PunchKind, RequestDto};
use mock_elmosanat::es_replay::{es_replay_router, load};
use rules::Policy;
use secrets::MemoryStore;
use store::{Config, Paths, Store, SystemKind};

fn j(y: i32, m: u8, d: u8) -> Date {
    Date::from_jalali(y, m, d).unwrap()
}

async fn spawn_mock() -> String {
    let dir = format!(
        "{}/../../fixtures/elmosanat-es-json",
        env!("CARGO_MANIFEST_DIR")
    );
    let router = es_replay_router(
        load(std::path::Path::new(&dir)).unwrap(),
        Duration::from_secs(1800),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    format!("http://{addr}")
}

/// The day the answers were captured: 1405/08/23, early afternoon.
async fn core(dir: &tempfile::TempDir, base_url: &str, system: SystemKind) -> AppCore {
    AppCore::from_parts(Parts {
        paths: Paths::in_dir(dir.path()),
        config: Config {
            base_url: base_url.into(),
            system,
            ..Config::default()
        },
        policy: Policy::default(),
        store: Store::in_memory().await.unwrap(),
        secrets: Arc::new(MemoryStore::default()),
        clock: Clock::Fixed(j(1405, 8, 23), Minutes::hm(14, 0)),
    })
}

#[tokio::test]
async fn logs_in_syncs_and_computes_a_real_day() {
    let dir = tempfile::tempdir().unwrap();
    let app = core(&dir, &spawn_mock().await, SystemKind::Es).await;
    let status = app.login("1000", "any").await.unwrap();
    assert!(status.logged_in);
    assert_eq!(status.full_name.as_deref(), Some("نام نمونه"));
    assert_eq!(status.system, "es");
    assert_eq!(status.last_error, None, "{status:?}");
    assert!(status.can_submit, "manual punches are filed");
    assert!(status.can_withdraw, "pending requests can be withdrawn");
    assert!(
        status.can_modify,
        "leaves and missions can be edited in place"
    );

    // 1405/07/22: in 09:02, out 17:40 → 518 minutes worked, 22 short; the system said the same
    // (deficit 1:02, overtime 0:40).
    let day = app.day(j(1405, 7, 22)).await.unwrap();
    let DayState::Complete { breakdown, .. } = day.day.state else {
        panic!("{:?}", day.day.state)
    };
    assert_eq!(breakdown.worked, Minutes(518));
    assert_eq!(breakdown.result, Minutes(22));
    let system = day.system.expect("the system's own result is cached");
    assert_eq!(system.deficit - system.overtime, breakdown.result);

    // Today (08/23): one device punch, the morning's entry.
    let today = app.today().await.unwrap();
    assert_eq!(today.first_in, Some(Minutes::hm(7, 51)));
}

/// The old system's mock, to tell the two apart by asking, not by name.
async fn spawn_old_mock() -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(
            listener,
            mock_elmosanat::sim_router(mock_elmosanat::SimConfig::default()),
        )
        .await
        .unwrap()
    });
    format!("http://{addr}")
}

#[tokio::test]
async fn the_system_is_found_from_the_address_by_itself() {
    // Both mocks are 127.0.0.1: the name says nothing, so the address is asked. The new system's
    // app serves `config.json`; the old site doesn't.
    let (new_dir, old_dir) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let new_url = spawn_mock().await;
    let new = core(&new_dir, &new_url, SystemKind::Auto).await;
    let test = new.connection_test(&new_url, "1000").await;
    assert!(test.reachable, "{test:?}");
    let status = new.login("1000", "any").await.unwrap();
    assert_eq!(status.system, "es");
    assert!(status.can_submit && status.can_withdraw);
    // Found once and kept: config.toml remembers it, so the next start doesn't ask.
    let saved = std::fs::read_to_string(new_dir.path().join("config.toml")).unwrap();
    assert!(saved.contains("system = \"es\""), "{saved}");

    let old = core(&old_dir, &spawn_old_mock().await, SystemKind::Auto).await;
    let status = old.login("punctual", "demo").await.unwrap();
    assert_eq!(status.system, "elmo");
    assert!(status.can_submit && status.can_withdraw);
}

#[tokio::test]
async fn a_stored_sign_in_is_checked_at_startup_and_only_a_yes_is_kept() {
    // The app starts already signed in (a username is stored): nothing logs in, so the system is
    // settled from the address when it opens.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    let mut config = Config {
        base_url: spawn_mock().await,
        username: Some("1000".into()),
        ..Config::default()
    };
    app_core::settle_system(&mut config, &path).await.unwrap();
    assert_eq!(config.system, SystemKind::Es);
    assert!(
        std::fs::read_to_string(&path)
            .unwrap()
            .contains("system = \"es\"")
    );

    // The old site, or nothing answering, stays undecided: never fixed wrongly, and a login asks
    // again. Nothing answering isn't even noted.
    let path = dir.path().join("offline.toml");
    let mut config = Config {
        base_url: "http://127.0.0.1:9".to_string(),
        username: Some("1000".into()),
        ..Config::default()
    };
    app_core::settle_system(&mut config, &path).await.unwrap();
    assert_eq!(
        (config.system, config.old_site_at),
        (SystemKind::Auto, None)
    );
    assert!(!path.exists(), "nothing was saved");

    // The old site answering is noted, so the next startup doesn't wait on it.
    let path = dir.path().join("old.toml");
    let old = spawn_old_mock().await;
    let mut config = Config {
        base_url: old.clone(),
        username: Some("1000".into()),
        ..Config::default()
    };
    app_core::settle_system(&mut config, &path).await.unwrap();
    assert_eq!(config.system, SystemKind::Auto);
    assert_eq!(config.old_site_at.as_deref(), Some(old.as_str()));
    std::fs::remove_file(&path).unwrap();
    app_core::settle_system(&mut config, &path).await.unwrap();
    assert!(!path.exists(), "not asked again");

    // No stored sign-in: nothing to settle yet; the login will.
    let mut fresh = Config {
        base_url: spawn_mock().await,
        ..Config::default()
    };
    app_core::settle_system(&mut fresh, &path).await.unwrap();
    assert_eq!(fresh.system, SystemKind::Auto);
}

#[tokio::test]
async fn another_address_is_asked_again() {
    let dir = tempfile::tempdir().unwrap();
    let new_url = spawn_mock().await;
    let app = core(&dir, &new_url, SystemKind::Auto).await;
    app.login("1000", "any").await.unwrap();
    // Pointing at the old system's mock logs out and forgets what the last address was.
    app.set_base_url(&spawn_old_mock().await).await.unwrap();
    let status = app.login("punctual", "demo").await.unwrap();
    assert_eq!(status.system, "elmo");
}

#[tokio::test]
async fn a_name_that_says_so_is_not_asked() {
    use store::SystemKind as K;
    assert_eq!(K::named("https://es.example.com"), Some(K::Es));
    assert_eq!(K::named("https://eslic.example.com/api/"), Some(K::Es));
    // The old site's name says nothing: it is asked, as an IP is.
    assert_eq!(K::named("https://eos.example.com"), None);
    assert_eq!(K::named("http://127.0.0.1:8787"), None);
}

#[tokio::test]
async fn a_session_open_elsewhere_asks_before_it_is_ended_when_the_switch_is_off() {
    let dir = tempfile::tempdir().unwrap();
    let app = core(&dir, &spawn_mock().await, SystemKind::Es).await;
    // The standing choice to end the other session is on by default; off, the user is asked.
    app.set_close_other_session(false).await.unwrap();
    let err = app.login("1000", "taken").await.unwrap_err();
    assert_eq!(err.code(), ErrorCode::SessionTaken);
    assert!(!app.status().await.unwrap().logged_in);
    let status = app.login_with("1000", "taken", true).await.unwrap();
    assert!(status.logged_in);
}

async fn expire_sessions(url: &str) {
    reqwest::Client::new()
        .post(format!("{url}/__admin/expire-sessions"))
        .send()
        .await
        .unwrap();
}

#[tokio::test]
async fn another_open_session_is_ended_by_default_without_asking() {
    // The user's standing choice (1405/08/27): "if this happens, close that session and use this
    // one". The mock says the user is signed in elsewhere for the password `taken`.
    let dir = tempfile::tempdir().unwrap();
    let app = core(&dir, &spawn_mock().await, SystemKind::Es).await;
    assert!(app.status().await.unwrap().close_other_session);
    let status = app.login("1000", "taken").await.unwrap();
    assert!(status.logged_in, "no question, no stop");
}

#[tokio::test]
async fn a_session_ended_from_elsewhere_logs_in_again_closing_the_other() {
    let dir = tempfile::tempdir().unwrap();
    let url = spawn_mock().await;
    let app = core(&dir, &url, SystemKind::Es).await;
    app.login("1000", "taken").await.unwrap();

    // The session dies (the browser signed in, say) and the other one is open: the sync logs in
    // again by itself and ends it, the way the failed submit of 1405/08/27 should have.
    expire_sessions(&url).await;
    app.sync().await.unwrap();

    // Switched off, the same stops and says so: nothing can ask in the background.
    app.set_close_other_session(false).await.unwrap();
    expire_sessions(&url).await;
    let err = app.sync().await.unwrap_err();
    assert_eq!(err.code(), ErrorCode::SessionTaken);

    // Switched on again it goes through at once, in the session already in use.
    app.set_close_other_session(true).await.unwrap();
    app.sync().await.unwrap();

    // What failed on 1405/08/27: a request filed just as the session died. The 401 means nothing
    // was processed, so after the new login it goes once, and only once.
    expire_sessions(&url).await;
    app.submit_dto(&entry(j(1405, 8, 21), Minutes::hm(8, 0)))
        .await
        .unwrap();
    assert_eq!(archive_rows(&url).await.len(), 1);
}

/// The rows the mock's archive holds (what was filed).
async fn archive_rows(url: &str) -> Vec<serde_json::Value> {
    reqwest::get(format!("{url}/__admin/archive"))
        .await
        .unwrap()
        .json()
        .await
        .unwrap()
}

fn entry(date: Date, at: Minutes) -> RequestDto {
    RequestDto::ManualPunch {
        date,
        at,
        kind: PunchKind::In,
        note: String::new(),
    }
}

#[tokio::test]
async fn a_manual_punch_is_filed_and_counts_as_pending_on_its_day() {
    let dir = tempfile::tempdir().unwrap();
    let url = spawn_mock().await;
    let app = core(&dir, &url, SystemKind::Es).await;
    // Before the login the answer is the same: it files, but it can't replace a request.
    let before = app.status().await.unwrap();
    assert!(before.can_submit && !before.can_withdraw);
    app.login("1000", "any").await.unwrap();

    // 1405/08/21, a Thursday the captured data has no punches for: an entry at 08:00.
    let day = j(1405, 8, 21);
    let filed = app
        .submit_dto(&entry(day, Minutes::hm(8, 0)))
        .await
        .unwrap();
    assert!(!filed.id.is_empty());
    assert_eq!(archive_rows(&url).await.len(), 1);

    // The sync after it brings the request back from the archive: pending and by hand, and it
    // counts like an approved one (the 1405/07/29 decision).
    let d = app.day(day).await.unwrap();
    assert_eq!(d.punches.len(), 1, "{:?}", d.punches);
    assert_eq!(d.punches[0].at, Minutes::hm(8, 0));
    assert_eq!(d.punches[0].status, Approval::Pending);
    assert_eq!(d.punches[0].source, dto::PunchSource::Manual);

    // The same request again is that request, and nothing is filed twice.
    let again = app
        .submit_dto(&entry(day, Minutes::hm(8, 0)))
        .await
        .unwrap();
    assert_eq!(again.id, filed.id);
    assert_eq!(archive_rows(&url).await.len(), 1);
}

#[tokio::test]
async fn the_leave_kinds_outlive_a_restart_away_from_the_system() {
    // Report 1405/09/24: after an update (a restart) off the office network, no sync answered and
    // the Requests page offered no leave at all, as if the account had none set up.
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("shenavar.db");
    let all = ["hourly", "unpaid_sick", "unpaid", "sick", "daily", "women"];
    let kinds = |s: &dto::StatusDto| -> Vec<String> {
        s.leave_types.iter().map(|t| t.kind.clone()).collect()
    };
    let at = |base_url: &str, store: Store| {
        AppCore::from_parts(Parts {
            paths: Paths::in_dir(dir.path()),
            config: Config {
                base_url: base_url.into(),
                system: SystemKind::Es,
                username: Some("1000".into()),
                ..Config::default()
            },
            policy: Policy::default(),
            store,
            secrets: Arc::new(MemoryStore::default()),
            clock: Clock::Fixed(j(1405, 8, 23), Minutes::hm(14, 0)),
        })
    };

    // Before the system ever listed them: the kinds it is known to have, not its own answer, so
    // the page doesn't read them as "none set up".
    let fresh = at("http://127.0.0.1:9", Store::open(&db).await.unwrap());
    let s = fresh.status().await.unwrap();
    assert_eq!(kinds(&s), ["hourly", "daily", "sick", "women"]);
    assert!(!s.leave_types_listed);
    drop(fresh);

    // Signed in at the office: the system's own list.
    let app = at(&spawn_mock().await, Store::open(&db).await.unwrap());
    let s = app.login("1000", "any").await.unwrap();
    assert_eq!(kinds(&s), all);
    assert!(s.leave_types_listed);
    drop(app);

    // Started again where the system doesn't answer: the list the last sync saw.
    let away = at("http://127.0.0.1:9", Store::open(&db).await.unwrap());
    assert!(away.sync().await.is_err(), "nothing answers");
    let s = away.status().await.unwrap();
    assert_eq!(kinds(&s), all);
    assert!(s.leave_types_listed);
}

#[tokio::test]
async fn the_profile_has_what_the_system_names() {
    let dir = tempfile::tempdir().unwrap();
    let app = core(&dir, &spawn_mock().await, SystemKind::Es).await;
    app.login("1000", "any").await.unwrap();
    let p = app.profile().await.unwrap();
    assert!(p.loaded);
    assert_eq!(p.email.as_deref(), Some("user@example.com"));
    assert_eq!(p.job_title.as_deref(), None);
    assert_eq!(p.phone.as_deref(), Some("09120000000"));
    assert_eq!(p.org_chart.as_deref(), Some("فناوری اطلاعات"));
    assert!(
        p.occasions_today.is_empty(),
        "the capture's description is [\"\"]"
    );
    // The overtime archive is read (empty for this account): Requests lists no permit.
    let range = app.range(None, None).await.unwrap();
    assert!(app.leaves(range).await.unwrap().overtime.is_empty());
}

#[tokio::test]
async fn leaves_are_filed_and_withdrawals_work_but_overtime_is_not() {
    let dir = tempfile::tempdir().unwrap();
    let url = spawn_mock().await;
    let app = core(&dir, &url, SystemKind::Es).await;
    let status = app.login("1000", "any").await.unwrap();
    // The menus offer what the system's own leave form lists, in its order; no overtime permit.
    let kinds: Vec<&str> = status.leave_types.iter().map(|t| t.kind.as_str()).collect();
    assert_eq!(
        kinds,
        ["hourly", "unpaid_sick", "unpaid", "sick", "daily", "women"]
    );
    assert!(!status.can_overtime);
    app.submit_dto(&entry(j(1405, 8, 21), Minutes::hm(8, 0)))
        .await
        .unwrap();

    // A daily leave goes, and the sync after it brings it back pending: the day owes nothing.
    let day = j(1405, 8, 20);
    let leave = RequestDto::DailyLeave {
        date: day,
        until: None,
        note: String::new(),
    };
    app.submit_dto(&leave).await.unwrap();
    let d = app.day(day).await.unwrap();
    assert_eq!(d.leaves.len(), 1, "{:?}", d.leaves);
    assert_eq!(d.leaves[0].kind, dto::LeaveKind::Daily);
    assert_eq!(d.leaves[0].status, Approval::Pending);

    let overtime = RequestDto::OvertimePermit {
        date: day,
        start: Minutes::hm(17, 0),
        end: Minutes::hm(19, 0),
        note: String::new(),
    };
    let err = app.submit_dto(&overtime).await.unwrap_err();
    assert_eq!(err.code(), ErrorCode::Unsupported);

    // A pending punch can be withdrawn on the new system (1405/09/09).
    let withdraw = RequestDto::WithdrawPunch {
        date: j(1405, 8, 21),
        at: Minutes::hm(8, 0),
        kind: PunchKind::In,
    };
    app.submit_dto(&withdraw).await.unwrap();
    assert_eq!(archive_rows(&url).await.len(), 0, "the punch is gone");
}

/// The reason each filed request carried, oldest first.
async fn reasons(url: &str) -> Vec<String> {
    reqwest::get(format!("{url}/__admin/reasons"))
        .await
        .unwrap()
        .json()
        .await
        .unwrap()
}

#[tokio::test]
async fn the_reason_on_a_request_is_the_one_in_settings_and_never_empty() {
    let dir = tempfile::tempdir().unwrap();
    let url = spawn_mock().await;
    let app = core(&dir, &url, SystemKind::Es).await;
    let status = app.login("1000", "any").await.unwrap();
    assert_eq!(status.request_reason, "ثبت دستی تردد");

    // The new system refuses a request without a reason (the real one did, 1405/08/27): the
    // default goes with the first request without anyone setting anything.
    let day = j(1405, 8, 21);
    app.submit_dto(&entry(day, Minutes::hm(8, 0)))
        .await
        .unwrap();

    // The user's own, trimmed and on one line.
    let status = app
        .set_request_reason("  دورکاری   از خانه ")
        .await
        .unwrap();
    assert_eq!(status.request_reason, "دورکاری از خانه");
    app.submit_dto(&entry(day, Minutes::hm(9, 0)))
        .await
        .unwrap();

    // Cleared: the default comes back, so a request is never sent without a reason.
    let status = app.set_request_reason("   ").await.unwrap();
    assert_eq!(status.request_reason, "ثبت دستی تردد");
    app.submit_dto(&entry(day, Minutes::hm(10, 0)))
        .await
        .unwrap();
    assert_eq!(
        reasons(&url).await,
        ["ثبت دستی تردد", "دورکاری از خانه", "ثبت دستی تردد"]
    );

    // Too long is refused and changes nothing.
    assert!(app.set_request_reason(&"ا".repeat(101)).await.is_err());
    assert_eq!(app.status().await.unwrap().request_reason, "ثبت دستی تردد");

    // It is kept in the config file, for the next start.
    app.set_request_reason("ثبت دستی").await.unwrap();
    let saved = std::fs::read_to_string(dir.path().join("config.toml")).unwrap();
    assert!(saved.contains("request_reason = \"ثبت دستی\""), "{saved}");
}
