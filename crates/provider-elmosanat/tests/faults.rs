//! The HTTP adapter against an in-process `mock-elmosanat`, including every fault it can inject.

use std::time::Duration;

use domain::{ApprovalStatus, Date, DateRange, LeaveKind, Minutes, PunchKind};
use mock_elmosanat::{FaultMode, Faults, SimConfig, sim_router};
use provider::{AttendanceProvider, Credentials, ProviderError, Request};
use provider_elmosanat::wire::ReportFormat;
use provider_elmosanat::{ElmoProvider, Probe};

async fn spawn(cfg: SimConfig) -> ElmoProvider {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, sim_router(cfg)).await.unwrap() });
    ElmoProvider::new(format!("http://{addr}").parse().unwrap()).with_retries(2, RETRY)
}

/// Short, so the retries don't slow the tests.
const RETRY: Duration = Duration::from_millis(5);

fn creds() -> Credentials {
    Credentials::new("punctual", "demo")
}

fn mehr() -> DateRange {
    DateRange::jalali_month(1405, 7).unwrap()
}

#[tokio::test]
async fn reads_punches_and_leaves() {
    let p = spawn(SimConfig::default()).await;
    let s = p.login(&creds()).await.unwrap();
    assert_eq!(s.full_name, "کاربر وقت‌شناس");
    let punches = p.punches(&s, mehr()).await.unwrap();
    let today = Date::from_jalali(1405, 7, 19).unwrap();
    let todays: Vec<_> = punches.iter().filter(|x| x.date == today).collect();
    assert_eq!(todays.len(), 1);
    assert_eq!(todays[0].at, Minutes::hm(8, 20));
    assert!(p.leaves(&s, mehr()).await.unwrap().is_empty());
}

#[tokio::test]
async fn wrong_password() {
    let p = spawn(SimConfig::default()).await;
    let err = p
        .login(&Credentials::new("punctual", "nope"))
        .await
        .unwrap_err();
    assert_eq!(err, ProviderError::InvalidCredentials);
}

#[tokio::test]
async fn connection_test_needs_no_password_and_keeps_the_session() {
    let p = spawn(SimConfig::default()).await;
    let s = p.login(&creds()).await.unwrap();
    let known = Probe {
        user_known: Some(true),
    };
    assert_eq!(p.probe(Some("punctual")).await.unwrap(), known);
    assert_eq!(
        p.probe(Some("nobody")).await.unwrap().user_known,
        Some(false)
    );
    assert_eq!(p.probe(Some("  ")).await.unwrap().user_known, None);
    // A fresh jar: the logged-in session still works.
    p.punches(&s, mehr()).await.unwrap();
}

/// A port nothing listens on, so connecting is refused. Not a freed ephemeral one: another
/// test's mock could take it before the request is sent (it did, 1405/08/16).
fn nobody_listening() -> ElmoProvider {
    ElmoProvider::new("http://127.0.0.1:1".parse().unwrap()).with_retries(2, RETRY)
}

#[tokio::test]
async fn connection_test_without_a_server() {
    let p = nobody_listening();
    match p.probe(None).await {
        // The cause is in the message, not just the URL.
        Err(ProviderError::Network(m)) => assert!(m.contains("onnect"), "{m}"),
        other => panic!("{other:?}"),
    }
}

async fn admin(p: &ElmoProvider, path: &str, body: serde_json::Value) {
    reqwest::Client::new()
        .post(p.base_url().join(path).unwrap())
        .json(&body)
        .send()
        .await
        .unwrap();
}

#[tokio::test]
async fn expired_session() {
    let p = spawn(SimConfig::default()).await;
    let s = p.login(&creds()).await.unwrap();
    admin(&p, "/__admin/expire-sessions", serde_json::json!({})).await;
    assert_eq!(
        p.punches(&s, mehr()).await.unwrap_err(),
        ProviderError::SessionExpired
    );
}

/// The system's own report of a pay period comes back as a file, in either format.
#[tokio::test]
async fn the_period_report_comes_back_as_a_file() {
    let p = spawn(SimConfig::default()).await;
    let s = p.login(&creds()).await.unwrap();
    let pdf = p
        .period_report(&s, 1405, 7, ReportFormat::Pdf)
        .await
        .unwrap();
    assert_eq!(pdf.format, ReportFormat::Pdf);
    assert!(pdf.bytes.starts_with(b"%PDF-"));
    // The mock writes which report it is: the page and the export named the same one.
    assert!(
        String::from_utf8_lossy(&pdf.bytes).contains("year 1405, period 7"),
        "{:?}",
        String::from_utf8_lossy(&pdf.bytes)
    );
    let word = p
        .period_report(&s, 1405, 3, ReportFormat::Word)
        .await
        .unwrap();
    assert!(word.bytes.starts_with(b"PK"));
}

