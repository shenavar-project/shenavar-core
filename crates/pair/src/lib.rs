//! Signing a phone in from the desktop with a QR code (asked 1405/09/17: "login with QR code … when I
//! scan it with my phone, it logs in automatically").
//!
//! The desktop listens on a random port and shows an [`Offer`] as a QR: its LAN addresses, the port,
//! a one-time 256-bit key, and the system's address and the username (which aren't secret). The
//! password is never in the code: the phone connects, sends a hello sealed with the key (which
//! proves it read the code), and the desktop answers with the [`Credentials`] sealed with the same
//! key. The listener takes one phone, then closes; it also closes when the offer expires or after
//! [`MAX_ATTEMPTS`] hellos that don't open. Nothing here logs a key, a URL or a password.
//!
//! The wire is one line of JSON each way over TCP: `{"v":1,"n":<nonce>,"c":<sealed>}`, or
//! `{"v":1,"e":<reason>}` when the desktop refuses.

pub mod link;
mod qr;

pub use qr::svg as qr_svg;
#[doc(hidden)]
pub use qr::{Style as QrStyle, svg_with as qr_svg_with};

use std::fmt;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::Instant;

/// What a pairing link starts with; the phone's URL scheme opens it.
pub const SCHEME: &str = "shenavar";
const HOST: &str = "pair";
const VERSION: u32 = 1;
const KEY_LEN: usize = 32;
const AAD_HELLO: &[u8] = b"shenavar-pair-v1/hello";
const AAD_CREDS: &[u8] = b"shenavar-pair-v1/credentials";

/// Hellos that don't open before the desktop gives up on the offer.
pub const MAX_ATTEMPTS: u32 = 5;
/// The longest line either end reads.
const MAX_LINE: usize = 16 * 1024;
/// How long one connection may take to say its line.
const LINE_TIMEOUT: Duration = Duration::from_secs(6);
/// Addresses in one offer, to keep the code small enough to scan.
const MAX_ADDRS: usize = 4;

#[derive(Debug, thiserror::Error)]
pub enum PairError {
    #[error("{}", text::errors::pair::NOT_OURS)]
    NotAnOffer,
    #[error("{}", text::errors::pair::INCOMPLETE)]
    BadOffer,
    /// No address in the offer answered: another network, or a firewall.
    #[error("{}", text::errors::pair::UNREACHABLE)]
    Unreachable,
    #[error("{}", text::errors::pair::EXPIRED)]
    Expired,
    #[error("{}", text::errors::pair::REFUSED)]
    Refused,
    #[error("{}", text::errors::pair::TOO_MANY)]
    TooManyAttempts,
    #[error("{}", text::errors::pair::UNREADABLE)]
    Protocol,
    #[error("{0}")]
    Io(#[from] std::io::Error),
}

pub type Result<T> = std::result::Result<T, PairError>;

/// What the QR carries. `key` is the only secret; the rest says where to connect and what to
/// fill in when the phone can't (`base_url`, `username`, `host_name`).
#[derive(Clone, PartialEq, Eq)]
pub struct Offer {
    pub addrs: Vec<IpAddr>,
    pub port: u16,
    pub key: [u8; KEY_LEN],
    pub base_url: Option<String>,
    pub username: Option<String>,
    /// The desktop's name, shown on the phone («از رایانه‌ی …»).
    pub host_name: Option<String>,
}

impl fmt::Debug for Offer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Offer")
            .field("addrs", &self.addrs)
            .field("port", &self.port)
            .field("key", &"<hidden>")
            .field("base_url", &self.base_url)
            .field("username", &self.username)
            .field("host_name", &self.host_name)
            .finish()
    }
}

