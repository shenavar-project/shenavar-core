//! The adapter over HTTP against `mock-elmosanat --mode es-replay` (the captured answers),
//! including a token that dies and a session that ends. Nothing here touches a real server.

use std::time::Duration;

use domain::{ApprovalStatus, Date, DateRange, Minutes, PunchKind};
use mock_elmosanat::es_replay::{es_replay_router, load};
use provider::{AttendanceProvider, AttendanceSystem, Credentials, ProviderError, Request};
use provider_es::EsProvider;

struct Server {
    provider: EsProvider,
    url: String,
}

async fn spawn(ttl: Duration) -> Server {
    let dir = format!(
        "{}/../../fixtures/elmosanat-es-json",
        env!("CARGO_MANIFEST_DIR")
    );
    let router = es_replay_router(load(std::path::Path::new(&dir)).unwrap(), ttl);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let url = format!("http://{addr}");
    Server {
        provider: EsProvider::new(url.parse().unwrap()).with_retries(1, Duration::from_millis(5)),
        url,
    }
}

fn creds() -> Credentials {
    Credentials::new("1000", "any")
}

fn j(y: i32, m: u8, d: u8) -> Date {
    Date::from_jalali(y, m, d).unwrap()
}

fn range(a: (i32, u8, u8), b: (i32, u8, u8)) -> DateRange {
    DateRange {
        start: j(a.0, a.1, a.2),
        end: j(b.0, b.1, b.2),
    }
}

async fn admin(server: &Server, what: &str) {
    reqwest::Client::new()
        .post(format!("{}/__admin/{what}", server.url))
        .send()
        .await
        .unwrap();
}

#[tokio::test]
async fn logs_in_and_reads_what_the_rules_need() {
    let s = spawn(Duration::from_secs(1800)).await;
    let session = s.provider.login(&creds()).await.unwrap();
    assert_eq!(session.full_name, "نام نمونه");

    // 1405/07/22, the day the system calculated: 09:02 in, 17:40 out.
    let day = range((1405, 7, 22), (1405, 7, 22));
    let punches = s.provider.punches(&session, day).await.unwrap();
    assert_eq!(punches.len(), 2);
    assert_eq!(punches[0].kind, PunchKind::In);
    assert_eq!(punches[0].at, Minutes::hm(9, 2));
    assert_eq!(punches[1].at, Minutes::hm(17, 40));
    assert!(punches.iter().all(|p| p.status == ApprovalStatus::Approved));

    // The sync's range spans two periods; the days outside the range stay out.
    let wide = range((1405, 7, 1), (1405, 8, 30));
    let all = s.provider.punches(&session, wide).await.unwrap();
    assert!(all.iter().all(|p| wide.contains(p.date)));
    assert!(all.iter().any(|p| p.date == j(1405, 8, 11)));

    let results = s.provider.day_work(&session, wide).await.unwrap();
    assert!(results.iter().any(|d| d.date == j(1405, 7, 22)));
    assert!(
        !results.iter().any(|d| d.date == j(1405, 8, 11)),
        "not calculated"
    );

    assert_eq!(s.provider.work_calendar(&session).await.unwrap().len(), 365);
    let balance = s.provider.leave_balance(&session).await.unwrap();
    assert_eq!(balance.to_end_of_year, Minutes::hm(86, 40));
    let home = s.provider.home(&session).await.unwrap();
    assert_eq!(home.profile.personnel_no.as_deref(), Some("1000"));
    assert_eq!(home.profile.email.as_deref(), Some("user@example.com"));
    assert_eq!(home.profile.job_title, None, "empty in the capture");
    assert!(
        home.occasions.is_empty(),
        "the capture's description is [\"\"]"
    );
    assert!(s.provider.leaves(&session, wide).await.unwrap().is_empty());
    // The overtime archive's route, method, query and body are the site's: answered, and empty.
    let permits = s.provider.overtime_requests(&session, wide).await.unwrap();
    assert!(permits.is_empty());
}

#[tokio::test]
async fn a_wrong_password_is_a_refusal_never_a_retry() {
    let s = spawn(Duration::from_secs(1800)).await;
    let err = s
        .provider
        .login(&Credentials::new("1000", "wrong"))
        .await
        .unwrap_err();
    assert_eq!(err, ProviderError::InvalidCredentials);
}