/// The real server answers 500 to a period it has no report for; that is a server error here.
#[tokio::test]
async fn a_period_without_a_report_is_a_server_error() {
    let p = spawn(SimConfig::default()).await;
    let s = p.login(&creds()).await.unwrap();
    for (year, period) in [(1405, 13), (1405, 0), (1500, 1)] {
        assert_eq!(
            p.period_report(&s, year, period, ReportFormat::Pdf)
                .await
                .unwrap_err(),
            ProviderError::Server(500),
            "{year}/{period}"
        );
    }
}

#[tokio::test]
async fn the_period_report_needs_a_session() {
    let p = spawn(SimConfig::default()).await;
    let s = p.login(&creds()).await.unwrap();
    admin(&p, "/__admin/expire-sessions", serde_json::json!({})).await;
    assert_eq!(
        p.period_report(&s, 1405, 7, ReportFormat::Pdf)
            .await
            .unwrap_err(),
        ProviderError::SessionExpired
    );
}

/// A gateway that can't reach the server for a moment: the report is read again like any page.
#[tokio::test]
async fn the_period_report_is_sent_again_while_the_server_is_out_of_reach() {
    let p = spawn(SimConfig::default()).await;
    let s = p.login(&creds()).await.unwrap();
    admin(
        &p,
        "/__admin/faults",
        serde_json::json!({ "unavailable_next": 2 }),
    )
    .await;
    let r = p
        .period_report(&s, 1405, 7, ReportFormat::Pdf)
        .await
        .unwrap();
    assert!(r.bytes.starts_with(b"%PDF-"));
}

/// The report is reached the way a browser gets there: the summary page, «نمایش کارکرد»,
/// «مشاهده جزئیات» (a redirect to the detail page), the detail page, and then its «چاپ». The mock,
/// like the real system, answers 500 to the report in a session that skipped the detail page.
/// The report's two requests carry what a browser sends; the export names the page as referrer.
#[tokio::test]
async fn the_report_is_reached_through_the_detail_page() {
    use axum::http::HeaderMap;
    use std::sync::{Arc, Mutex};

    let seen: Arc<Mutex<Vec<(String, String, HeaderMap)>>> = Arc::default();
    let log = seen.clone();
    let app = sim_router(SimConfig::default()).layer(axum::middleware::from_fn(
        move |req: axum::extract::Request, next: axum::middleware::Next| {
            let log = log.clone();
            async move {
                let path = req.uri().path().to_owned();
                if path.contains("PeriodWork") {
                    log.lock().unwrap().push((
                        req.method().to_string(),
                        path,
                        req.headers().clone(),
                    ));
                }
                next.run(req).await
            }
        },
    ));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let p = ElmoProvider::new(format!("http://{addr}").parse().unwrap()).with_retries(0, RETRY);
    let s = p.login(&creds()).await.unwrap();
    // Another year than the page starts on, so the year is changed first.
    let file = p
        .period_report(&s, 1404, 7, ReportFormat::Pdf)
        .await
        .unwrap();
    assert!(String::from_utf8_lossy(&file.bytes).contains("year 1404, period 7"));

    let seen = seen.lock().unwrap();
    let route: Vec<(&str, &str)> = seen
        .iter()
        .map(|(m, path, _)| (m.as_str(), path.rsplit('/').next().unwrap()))
        .collect();
    assert_eq!(
        route,
        [
            ("GET", "eosPeriodWork.aspx"),
            ("POST", "eosPeriodWork.aspx"),
            ("POST", "eosPeriodWork.aspx"),
            ("POST", "eosPeriodWork.aspx"),
            ("GET", "eosPeriodWorkDetail.aspx"),
            ("GET", "rpPersonelPeriodWorkDetail.aspx"),
            ("POST", "rpPersonelPeriodWorkDetail.aspx"),
        ]
    );
    for (method, path, h) in seen
        .iter()
        .filter(|(_, path, _)| path.contains("/reports/"))
    {
        let get = |name: &str| h.get(name).and_then(|v| v.to_str().ok()).unwrap_or("");
        assert!(
            get("user-agent").starts_with("Mozilla/5.0"),
            "{method} {path}"
        );
        assert!(get("accept").contains("text/html"), "{method} {path}");
        assert!(!get("accept-language").is_empty(), "{method} {path}");
    }
    let post = &seen.last().unwrap().2;
    let referer = post.get("referer").unwrap().to_str().unwrap();
    assert!(
        referer.ends_with("rpPersonelPeriodWorkDetail.aspx?Y=1404&POM=P&P=7"),
        "{referer}"
    );
    assert_eq!(
        post.get("origin").unwrap().to_str().unwrap(),
        format!("http://{addr}")
    );
}