impl Offer {
    /// `shenavar://pair?v=1&a=…&p=…&k=…&s=…&u=…&n=…`, the text of the QR.
    pub fn url(&self) -> String {
        let mut u = url::Url::parse(&format!("{SCHEME}://{HOST}")).expect("static url");
        {
            let mut q = u.query_pairs_mut();
            q.append_pair("v", &VERSION.to_string());
            let addrs: Vec<String> = self.addrs.iter().map(IpAddr::to_string).collect();
            q.append_pair("a", &addrs.join(","));
            q.append_pair("p", &self.port.to_string());
            q.append_pair("k", &B64.encode(self.key));
            if let Some(s) = &self.base_url {
                q.append_pair("s", s);
            }
            if let Some(s) = &self.username {
                q.append_pair("u", s);
            }
            if let Some(s) = &self.host_name {
                q.append_pair("n", s);
            }
        }
        u.into()
    }

    /// Reads a scanned text. Anything else than a pairing link is [`PairError::NotAnOffer`].
    pub fn parse(text: &str) -> Result<Offer> {
        let u = url::Url::parse(text.trim()).map_err(|_| PairError::NotAnOffer)?;
        if u.scheme() != SCHEME || u.host_str() != Some(HOST) {
            return Err(PairError::NotAnOffer);
        }
        let mut v = None;
        let (mut addrs, mut port, mut key) = (Vec::new(), None, None);
        let (mut base_url, mut username, mut host_name) = (None, None, None);
        for (k, val) in u.query_pairs() {
            match &*k {
                "v" => v = val.parse::<u32>().ok(),
                "a" => {
                    addrs = val
                        .split(',')
                        .filter(|s| !s.is_empty())
                        .map(|s| s.parse::<IpAddr>().map_err(|_| PairError::BadOffer))
                        .collect::<Result<_>>()?
                }
                "p" => port = val.parse::<u16>().ok(),
                "k" => {
                    let bytes = B64
                        .decode(val.as_bytes())
                        .map_err(|_| PairError::BadOffer)?;
                    key = Some(<[u8; KEY_LEN]>::try_from(bytes).map_err(|_| PairError::BadOffer)?);
                }
                "s" => base_url = Some(val.into_owned()),
                "u" => username = Some(val.into_owned()),
                "n" => host_name = Some(val.into_owned()),
                _ => {}
            }
        }
        if v != Some(VERSION) {
            return Err(PairError::BadOffer);
        }
        match (port, key) {
            (Some(port), Some(key)) if !addrs.is_empty() && port != 0 => Ok(Offer {
                addrs,
                port,
                key,
                base_url,
                username,
                host_name,
            }),
            _ => Err(PairError::BadOffer),
        }
    }
}

/// What the phone gets: enough to sign in by itself, and the settings that change its figures
/// (`app-core` chooses and applies them; this crate only carries them).
#[derive(Clone, Serialize, Deserialize)]
pub struct Credentials {
    pub base_url: String,
    pub username: String,
    pub password: String,
    #[serde(default)]
    pub settings: serde_json::Value,
    /// The key the phone and the desktop go on sharing (`link`), for a phone that says it knows of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<LinkOffer>,
}

/// A key of the phone's own, and the port the desktop listens on.
#[derive(Clone, Serialize, Deserialize)]
pub struct LinkOffer {
    /// Base64, as the code's own key.
    pub key: String,
    pub port: u16,
}

impl fmt::Debug for Credentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Credentials")
            .field("base_url", &self.base_url)
            .field("username", &self.username)
            .field("password", &"<hidden>")
            .finish_non_exhaustive()
    }
}

#[derive(Serialize, Deserialize)]
struct Hello {
    device: String,
    /// It keeps a link; a phone from before them doesn't say.
    #[serde(default)]
    link: bool,
}

#[derive(Serialize, Deserialize, Default)]
struct Wire {
    v: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    n: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    c: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    e: Option<String>,
}

impl Wire {
    fn refusal(why: &str) -> Wire {
        Wire {
            v: VERSION,
            e: Some(why.into()),
            ..Wire::default()
        }
    }
}

fn random<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    getrandom::fill(&mut b).expect("the OS random source");
    b
}

