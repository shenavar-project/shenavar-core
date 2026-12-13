//! Pulls punches and leaves from the provider, diffs them against the cache and reports changes.
//! The cache only changes after a fully successful fetch.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use domain::{ApprovalStatus, DateRange, Leave, Punch};
use provider::{AttendanceProvider, Credentials, ProviderError, Request, RequestId, Session};
use secrets::SecretStore;
use store::Store;
use tokio::sync::{Mutex, mpsc};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChangeEvent {
    PunchAdded(Punch),
    PunchRemoved(Punch),
    PunchStatusChanged { punch: Punch, from: ApprovalStatus },
    LeaveAdded(Leave),
    LeaveRemoved(Leave),
    LeaveStatusChanged { leave: Leave, from: ApprovalStatus },
}

#[derive(Debug, thiserror::Error)]
pub enum SyncError {
    #[error("not logged in")]
    NotLoggedIn,
    #[error(transparent)]
    Provider(#[from] ProviderError),
    #[error(transparent)]
    Store(#[from] store::StoreError),
    #[error(transparent)]
    Secrets(#[from] secrets::SecretError),
}

pub type Result<T> = std::result::Result<T, SyncError>;

pub struct Syncer {
    provider: Arc<dyn AttendanceProvider>,
    store: Store,
    secrets: Arc<dyn SecretStore>,
    username: String,
    session: Mutex<Option<Session>>,
    /// When the stored password logs in again (the session ended) and the system says the user is
    /// signed in elsewhere, end that other session instead of failing: the user's standing choice
    /// (`Config::close_other_session`). Off unless set.
    close_other: AtomicBool,
}

impl Syncer {
    pub fn new(
        provider: Arc<dyn AttendanceProvider>,
        store: Store,
        secrets: Arc<dyn SecretStore>,
        username: &str,
    ) -> Self {
        Syncer {
            provider,
            store,
            secrets,
            username: username.into(),
            session: Mutex::new(None),
            close_other: AtomicBool::new(false),
        }
    }

    /// The user's choice to end their session elsewhere when this one has to log in again.
    pub fn with_close_other_session(self, on: bool) -> Self {
        self.set_close_other_session(on);
        self
    }

    pub fn set_close_other_session(&self, on: bool) {
        self.close_other.store(on, Ordering::Relaxed);
    }

    fn account(&self) -> String {
        format!("elmo:{}", self.username)
    }

    /// Logs in and, only on success, keeps the password in the secret store.
    pub async fn login(&self, password: &str) -> Result<Session> {
        self.login_with(password, false).await
    }

    /// `force`: end the user's session elsewhere (the new system allows one), after they
    /// confirmed it. A background login does it only if the user chose so once for all
    /// (`with_close_other_session`).
    pub async fn login_with(&self, password: &str, force: bool) -> Result<Session> {
        let session = self
            .provider
            .login(&Credentials {
                force,
                ..Credentials::new(&self.username, password)
            })
            .await?;
        self.secrets.set(&self.account(), password)?;
        *self.session.lock().await = Some(session.clone());
        Ok(session)
    }

    /// A password is stored, so syncing can log in by itself.
    pub fn has_credentials(&self) -> Result<bool> {
        Ok(self.secrets.get(&self.account())?.is_some())
    }

    /// The stored password, to hand to the user's phone when they pair it with a QR code
    /// (`app-core`'s pairing, sealed for that phone); nothing else reads it out of the store.
    pub fn stored_password(&self) -> Result<Option<String>> {
        Ok(self.secrets.get(&self.account())?)
    }

    /// Forgets the session and the stored password.
    pub async fn logout(&self) -> Result<()> {
        *self.session.lock().await = None;
        self.secrets.delete(&self.account())?;
        Ok(())
    }

    async fn session(&self, fresh: bool) -> Result<Session> {
        let mut guard = self.session.lock().await;
        if !fresh && let Some(s) = guard.as_ref() {
            return Ok(s.clone());
        }
        let password = self
            .secrets
            .get(&self.account())?
            .ok_or(SyncError::NotLoggedIn)?;
        let s = match self
            .provider
            .login(&Credentials {
                force: self.close_other.load(Ordering::Relaxed),
                ..Credentials::new(&self.username, password)
            })
            .await
        {
            Ok(s) => s,
            // Every retry with it would be another failed login at the server; wait for the
            // user to log in again instead.
            Err(e @ ProviderError::InvalidCredentials) => {
                tracing::warn!("stored password rejected; forgetting it");
                self.secrets.delete(&self.account())?;
                return Err(e.into());
            }
            Err(e) => return Err(e.into()),
        };
        *guard = Some(s.clone());
        Ok(s)
    }

    /// Runs `call` with the current session, logging in again once if it has expired.
    /// Also for provider reads beyond the trait (work calendar, daily results).
    pub async fn with_session<T, F, Fut>(&self, call: F) -> Result<T>
    where
        F: Fn(Session) -> Fut,
        Fut: Future<Output = provider::Result<T>>,
    {
        match call(self.session(false).await?).await {
            Err(ProviderError::SessionExpired) => {
                tracing::info!("session expired; logging in again");
                Ok(call(self.session(true).await?).await?)
            }
            other => Ok(other?),
        }
    }

    pub async fn submit(&self, req: Request) -> Result<RequestId> {
        self.with_session(|s| {
            let req = req.clone();
            async move { self.provider.submit(&s, req).await }
        })
        .await
    }

    pub async fn sync(&self, range: DateRange) -> Result<Vec<ChangeEvent>> {
        let punches = self
            .with_session(|s| async move { self.provider.punches(&s, range).await })
            .await?;
        let leaves = self
            .with_session(|s| async move { self.provider.leaves(&s, range).await })
            .await?;

        let old_punches = self.store.punches(range).await?;
        let old_leaves = self.store.leaves(range).await?;
        let mut changes = diff_punches(&old_punches, &punches);
        changes.extend(diff_leaves(&old_leaves, &leaves));

        self.store.replace_range(range, &punches, &leaves).await?;
        self.store.add_synced(range).await?;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64);
        self.store.set_last_sync(now).await?;
        tracing::debug!(changes = changes.len(), "synced");
        Ok(changes)
    }
}

fn diff_punches(old: &[Punch], new: &[Punch]) -> Vec<ChangeEvent> {
    let key = |p: &Punch| (p.date, p.at, p.kind);
    let old_by: HashMap<_, &Punch> = old.iter().map(|p| (key(p), p)).collect();
    let new_by: HashMap<_, &Punch> = new.iter().map(|p| (key(p), p)).collect();
    let mut out = Vec::new();
    for p in new {
        match old_by.get(&key(p)) {
            None => out.push(ChangeEvent::PunchAdded(*p)),
            Some(o) if o.status != p.status => out.push(ChangeEvent::PunchStatusChanged {
                punch: *p,
                from: o.status,
            }),
            Some(_) => {}
        }
    }
    out.extend(
        old.iter()
            .filter(|p| !new_by.contains_key(&key(p)))
            .map(|p| ChangeEvent::PunchRemoved(*p)),
    );
    out
}

fn diff_leaves(old: &[Leave], new: &[Leave]) -> Vec<ChangeEvent> {
    let old_by: HashMap<&str, &Leave> = old.iter().map(|l| (l.id.as_str(), l)).collect();
    let new_ids: Vec<&str> = new.iter().map(|l| l.id.as_str()).collect();
    let mut out = Vec::new();
    for l in new {
        match old_by.get(l.id.as_str()) {
            None => out.push(ChangeEvent::LeaveAdded(l.clone())),
            Some(o) if o.status != l.status => out.push(ChangeEvent::LeaveStatusChanged {
                leave: l.clone(),
                from: o.status,
            }),
            Some(_) => {}
        }
    }
    out.extend(
        old.iter()
            .filter(|l| !new_ids.contains(&l.id.as_str()))
            .map(|l| ChangeEvent::LeaveRemoved(l.clone())),
    );
    out
}

/// Syncs `range()` now and then every `every`. After a failure it retries sooner (30 s,
/// doubling, capped at `every`). Stops when the receiver is dropped.
pub fn spawn_polling(
    syncer: Arc<Syncer>,
    every: Duration,
    range: impl Fn() -> DateRange + Send + 'static,
) -> mpsc::Receiver<Result<Vec<ChangeEvent>>> {
    let (tx, rx) = mpsc::channel(8);
    tokio::spawn(async move {
        let mut backoff = Duration::from_secs(30);
        loop {
            let result = syncer.sync(range()).await;
            let wait = if result.is_ok() {
                backoff = Duration::from_secs(30);
                every
            } else {
                let w = backoff.min(every);
                backoff = (backoff * 2).min(every);
                w
            };
            if tx.send(result).await.is_err() {
                break;
            }
            tokio::time::sleep(wait).await;
        }
    });
    rx
}

#[cfg(test)]
mod tests {
    use super::*;
    use domain::{Date, Minutes, PunchKind, PunchSource};

    fn p(h: i32, status: ApprovalStatus) -> Punch {
        Punch {
            date: Date::from_jalali(1405, 7, 1).unwrap(),
            at: Minutes::hm(h, 0),
            kind: PunchKind::In,
            status,
            source: PunchSource::Device,
        }
    }

    #[test]
    fn punch_diff() {
        let old = [
            p(8, ApprovalStatus::Pending),
            p(9, ApprovalStatus::Approved),
        ];
        let new = [
            p(8, ApprovalStatus::Approved),
            p(10, ApprovalStatus::Approved),
        ];
        let d = diff_punches(&old, &new);
        assert_eq!(
            d,
            vec![
                ChangeEvent::PunchStatusChanged {
                    punch: new[0],
                    from: ApprovalStatus::Pending
                },
                ChangeEvent::PunchAdded(new[1]),
                ChangeEvent::PunchRemoved(old[1]),
            ]
        );
    }
}