#[tokio::test]
async fn another_open_session_asks_before_ending_it() {
    let s = spawn(Duration::from_secs(1800)).await;
    let err = s
        .provider
        .login(&Credentials::new("1000", "taken"))
        .await
        .unwrap_err();
    assert!(matches!(err, ProviderError::SessionTaken(_)), "{err:?}");
    let forced = Credentials {
        force: true,
        ..Credentials::new("1000", "taken")
    };
    s.provider.login(&forced).await.unwrap();
}

#[tokio::test]
async fn a_dead_access_token_is_refreshed_once_and_the_read_goes_on() {
    let s = spawn(Duration::from_secs(1800)).await;
    let session = s.provider.login(&creds()).await.unwrap();
    admin(&s, "expire-access").await;
    let day = range((1405, 7, 22), (1405, 7, 22));
    assert_eq!(s.provider.punches(&session, day).await.unwrap().len(), 2);
    // The refreshed token is now the one in use, so the next read doesn't refresh again.
    assert!(s.provider.leave_balance(&session).await.is_ok());
}

#[tokio::test]
async fn an_ended_session_is_session_expired_so_the_syncer_logs_in_again() {
    let s = spawn(Duration::from_secs(1800)).await;
    let session = s.provider.login(&creds()).await.unwrap();
    admin(&s, "expire-sessions").await;
    let err = s.provider.leave_balance(&session).await.unwrap_err();
    assert_eq!(err, ProviderError::SessionExpired);
    // A new login works again.
    let again = s.provider.login(&creds()).await.unwrap();
    assert!(s.provider.leave_balance(&again).await.is_ok());
}

#[tokio::test]
async fn the_connection_test_needs_no_account() {
    let s = spawn(Duration::from_secs(1800)).await;
    assert_eq!(
        s.provider.probe(Some("1000")).await.unwrap().user_known,
        None
    );
}

/// The rows the mock's archive holds (what was filed).
async fn archive(server: &Server) -> Vec<serde_json::Value> {
    reqwest::get(format!("{}/__admin/archive", server.url))
        .await
        .unwrap()
        .json()
        .await
        .unwrap()
}

/// What the next good `AddIo` does, once: `swallow` or `lose`.
async fn add_io_mode(server: &Server, mode: &str) {
    admin(server, &format!("add-io/{mode}")).await;
}

fn entry(date: Date, at: Minutes) -> Request {
    Request::ManualPunch {
        date,
        at,
        kind: PunchKind::In,
        note: String::new(),
        reason: "ثبت دستی تردد".into(),
    }
}

#[tokio::test]
async fn a_manual_punch_is_filed_found_again_and_never_filed_twice() {
    let s = spawn(Duration::from_secs(1800)).await;
    let session = s.provider.login(&creds()).await.unwrap();
    let caps = s.provider.capabilities();
    assert!(caps.submit);
    assert!(caps.withdraw);
    assert!(caps.modify);

    // 1405/08/21, a Thursday the captured data has no punches for.
    let day = j(1405, 8, 21);
    let id = s
        .provider
        .submit(&session, entry(day, Minutes::hm(8, 0)))
        .await
        .unwrap();
    assert_eq!(archive(&s).await.len(), 1);

    // It is a request, not a punch: it comes back from the archive, pending and by hand.
    let punches = s
        .provider
        .punches(&session, range((1405, 8, 21), (1405, 8, 21)))
        .await
        .unwrap();
    assert_eq!(punches.len(), 1, "{punches:?}");
    assert_eq!(punches[0].at, Minutes::hm(8, 0));
    assert_eq!(punches[0].kind, PunchKind::In);
    assert_eq!(punches[0].status, ApprovalStatus::Pending);
    assert_eq!(punches[0].source, domain::PunchSource::Manual);

    // The same again is that request, and nothing is sent.
    let again = s
        .provider
        .submit(&session, entry(day, Minutes::hm(8, 0)))
        .await
        .unwrap();
    assert_eq!(again, id);
    assert_eq!(archive(&s).await.len(), 1, "never filed twice");

    // Another time is another request.
    let other = s
        .provider
        .submit(&session, entry(day, Minutes::hm(9, 30)))
        .await
        .unwrap();
    assert_ne!(other, id);
    assert_eq!(archive(&s).await.len(), 2);
}