fn seal(key: &[u8; KEY_LEN], aad: &[u8], body: &[u8]) -> Wire {
    let nonce = random::<12>();
    let c = ChaCha20Poly1305::new(Key::from_slice(key))
        .encrypt(Nonce::from_slice(&nonce), Payload { msg: body, aad })
        .expect("sealing never fails");
    Wire {
        v: VERSION,
        n: Some(B64.encode(nonce)),
        c: Some(B64.encode(c)),
        e: None,
    }
}

fn open(key: &[u8; KEY_LEN], aad: &[u8], w: &Wire) -> Option<Vec<u8>> {
    let nonce = B64.decode(w.n.as_deref()?).ok()?;
    let c = B64.decode(w.c.as_deref()?).ok()?;
    if nonce.len() != 12 {
        return None;
    }
    ChaCha20Poly1305::new(Key::from_slice(key))
        .decrypt(Nonce::from_slice(&nonce), Payload { msg: &c, aad })
        .ok()
}

async fn read_line(
    stream: &mut BufReader<TcpStream>,
    longest: usize,
    wait: Duration,
) -> Result<Wire> {
    let mut buf = Vec::new();
    let read = tokio::time::timeout(wait, async {
        loop {
            let chunk = stream.fill_buf().await?;
            if chunk.is_empty() {
                return Ok::<_, std::io::Error>(());
            }
            if let Some(i) = chunk.iter().position(|&b| b == b'\n') {
                buf.extend_from_slice(&chunk[..i]);
                stream.consume(i + 1);
                return Ok(());
            }
            let n = chunk.len();
            buf.extend_from_slice(chunk);
            stream.consume(n);
            if buf.len() > longest {
                return Err(std::io::Error::other("line too long"));
            }
        }
    })
    .await
    .map_err(|_| PairError::Protocol)?;
    read?;
    serde_json::from_slice(&buf).map_err(|_| PairError::Protocol)
}

async fn write_line(stream: &mut BufReader<TcpStream>, w: &Wire) -> Result<()> {
    let mut line = serde_json::to_vec(w).map_err(|_| PairError::Protocol)?;
    line.push(b'\n');
    let s = stream.get_mut();
    s.write_all(&line).await?;
    s.flush().await?;
    Ok(())
}

/// The phone that took the offer.
#[derive(Debug, Clone)]
pub struct Joined {
    pub device: String,
    pub from: SocketAddr,
    /// It got the credentials' link too.
    pub linked: bool,
}

/// The desktop's side: a listener on every interface and the offer's key.
pub struct Host {
    listener: TcpListener,
    key: [u8; KEY_LEN],
}

impl Host {
    /// Listens on a random port of every interface (the phone comes over the LAN).
    pub async fn bind() -> Result<Host> {
        Self::bind_on(IpAddr::V4(Ipv4Addr::UNSPECIFIED)).await
    }

    /// Listens on one address (tests use loopback).
    pub async fn bind_on(ip: IpAddr) -> Result<Host> {
        let listener = TcpListener::bind(SocketAddr::new(ip, 0)).await?;
        Ok(Host {
            listener,
            key: random::<KEY_LEN>(),
        })
    }

    pub fn port(&self) -> u16 {
        self.listener.local_addr().map(|a| a.port()).unwrap_or(0)
    }

    /// The offer to show, for these addresses.
    pub fn offer(
        &self,
        addrs: Vec<IpAddr>,
        base_url: Option<String>,
        username: Option<String>,
        host_name: Option<String>,
    ) -> Offer {
        Offer {
            addrs,
            port: self.port(),
            key: self.key,
            base_url,
            username,
            host_name,
        }
    }

