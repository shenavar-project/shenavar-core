use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use pair::PairError;
use pair::link::{LinkKey, Listener, ask, find_at, new_key};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const HERE: Ipv4Addr = Ipv4Addr::LOCALHOST;
const SOON: Duration = Duration::from_secs(2);

/// A desktop on this machine that answers with what it was told, reversed.
async fn desktop(keys: Vec<LinkKey>) -> (SocketAddr, Option<u16>, Arc<Mutex<Vec<LinkKey>>>) {
    let l = Listener::bind_on(IpAddr::V4(HERE), 0).await.unwrap();
    let (at, probe) = (SocketAddr::new(HERE.into(), l.port()), l.probe_port());
    let keys = Arc::new(Mutex::new(keys));
    let ours = keys.clone();
    tokio::spawn(l.serve(
        move || ours.lock().unwrap().clone(),
        |_, _, mut body| async move {
            body.reverse();
            Some(body)
        },
    ));
    (at, probe, keys)
}

#[tokio::test]
async fn a_linked_phone_is_answered_and_another_is_not() {
    let (a, b) = (new_key(), new_key());
    let (at, _, keys) = desktop(vec![a, b]).await;
    for k in [a, b] {
        let (from, body) = ask(&[at], &k, b"abc", SOON).await.unwrap();
        assert_eq!((from, body.as_slice()), (at, &b"cba"[..]));
    }
    let e = ask(&[at], &new_key(), b"abc", SOON).await.unwrap_err();
    assert!(matches!(e, PairError::Refused), "{e:?}");
    // Unlinked while it listens.
    keys.lock().unwrap().retain(|k| *k != b);
    assert!(ask(&[at], &b, b"abc", SOON).await.is_err());
    assert!(ask(&[at], &a, b"abc", SOON).await.is_ok());
}

#[tokio::test]
async fn years_of_notes_fit() {
    let k = new_key();
    let (at, _, _) = desktop(vec![k]).await;
    let long = vec![b'x'; 1_500_000];
    assert_eq!(ask(&[at], &k, &long, SOON).await.unwrap().1, long);
}

#[tokio::test]
async fn wrong_lines_never_stop_it() {
    let k = new_key();
    let (at, _, _) = desktop(vec![k]).await;
    for n in 0..30 {
        let mut s = tokio::net::TcpStream::connect(at).await.unwrap();
        let line: &[u8] = if n % 2 == 0 {
            b"GET / HTTP/1.1\n"
        } else {
            b"{\"v\":1,\"n\":\"AAAA\",\"c\":\"AAAA\"}\n"
        };
        s.write_all(line).await.unwrap();
        let mut said = String::new();
        let _ = s.read_to_string(&mut said).await;
        assert!(!said.contains("\"c\""), "nothing sealed for a stranger");
    }
    // Connections that say nothing hold their seats only for a while, and never all of the desktop.
    let _idle = tokio::net::TcpStream::connect(at).await.unwrap();
    assert!(ask(&[at], &k, b"abc", SOON).await.is_ok());
}

#[tokio::test]
async fn the_address_that_answers_is_the_one_found() {
    let k = new_key();
    let (at, _, _) = desktop(vec![k]).await;
    // One that is closed, one that takes the call and says nothing.
    let mute = tokio::net::TcpListener::bind((HERE, 0)).await.unwrap();
    let closed = SocketAddr::new(HERE.into(), 1);
    let t = Instant::now();
    let (from, _) = ask(&[closed, mute.local_addr().unwrap(), at], &k, b"abc", SOON)
        .await
        .unwrap();
    assert_eq!(from, at);
    assert!(
        t.elapsed() < Duration::from_secs(1),
        "the mute one isn't waited for"
    );
}

#[tokio::test]
async fn no_desktop_there_is_said_soon() {
    let nobody = SocketAddr::new(HERE.into(), 1);
    let t = Instant::now();
    let e = ask(&[nobody], &new_key(), b"", Duration::from_millis(300)).await;
    // A proxy on this machine may answer for closed ports; it can't seal an answer.
    assert!(e.is_err());
    assert!(t.elapsed() < Duration::from_secs(7));
}

#[tokio::test]
async fn a_broadcast_finds_the_linked_desktop_only() {
    let k = new_key();
    let (at, probe, _) = desktop(vec![new_key(), k]).await;
    let probe = probe.unwrap();
    let found = find_at(&k, &[HERE], probe, Duration::from_millis(600)).await;
    assert_eq!(found, [at], "where it listens, not where it was asked");
    let none = find_at(&new_key(), &[HERE], probe, Duration::from_millis(300)).await;
    assert!(none.is_empty());
}

/// As on a LAN, but on the loopback's own broadcast address, which only Linux has: the listener is on every
/// interface, and the question goes to no one in particular.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_real_broadcast_reaches_a_listener_on_every_interface() {
    let k = new_key();
    let l = Listener::bind_on(Ipv4Addr::UNSPECIFIED.into(), 0)
        .await
        .unwrap();
    let (port, probe) = (l.port(), l.probe_port().unwrap());
    tokio::spawn(l.serve(move || vec![k], |_, _, body| async move { Some(body) }));
    let everyone = Ipv4Addr::new(127, 255, 255, 255);
    let found = find_at(&k, &[everyone], probe, Duration::from_millis(600)).await;
    assert_eq!(found, [SocketAddr::new(HERE.into(), port)]);
    let (_, body) = ask(&found, &k, b"abc", SOON).await.unwrap();
    assert_eq!(body, b"abc");
}

#[tokio::test]
async fn a_taken_port_moves_the_listener() {
    let first = tokio::net::TcpListener::bind((HERE, 0)).await.unwrap();
    let port = first.local_addr().unwrap().port();
    let l = Listener::bind_on(HERE.into(), port).await.unwrap();
    assert_ne!(l.port(), port);
}

#[tokio::test]
async fn an_answer_of_another_question_does_not_open() {
    // A relay that gives every question the first answer it ever saw.
    let k = new_key();
    let (at, _, _) = desktop(vec![k]).await;
    let relay = tokio::net::TcpListener::bind((HERE, 0)).await.unwrap();
    let there = relay.local_addr().unwrap();
    tokio::spawn(async move {
        let mut kept: Option<Vec<u8>> = None;
        loop {
            let (mut c, _) = relay.accept().await.unwrap();
            let mut line = Vec::new();
            loop {
                let b = c.read_u8().await.unwrap();
                line.push(b);
                if b == b'\n' {
                    break;
                }
            }
            if kept.is_none() {
                let mut d = tokio::net::TcpStream::connect(at).await.unwrap();
                d.write_all(&line).await.unwrap();
                let mut a = Vec::new();
                d.read_to_end(&mut a).await.unwrap();
                kept = Some(a);
            }
            c.write_all(kept.as_ref().unwrap()).await.unwrap();
        }
    });
    assert!(ask(&[there], &k, b"abc", SOON).await.is_ok());
    let e = ask(&[there], &k, b"abc", SOON).await.unwrap_err();
    assert!(matches!(e, PairError::Protocol), "{e:?}");
}
