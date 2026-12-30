//! The phone and the desktop keeping the same notes, over the LAN (asked 1405/10/08; what crosses, who may and
//! how they find each other: `docs/superpowers/specs/2026-12-29-lan-sync-design.md`). A pairing code links them.
//! The desktop listens while a phone is linked (`links_open`), the phone asks (`link_sync`), and one exchange
//! carries both directions. Never logged: a key, a note, an address.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use domain::Date;
use dto::{LinkDto, LinkProblem, LinksDto};
use pair::PairError;
use pair::link::{self, LinkKey, Listener};
use serde::{Deserialize, Serialize};
use store::{Kept, KeptDay, Ties};

use crate::service::{AppCore, AppError, Result};

/// The secret store's entry for the keys; not a username, which has no space.
const SECRET: &str = "linked devices";
/// Devices linked at once. One more takes the place of the one not heard from the longest.
const MOST: usize = 8;
/// How long an address may take to answer, and how long the network is asked.
const CONNECT: Duration = Duration::from_millis(1500);
const FIND: Duration = Duration::from_millis(1200);
/// Addresses remembered for each desktop: at the office, at home.
const ADDRS: usize = 6;

/// A linked device. The key is in the secret store, the rest in the cache (`LinkNote`).
#[derive(Clone)]
struct Link {
    key: LinkKey,
    note: LinkNote,
    problem: Option<LinkProblem>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct LinkNote {
    id: String,
    #[serde(default)]
    name: Option<String>,
    /// Where it last answered, the latest first (the phone's side).
    #[serde(default)]
    addrs: Vec<SocketAddr>,
    /// The last exchange, Unix seconds.
    #[serde(default)]
    last: Option<i64>,
}

#[derive(Default)]
struct Inner {
    me: Weak<AppCore>,
    listens: bool,
    task: Option<tokio::task::AbortHandle>,
    port: Option<u16>,
    all: Vec<Link>,
    /// The key inside the code on screen: good from the moment a phone reads it.
    offered: Option<Link>,
}

#[derive(Default)]
pub(crate) struct Links {
    inner: Arc<Mutex<Inner>>,
    changed: Arc<tokio::sync::Notify>,
    /// One exchange at a time.
    busy: tokio::sync::Mutex<()>,
}

/// What the phone says. The answer has the same days back, or why not.
#[derive(Serialize, Deserialize)]
struct Ask {
    v: u32,
    base_url: String,
    username: String,
    #[serde(default)]
    device: Option<String>,
    #[serde(default)]
    days: serde_json::Value,
}

#[derive(Default, Serialize, Deserialize)]
struct Answer {
    v: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    refused: Option<String>,
    #[serde(default)]
    days: serde_json::Value,
}

const OTHER_ACCOUNT: &str = "account";

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or_default()
}

/// A name another device gave itself, fit to show.
fn shown(name: &str) -> Option<String> {
    let n: String = name
        .chars()
        .filter(|c| !c.is_control())
        .take(60)
        .collect::<String>()
        .trim()
        .to_owned();
    (!n.is_empty()).then_some(n)
}

/// The same system, however its address was typed.
fn same_system(a: &str, b: &str) -> bool {
    let of = |s: &str| {
        let u = url::Url::parse(s).ok()?;
        Some((u.host_str()?.to_lowercase(), u.port_or_known_default()))
    };
    of(a).is_some() && of(a) == of(b)
}

/// Whether a day from another device is one this one could have written.
fn sane(d: &KeptDay) -> bool {
    match &d.is {
        Kept::Note(Some(t)) => !t.trim().is_empty() && t.chars().count() <= 4 * dto::DAY_NOTE_MAX,
        Kept::Arrived(Some(at)) | Kept::Left(Some(at)) => (0..1440).contains(&at.0),
        _ => true,
    }
}