/// Straight to the report's page, as the first version did: the mock refuses it like the real one.
#[tokio::test]
async fn the_report_page_alone_is_refused() {
    let p = spawn(SimConfig::default()).await;
    let s = p.login(&creds()).await.unwrap();
    let res = reqwest::Client::new()
        .get(
            p.base_url()
                .join(&provider_elmosanat::wire::report::path(1405, 7))
                .unwrap(),
        )
        .header("cookie", s.token.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 500);
}

/// An export has to name a report the page gave out: the client always loads the page first.
#[tokio::test]
async fn an_export_without_the_page_is_refused() {
    use provider_elmosanat::wire::{PERIOD_REPORT, report};
    let p = spawn(SimConfig::default()).await;
    let s = p.login(&creds()).await.unwrap();
    let post = |guid: &str| {
        let form = [
            (report::COMPONENT, report::VIEWER.to_owned()),
            (report::ACTION, report::EXPORT.to_owned()),
            (
                report::PARAMETERS,
                report::parameters(guid, ReportFormat::Pdf),
            ),
        ];
        reqwest::Client::new()
            .post(p.base_url().join(&report::path(1405, 7)).unwrap())
            .header("cookie", s.token.clone())
            .form(&form)
            .send()
    };
    let res = post("0123456789abcdef").await.unwrap();
    assert_eq!(res.status(), 500);
    assert!(PERIOD_REPORT.ends_with(".aspx"));
}

#[tokio::test]
async fn submit_creates_a_pending_leave() {
    let p = spawn(SimConfig::default()).await;
    let s = p.login(&creds()).await.unwrap();
    let date = Date::from_jalali(1405, 7, 20).unwrap();
    let req = Request::HourlyLeave {
        date,
        start: Minutes::hm(15, 0),
        end: Minutes::hm(17, 0),
        note: String::new(),
    };
    let id = p.submit(&s, req).await.unwrap();
    let leaves = p.leaves(&s, mehr()).await.unwrap();
    let mine = leaves.iter().find(|l| l.id == id.0).unwrap();
    assert_eq!(mine.status, ApprovalStatus::Pending);
    assert_eq!(
        mine.kind,
        LeaveKind::Hourly {
            start: Minutes::hm(15, 0),
            end: Minutes::hm(17, 0)
        }
    );
}

/// An identical request already pending is returned, never filed a second time.
#[tokio::test]
async fn the_same_request_is_not_sent_twice() {
    let p = spawn(SimConfig::default()).await;
    let s = p.login(&creds()).await.unwrap();
    let req = Request::HourlyLeave {
        date: Date::from_jalali(1405, 7, 21).unwrap(),
        start: Minutes::hm(8, 0),
        end: Minutes::hm(9, 30),
        note: String::new(),
    };
    let first = p.submit(&s, req.clone()).await.unwrap();
    let again = p.submit(&s, req).await.unwrap();
    assert_eq!(first, again);
    let mine = p
        .leaves(&s, mehr())
        .await
        .unwrap()
        .into_iter()
        .filter(|l| l.date == Date::from_jalali(1405, 7, 21).unwrap())
        .count();
    assert_eq!(mine, 1);
}