#[tokio::test]
async fn a_lost_answer_is_settled_by_the_archive_not_guessed() {
    let s = spawn(Duration::from_secs(1800)).await;
    let session = s.provider.login(&creds()).await.unwrap();
    let day = j(1405, 8, 21);

    // Stored, but the answer was an error: it is in the archive, so it is filed.
    add_io_mode(&s, "lose").await;
    s.provider
        .submit(&session, entry(day, Minutes::hm(8, 0)))
        .await
        .unwrap();
    assert_eq!(archive(&s).await.len(), 1);

    // Answered OK, but it never reached the archive: unconfirmed, never "done" and never resent.
    add_io_mode(&s, "swallow").await;
    let err = s
        .provider
        .submit(&session, entry(day, Minutes::hm(9, 0)))
        .await
        .unwrap_err();
    assert!(matches!(err, ProviderError::Unconfirmed(_)), "{err:?}");
    assert_eq!(archive(&s).await.len(), 1, "sent once, not retried");
}

#[tokio::test]
async fn overtime_permits_are_not_filed_and_nothing_is_sent() {
    let s = spawn(Duration::from_secs(1800)).await;
    let session = s.provider.login(&creds()).await.unwrap();
    assert!(
        !s.provider.capabilities().overtime,
        "the account has no overtime type, and filing one isn't built"
    );
    let req = Request::OvertimePermit {
        date: j(1405, 8, 21),
        start: Minutes::hm(17, 0),
        end: Minutes::hm(19, 0),
        note: String::new(),
    };
    let err = s.provider.submit(&session, req).await.unwrap_err();
    assert!(matches!(err, ProviderError::Unsupported(_)), "{err:?}");
    assert!(archive(&s).await.is_empty());
    assert!(leave_archive(&s).await.is_empty());
}

async fn leave_archive(server: &Server) -> Vec<serde_json::Value> {
    reqwest::get(format!("{}/__admin/leave-archive", server.url))
        .await
        .unwrap()
        .json()
        .await
        .unwrap()
}

fn daily(date: Date) -> Request {
    Request::DailyLeave {
        date,
        until: None,
        note: String::new(),
    }
}

#[tokio::test]
async fn the_leave_types_are_the_systems_own() {
    use provider::LeaveSort as S;
    let s = spawn(Duration::from_secs(1800)).await;
    let session = s.provider.login(&creds()).await.unwrap();
    let types = s.provider.leave_types(&session).await.unwrap();
    let sorts: Vec<S> = types.iter().map(|t| t.sort).collect();
    // In the system's own order (the capture of 1405/08/23).
    assert_eq!(
        sorts,
        [
            S::Hourly,
            S::UnpaidSick,
            S::Unpaid,
            S::Sick,
            S::Daily,
            S::Women
        ]
    );
    assert_eq!(types[4].name, "مرخصی استحقاقی روزانه");
}