impl Links {
    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().expect("not poisoned")
    }

    pub(crate) fn owner(&self) -> Weak<AppCore> {
        self.lock().me.clone()
    }

    /// Stops listening once no phone is linked and no code is shown.
    fn settle(&self) {
        let mut i = self.lock();
        if i.all.is_empty() && i.offered.is_none() {
            if let Some(t) = i.task.take() {
                t.abort();
            }
            i.port = None;
        }
    }

    /// The code is off the screen: its key is worth nothing unless a phone took it.
    pub(crate) fn withdraw(&self) {
        self.lock().offered = None;
        self.settle();
    }

    fn dto(&self, changed: Vec<Date>) -> LinksDto {
        LinksDto {
            version: dto::DTO_VERSION,
            links: self
                .lock()
                .all
                .iter()
                .map(|l| LinkDto {
                    id: l.note.id.clone(),
                    name: l.note.name.clone(),
                    last: l.note.last,
                    problem: l.problem,
                })
                .collect(),
            changed,
        }
    }
}

impl AppCore {
    /// Reads the linked devices, and listens for the phones if `listen` (the desktop). Once, after `open`.
    pub async fn links_open(self: &Arc<Self>, listen: bool) {
        let keys: BTreeMap<String, String> = match self.secrets.get(SECRET) {
            Ok(s) => s
                .and_then(|s| serde_json::from_str(&s).ok())
                .unwrap_or_default(),
            Err(e) => {
                tracing::warn!(error = %e, "links: the keys can't be read");
                BTreeMap::new()
            }
        };
        let notes: Vec<LinkNote> = match self.store.links().await {
            Ok(Some(s)) => serde_json::from_str(&s).unwrap_or_default(),
            _ => Vec::new(),
        };
        let all = keys
            .into_iter()
            .filter_map(|(id, key)| {
                let key = LinkKey::try_from(B64.decode(key).ok()?).ok()?;
                let note = notes.iter().find(|n| n.id == id).cloned();
                Some(Link {
                    key,
                    note: note.unwrap_or(LinkNote {
                        id,
                        ..LinkNote::default()
                    }),
                    problem: None,
                })
            })
            .collect::<Vec<_>>();
        let any = !all.is_empty();
        {
            let mut i = self.links.lock();
            i.me = Arc::downgrade(self);
            i.listens = listen;
            i.all = all;
        }
        if any {
            self.listen().await;
        }
    }

    /// Waits until a phone brought something new, for the window to show it.
    pub async fn link_changed(&self) {
        self.links.changed.notified().await
    }

    pub fn links(&self) -> LinksDto {
        self.links.dto(Vec::new())
    }

    /// Starts listening, unless it does already. The port, or `None` on a phone or when nothing can listen.
    async fn listen(&self) -> Option<u16> {
        let me = {
            let i = self.links.lock();
            if !i.listens || i.port.is_some() {
                return i.port;
            }
            i.me.clone()
        };
        let listener = match Listener::bind().await {
            Ok(l) => l,
            Err(e) => {
                tracing::warn!(error = %e, "links: can't listen");
                return None;
            }
        };
        let port = listener.port();
        let inner = self.links.inner.clone();
        let keys = move || {
            let i = inner.lock().expect("not poisoned");
            i.all.iter().chain(&i.offered).map(|l| l.key).collect()
        };
        let mut i = self.links.lock();
        if i.port.is_some() {
            return i.port;
        }
        let task = tokio::spawn(listener.serve(keys, move |key, _, body| {
            let me = me.clone();
            async move { me.upgrade()?.answer(key, &body).await }
        }));
        i.task = Some(task.abort_handle());
        i.port = Some(port);
        tracing::info!(port, "links: listening");
        Some(port)
    }

    /// A key for the code about to be shown, and the port it is good at.
    pub(crate) async fn link_offer(&self) -> Option<pair::LinkOffer> {
        self.links.lock().me.upgrade()?;
        let link = Link {
            key: link::new_key(),
            note: LinkNote {
                id: B64.encode(&link::new_key()[..8]),
                ..LinkNote::default()
            },
            problem: None,
        };
        let key = link.key;
        self.links.lock().offered = Some(link);
        let Some(port) = self.listen().await else {
            self.links.withdraw();
            return None;
        };
        Some(pair::LinkOffer {
            key: B64.encode(key),
            port,
        })
    }

