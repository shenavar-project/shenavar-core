//! Signing the user's phone in with a QR code (asked 1405/09/17). The desktop shows a one-time code
//! (`pair_start`) and listens on the LAN until one phone has taken it, it expires, or wrong attempts
//! end it (`pair` crate); the phone reads it and signs in by itself (`pair_join`). What crosses is the
//! system's address, the username, the stored password and the settings that change the figures, so
//! the phone counts exactly as the desktop does. Never logged: the code, its key, the password.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use dto::{PairOfferDto, PairState, PairStatusDto, StatusDto};
use pair::{Credentials, Offer, PairError};

use crate::service::{AppCore, AppError, Result};

/// How long a code stands.
pub const OFFER_SECONDS: u32 = 120;
/// How long the phone waits for each of the desktop's addresses.
const JOIN_TIMEOUT: Duration = Duration::from_secs(5);

/// The config fields the phone takes over: what decides its figures and how it signs in. Each is
/// copied as it is (the same `Config` on both ends); one the desktop leaves unset is unset on the
/// phone too.
const SHARED: &[&str] = &[
    "system",
    "accept_invalid_certs",
    "close_other_session",
    "period_start_day",
    "remote_weekdays",
    "remote_dates",
    "office_dates",
    "policy",
    "quick_entry",
    "quick_exit",
    "request_reason",
    "remote_as_mission",
    "women_day",
    "utc_offset_minutes",
];

#[derive(Default)]
struct Inner {
    task: Option<tokio::task::AbortHandle>,
    state: Option<PairState>,
    device: Option<String>,
    deadline: Option<std::time::Instant>,
    message: Option<String>,
}

/// The code on screen, if any, and where it stands.
#[derive(Default, Clone)]
pub struct Pairing(Arc<Mutex<Inner>>);

impl Pairing {
    fn stop(&self) {
        let mut i = self.0.lock().expect("not poisoned");
        if let Some(t) = i.task.take() {
            t.abort();
        }
        *i = Inner::default();
    }

    fn status(&self) -> PairStatusDto {
        let i = self.0.lock().expect("not poisoned");
        let left = i
            .deadline
            .map(|d| {
                d.saturating_duration_since(std::time::Instant::now())
                    .as_secs() as u32
            })
            .unwrap_or(0);
        PairStatusDto {
            version: dto::DTO_VERSION,
            state: i.state.unwrap_or(PairState::Idle),
            device: i.device.clone(),
            seconds_left: if i.state == Some(PairState::Waiting) {
                left
            } else {
                0
            },
            message: i.message.clone(),
        }
    }
}

impl From<PairError> for AppError {
    fn from(e: PairError) -> Self {
        AppError::Pair(e)
    }
}

/// The address as the code shows it: without `https://` and a trailing slash, to keep it small.
fn short_url(base_url: &str) -> String {
    base_url
        .strip_prefix("https://")
        .unwrap_or(base_url)
        .trim_end_matches('/')
        .to_owned()
}

/// The phone takes `short_url`'s form back.
pub(crate) fn full_url(s: &str) -> String {
    if s.contains("://") {
        s.to_owned()
    } else {
        format!("https://{s}")
    }
}

fn host_name() -> Option<String> {
    let n = gethostname::gethostname()
        .to_string_lossy()
        .trim()
        .to_owned();
    (!n.is_empty()).then(|| n.chars().take(40).collect())
}

impl AppCore {
    /// Shows a new code (ending any other): the user must be signed in with the password stored.
    pub async fn pair_start(&self) -> Result<PairOfferDto> {
        let acct = self.account().await?;
        let password = acct
            .syncer
            .stored_password()?
            .ok_or_else(|| AppError::BadRequest(text::errors::core::NO_PASSWORD.into()))?;
        let config = self.config().await;
        let username = config.username.clone().ok_or(AppError::NotLoggedIn)?;
        let creds = Credentials {
            base_url: config.base_url.clone(),
            username: username.clone(),
            password,
            settings: shared_settings(&config),
            link: None,
        };
        self.pair_stop();
        let host = pair::Host::bind().await?;
        let server = url::Url::parse(&config.base_url)
            .ok()
            .and_then(|u| Some(format!("{}:{}", u.host_str()?, u.port_or_known_default()?)));
        let addrs = tokio::task::spawn_blocking(move || {
            let toward: Vec<&str> = server.as_deref().into_iter().collect();
            pair::lan_addrs(&toward)
        })
        .await
        .unwrap_or_default();
        if addrs.is_empty() {
            return Err(AppError::BadRequest(text::errors::core::NO_NETWORK.into()));
        }
        let name = host_name();
        let offer = host.offer(
            addrs.clone(),
            Some(short_url(&config.base_url)),
            Some(username),
            name.clone(),
        );
        let url = offer.url();
        let svg = pair::qr_svg(&url, 280)
            .ok_or_else(|| AppError::BadRequest(text::errors::core::NO_CODE.into()))?;
        let port = offer.port;

        let creds = Credentials {
            link: self.link_offer().await,
            ..creds
        };
        let deadline = std::time::Instant::now() + Duration::from_secs(OFFER_SECONDS.into());
        let core = self.links.owner();
        let state = self.pairing.clone();
        let task = tokio::spawn(async move {
            let r = host
                .serve(&creds, tokio::time::Instant::from_std(deadline))
                .await;
            if let Some(core) = core.upgrade() {
                if let Ok(j) = &r
                    && j.linked
                    && let Err(e) = core.link_taken(Some(&j.device)).await
                {
                    tracing::warn!(error = %e, "links: the phone couldn't be kept");
                }
                core.links.withdraw();
            }
            let mut i = state.0.lock().expect("not poisoned");
            i.task = None;
            match r {
                Ok(joined) => {
                    tracing::info!(device = %joined.device, "pairing: a phone signed in");
                    i.state = Some(PairState::Joined);
                    i.device = Some(joined.device);
                }
                Err(PairError::Expired) => i.state = Some(PairState::Expired),
                Err(e) => {
                    tracing::warn!(error = %e, "pairing ended");
                    i.state = Some(PairState::Failed);
                    i.message = Some(e.to_string());
                }
            }
        });
        {
            let mut i = self.pairing.0.lock().expect("not poisoned");
            i.task = Some(task.abort_handle());
            i.state = Some(PairState::Waiting);
            i.deadline = Some(deadline);
        }
        tracing::info!(addrs = addrs.len(), port, "pairing: code shown");
        Ok(PairOfferDto {
            version: dto::DTO_VERSION,
            svg,
            url,
            addrs: addrs.iter().map(ToString::to_string).collect(),
            port,
            expires_in: OFFER_SECONDS,
            host_name: name,
        })
    }

