//! The phone and the desktop finding each other again on the LAN, after a code linked them, to hold the
//! same notes (`docs/superpowers/specs/2026-12-29-lan-sync-design.md`; the way mineparty95 finds a
//! room). The desktop listens; the phone asks. One sealed line each way over TCP, and a UDP broadcast when
//! the phone doesn't know where the desktop is. What the lines say is the caller's.
//!
//! In clear there is a version and a nonce, nothing else. A line that doesn't open is answered with a
//! refusal and forgotten: it is never counted, or anyone on the network could stop the listener.

use std::collections::BTreeSet;
use std::future::Future;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use tokio::io::BufReader;
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio::sync::Semaphore;

use crate::{KEY_LEN, PairError, Result, Wire, open, random, read_line, seal, write_line};

/// Where the desktop listens, TCP and UDP. Another TCP port when it is taken; the broadcast then has no
/// one to answer it, unless who took it is Shenavar too.
pub const PORT: u16 = 48732;

/// The key a phone and a desktop share. Secret: kept where the password is.
pub type LinkKey = [u8; KEY_LEN];

const AAD_ASK: &[u8] = b"shenavar-link-v1/ask";
const AAD_ANSWER: &[u8] = b"shenavar-link-v1/answer";
const AAD_PROBE: &[u8] = b"shenavar-link-v1/probe";
const AAD_HERE: &[u8] = b"shenavar-link-v1/here";

/// The longest line: years of notes fit in it.
const MAX_LINE: usize = 4 * 1024 * 1024;
/// How long either end waits for the other's line.
const LINE_TIMEOUT: Duration = Duration::from_secs(6);
/// Connections answered at once; one more is dropped.
const AT_ONCE: usize = 8;

pub fn new_key() -> LinkKey {
    random()
}

/// An answer belongs to one question: an old one, sent again, doesn't open.
fn to(aad: &[u8], question: &Wire) -> Vec<u8> {
    let mut a = aad.to_vec();
    a.push(b'/');
    a.extend_from_slice(question.n.as_deref().unwrap_or_default().as_bytes());
    a
}

/// Which of `keys` opens it.
fn opened(keys: &[LinkKey], aad: &[u8], w: &Wire) -> Option<(LinkKey, Vec<u8>)> {
    keys.iter().find_map(|k| Some((*k, open(k, aad, w)?)))
}

/// The desktop's side.
pub struct Listener {
    tcp: TcpListener,
    udp: Option<UdpSocket>,
}

impl Listener {
    /// Every interface, on [`PORT`] if it is free.
    pub async fn bind() -> Result<Listener> {
        Listener::bind_on(IpAddr::V4(Ipv4Addr::UNSPECIFIED), PORT).await
    }

    pub async fn bind_on(ip: IpAddr, port: u16) -> Result<Listener> {
        let tcp = match TcpListener::bind((ip, port)).await {
            Ok(l) => l,
            Err(_) => TcpListener::bind((ip, 0)).await?,
        };
        Ok(Listener {
            tcp,
            udp: UdpSocket::bind((ip, port)).await.ok(),
        })
    }

    pub fn port(&self) -> u16 {
        self.tcp.local_addr().map(|a| a.port()).unwrap_or(0)
    }

    /// Where the broadcast is answered; `None` when another program has the port.
    pub fn probe_port(&self) -> Option<u16> {
        self.udp.as_ref()?.local_addr().ok().map(|a| a.port())
    }

    /// Answers for as long as it is polled. `keys` are asked for on every line, so a phone linked or
    /// unlinked in between counts at once; `answer` gets the key that opened the line and what it said.
    pub async fn serve<K, A, F>(self, keys: K, answer: A)
    where
        K: Fn() -> Vec<LinkKey> + Send + Sync + 'static,
        A: Fn(LinkKey, SocketAddr, Vec<u8>) -> F + Send + Sync + 'static,
        F: Future<Output = Option<Vec<u8>>> + Send,
    {
        let port = self.port();
        let (keys, answer) = (Arc::new(keys), Arc::new(answer));
        let room = Arc::new(Semaphore::new(AT_ONCE));
        // Ends with this future: a listener that is dropped answers nothing more.
        let mut calls = tokio::task::JoinSet::new();
        let probes = probes(self.udp, keys.clone(), port);
        tokio::pin!(probes);
        loop {
            tokio::select! {
                _ = &mut probes => {}
                Some(_) = calls.join_next() => {}
                r = self.tcp.accept() => {
                    let Ok((stream, from)) = r else {
                        // Out of sockets, or a connection that left at once.
                        tokio::time::sleep(Duration::from_millis(200)).await;
                        continue;
                    };
                    let Ok(seat) = room.clone().try_acquire_owned() else { continue };
                    let (keys, answer) = (keys.clone(), answer.clone());
                    calls.spawn(async move {
                        let _seat = seat;
                        let _ = call(stream, from, &*keys, &*answer).await;
                    });
                }
            }
        }
    }
}

async fn call<K, A, F>(stream: TcpStream, from: SocketAddr, keys: &K, answer: &A) -> Result<()>
where
    K: Fn() -> Vec<LinkKey>,
    A: Fn(LinkKey, SocketAddr, Vec<u8>) -> F,
    F: Future<Output = Option<Vec<u8>>>,
{
    let mut stream = BufReader::new(stream);
    let ask = read_line(&mut stream, MAX_LINE, LINE_TIMEOUT).await?;
    let Some((key, body)) = opened(&keys(), AAD_ASK, &ask) else {
        return write_line(&mut stream, &Wire::refusal("key")).await;
    };
    let line = match answer(key, from, body).await {
        Some(body) => seal(&key, &to(AAD_ANSWER, &ask), &body),
        None => Wire::refusal("no"),
    };
    tokio::time::timeout(LINE_TIMEOUT, write_line(&mut stream, &line))
        .await
        .map_err(|_| PairError::Protocol)?
}