    /// A phone took the code's key: it is linked from now on. An older link of the same name is this
    /// phone's too, from before it was signed out or installed again.
    pub(crate) async fn link_taken(&self, device: Option<&str>) -> Result<()> {
        let Some(mut link) = self.links.lock().offered.take() else {
            return Ok(());
        };
        link.note.name = device.and_then(shown);
        self.link_keep(link).await
    }

    async fn link_keep(&self, link: Link) -> Result<()> {
        {
            let mut i = self.links.lock();
            i.all
                .retain(|l| l.note.name.is_none() || l.note.name != link.note.name);
            i.all.push(link);
            if i.all.len() > MOST {
                let oldest = (0..i.all.len() - 1).min_by_key(|&n| i.all[n].note.last);
                i.all.remove(oldest.unwrap_or(0));
            }
        }
        tracing::info!(linked = self.links.lock().all.len(), "links: linked");
        self.links_save(true).await?;
        self.links.changed.notify_one();
        Ok(())
    }

    /// Writes the devices down: the keys (`keys`) only when one came or went.
    async fn links_save(&self, keys: bool) -> Result<()> {
        let all = self.links.lock().all.clone();
        if keys {
            let map: BTreeMap<_, _> = all
                .iter()
                .map(|l| (l.note.id.clone(), B64.encode(l.key)))
                .collect();
            if map.is_empty() {
                self.secrets.delete(SECRET)?;
            } else {
                let text = serde_json::to_string(&map).expect("a map of texts");
                self.secrets.set(SECRET, &text)?;
            }
        }
        let notes: Vec<_> = all.into_iter().map(|l| l.note).collect();
        let text = serde_json::to_string(&notes).expect("plain values");
        Ok(self.store.set_links(&text).await?)
    }

    /// Ends one link on this side. The other finds out when it next asks.
    pub async fn unlink(&self, id: &str) -> Result<LinksDto> {
        self.links.lock().all.retain(|l| l.note.id != id);
        self.links_save(true).await?;
        self.links.settle();
        Ok(self.links())
    }

    /// Signing out: nothing is linked, and nothing listens.
    pub(crate) fn links_forget(&self) -> Result<()> {
        {
            let mut i = self.links.lock();
            i.all.clear();
            i.offered = None;
        }
        self.links.settle();
        Ok(self.secrets.delete(SECRET)?)
    }

    /// The phone's side of a code while it is signed in already: takes the link and nothing else, and
    /// exchanges at once. Refused when the desktop is signed in as someone else.
    pub async fn link_join(&self, text: &str, device: &str) -> Result<LinksDto> {
        let offer = pair::Offer::parse(text)?;
        let creds = pair::join(&offer, device, Duration::from_secs(5)).await?;
        let config = self.config().await;
        let base_url = crate::pairing::full_url(&creds.base_url);
        if config.username.as_deref() != Some(creds.username.as_str())
            || !same_system(&config.base_url, &base_url)
        {
            return Err(AppError::BadRequest(
                text::errors::core::LINK_OTHER_ACCOUNT.into(),
            ));
        }
        let Some(link) = creds.link else {
            return Err(AppError::BadRequest(
                text::errors::core::LINK_TOO_OLD.into(),
            ));
        };
        self.link_from(&link, &offer).await?;
        self.link_sync(device).await
    }

    /// Keeps the link a code brought, at the addresses the code had.
    pub(crate) async fn link_from(&self, l: &pair::LinkOffer, offer: &pair::Offer) -> Result<()> {
        let key = B64
            .decode(&l.key)
            .ok()
            .and_then(|k| LinkKey::try_from(k).ok());
        let key = key.ok_or(PairError::Protocol)?;
        let addrs = offer.addrs.iter().map(|ip| SocketAddr::new(*ip, l.port));
        self.link_add(key, offer.host_name.as_deref(), addrs.collect())
            .await
    }