    /// Waits for the phone until `deadline`, hands it `creds` once, and closes. A hello that
    /// doesn't open is answered with a refusal and counted; the offer ends after [`MAX_ATTEMPTS`].
    pub async fn serve(self, creds: &Credentials, deadline: Instant) -> Result<Joined> {
        let mut failures = 0;
        loop {
            let (stream, from) =
                match tokio::time::timeout_at(deadline, self.listener.accept()).await {
                    Err(_) => return Err(PairError::Expired),
                    Ok(r) => r?,
                };
            let mut stream = BufReader::new(stream);
            let hello = match read_line(&mut stream, MAX_LINE, LINE_TIMEOUT).await {
                Ok(w) => w,
                Err(_) => continue,
            };
            let Some(hello) = open(&self.key, AAD_HELLO, &hello)
                .and_then(|b| serde_json::from_slice::<Hello>(&b).ok())
            else {
                failures += 1;
                let _ = write_line(&mut stream, &Wire::refusal("key")).await;
                if failures >= MAX_ATTEMPTS {
                    return Err(PairError::TooManyAttempts);
                }
                continue;
            };
            let creds = Credentials {
                link: creds.link.clone().filter(|_| hello.link),
                ..creds.clone()
            };
            let body = serde_json::to_vec(&creds).map_err(|_| PairError::Protocol)?;
            if write_line(&mut stream, &seal(&self.key, AAD_CREDS, &body))
                .await
                .is_err()
            {
                // The phone left before it heard: the offer still stands for another try.
                continue;
            }
            let device: String = hello
                .device
                .chars()
                .filter(|c| !c.is_control())
                .take(60)
                .collect();
            return Ok(Joined {
                device,
                from,
                linked: creds.link.is_some(),
            });
        }
    }
}

/// The phone's side: tries every address of the offer at once and takes the first that answers.
pub async fn join(offer: &Offer, device: &str, timeout: Duration) -> Result<Credentials> {
    let hello = serde_json::to_vec(&Hello {
        device: device.into(),
        link: true,
    })
    .map_err(|_| PairError::Protocol)?;
    let mut tries = tokio::task::JoinSet::new();
    for ip in offer.addrs.iter().take(MAX_ADDRS * 2) {
        let addr = SocketAddr::new(*ip, offer.port);
        let key = offer.key;
        let hello = hello.clone();
        tries.spawn(async move { join_one(addr, &key, &hello, timeout).await });
    }
    let mut worst = PairError::Unreachable;
    while let Some(r) = tries.join_next().await {
        match r {
            Ok(Ok(creds)) => return Ok(creds),
            // The most telling failure wins: a desktop that answered says more than silence.
            Ok(Err(e)) => {
                if rank(&e) > rank(&worst) {
                    worst = e;
                }
            }
            Err(_) => {}
        }
    }
    Err(worst)
}

fn rank(e: &PairError) -> u8 {
    match e {
        PairError::Unreachable | PairError::Io(_) => 0,
        PairError::Protocol => 1,
        _ => 2,
    }
}

async fn join_one(
    addr: SocketAddr,
    key: &[u8; KEY_LEN],
    hello: &[u8],
    timeout: Duration,
) -> Result<Credentials> {
    let stream = match tokio::time::timeout(timeout, TcpStream::connect(addr)).await {
        Ok(Ok(s)) => s,
        _ => return Err(PairError::Unreachable),
    };
    let mut stream = BufReader::new(stream);
    write_line(&mut stream, &seal(key, AAD_HELLO, hello)).await?;
    let answer = read_line(&mut stream, MAX_LINE, LINE_TIMEOUT)
        .await
        .map_err(|_| PairError::Expired)?;
    if answer.e.is_some() {
        return Err(PairError::Refused);
    }
    let body = open(key, AAD_CREDS, &answer).ok_or(PairError::Protocol)?;
    serde_json::from_slice(&body).map_err(|_| PairError::Protocol)
}

/// The desktop's addresses a phone may reach: first the one the OS would use toward each of
/// `toward` (the system's server, then the internet), then every other private IPv4 address.
/// Loopback and link-local ones are left out; at most [`MAX_ADDRS`].
pub fn lan_addrs(toward: &[&str]) -> Vec<IpAddr> {
    let mut out: Vec<IpAddr> = Vec::new();
    let mut add = |ip: IpAddr| {
        if usable(ip) && !out.contains(&ip) {
            out.push(ip);
        }
    };
    for target in toward.iter().copied().chain(["1.1.1.1:53"]) {
        if let Some(ip) = route_to(target) {
            add(ip);
        }
    }
    if let Ok(list) = local_ip_address::list_afinet_netifas() {
        let mut private: Vec<IpAddr> = list
            .into_iter()
            .map(|(_, ip)| ip)
            .filter(|ip| is_private(*ip))
            .collect();
        private.sort_by_key(|ip| !matches!(ip, IpAddr::V4(v) if v.octets()[0] == 192));
        for ip in private {
            add(ip);
        }
    }
    out.truncate(MAX_ADDRS);
    out
}