/// Sick leave over several days (no quota), and an overtime permit, end to end.
/// The archive grids show 20 rows a page, newest day first. Past 20 open requests the old ones
/// were lost: their day read as empty, and they were filed again (1405/07/21).
#[tokio::test]
async fn archives_are_read_past_the_first_page() {
    let p = spawn(SimConfig::default()).await;
    let s = p.login(&creds()).await.unwrap();
    let punch = |day, kind, at| Request::ManualPunch {
        date: Date::from_jalali(1405, 6, day).unwrap(),
        at,
        kind,
        note: String::new(),
        reason: String::new(),
    };
    let mut rejected = Vec::new();
    for day in 1..=23 {
        let at = Minutes::hm(8, 0);
        p.submit(&s, punch(day, PunchKind::In, at)).await.unwrap();
        let at = Minutes::hm(17, 0);
        rejected.push(p.submit(&s, punch(day, PunchKind::Out, at)).await.unwrap());
    }

    let again = punch(1, PunchKind::In, Minutes::hm(8, 0));
    let sent = p.submit(&s, again.clone()).await.unwrap();
    assert_eq!(p.submit(&s, again).await.unwrap(), sent);

    for id in &rejected {
        let path = format!("/__admin/reject/{}", id.0);
        admin(&p, &path, serde_json::json!({})).await;
    }
    let shahrivar = DateRange::jalali_month(1405, 6).unwrap();
    let punches = p.punches(&s, shahrivar).await.unwrap();
    let count = |status| punches.iter().filter(|x| x.status == status).count();
    // Rejected is searched after the 2 pages of Pending, and must start on its own first page.
    assert_eq!(count(ApprovalStatus::Pending), 23);
    assert_eq!(count(ApprovalStatus::Rejected), 23);

    // A partial list would replace what is cached, so a pager that doesn't move is an error.
    let fault = serde_json::json!({"mode": "stuck_pager"});
    admin(&p, "/__admin/faults", fault).await;
    assert!(matches!(
        p.punches(&s, shahrivar).await.unwrap_err(),
        ProviderError::Malformed(_)
    ));
}

#[tokio::test]
async fn sick_leave_and_overtime_permit() {
    let p = spawn(SimConfig::default()).await;
    let s = p.login(&creds()).await.unwrap();
    let (first, last) = (
        Date::from_jalali(1405, 7, 26).unwrap(),
        Date::from_jalali(1405, 7, 28).unwrap(),
    );
    p.submit(
        &s,
        Request::SickLeave {
            date: first,
            until: Some(last),
            note: "سرماخوردگی".into(),
        },
    )
    .await
    .unwrap();
    let sick: Vec<Date> = p
        .leaves(&s, mehr())
        .await
        .unwrap()
        .into_iter()
        .filter(|l| l.kind == LeaveKind::Sick && l.status == ApprovalStatus::Pending)
        .map(|l| l.date)
        .collect();
    assert_eq!(sick.len(), 3);
    assert_eq!((sick[0], sick[2]), (first, last));

    let date = Date::from_jalali(1405, 7, 22).unwrap();
    let id = p
        .submit(
            &s,
            Request::OvertimePermit {
                date,
                start: Minutes::hm(17, 0),
                end: Minutes::hm(20, 0),
                note: String::new(),
            },
        )
        .await
        .unwrap();
    let permits = p.overtime_requests(&s, mehr()).await.unwrap();
    assert_eq!(permits.len(), 1);
    assert_eq!(permits[0].0, ApprovalStatus::Pending);
    assert_eq!(permits[0].1.id, id.0);
    admin(
        &p,
        &format!("/__admin/approve/{}", id.0),
        serde_json::json!({}),
    )
    .await;
    let permits = p.overtime_requests(&s, mehr()).await.unwrap();
    assert_eq!(permits[0].0, ApprovalStatus::Approved);
}

#[tokio::test]
async fn refused_request() {
    let p = spawn(SimConfig::default()).await;
    let s = p.login(&creds()).await.unwrap();
    let date = Date::from_jalali(1405, 7, 20).unwrap();
    let req = Request::HourlyLeave {
        date,
        start: Minutes::hm(17, 0),
        end: Minutes::hm(15, 0),
        note: String::new(),
    };
    assert!(matches!(
        p.submit(&s, req).await.unwrap_err(),
        ProviderError::Refused(_)
    ));
}

async fn with_fault(mode: FaultMode) -> ProviderError {
    let p = spawn(SimConfig::default()).await;
    let s = p.login(&creds()).await.unwrap();
    // Faults can be switched at runtime through the admin endpoint; set them after login.
    let base = p.base_url().clone();
    reqwest::Client::new()
        .post(base.join("/__admin/faults").unwrap())
        .json(&serde_json::json!({ "mode": match mode {
            FaultMode::ServerError => "server_error",
            FaultMode::Malformed => "malformed",
            FaultMode::Expire => "expire",
            FaultMode::StuckPager => "stuck_pager",
            FaultMode::None => "none",
        }}))
        .send()
        .await
        .unwrap();
    p.punches(&s, mehr()).await.unwrap_err()
}

