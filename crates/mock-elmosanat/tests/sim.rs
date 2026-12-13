use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use domain::{Date, DateRange, Minutes};
use http_body_util::BodyExt;
use mock_elmosanat::{FaultMode, Faults, SimConfig, sim_router};
use provider::{AttendanceProvider, Credentials};
use provider_elmosanat::wire::{self, field};
use provider_elmosanat::{ElmoProvider, html, login, pages};

fn cfg() -> SimConfig {
    SimConfig::default()
}

#[derive(Debug)]
struct Reply {
    status: StatusCode,
    location: Option<String>,
    cookie: Option<String>,
    body: String,
}

async fn call(app: &Router, req: Request<Body>) -> Reply {
    let res = tower::ServiceExt::oneshot(app.clone(), req).await.unwrap();
    let header = |name| {
        res.headers()
            .get(name)
            .map(|v: &axum::http::HeaderValue| v.to_str().unwrap().to_owned())
    };
    let (location, cookie) = (header(header::LOCATION), header(header::SET_COOKIE));
    let status = res.status();
    let body = res.into_body().collect().await.unwrap().to_bytes();
    Reply {
        status,
        location,
        cookie: cookie.map(|c| c.split(';').next().unwrap().to_owned()),
        body: String::from_utf8(body.to_vec()).unwrap(),
    }
}

fn get(path: &str, cookie: &str) -> Request<Body> {
    Request::get(path)
        .header(header::COOKIE, cookie)
        .body(Body::empty())
        .unwrap()
}

fn post_form(path: &str, cookie: &str, fields: &[(String, String)]) -> Request<Body> {
    let body = url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(fields)
        .finish();
    Request::post(path)
        .header(header::COOKIE, cookie)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from(body))
        .unwrap()
}

/// Logs in like the browser does and returns the session cookie, or the failed reply.
async fn try_login(app: &Router, user: &str, password: &str) -> Result<String, Reply> {
    let page = call(app, get(wire::LOGIN, "")).await;
    let cookie = page.cookie.clone().expect("login page starts a session");
    let mut form = html::Form::parse(&page.body).unwrap();
    let pass = login::eos_encode(password).unwrap();
    form.set(field::USERNAME, user)
        .set(field::ENCRYPTED_PASS, &pass)
        .set(field::ENCRYPTED_NEW_PASS, &pass)
        .set(field::SUBMIT_CLICKED, "true");
    let r = call(app, post_form(wire::LOGIN, &cookie, form.fields())).await;
    if r.status == StatusCode::FOUND {
        assert_eq!(r.location.as_deref(), Some(wire::HOME));
        Ok(r.cookie.unwrap_or(cookie))
    } else {
        Err(r)
    }
}

#[tokio::test]
async fn wrong_password_shows_the_login_page_again() {
    let app = sim_router(cfg());
    let r = try_login(&app, "punctual", "x").await.unwrap_err();
    assert_eq!(r.status, StatusCode::OK);
    assert!(html::is_login_page(&r.body));
}

#[tokio::test]
async fn app_pages_need_a_session() {
    let app = sim_router(cfg());
    let r = call(&app, get(wire::PUNCH_REPORT, "")).await;
    assert_eq!(r.status, StatusCode::FOUND);
    assert!(r.location.unwrap().starts_with("/eosLogin.aspx?ReturnUrl="));
}

#[tokio::test]
async fn the_login_page_ends_the_session() {
    let app = sim_router(cfg());
    let c = try_login(&app, "punctual", "demo").await.unwrap();
    assert_eq!(call(&app, get(wire::HOME, &c)).await.status, StatusCode::OK);
    call(&app, get(wire::LOGIN, &c)).await;
    assert_eq!(
        call(&app, get(wire::HOME, &c)).await.status,
        StatusCode::FOUND
    );
}

#[tokio::test]
async fn postback_without_viewstate_is_a_server_error() {
    let app = sim_router(cfg());
    let c = try_login(&app, "punctual", "demo").await.unwrap();
    let fields = [(
        field::EVENT_TARGET.to_owned(),
        wire::button::VIEW.to_owned(),
    )];
    let r = call(&app, post_form(wire::PUNCH_REPORT, &c, &fields)).await;
    assert_eq!(r.status, StatusCode::INTERNAL_SERVER_ERROR);
}

#[tokio::test]
async fn every_persona_can_log_in() {
    let p = spawn(cfg()).await;
    for user in [
        "punctual", "late", "early", "missing", "telework", "multi", "leaves",
    ] {
        p.login(&Credentials::new(user, "demo")).await.unwrap();
    }
}