#[tokio::test]
async fn a_leave_is_filed_found_again_and_never_filed_twice() {
    let s = spawn(Duration::from_secs(1800)).await;
    let session = s.provider.login(&creds()).await.unwrap();

    let day = j(1405, 8, 25);
    let id = s.provider.submit(&session, daily(day)).await.unwrap();
    let rows = leave_archive(&s).await;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["VacationId"], 10003, "the daily entitled type");

    // A request, not yet in «کارکرد»: it comes back from the archive, pending.
    let one = range((1405, 8, 25), (1405, 8, 25));
    let leaves = s.provider.leaves(&session, one).await.unwrap();
    assert_eq!(leaves.len(), 1, "{leaves:?}");
    assert_eq!(leaves[0].kind, domain::LeaveKind::Daily);
    assert_eq!(leaves[0].status, ApprovalStatus::Pending);

    // The same again is that request, and nothing is sent.
    let again = s.provider.submit(&session, daily(day)).await.unwrap();
    assert_eq!(again, id);
    assert_eq!(leave_archive(&s).await.len(), 1, "never filed twice");

    // Hourly: its times go with it and come back.
    let hourly = Request::HourlyLeave {
        date: j(1405, 8, 26),
        start: Minutes::hm(8, 0),
        end: Minutes::hm(10, 30),
        note: "دندان‌پزشکی".into(),
    };
    s.provider.submit(&session, hourly).await.unwrap();
    let rows = leave_archive(&s).await;
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[1]["VacationId"], 10002);
    let leaves = s
        .provider
        .leaves(&session, range((1405, 8, 26), (1405, 8, 26)))
        .await
        .unwrap();
    assert_eq!(
        leaves.iter().map(|l| l.kind).collect::<Vec<_>>(),
        [domain::LeaveKind::Hourly {
            start: Minutes::hm(8, 0),
            end: Minutes::hm(10, 30)
        }]
    );

    // Unpaid, two days: one leave per day, unpaid.
    let unpaid = Request::UnpaidLeave {
        date: j(1405, 8, 27),
        until: Some(j(1405, 8, 28)),
        note: String::new(),
        sick: false,
    };
    s.provider.submit(&session, unpaid).await.unwrap();
    assert_eq!(leave_archive(&s).await[2]["VacationId"], 10007);
    let leaves = s
        .provider
        .leaves(&session, range((1405, 8, 27), (1405, 8, 28)))
        .await
        .unwrap();
    assert_eq!(leaves.len(), 2, "{leaves:?}");
    assert!(leaves.iter().all(|l| l.kind == domain::LeaveKind::Unpaid));

    // Unpaid sick is its own type.
    let sick = Request::UnpaidLeave {
        date: j(1405, 9, 1),
        until: None,
        note: String::new(),
        sick: true,
    };
    s.provider.submit(&session, sick).await.unwrap();
    assert_eq!(leave_archive(&s).await[3]["VacationId"], 10006);
}

#[tokio::test]
async fn a_lost_leave_answer_is_settled_by_the_archive_not_guessed() {
    let s = spawn(Duration::from_secs(1800)).await;
    let session = s.provider.login(&creds()).await.unwrap();

    add_io_mode(&s, "lose").await;
    s.provider
        .submit(&session, daily(j(1405, 8, 25)))
        .await
        .unwrap();
    assert_eq!(leave_archive(&s).await.len(), 1);

    add_io_mode(&s, "swallow").await;
    let err = s
        .provider
        .submit(&session, daily(j(1405, 8, 26)))
        .await
        .unwrap_err();
    assert!(matches!(err, ProviderError::Unconfirmed(_)), "{err:?}");
    assert_eq!(leave_archive(&s).await.len(), 1, "sent once, not retried");
}