/// Tells a linked phone that asks the whole network where this desktop is. Says nothing to anyone else.
async fn probes<K: Fn() -> Vec<LinkKey>>(udp: Option<UdpSocket>, keys: Arc<K>, port: u16) {
    let Some(udp) = udp else {
        return std::future::pending().await;
    };
    let mut buf = [0u8; 512];
    loop {
        let Ok((n, from)) = udp.recv_from(&mut buf).await else {
            // Windows reports an earlier answer that found its port closed.
            tokio::time::sleep(Duration::from_millis(50)).await;
            continue;
        };
        let Ok(ask) = serde_json::from_slice::<Wire>(&buf[..n]) else {
            continue;
        };
        if let Some((key, _)) = opened(&keys(), AAD_PROBE, &ask) {
            let body = serde_json::to_vec(&port).unwrap_or_default();
            let here = seal(&key, &to(AAD_HERE, &ask), &body);
            let _ = udp
                .send_to(&serde_json::to_vec(&here).unwrap_or_default(), from)
                .await;
        }
    }
}

/// The phone's side: asks at every address at once, and takes the first answer that opens. The same
/// question may reach the desktop twice, by two of its addresses.
pub async fn ask(
    addrs: &[SocketAddr],
    key: &LinkKey,
    body: &[u8],
    connect: Duration,
) -> Result<(SocketAddr, Vec<u8>)> {
    let mut tries = tokio::task::JoinSet::new();
    let question = Arc::new(seal(key, AAD_ASK, body));
    for addr in addrs.iter().copied().collect::<BTreeSet<_>>() {
        let (key, question) = (*key, question.clone());
        tries.spawn(async move {
            Ok::<_, PairError>((addr, one(addr, &key, &question, connect).await?))
        });
    }
    let mut worst = PairError::Unreachable;
    while let Some(r) = tries.join_next().await {
        match r {
            Ok(Ok(answer)) => return Ok(answer),
            // The most telling failure wins: a desktop that refused says more than silence.
            Ok(Err(e)) if crate::rank(&e) > crate::rank(&worst) => worst = e,
            _ => {}
        }
    }
    Err(worst)
}

async fn one(
    addr: SocketAddr,
    key: &LinkKey,
    question: &Wire,
    connect: Duration,
) -> Result<Vec<u8>> {
    let stream = match tokio::time::timeout(connect, TcpStream::connect(addr)).await {
        Ok(Ok(s)) => s,
        _ => return Err(PairError::Unreachable),
    };
    let mut stream = BufReader::new(stream);
    tokio::time::timeout(LINE_TIMEOUT, write_line(&mut stream, question))
        .await
        .map_err(|_| PairError::Protocol)??;
    let answer = read_line(&mut stream, MAX_LINE, LINE_TIMEOUT).await?;
    match answer.e.as_deref() {
        Some("key") => return Err(PairError::Refused),
        Some(_) => return Err(PairError::Protocol),
        None => {}
    }
    open(key, &to(AAD_ANSWER, question), &answer).ok_or(PairError::Protocol)
}

/// Asks the whole network where the desktop is, and answers with the addresses it answered from, for as
/// long as `wait` or until one is found and no other follows.
pub async fn find(key: &LinkKey, wait: Duration) -> Vec<SocketAddr> {
    find_at(key, &broadcasts(), PORT, wait).await
}

pub async fn find_at(
    key: &LinkKey,
    targets: &[Ipv4Addr],
    port: u16,
    wait: Duration,
) -> Vec<SocketAddr> {
    let mut found = Vec::new();
    let Ok(udp) = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).await else {
        return found;
    };
    let _ = udp.set_broadcast(true);
    let probe = seal(key, AAD_PROBE, b"");
    let line = serde_json::to_vec(&probe).unwrap_or_default();
    let here = to(AAD_HERE, &probe);
    let mut buf = [0u8; 512];
    let end = tokio::time::Instant::now() + wait;
    // Twice, since a broadcast is easily lost on Wi-Fi.
    for (round, until) in [(0, end - wait / 2), (1, end)] {
        if round == 1 && !found.is_empty() {
            break;
        }
        for ip in targets {
            let _ = udp.send_to(&line, (*ip, port)).await;
        }
        let mut until = until;
        while let Ok(r) = tokio::time::timeout_at(until, udp.recv_from(&mut buf)).await {
            let Ok((n, from)) = r else { continue };
            let port = serde_json::from_slice::<Wire>(&buf[..n])
                .ok()
                .and_then(|w| open(key, &here, &w))
                .and_then(|b| serde_json::from_slice::<u16>(&b).ok());
            if let Some(port) = port {
                let at = SocketAddr::new(from.ip(), port);
                if !found.contains(&at) {
                    found.push(at);
                }
                until = until.min(tokio::time::Instant::now() + Duration::from_millis(150));
            }
        }
    }
    found
}

/// Where a broadcast goes: everywhere, and by each interface to its own network. The first alone leaves by
/// one interface only, on a phone often not the Wi-Fi.
fn broadcasts() -> Vec<Ipv4Addr> {
    let mut out = vec![Ipv4Addr::BROADCAST];
    for i in if_addrs::get_if_addrs().unwrap_or_default() {
        if let if_addrs::IfAddr::V4(v) = i.addr
            && !v.ip.is_loopback()
            && let Some(b) = v.broadcast
            && !out.contains(&b)
        {
            out.push(b);
        }
    }
    out
}