/// The local address the OS picks to reach `target` (a UDP "connect" sends nothing).
fn route_to(target: &str) -> Option<IpAddr> {
    use std::net::ToSocketAddrs;
    let to = target.to_socket_addrs().ok()?.find(SocketAddr::is_ipv4)?;
    let sock = UdpSocket::bind("0.0.0.0:0").ok()?;
    sock.connect(to).ok()?;
    Some(sock.local_addr().ok()?.ip())
}

fn usable(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => {
            !(v.is_loopback() || v.is_link_local() || v.is_unspecified() || v.is_multicast())
        }
        IpAddr::V6(_) => false,
    }
}

fn is_private(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => {
            let o = v.octets();
            v.is_private() || (o[0] == 100 && (64..128).contains(&o[1]))
        }
        IpAddr::V6(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn offer() -> Offer {
        Offer {
            addrs: vec!["192.168.1.5".parse().unwrap(), "10.0.0.7".parse().unwrap()],
            port: 41234,
            key: [7; KEY_LEN],
            base_url: Some("https://es.example.com/".into()),
            username: Some("12345".into()),
            host_name: Some("دفتر ۲".into()),
        }
    }

    #[test]
    fn url_round_trips() {
        let o = offer();
        let url = o.url();
        assert!(url.starts_with("shenavar://pair?v=1&"));
        assert_eq!(Offer::parse(&url).unwrap(), o);
    }

    #[test]
    fn other_texts_are_not_offers() {
        assert!(matches!(
            Offer::parse("https://example.com"),
            Err(PairError::NotAnOffer)
        ));
        assert!(matches!(Offer::parse("hello"), Err(PairError::NotAnOffer)));
        assert!(matches!(
            Offer::parse("shenavar://pair?v=1&a=1.2.3.4&p=9"),
            Err(PairError::BadOffer)
        ));
        assert!(matches!(
            Offer::parse("shenavar://pair?v=2&a=1.2.3.4&p=9&k=AAAA"),
            Err(PairError::BadOffer)
        ));
    }

    #[test]
    fn an_older_phone_asks_for_no_link() {
        let h: Hello = serde_json::from_str(r#"{"device":"Pixel 9"}"#).unwrap();
        assert!(!h.link);
        // And an older desktop sends none.
        let c: Credentials =
            serde_json::from_str(r#"{"base_url":"a","username":"b","password":"c"}"#).unwrap();
        assert!(c.link.is_none());
    }

    #[test]
    fn debug_hides_the_secrets() {
        let o = format!("{:?}", offer());
        assert!(!o.contains("[7, 7"), "{o}");
        let c = Credentials {
            base_url: "x".into(),
            username: "u".into(),
            password: "hunter2".into(),
            settings: serde_json::Value::Null,
            link: Some(LinkOffer {
                key: "hunter3".into(),
                port: 1,
            }),
        };
        assert!(!format!("{c:?}").contains("hunter"));
    }

    #[test]
    fn a_sealed_message_opens_only_with_its_key_and_purpose() {
        let w = seal(&[1; KEY_LEN], AAD_HELLO, b"hi");
        assert_eq!(
            open(&[1; KEY_LEN], AAD_HELLO, &w).as_deref(),
            Some(&b"hi"[..])
        );
        assert!(open(&[2; KEY_LEN], AAD_HELLO, &w).is_none());
        assert!(open(&[1; KEY_LEN], AAD_CREDS, &w).is_none());
    }

    #[test]
    fn addresses_are_lan_ones() {
        for ip in lan_addrs(&[]) {
            assert!(usable(ip), "{ip}");
        }
    }
}