#[tokio::test]
async fn server_error_fault() {
    assert_eq!(
        with_fault(FaultMode::ServerError).await,
        ProviderError::Server(500)
    );
}

#[tokio::test]
async fn malformed_fault() {
    assert!(matches!(
        with_fault(FaultMode::Malformed).await,
        ProviderError::Malformed(_)
    ));
}

#[tokio::test]
async fn expire_fault() {
    assert_eq!(
        with_fault(FaultMode::Expire).await,
        ProviderError::SessionExpired
    );
}

#[tokio::test]
async fn latency_below_timeout_is_fine() {
    let faults = Faults {
        latency_ms: 50,
        ..Faults::default()
    };
    let p = spawn(SimConfig {
        faults,
        ..SimConfig::default()
    })
    .await;
    let s = p.login(&creds()).await.unwrap();
    assert!(p.punches(&s, mehr()).await.is_ok());
}

#[tokio::test]
async fn latency_above_timeout_is_a_network_error() {
    let faults = Faults {
        latency_ms: 500,
        ..Faults::default()
    };
    let p = spawn(SimConfig {
        faults,
        ..SimConfig::default()
    })
    .await
    .with_timeout(Duration::from_millis(100));
    assert!(matches!(
        p.login(&creds()).await.unwrap_err(),
        ProviderError::Network(_)
    ));
}

#[tokio::test]
async fn server_down_is_a_network_error() {
    let p = nobody_listening();
    assert!(matches!(
        p.login(&creds()).await.unwrap_err(),
        ProviderError::Network(_)
    ));
}

/// A gateway that can't reach the server for a moment: reads are sent again until it can.
#[tokio::test]
async fn reads_are_sent_again_while_the_server_is_out_of_reach() {
    let faults = Faults {
        unavailable_next: 2,
        ..Faults::default()
    };
    let p = spawn(SimConfig {
        faults,
        ..SimConfig::default()
    })
    .await;
    let s = p.login(&creds()).await.unwrap();
    admin(
        &p,
        "/__admin/faults",
        serde_json::json!({ "unavailable_next": 2 }),
    )
    .await;
    assert!(!p.punches(&s, mehr()).await.unwrap().is_empty());
}

#[tokio::test]
async fn retries_give_up_in_the_end() {
    let faults = Faults {
        unavailable_next: 3,
        ..Faults::default()
    };
    let p = spawn(SimConfig {
        faults,
        ..SimConfig::default()
    })
    .await;
    assert_eq!(
        p.login(&creds()).await.unwrap_err(),
        ProviderError::Server(503)
    );
    // Without retries, the first 503 is the answer.
    let p = spawn(SimConfig {
        faults: Faults {
            unavailable_next: 1,
            ..Faults::default()
        },
        ..SimConfig::default()
    })
    .await
    .with_retries(0, RETRY);
    assert_eq!(
        p.login(&creds()).await.unwrap_err(),
        ProviderError::Server(503)
    );
}

#[tokio::test]
async fn sha256_login() {
    // `late` logs in with encryption type 1, `punctual` with type 0.
    let p = spawn(SimConfig::default()).await;
    let s = p.login(&Credentials::new("late", "demo")).await.unwrap();
    assert!(!p.punches(&s, mehr()).await.unwrap().is_empty());
    assert_eq!(
        p.login(&Credentials::new("late", "nope"))
            .await
            .unwrap_err(),
        ProviderError::InvalidCredentials
    );
}

#[tokio::test]
async fn unknown_user_is_invalid_credentials() {
    let p = spawn(SimConfig::default()).await;
    assert_eq!(
        p.login(&Credentials::new("nobody", "demo"))
            .await
            .unwrap_err(),
        ProviderError::InvalidCredentials
    );
}

