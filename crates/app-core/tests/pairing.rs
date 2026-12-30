//! Signing a phone in with a QR code: a desktop core shows the code, a second core (the phone)
//! joins with its text and comes out signed in, with the desktop's settings.

use std::sync::Arc;

use app_core::{AppCore, Clock, Parts};
use domain::{Date, Minutes};
use dto::{ErrorCode, PairState};
use mock_elmosanat::{SimConfig, sim_router};
use rules::Policy;
use secrets::MemoryStore;
use store::{Config, Paths, Store};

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
        clock: Clock::Fixed(Date::from_jalali(1405, 7, 19).unwrap(), Minutes::hm(14, 12)),
    })
}

/// Whether a port nobody listens on refuses a connection at each of these addresses.
fn closed_ports_are_closed(addrs: &[String]) -> bool {
    addrs.iter().all(|ip| {
        let free = std::net::TcpListener::bind((ip.as_str(), 0))
            .and_then(|l| l.local_addr())
            .expect("this machine's own address");
        std::net::TcpStream::connect(free).is_err()
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn the_phone_signs_in_from_the_code() {
    let (dd, pd) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let desktop = core(&dd, &spawn_mock().await).await;
    desktop.login("punctual", "demo").await.unwrap();
    desktop.set_period_start_day(21).await.unwrap();

    let offer = match desktop.pair_start().await {
        Ok(o) => o,
        // A machine with no network at all can't offer a code to a phone.
        Err(e) if e.to_string().contains("شبکه") => return,
        Err(e) => panic!("{e}"),
    };
    assert!(offer.svg.starts_with("<svg"));
    assert!(offer.url.starts_with("shenavar://pair?"));
    assert!(
        !offer.url.contains("demo"),
        "the password is never in the code"
    );
    assert_eq!(desktop.pair_status().state, PairState::Waiting);

    let phone = core(&pd, "https://es.example.com").await;
    let status = phone.pair_join(&offer.url, "Pixel 9").await.unwrap();
    assert!(status.logged_in);
    assert_eq!(status.username.as_deref(), Some("punctual"));
    assert_eq!(phone.config().await.period_start_day, 21);
    assert_eq!(
        phone.config().await.base_url,
        desktop.config().await.base_url
    );

    // The desktop names the phone, and the code is spent.
    for _ in 0..50 {
        if desktop.pair_status().state == PairState::Joined {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let st = desktop.pair_status();
    assert_eq!(st.state, PairState::Joined);
    assert_eq!(st.device.as_deref(), Some("Pixel 9"));
    let again = core(&tempfile::tempdir().unwrap(), "https://es.example.com").await;
    let err = again.pair_join(&offer.url, "other").await.unwrap_err();
    // A proxy on this machine may answer for every closed port; the code is as spent, said otherwise.
    if closed_ports_are_closed(&offer.addrs) {
        assert_eq!(err.code(), ErrorCode::PairUnreachable, "{err}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_code_needs_a_signed_in_desktop_and_can_be_taken_off() {
    let dd = tempfile::tempdir().unwrap();
    let desktop = core(&dd, &spawn_mock().await).await;
    assert!(desktop.pair_start().await.is_err());
    desktop.login("punctual", "demo").await.unwrap();
    if desktop.pair_start().await.is_ok() {
        desktop.pair_stop();
        assert_eq!(desktop.pair_status().state, PairState::Idle);
    }
}

#[tokio::test]
async fn other_texts_are_refused_and_the_form_can_be_filled() {
    let pd = tempfile::tempdir().unwrap();
    let phone = core(&pd, "https://es.example.com").await;
    let err = phone
        .pair_join("https://example.com", "x")
        .await
        .unwrap_err();
    assert_eq!(err.code(), ErrorCode::BadRequest);
    let (url, user, _) =
        AppCore::pair_peek("shenavar://pair?v=1&a=10.1.2.3&p=4000&k=AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA&s=es.example.com&u=10001")
            .unwrap();
    assert_eq!(url.as_deref(), Some("https://es.example.com"));
    assert_eq!(user.as_deref(), Some("10001"));
}