    /// Links a device whose key is known already. Tests link two cores with it.
    #[doc(hidden)]
    pub async fn link_add(
        &self,
        key: LinkKey,
        name: Option<&str>,
        addrs: Vec<SocketAddr>,
    ) -> Result<()> {
        let id = B64.encode(&link::new_key()[..8]);
        self.link_keep(Link {
            key,
            note: LinkNote {
                id,
                name: name.and_then(shown),
                addrs,
                last: None,
            },
            problem: None,
        })
        .await?;
        self.listen().await;
        Ok(())
    }

    /// Where this desktop listens.
    #[doc(hidden)]
    pub fn link_port(&self) -> Option<u16> {
        self.links.lock().port
    }

    /// The phone's side: exchanges with every linked desktop that is on this network. A desktop that isn't
    /// is no error; what became of each is in the answer, and the days that changed here.
    pub async fn link_sync(&self, device: &str) -> Result<LinksDto> {
        let _one = self.links.busy.lock().await;
        let links = self.links.lock().all.clone();
        let config = self.config().await;
        let Some(username) = config.username.clone() else {
            return Ok(self.links());
        };
        let mut changed = Vec::new();
        for l in links {
            let ask = Ask {
                v: 1,
                base_url: config.base_url.clone(),
                username: username.clone(),
                device: shown(device),
                days: serde_json::to_value(self.kept().await?).unwrap_or_default(),
            };
            let body = serde_json::to_vec(&ask).expect("plain values");
            let r = exchange(&l, &body).await;
            let problem = match &r {
                Ok((_, a)) if a.refused.is_some() => Some(LinkProblem::OtherAccount),
                Ok(_) => None,
                Err(PairError::Refused) => Some(LinkProblem::Unlinked),
                Err(_) => Some(LinkProblem::Unreachable),
            };
            if let (Ok((_, answer)), None) = (&r, problem) {
                let days = store::kept_from_json(answer.days.clone());
                changed.extend(self.take_kept(days, Ties::Theirs).await?);
            }
            {
                let mut i = self.links.lock();
                let Some(mine) = i.all.iter_mut().find(|x| x.note.id == l.note.id) else {
                    continue;
                };
                mine.problem = problem;
                if let Ok((from, _)) = &r {
                    mine.note.addrs.retain(|a| a != from);
                    mine.note.addrs.insert(0, *from);
                    mine.note.addrs.truncate(ADDRS);
                    if problem.is_none() {
                        mine.note.last = Some(now_secs());
                    }
                }
            }
            tracing::info!(?problem, "links: asked");
        }
        self.links_save(false).await?;
        changed.sort();
        changed.dedup();
        Ok(self.links.dto(changed))
    }

    /// The desktop's side of one exchange.
    async fn answer(&self, key: LinkKey, body: &[u8]) -> Option<Vec<u8>> {
        let ask: Ask = serde_json::from_slice(body).ok()?;
        if self
            .links
            .lock()
            .offered
            .as_ref()
            .is_some_and(|l| l.key == key)
        {
            self.link_taken(ask.device.as_deref()).await.ok()?;
        }
        let config = self.config().await;
        let same = config.username.as_deref() == Some(ask.username.as_str())
            && same_system(&config.base_url, &ask.base_url);
        let answer = if same {
            let _one = self.links.busy.lock().await;
            let days = store::kept_from_json(ask.days);
            let changed = match self.take_kept(days, Ties::Mine).await {
                Ok(c) => c,
                Err(e) => {
                    tracing::warn!(error = %e, "links: the days couldn't be kept");
                    return None;
                }
            };
            {
                let mut i = self.links.lock();
                let l = i.all.iter_mut().find(|l| l.key == key)?;
                l.note.last = Some(now_secs());
                if let Some(n) = ask.device.as_deref().and_then(shown) {
                    l.note.name = Some(n);
                }
            }
            self.links_save(false).await.ok()?;
            tracing::info!(changed = changed.len(), "links: answered");
            if !changed.is_empty() {
                self.links.changed.notify_one();
            }
            Answer {
                v: 1,
                refused: None,
                days: serde_json::to_value(self.kept().await.ok()?).ok()?,
            }
        } else {
            Answer {
                v: 1,
                refused: Some(OTHER_ACCOUNT.into()),
                ..Answer::default()
            }
        };
        serde_json::to_vec(&answer).ok()
    }