#[tokio::test]
async fn telework_punches_come_back_manual() {
    let p = spawn(SimConfig::default()).await;
    let s = p
        .login(&Credentials::new("telework", "demo"))
        .await
        .unwrap();
    let punches = p.punches(&s, mehr()).await.unwrap();
    let tuesdays: Vec<_> = punches
        .iter()
        .filter(|x| x.date.weekday() == domain::Weekday::Tuesday)
        .collect();
    assert!(!tuesdays.is_empty());
    assert!(
        tuesdays
            .iter()
            .all(|x| x.source == domain::PunchSource::Manual)
    );
    assert!(
        punches
            .iter()
            .filter(|x| x.date.weekday() != domain::Weekday::Tuesday)
            .all(|x| x.source == domain::PunchSource::Device)
    );
}

#[tokio::test]
async fn manual_punch_is_pending_until_approved() {
    let p = spawn(SimConfig::default()).await;
    let s = p.login(&creds()).await.unwrap();
    let date = Date::from_jalali(1405, 7, 13).unwrap();
    let req = Request::ManualPunch {
        date,
        at: Minutes::hm(18, 5),
        kind: domain::PunchKind::Out,
        note: "دورکاری".into(),
        reason: String::new(),
    };
    let id = p.submit(&s, req).await.unwrap();
    let find = |punches: Vec<domain::Punch>| {
        punches
            .into_iter()
            .find(|x| x.date == date && x.at == Minutes::hm(18, 5))
            .unwrap()
    };
    let mine = find(p.punches(&s, mehr()).await.unwrap());
    assert_eq!(mine.status, ApprovalStatus::Pending);
    assert_eq!(mine.source, domain::PunchSource::Manual);

    admin(
        &p,
        &format!("/__admin/approve/{}", id.0),
        serde_json::json!({}),
    )
    .await;
    let mine = find(p.punches(&s, mehr()).await.unwrap());
    assert_eq!(mine.status, ApprovalStatus::Approved);
    assert_eq!(mine.source, domain::PunchSource::Manual);

    admin(
        &p,
        &format!("/__admin/reject/{}", id.0),
        serde_json::json!({}),
    )
    .await;
    let mine = find(p.punches(&s, mehr()).await.unwrap());
    assert_eq!(mine.status, ApprovalStatus::Rejected);
}

#[tokio::test]
async fn daily_leave_request() {
    let p = spawn(SimConfig::default()).await;
    let s = p.login(&creds()).await.unwrap();
    let date = Date::from_jalali(1405, 7, 26).unwrap();
    let id = p
        .submit(
            &s,
            Request::DailyLeave {
                date,
                until: None,
                note: String::new(),
            },
        )
        .await
        .unwrap();
    let leaves = p.leaves(&s, mehr()).await.unwrap();
    let mine = leaves.iter().find(|l| l.id == id.0).unwrap();
    assert_eq!((mine.date, mine.kind), (date, LeaveKind::Daily));
}

#[tokio::test]
async fn system_results_calendar_and_balance() {
    let p = spawn(SimConfig::default()).await;
    let s = p.login(&creds()).await.unwrap();
    let days = p.day_work(&s, mehr()).await.unwrap();
    // Only days before the fake "now" (19 Mehr) have a result.
    assert_eq!(days.len(), 18);
    assert!(
        days.iter()
            .all(|d| d.date < Date::from_jalali(1405, 7, 19).unwrap())
    );
    let calendar = p.work_calendar(&s).await.unwrap();
    assert_eq!(calendar.len(), 365);
    let balance = p.leave_balance(&s).await.unwrap();
    assert_eq!(balance.to_end_of_year, Minutes::hm(208, 0));
}

#[tokio::test]
async fn replay_serves_the_captured_pages() {
    let dir =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/elmosanat-html");
    let router = mock_elmosanat::replay::replay_router(mock_elmosanat::replay::load(&dir).unwrap());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let p = ElmoProvider::new(format!("http://{addr}").parse().unwrap());

    let s = p.login(&Credentials::new("anyone", "x")).await.unwrap();
    assert_eq!(s.full_name, "کاربر نمونه");
    let range = DateRange {
        start: Date::from_jalali(1405, 7, 1).unwrap(),
        end: Date::from_jalali(1405, 7, 25).unwrap(),
    };
    let punches = p.punches(&s, range).await.unwrap();
    assert_eq!(punches.len(), 30, "32 report rows minus 2 hourly leaves");
    let first = &punches[0];
    assert_eq!(
        (first.at, first.status),
        (Minutes::hm(7, 13), ApprovalStatus::Approved)
    );
    let manual = punches
        .iter()
        .filter(|x| x.source == domain::PunchSource::Manual)
        .count();
    assert_eq!(manual, 20, "the 20 punches in the manual-punch archive");
    let pending = punches
        .iter()
        .filter(|x| x.status == ApprovalStatus::Pending)
        .count();
    assert_eq!(pending, 2, "07/22 is not transferred yet");

    let leaves = p.leaves(&s, range).await.unwrap();
    let hourly: Vec<_> = leaves
        .iter()
        .filter(|l| matches!(l.kind, LeaveKind::Hourly { .. }))
        .collect();
    assert_eq!(hourly.len(), 2);
    assert!(leaves.iter().all(|l| l.status == ApprovalStatus::Approved));
}