    pub fn pair_status(&self) -> PairStatusDto {
        self.pairing.status()
    }

    /// Takes the code off: the desktop stops listening.
    pub fn pair_stop(&self) {
        self.pairing.stop();
        self.links.withdraw();
    }

    /// The phone's side: reads the code, gets the credentials from the desktop, takes over its
    /// settings and signs in (which checks the password with the system, as a typed login does).
    /// When no address answers the error is `PairUnreachable`; the phone then shows the form with
    /// the code's address and username filled in. It ends the user's other session on the new
    /// system without asking, whatever `close_other_session` says: scanning is the user asking for
    /// this phone to be signed in, the code is spent once read (nothing to answer a question with),
    /// and the session it ends is most likely the desktop's own, which signs in again by itself.
    pub async fn pair_join(&self, text: &str, device: &str) -> Result<StatusDto> {
        let offer = Offer::parse(text)?;
        let creds = pair::join(&offer, device, JOIN_TIMEOUT).await?;
        tracing::info!("pairing: credentials received");
        self.set_base_url(&full_url(&creds.base_url)).await?;
        self.adopt_settings(&creds.settings).await?;
        let status = self
            .login_with(&creds.username, &creds.password, true)
            .await?;
        // Signed in is what was asked for: the notes come now if they can, else the next time.
        if let Some(link) = &creds.link {
            let kept = match self.link_from(link, &offer).await {
                Ok(()) => self.link_sync(device).await.map(|_| ()),
                e => e,
            };
            if let Err(e) = kept {
                tracing::warn!(error = %e, "links: not linked with the code");
            }
        }
        Ok(status)
    }

    /// What the code says without connecting (the form's fallback): its address and username.
    pub fn pair_peek(text: &str) -> Result<(Option<String>, Option<String>, Option<String>)> {
        let o = Offer::parse(text)?;
        Ok((o.base_url.as_deref().map(full_url), o.username, o.host_name))
    }

    async fn adopt_settings(&self, shared: &serde_json::Value) -> Result<()> {
        let Some(shared) = shared.as_object() else {
            return Ok(());
        };
        let mut config = self.config.write().await;
        let mut mine =
            serde_json::to_value(&*config).map_err(|e| AppError::BadRequest(e.to_string()))?;
        let fields = mine.as_object_mut().expect("config is a table");
        for key in SHARED {
            match shared.get(*key) {
                Some(v) => {
                    fields.insert((*key).to_owned(), v.clone());
                }
                None => {
                    fields.remove(*key);
                }
            }
        }
        let next: store::Config =
            serde_json::from_value(mine).map_err(|e| AppError::BadRequest(e.to_string()))?;
        *config = next;
        config.save(&self.paths.config)?;
        self.set_offset(config.utc_offset_minutes);
        Ok(())
    }
}

fn shared_settings(config: &store::Config) -> serde_json::Value {
    let all = serde_json::to_value(config).unwrap_or_default();
    let mut out = serde_json::Map::new();
    if let Some(all) = all.as_object() {
        for key in SHARED {
            if let Some(v) = all.get(*key) {
                out.insert((*key).to_owned(), v.clone());
            }
        }
    }
    serde_json::Value::Object(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_code_keeps_the_address_short() {
        assert_eq!(short_url("https://es.example.com/"), "es.example.com");
        assert_eq!(full_url("es.example.com"), "https://es.example.com");
        assert_eq!(full_url("http://127.0.0.1:8787"), "http://127.0.0.1:8787");
        assert_eq!(short_url("http://127.0.0.1:8787"), "http://127.0.0.1:8787");
    }

    #[test]
    fn only_the_shared_fields_cross() {
        let c = store::Config {
            period_start_day: 21,
            diagnostics_email: "me@example.com".into(),
            ..store::Config::default()
        };
        let s = shared_settings(&c);
        assert_eq!(s["period_start_day"], 21);
        assert!(s.get("diagnostics_email").is_none());
        assert!(s.get("username").is_none());
        assert!(s.get("base_url").is_none());
    }
}