    /// Everything the user keeps about days, the remote marks of the config with it.
    async fn kept(&self) -> Result<Vec<KeptDay>> {
        let mut out = self.store.kept().await?;
        let config = self.config.read().await;
        let marks = crate::service::remote_marks(&config);
        let mut at: BTreeMap<Date, i64> = marks.keys().map(|d| (*d, 0)).collect();
        at.extend(self.store.remote_stamps().await?);
        out.extend(at.into_iter().map(|(date, at)| KeptDay {
            date,
            at,
            is: Kept::Remote(marks.get(&date).copied()),
        }));
        Ok(out)
    }

    /// Takes what the other device changed since; answers the days that are different now.
    async fn take_kept(&self, mut theirs: Vec<KeptDay>, ties: Ties) -> Result<Vec<Date>> {
        theirs.retain(sane);
        let mut changed = self.store.take(&theirs, ties).await?;
        // The config is written before the stamps: a stop in between only makes the same days come again.
        let mut config = self.config.write().await;
        let mut marks = crate::service::remote_marks(&config);
        let stamps: BTreeMap<Date, i64> = self.store.remote_stamps().await?.into_iter().collect();
        let mut stamped = Vec::new();
        let mut set = Vec::new();
        for d in &theirs {
            let Kept::Remote(theirs) = d.is else { continue };
            let (have, mine) = (marks.get(&d.date).copied(), stamps.get(&d.date).copied());
            if have != theirs {
                if !store::theirs_wins(mine, have.is_none(), d.at, ties) {
                    continue;
                }
                match theirs {
                    Some(remote) => marks.insert(d.date, remote),
                    None => marks.remove(&d.date),
                };
                set.push(d.date);
            }
            if d.at > mine.unwrap_or_default() {
                stamped.push((d.date, d.at));
            }
        }
        if !set.is_empty() {
            crate::service::set_remote_marks(&mut config, &marks);
            config.save(&self.paths.config)?;
        }
        self.store.stamp_remote(&stamped).await?;
        drop(config);
        changed.extend(set);
        changed.sort();
        changed.dedup();
        Ok(changed)
    }
}

/// One question to one desktop: where it last was, else wherever the network says it is.
async fn exchange(l: &Link, body: &[u8]) -> pair::Result<(SocketAddr, Answer)> {
    let mut r = link::ask(&l.note.addrs, &l.key, body, CONNECT).await;
    if !matches!(r, Ok(_) | Err(PairError::Refused)) {
        let found = link::find(&l.key, FIND).await;
        if !found.is_empty() {
            r = link::ask(&found, &l.key, body, CONNECT).await;
        }
    }
    let (from, body) = r?;
    let answer = serde_json::from_slice(&body).map_err(|_| PairError::Protocol)?;
    Ok((from, answer))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_system_however_it_is_written() {
        assert!(same_system(
            "https://es.example.com",
            "https://ES.example.com/"
        ));
        assert!(same_system(
            "https://es.example.com:443/",
            "https://es.example.com"
        ));
        assert!(!same_system(
            "https://es.example.com",
            "https://es2.example.com"
        ));
        assert!(!same_system("http://10.0.0.5:8080", "http://10.0.0.5"));
        assert!(!same_system("", ""));
    }

    #[test]
    fn a_strange_day_is_left_out() {
        let day = |is| KeptDay {
            date: Date::from_jalali(1405, 7, 1).unwrap(),
            at: 1,
            is,
        };
        let at = |m| Some(domain::Minutes(m));
        assert!(sane(&day(Kept::Note(Some("نوبت".into())))));
        assert!(sane(&day(Kept::Note(None))));
        assert!(!sane(&day(Kept::Note(Some(" ".into())))));
        assert!(!sane(&day(Kept::Note(Some("x".repeat(9000))))));
        assert!(!sane(&day(Kept::Arrived(at(1440)))));
        assert!(!sane(&day(Kept::Left(at(-1)))));
        assert!(sane(&day(Kept::Arrived(at(480)))));
        assert!(sane(&day(Kept::Left(None))));
    }
}