/// A pending punch request is withdrawn: found among the open ones, its row clicked and checked,
/// deleted, and gone when the archive is read again. Once approved, it can't be.
#[tokio::test]
async fn a_pending_punch_request_is_withdrawn() {
    use provider_elmosanat::Withdrawal;
    let p = spawn(SimConfig::default()).await;
    let s = p.login(&creds()).await.unwrap();
    let date = Date::from_jalali(1405, 7, 13).unwrap();
    let punch = |at| Request::ManualPunch {
        date,
        at,
        kind: domain::PunchKind::Out,
        note: String::new(),
        reason: String::new(),
    };
    p.submit(&s, punch(Minutes::hm(18, 5))).await.unwrap();
    let other = p.submit(&s, punch(Minutes::hm(19, 0))).await.unwrap();
    let w = |at| Withdrawal::Punch {
        date,
        at,
        kind: domain::PunchKind::Out,
    };
    p.withdraw(&s, &w(Minutes::hm(18, 5))).await.unwrap();
    let left: Vec<Minutes> = p
        .punches(&s, mehr())
        .await
        .unwrap()
        .into_iter()
        .filter(|x| x.date == date && x.source == domain::PunchSource::Manual)
        .map(|x| x.at)
        .collect();
    assert_eq!(left, [Minutes::hm(19, 0)], "only that one went");
    // Gone already: nothing to withdraw.
    assert!(matches!(
        p.withdraw(&s, &w(Minutes::hm(18, 5))).await,
        Err(ProviderError::Refused(_))
    ));
    // Approved: no longer an open request.
    admin(
        &p,
        &format!("/__admin/approve/{}", other.0),
        serde_json::json!({}),
    )
    .await;
    assert!(matches!(
        p.withdraw(&s, &w(Minutes::hm(19, 0))).await,
        Err(ProviderError::Refused(_))
    ));
}

/// A pending leave is withdrawn by its request number, whole.
#[tokio::test]
async fn a_pending_leave_is_withdrawn() {
    use provider_elmosanat::Withdrawal;
    let p = spawn(SimConfig::default()).await;
    let s = p.login(&creds()).await.unwrap();
    let date = Date::from_jalali(1405, 7, 22).unwrap();
    let id = p
        .submit(
            &s,
            Request::DailyLeave {
                date,
                until: None,
                note: String::new(),
            },
        )
        .await
        .unwrap();
    assert!(
        p.leaves(&s, mehr())
            .await
            .unwrap()
            .iter()
            .any(|l| l.id == id.0)
    );
    p.withdraw(
        &s,
        &Withdrawal::Leave {
            id: format!("{}@1405/07/22", id.0),
            date,
        },
    )
    .await
    .unwrap();
    assert!(
        !p.leaves(&s, mehr())
            .await
            .unwrap()
            .iter()
            .any(|l| l.id == id.0)
    );
}

/// The women's day («استعلاجی خانم ها», type 4) goes as a whole-day leave and reads back as one.
#[tokio::test]
async fn womens_day_leave_round_trips() {
    let p = spawn(SimConfig::default()).await;
    let s = p.login(&creds()).await.unwrap();
    let date = Date::from_jalali(1405, 7, 27).unwrap();
    p.submit(
        &s,
        Request::WomenLeave {
            date,
            until: None,
            note: String::new(),
        },
    )
    .await
    .unwrap();
    let women: Vec<Date> = p
        .leaves(&s, mehr())
        .await
        .unwrap()
        .into_iter()
        .filter(|l| l.kind == LeaveKind::Women && l.status == ApprovalStatus::Pending)
        .map(|l| l.date)
        .collect();
    assert_eq!(women, [date]);
}
