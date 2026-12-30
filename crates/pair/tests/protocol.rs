//! The desktop's side and the phone's, together on loopback.

use std::net::{IpAddr, Ipv4Addr};
use std::time::Duration;

use pair::{Credentials, Host, Offer, PairError, join};
use tokio::time::Instant;

const LOOP: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);

fn creds() -> Credentials {
    Credentials {
        base_url: "https://es.example.com/".into(),
        username: "12345".into(),
        password: "s3cret".into(),
        settings: serde_json::json!({"period_start_day": 21}),
        link: Some(pair::LinkOffer {
            key: "a-key".into(),
            port: 48732,
        }),
    }
}

async fn host() -> (Host, Offer) {
    let h = Host::bind_on(LOOP).await.unwrap();
    let o = h.offer(
        vec![LOOP],
        Some("es.example.com".into()),
        Some("12345".into()),
        Some("office".into()),
    );
    (h, o)
}

#[tokio::test]
async fn the_phone_gets_the_credentials_once() {
    let (h, offer) = host().await;
    let c = creds();
    let serving =
        tokio::spawn(async move { h.serve(&c, Instant::now() + Duration::from_secs(10)).await });
    let got = join(&offer, "Pixel 9", Duration::from_secs(3))
        .await
        .unwrap();
    assert_eq!(got.password, "s3cret");
    assert_eq!(got.username, "12345");
    assert_eq!(got.settings["period_start_day"], 21);
    assert_eq!(got.link.unwrap().port, 48732);
    let joined = serving.await.unwrap().unwrap();
    assert!(joined.linked);
    assert_eq!(joined.device, "Pixel 9");
    // The listener is gone: the same code can't be used again.
    assert!(matches!(
        join(&offer, "other", Duration::from_secs(2)).await,
        Err(PairError::Unreachable)
    ));
}

#[tokio::test]
async fn a_wrong_key_is_refused_and_the_offer_still_stands() {
    let (h, offer) = host().await;
    let c = creds();
    let serving =
        tokio::spawn(async move { h.serve(&c, Instant::now() + Duration::from_secs(10)).await });
    let mut forged = offer.clone();
    forged.key = [9; 32];
    assert!(matches!(
        join(&forged, "thief", Duration::from_secs(2)).await,
        Err(PairError::Refused)
    ));
    let got = join(&offer, "mine", Duration::from_secs(2)).await.unwrap();
    assert_eq!(got.password, "s3cret");
    assert_eq!(serving.await.unwrap().unwrap().device, "mine");
}

#[tokio::test]
async fn too_many_wrong_keys_end_the_offer() {
    let (h, offer) = host().await;
    let c = creds();
    let serving =
        tokio::spawn(async move { h.serve(&c, Instant::now() + Duration::from_secs(10)).await });
    let mut forged = offer.clone();
    forged.key = [9; 32];
    for _ in 0..pair::MAX_ATTEMPTS {
        let _ = join(&forged, "thief", Duration::from_secs(2)).await;
    }
    assert!(matches!(
        serving.await.unwrap(),
        Err(PairError::TooManyAttempts)
    ));
    assert!(join(&offer, "mine", Duration::from_secs(1)).await.is_err());
}

#[tokio::test]
async fn an_offer_expires() {
    let (h, offer) = host().await;
    let c = creds();
    let r = h
        .serve(&c, Instant::now() + Duration::from_millis(200))
        .await;
    assert!(matches!(r, Err(PairError::Expired)));
    assert!(join(&offer, "late", Duration::from_secs(1)).await.is_err());
}

#[tokio::test]
async fn silence_on_every_address_is_unreachable() {
    let (_h, mut offer) = host().await;
    // A port nothing listens on.
    let free = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    offer.port = free;
    assert!(matches!(
        join(&offer, "x", Duration::from_secs(1)).await,
        Err(PairError::Unreachable)
    ));
}