/// POST `AddVacation` as the signed-in user, returning the status.
async fn post_add_leave(server: &Server, body: serde_json::Value) -> (u16, String) {
    let login: serde_json::Value = reqwest::Client::new()
        .post(format!("{}/api/Auth/Login", server.url))
        .json(&serde_json::json!({ "username": "1000", "password": "any", "LoginType": 0, "IsForceToLogOut": false }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let token = login["Data"]["AuthInfo"]["AccessToken"].as_str().unwrap();
    let r = reqwest::Client::new()
        .post(format!(
            "{}/api/EmployeePanelVacation/AddVacation",
            server.url
        ))
        .header("Authorization", format!("ETSBearer {token}"))
        .json(&body)
        .send()
        .await
        .unwrap();
    (r.status().as_u16(), r.text().await.unwrap())
}

#[tokio::test]
async fn the_mock_takes_only_the_plus_forms_leave_body() {
    let s = spawn(Duration::from_secs(1800)).await;
    // The «درخواست ها» edit dialog's body: not what Shenavar sends, so the mock refuses it.
    let dialog = serde_json::json!({
        "EmployeeId": 100001, "Group": false, "EmployeeIds": null, "RegionId": 0,
        "RemoveAttechedPicture": true, "VacationRegistrationId": 0, "AttachedPictureContentType": "jpg",
        "VacationId": 10003, "VacationKind": 1, "VacationTypeId": 10002, "BeginDate": "1405/08/25",
        "EndDate": "1405/08/25", "BeginTime": "00:00", "EndTime": "00:00", "RequestDate": "1405/08/25",
        "RequestReason": "مرخصی", "Description": "",
    });
    assert_eq!(post_add_leave(&s, dialog).await.0, 417);

    let t = provider_es::map::builtin_leave_types()
        .into_iter()
        .find(|t| t.sort == provider::LeaveSort::Daily)
        .unwrap();
    let days = range((1405, 8, 25), (1405, 8, 25));
    let good = provider_es::map::add_vacation_body(100001, &t, days, None, "مرخصی", "");
    let mut no_reason = good.clone();
    no_reason["RequestReason"] = serde_json::json!("");
    let (status, text) = post_add_leave(&s, no_reason).await;
    assert_eq!(status, 417);
    assert!(text.contains("علت درخواست نمی تواند خالی باشد"), "{text}");
    assert!(
        leave_archive(&s).await.is_empty(),
        "nothing filed by a refusal"
    );

    assert_eq!(post_add_leave(&s, good).await.0, 200);
    assert_eq!(leave_archive(&s).await.len(), 1);
}

/// POST `AddIo` as the signed-in user, returning the status.
async fn post_add_io(server: &Server, token: &str, body: serde_json::Value) -> (u16, String) {
    let r = reqwest::Client::new()
        .post(format!("{}/api/RegisterIo/AddIo", server.url))
        .header("Authorization", format!("ETSBearer {token}"))
        .json(&body)
        .send()
        .await
        .unwrap();
    (r.status().as_u16(), r.text().await.unwrap())
}

#[tokio::test]
async fn the_mock_takes_only_the_plus_forms_body_like_the_real_server() {
    let s = spawn(Duration::from_secs(1800)).await;
    let login: serde_json::Value = reqwest::Client::new()
        .post(format!("{}/api/Auth/Login", s.url))
        .json(&serde_json::json!({ "username": "1000", "password": "any", "LoginType": 0, "IsForceToLogOut": false }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let token = login["Data"]["AuthInfo"]["AccessToken"].as_str().unwrap();

    // The «درخواست ها» dialog's body answered 417 on the real server (1405/08/27).
    let dialog = serde_json::json!({
        "OrgDateTimeInText": "1405/08/24 08:00", "FinalDateTimeInText": "1405/08/24 08:00",
        "OrgRecordIOType": 1, "FinalRecordIOType": 1, "RegionId": 0, "BusinessPartnerId": 100001,
        "EmployeeIds": null, "RequestDate": null,
    });
    assert_eq!(post_add_io(&s, token, dialog).await.0, 417);

    let good = provider_es::map::add_io_body(
        100001,
        j(1405, 8, 21),
        Minutes::hm(8, 0),
        PunchKind::In,
        "ثبت دستی تردد",
        "",
    );
    // Coordinates are the GPS check-in's: never accepted. Nor is a null where the form sends "".
    let mut gps = good.clone();
    gps["Latitude"] = serde_json::json!(35.7);
    assert_eq!(post_add_io(&s, token, gps).await.0, 417);
    let mut null_reason = good.clone();
    null_reason["RequestReason"] = serde_json::Value::Null;
    assert_eq!(post_add_io(&s, token, null_reason).await.0, 417);
    assert!(
        archive(&s).await.is_empty(),
        "nothing was filed by a refusal"
    );

    assert_eq!(post_add_io(&s, token, good).await.0, 200);
    assert_eq!(archive(&s).await.len(), 1);
}

#[tokio::test]
async fn a_request_without_a_reason_is_refused_before_anything_is_sent() {
    let s = spawn(Duration::from_secs(1800)).await;
    let session = s.provider.login(&creds()).await.unwrap();
    for reason in ["", "   "] {
        let req = Request::ManualPunch {
            date: j(1405, 8, 21),
            at: Minutes::hm(8, 0),
            kind: PunchKind::In,
            note: String::new(),
            reason: reason.into(),
        };
        let err = s.provider.submit(&session, req).await.unwrap_err();
        assert!(matches!(err, ProviderError::Refused(_)), "{err:?}");
    }
    assert!(archive(&s).await.is_empty());
}

#[tokio::test]
async fn the_servers_refusal_of_an_empty_reason_comes_back_in_its_words() {
    // What the real server answered on 1405/08/27, to an exit at 17:00 filed without a reason.
    let s = spawn(Duration::from_secs(1800)).await;
    let login: serde_json::Value = reqwest::Client::new()
        .post(format!("{}/api/Auth/Login", s.url))
        .json(&serde_json::json!({ "username": "1000", "password": "any", "LoginType": 0, "IsForceToLogOut": false }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let token = login["Data"]["AuthInfo"]["AccessToken"].as_str().unwrap();
    let body = provider_es::map::add_io_body(
        100001,
        j(1405, 8, 24),
        Minutes::hm(17, 0),
        PunchKind::Out,
        "",
        "",
    );
    let (status, text) = post_add_io(&s, token, body).await;
    assert_eq!(status, 417);
    assert!(
        text.contains("خروج در تاریخ24/08/1405 05:00:00 ب.ظ، علت درخواست نمی تواند خالی باشد."),
        "{text}"
    );
    assert!(archive(&s).await.is_empty(), "nothing was filed");
}

async fn mission_archive(server: &Server) -> Vec<serde_json::Value> {
    reqwest::get(format!("{}/__admin/mission-archive", server.url))
        .await
        .unwrap()
        .json()
        .await
        .unwrap()
}

fn mission(date: Date, from: (i32, i32), to: (i32, i32)) -> Request {
    Request::Mission {
        date,
        start: Minutes::hm(from.0, from.1),
        end: Minutes::hm(to.0, to.1),
        note: String::new(),
    }
}

#[tokio::test]
async fn a_telework_mission_is_filed_found_again_and_never_filed_twice() {
    let s = spawn(Duration::from_secs(1800)).await;
    let session = s.provider.login(&creds()).await.unwrap();
    assert!(s.provider.capabilities().mission);
    // The capture's own row, the user's «دورکاری» of 1405/08/26.
    assert_eq!(mission_archive(&s).await.len(), 1);

    // 1405/08/20, a Tuesday (a remote day).
    let day = j(1405, 8, 20);
    let id = s
        .provider
        .submit(&session, mission(day, (8, 0), (17, 0)))
        .await
        .unwrap();
    let rows = mission_archive(&s).await;
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[1]["Name"], "دورکاری");
    assert_eq!(rows[1]["LocalizedBeginDateInText"], "08:00 - 1405/08/20");

    // It comes back as presence: an entry and an exit from the mission, pending.
    let punches = s
        .provider
        .punches(&session, range((1405, 8, 20), (1405, 8, 20)))
        .await
        .unwrap();
    let mine: Vec<_> = punches
        .iter()
        .filter(|p| p.source == domain::PunchSource::Mission)
        .collect();
    assert_eq!(mine.len(), 2, "{punches:?}");
    assert_eq!(
        (mine[0].at, mine[1].at),
        (Minutes::hm(8, 0), Minutes::hm(17, 0))
    );
    assert!(mine.iter().all(|p| p.status == ApprovalStatus::Pending));

    // The same again is that mission, and nothing is sent.
    let again = s
        .provider
        .submit(&session, mission(day, (8, 0), (17, 0)))
        .await
        .unwrap();
    assert_eq!(again, id);
    assert_eq!(mission_archive(&s).await.len(), 2, "never filed twice");

    // Overlapping hours of that day are refused before anything is sent.
    let e = s
        .provider
        .submit(&session, mission(day, (9, 0), (12, 0)))
        .await
        .unwrap_err();
    assert!(matches!(e, ProviderError::Refused(_)), "{e:?}");
    assert_eq!(mission_archive(&s).await.len(), 2);
}

#[tokio::test]
async fn a_lost_mission_answer_is_settled_by_the_archive_not_guessed() {
    let s = spawn(Duration::from_secs(1800)).await;
    let session = s.provider.login(&creds()).await.unwrap();
    // The answer is lost but the mission went in: found, not refiled.
    add_io_mode(&s, "lose").await;
    let day = j(1405, 8, 13);
    s.provider
        .submit(&session, mission(day, (8, 0), (16, 30)))
        .await
        .unwrap();
    assert_eq!(mission_archive(&s).await.len(), 2);
    // The answer says yes but nothing went in: unconfirmed, never "refused".
    add_io_mode(&s, "swallow").await;
    let e = s
        .provider
        .submit(&session, mission(j(1405, 8, 6), (8, 0), (17, 0)))
        .await
        .unwrap_err();
    assert!(matches!(e, ProviderError::Unconfirmed(_)), "{e:?}");
}
