use std::sync::Arc;

use app_core::{AppCore, Clock, Parts};
use dev_api::{Api, router};
use domain::{Date, Minutes};
use mock_elmosanat::{SimConfig, sim_router};
use rules::Policy;
use store::{Config, Paths, Store};

async fn serve(r: axum::Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, r).await.unwrap() });
    format!("http://{addr}")
}

async fn api(dir: &tempfile::TempDir) -> String {
    let mock = serve(sim_router(SimConfig::default())).await;
    let app = AppCore::from_parts(Parts {
        paths: Paths::in_dir(dir.path()),
        config: Config {
            base_url: mock,
            ..Config::default()
        },
        policy: Policy::default(),
        store: Store::in_memory().await.unwrap(),
        secrets: Arc::new(secrets::MemoryStore::default()),
        clock: Clock::Fixed(Date::from_jalali(1405, 7, 19).unwrap(), Minutes::hm(14, 12)),
    });
    serve(router(Api {
        app: Arc::new(app),
        log_dir: dir.path().join("logs"),
    }))
    .await
}

#[tokio::test]
async fn login_then_read_today_and_errors_are_dtos() {
    let dir = tempfile::tempdir().unwrap();
    let base = api(&dir).await;
    let c = reqwest::Client::new();

    let r = c.get(format!("{base}/api/today")).send().await.unwrap();
    assert_eq!(r.status(), 200);

    let r = c
        .post(format!("{base}/api/login"))
        .json(&serde_json::json!({"username": "punctual", "password": "wrong"}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 401);
    let e: dto::ErrorDto = r.json().await.unwrap();
    assert_eq!(e.code, dto::ErrorCode::BadCredentials);

    let r = c
        .post(format!("{base}/api/login"))
        .json(&serde_json::json!({"username": "punctual", "password": "demo"}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let s: dto::StatusDto = r.json().await.unwrap();
    assert!(s.logged_in);

    let t: dto::TodayDto = c
        .get(format!("{base}/api/today"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(t.first_in, Some(Minutes::hm(8, 20)));

    let r = c
        .get(format!("{base}/api/day/1405-07-12"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 400, "Jalali with dashes is refused");
    let d: dto::DayDetailDto = c
        .get(format!("{base}/api/day/1405/07/12"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(d.day.date, Date::new(2026, 10, 4).unwrap());
    let r = c
        .get(format!("{base}/api/issues?from=2026-10-01&to=2026-09-01"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 400);
    let m: dto::MonthDto = c
        .get(format!("{base}/api/month/1405/7"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    // The pay period that ends in Mehr, 06/21–07/20 (the default since 1405/09/18).
    assert_eq!(m.days.len(), 31);
}