async fn spawn(cfg: SimConfig) -> ElmoProvider {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, sim_router(cfg)).await.unwrap() });
    ElmoProvider::new(format!("http://{addr}").parse().unwrap())
}

async fn admin(p: &ElmoProvider, path: &str, body: serde_json::Value) -> StatusCode {
    reqwest::Client::new()
        .post(p.base_url().join(path).unwrap())
        .json(&body)
        .send()
        .await
        .unwrap()
        .status()
        .as_u16()
        .try_into()
        .unwrap()
}

fn day19() -> DateRange {
    let d = Date::from_jalali(1405, 7, 19).unwrap();
    DateRange { start: d, end: d }
}

#[tokio::test]
async fn punches_stop_at_the_fake_now_and_the_admin_clock_moves_it() {
    let p = spawn(cfg()).await; // default now: 19 Mehr 1405, 14:12
    let s = p
        .login(&Credentials::new("punctual", "demo"))
        .await
        .unwrap();
    let today = p.punches(&s, day19()).await.unwrap();
    assert_eq!(today.len(), 1, "only the 08:20 entry so far: {today:?}");
    assert_eq!(today[0].at, Minutes::hm(8, 20));

    let status = admin(
        &p,
        "/__admin/clock",
        serde_json::json!({"date": "2026-10-11", "time": "18:00"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        p.punches(&s, day19()).await.unwrap().len(),
        2,
        "the exit is now in the past"
    );
}

#[tokio::test]
async fn reset_drops_submitted_requests() {
    let p = spawn(cfg()).await;
    let s = p
        .login(&Credentials::new("punctual", "demo"))
        .await
        .unwrap();
    let date = Date::from_jalali(1405, 7, 25).unwrap();
    let id = p
        .submit(
            &s,
            provider::Request::DailyLeave {
                date,
                until: None,
                note: String::new(),
            },
        )
        .await
        .unwrap();
    admin(&p, "/__admin/reset", serde_json::json!({})).await;
    let s = p
        .login(&Credentials::new("punctual", "demo"))
        .await
        .unwrap();
    let mehr = DateRange::jalali_month(1405, 7).unwrap();
    assert!(
        p.leaves(&s, mehr)
            .await
            .unwrap()
            .iter()
            .all(|l| l.id != id.0)
    );
}

#[tokio::test]
async fn malformed_fault_returns_a_page_without_a_grid() {
    let faults = Faults {
        mode: FaultMode::Malformed,
        ..Faults::default()
    };
    let app = sim_router(SimConfig { faults, ..cfg() });
    let c = try_login(&app, "punctual", "demo").await.unwrap();
    let r = call(&app, get(wire::PUNCH_REPORT, &c)).await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(pages::punch_report(&r.body).is_err());
}

#[tokio::test]
async fn server_error_fault_and_runtime_fault_switch() {
    let p = spawn(cfg()).await;
    let s = p
        .login(&Credentials::new("punctual", "demo"))
        .await
        .unwrap();
    admin(
        &p,
        "/__admin/faults",
        serde_json::json!({"mode": "server_error"}),
    )
    .await;
    assert_eq!(
        p.punches(&s, day19()).await.unwrap_err(),
        provider::ProviderError::Server(500)
    );
    admin(&p, "/__admin/faults", serde_json::json!({"mode": "none"})).await;
    assert!(p.punches(&s, day19()).await.is_ok());
}

#[tokio::test]
async fn fail_rate_one_always_fails() {
    let faults = Faults {
        fail_rate: 1.0,
        ..Faults::default()
    };
    let app = sim_router(SimConfig { faults, ..cfg() });
    let r = call(&app, get(wire::LOGIN, "")).await;
    assert_eq!(r.status, StatusCode::INTERNAL_SERVER_ERROR);
}

#[test]
fn personas_cover_the_required_cases() {
    let all = mock_elmosanat::personas::all();
    let names: Vec<&str> = all.iter().map(|p| p.username.as_str()).collect();
    assert_eq!(
        names,
        [
            "punctual", "late", "early", "missing", "telework", "multi", "leaves"
        ]
    );
    for p in &all {
        assert!(!p.punches.is_empty(), "{} has punches", p.username);
    }
}

/// Regenerate with `cargo run -p mock-elmosanat -- --dump-fixtures fixtures/mehr-1405`.
#[test]
fn fixtures_match_personas() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/mehr-1405");
    for p in mock_elmosanat::personas::all() {
        let file = std::fs::read_to_string(dir.join(format!("{}.json", p.username))).unwrap();
        let on_disk: provider::MockData = serde_json::from_str(&file).unwrap();
        assert_eq!(
            on_disk, p,
            "fixtures/mehr-1405/{}.json is stale",
            p.username
        );
    }
}
