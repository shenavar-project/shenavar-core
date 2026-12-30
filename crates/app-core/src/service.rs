//! `AppCore`: the one object the shells (Tauri, dev-api) talk to. Owns the config, policy,
//! cache and the logged-in account, syncs from the server and builds DTOs from the cache.
//! Reads never touch the network: they answer from the cache, so a failed sync loses nothing.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use domain::{Date, DateRange, Minutes, PunchKind, Weekday};
use dto::{
    ConnectionProblem, ConnectionTestDto, DayDetailDto, ErrorCode, ErrorDto, HelpDto, IssuesDto,
    LeavesDto, MonthDto, StatusDto, SystemDay, TodayDto,
};
use provider::{AttendanceProvider, AttendanceSystem, ProviderError, Request, RequestId};
use provider_elmosanat::ElmoProvider;
use provider_es::EsProvider;
use rules::Policy;
use secrets::SecretStore;
use store::{Config, Paths, Store, SystemKind};
use sync::{SyncError, Syncer};
use tokio::sync::RwLock;

use crate::build::{self, Inputs};
use crate::clock::Clock;

/// `AppCore::utc_offset` while the computer's own time zone is used.
const NO_OFFSET: i32 = i32::MIN;

/// The biggest workbook the import reads.
/// The built-in notification sounds, by the names config.toml stores (`sound::Preset::id`).
pub const SOUNDS: [&str; 6] = ["punch", "coin", "alert", "secret", "powerup", "lotus"];

pub const IMPORT_MAX_BYTES: usize = 10 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum AppError {
    #[error("not logged in")]
    NotLoggedIn,
    #[error(transparent)]
    Provider(#[from] ProviderError),
    #[error(transparent)]
    Store(#[from] store::StoreError),
    #[error(transparent)]
    Config(#[from] store::ConfigError),
    #[error(transparent)]
    Policy(#[from] crate::policy::PolicyError),
    #[error(transparent)]
    Secrets(#[from] secrets::SecretError),
    #[error(transparent)]
    Excel(#[from] xlsx::IoError),
    #[error("{0}")]
    BadRequest(String),
    #[error(transparent)]
    Pair(pair::PairError),
}

impl From<SyncError> for AppError {
    fn from(e: SyncError) -> Self {
        match e {
            SyncError::NotLoggedIn => AppError::NotLoggedIn,
            SyncError::Provider(e) => AppError::Provider(e),
            SyncError::Store(e) => AppError::Store(e),
            SyncError::Secrets(e) => AppError::Secrets(e),
        }
    }
}

impl AppError {
    pub fn code(&self) -> ErrorCode {
        match self {
            AppError::NotLoggedIn => ErrorCode::NotLoggedIn,
            AppError::Provider(ProviderError::InvalidCredentials) => ErrorCode::BadCredentials,
            AppError::Provider(ProviderError::SessionExpired) => ErrorCode::NotLoggedIn,
            AppError::Provider(ProviderError::Network(_)) => ErrorCode::Network,
            AppError::Provider(ProviderError::Refused(_)) => ErrorCode::Refused,
            AppError::Provider(ProviderError::Unconfirmed(_)) => ErrorCode::Unconfirmed,
            AppError::Provider(ProviderError::Unsupported(_)) => ErrorCode::Unsupported,
            AppError::Provider(ProviderError::SessionTaken(_)) => ErrorCode::SessionTaken,
            AppError::Provider(_) => ErrorCode::Server,
            AppError::BadRequest(_) => ErrorCode::BadRequest,
            AppError::Pair(pair::PairError::Unreachable) => ErrorCode::PairUnreachable,
            AppError::Pair(_) => ErrorCode::BadRequest,
            _ => ErrorCode::Internal,
        }
    }

    pub fn to_dto(&self) -> ErrorDto {
        ErrorDto {
            version: dto::DTO_VERSION,
            code: self.code(),
            message: self.to_string(),
        }
    }
}

pub type Result<T> = std::result::Result<T, AppError>;

/// A request the system decided on since the last sync: it was pending, now it isn't.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decision {
    pub date: Date,
    pub what: Decided,
    pub approved: bool,
}

/// A past day the user's noted times had counted, and the system's own now do, with other times.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoteDiffers {
    pub date: Date,
    /// Each side that differs: what was noted, then what the system has.
    pub sides: Vec<(PunchKind, Minutes, Minutes)>,
    /// The day's result now, when it has one.
    pub result: Option<Minutes>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decided {
    Punch {
        at: Minutes,
        kind: PunchKind,
    },
    Leave(domain::LeaveKind),
    Overtime {
        start: Minutes,
        end: Minutes,
    },
    /// A telework mission, whole (its In and Out change together).
    Mission {
        start: Minutes,
        end: Minutes,
    },
}

/// The decisions among sync's changes: pending → approved or rejected.
pub fn decisions(changes: &[sync::ChangeEvent]) -> Vec<Decision> {
    use domain::ApprovalStatus::{Approved, Pending, Rejected};
    changes
        .iter()
        .filter_map(|c| match c {
            // A mission is one decision, told by its start: its end changes with it.
            sync::ChangeEvent::PunchStatusChanged {
                punch,
                from: Pending,
            } if matches!(punch.status, Approved | Rejected)
                && punch.source == domain::PunchSource::Mission =>
            {
                (punch.kind == PunchKind::In).then(|| {
                    let end = changes
                        .iter()
                        .filter_map(|o| match o {
                            sync::ChangeEvent::PunchStatusChanged { punch: o, .. }
                                if o.source == domain::PunchSource::Mission
                                    && o.kind == PunchKind::Out
                                    && o.date == punch.date
                                    && o.status == punch.status
                                    && o.at > punch.at =>
                            {
                                Some(o.at)
                            }
                            _ => None,
                        })
                        .min()
                        .unwrap_or(punch.at);
                    Decision {
                        date: punch.date,
                        what: Decided::Mission {
                            start: punch.at,
                            end,
                        },
                        approved: punch.status == Approved,
                    }
                })
            }
            sync::ChangeEvent::PunchStatusChanged {
                punch,
                from: Pending,
            } if matches!(punch.status, Approved | Rejected) => Some(Decision {
                date: punch.date,
                what: Decided::Punch {
                    at: punch.at,
                    kind: punch.kind,
                },
                approved: punch.status == Approved,
            }),
            sync::ChangeEvent::LeaveStatusChanged {
                leave,
                from: Pending,
            } if matches!(leave.status, Approved | Rejected) => Some(Decision {
                date: leave.date,
                what: Decided::Leave(leave.kind),
                approved: leave.status == Approved,
            }),
            _ => None,
        })
        .collect()
}

#[derive(Clone)]
pub(crate) struct Account {
    /// The system the account's address is: one of the two adapters, behind the one trait.
    system: Arc<dyn AttendanceSystem>,
    pub(crate) syncer: Arc<Syncer>,
    full_name: Option<String>,
    /// The kinds of leave the system files, as it listed them at the last sync (`None` before).
    leave_types: Option<Vec<provider::LeaveType>>,
}

/// What `AppCore` is built from; `AppCore::open` fills it from the platform paths.
pub struct Parts {
    pub paths: Paths,
    pub config: Config,
    pub policy: Policy,
    pub store: Store,
    pub secrets: Arc<dyn SecretStore>,
    pub clock: Clock,
}

pub struct AppCore {
    pub(crate) paths: Paths,
    pub(crate) config: RwLock<Config>,
    policy: Policy,
    pub(crate) store: Store,
    pub(crate) secrets: Arc<dyn SecretStore>,
    clock: Clock,
    /// The UTC offset chosen in Settings (config `utc_offset_minutes`), read on every `now`;
    /// `NO_OFFSET` = the computer's time zone.
    utc_offset: std::sync::atomic::AtomicI32,
    account: RwLock<Option<Account>>,
    last_error: std::sync::Mutex<Option<String>>,
    /// Whether the system answered the last call that went to it (`contacted`; `StatusDto::reachable`).
    reachable: std::sync::Mutex<Option<bool>>,
    /// Days whose punches came and differ from the user's note, not yet taken
    /// (`take_note_differs`).
    differs: std::sync::Mutex<Vec<NoteDiffers>>,
    /// Decisions seen by syncs and not yet taken (`take_decisions`).
    decided: std::sync::Mutex<Vec<Decision>>,
    /// The QR code that signs a phone in, while one is shown (`pairing`).
    pub(crate) pairing: crate::pairing::Pairing,
    /// The devices that keep the same notes (`links`).
    pub(crate) links: crate::links::Links,
}

impl AppCore {
    /// Loads `config.toml`, `policy.toml` (next to it, else the built-in one) and the cache.
    pub async fn open(paths: Paths, clock: Clock) -> Result<AppCore> {
        let secrets: Arc<dyn SecretStore> =
            secrets::default_store(paths.secrets_fallback.clone(), &machine_secret()).into();
        AppCore::open_with_secrets(paths, clock, secrets).await
    }

    /// `open`, with the password kept in `secrets` instead of the OS keyring: the phone, whose
    /// key for the encrypted file comes from its own keystore (Android Keystore, iOS Keychain).
    pub async fn open_with_secrets(
        paths: Paths,
        clock: Clock,
        secrets: Arc<dyn SecretStore>,
    ) -> Result<AppCore> {
        let mut config = Config::load_or_default(&paths.config)?;
        settle_system(&mut config, &paths.config).await?;
        let policy = crate::policy::load(&policy_path(&paths))?;
        let store = Store::open(&paths.db).await?;
        Ok(AppCore::from_parts(Parts {
            paths,
            config,
            policy,
            store,
            secrets,
            clock,
        }))
    }

    pub fn from_parts(p: Parts) -> AppCore {
        let account = p
            .config
            .username
            .as_deref()
            .and_then(|u| account_for(&p.config, u, &p.store, &p.secrets, &p.paths).ok());
        let utc_offset = p.config.utc_offset_minutes.unwrap_or(NO_OFFSET);
        AppCore {
            paths: p.paths,
            config: RwLock::new(p.config),
            policy: p.policy,
            store: p.store,
            secrets: p.secrets,
            clock: p.clock,
            utc_offset: std::sync::atomic::AtomicI32::new(utc_offset),
            account: RwLock::new(account),
            last_error: std::sync::Mutex::new(None),
            reachable: std::sync::Mutex::new(None),
            differs: std::sync::Mutex::new(Vec::new()),
            decided: std::sync::Mutex::new(Vec::new()),
            pairing: Default::default(),
            links: Default::default(),
        }
    }

    pub fn paths(&self) -> &Paths {
        &self.paths
    }

    /// The policy as `policy.toml` has it.
    pub fn policy(&self) -> &Policy {
        &self.policy
    }

    /// The policy in effect: `policy.toml`, with the rules changed in Settings in their place
    /// and the user's remote weekdays (if chosen) as its telework days.
    pub async fn effective_policy(&self) -> Policy {
        let config = self.config.read().await;
        let mut policy = crate::policy::apply(&self.policy, &config.policy);
        if let Some(days) = &config.remote_weekdays {
            policy.telework_days = days.clone();
        }
        policy.office_dates = config_dates(&config.office_dates);
        policy
    }

    /// `policy.toml` with the rules changed in Settings, but its own telework days.
    async fn ruled_policy(&self) -> Policy {
        crate::policy::apply(&self.policy, &self.config.read().await.policy)
    }

    /// The rules in effect and `policy.toml`'s, for Settings («قوانین»).
    pub async fn rules(&self) -> dto::RulesDto {
        dto::RulesDto {
            version: dto::DTO_VERSION,
            rules: crate::convert::rule_set(&self.ruled_policy().await),
            defaults: crate::convert::rule_set(&self.policy),
        }
    }

    /// Takes `rules` as the rules in effect: only what differs from `policy.toml` is stored,
    /// so going back to a default is sending it. Refused (Persian, as shown) unless the times
    /// are in order; the quick-fill times are kept inside the new limits.
    pub async fn set_rules(&self, rules: &dto::RuleSetDto) -> Result<dto::RulesDto> {
        let wanted = crate::convert::with_rule_set(&self.policy, rules);
        crate::policy::validate(&wanted).map_err(AppError::BadRequest)?;
        {
            let mut config = self.config.write().await;
            config.policy = crate::policy::overrides(&self.policy, &wanted);
            let (entry, exit) = quick_times(&config, &wanted);
            config.quick_entry = entry.0;
            config.quick_exit = exit.0;
            config.save(&self.paths.config)?;
        }
        let changed = !self.config.read().await.policy.is_empty();
        tracing::info!(changed, "rules set");
        Ok(self.rules().await)
    }

    /// One-off remote days from the config.
    async fn remote_dates(&self) -> Vec<Date> {
        config_dates(&self.config.read().await.remote_dates)
    }

    pub fn store(&self) -> &Store {
        &self.store
    }

    pub async fn config(&self) -> Config {
        self.config.read().await.clone()
    }

    pub fn now(&self) -> (Date, Minutes) {
        let o = self.utc_offset.load(std::sync::atomic::Ordering::Relaxed);
        self.clock.now_at((o != NO_OFFSET).then_some(o))
    }

    /// The clock's offset from UTC, in minutes (`None`: the computer's time zone). Today,
    /// reminders and the tray follow it at once.
    pub async fn set_utc_offset(&self, minutes: Option<i32>) -> Result<StatusDto> {
        if minutes.is_some_and(|m| !crate::clock::UTC_OFFSETS.contains(&m)) {
            return Err(AppError::BadRequest(text::errors::rules::UTC_OFFSET.into()));
        }
        {
            let mut config = self.config.write().await;
            config.utc_offset_minutes = minutes;
            config.save(&self.paths.config)?;
        }
        self.set_offset(minutes);
        tracing::info!(?minutes, "time zone set");
        self.status().await
    }

    /// The day periods start on (config, kept to 1..=29).
    pub async fn period_start_day(&self) -> u8 {
        self.config
            .read()
            .await
            .period_start_day
            .clamp(1, domain::MAX_PERIOD_START)
    }

    /// The period today is in, by the Jalali month it ends in.
    pub async fn current_period(&self) -> (i32, u8) {
        self.now().0.period(self.period_start_day().await)
    }

    pub async fn period_range(&self, year: i32, month: u8) -> Result<DateRange> {
        DateRange::period(year, month, self.period_start_day().await)
            .ok_or_else(|| AppError::BadRequest(format!("no month {year}/{month}")))
    }

    pub(crate) fn set_offset(&self, minutes: Option<i32>) {
        self.utc_offset.store(
            minutes.unwrap_or(NO_OFFSET),
            std::sync::atomic::Ordering::Relaxed,
        );
    }

    pub(crate) async fn account(&self) -> Result<Account> {
        let acct = self
            .account
            .read()
            .await
            .clone()
            .ok_or(AppError::NotLoggedIn)?;
        if !acct.syncer.has_credentials()? {
            return Err(AppError::NotLoggedIn);
        }
        Ok(acct)
    }

    /// Notes whether a call that went to the system was answered: any answer, even a refusal, is
    /// one; a network failure isn't; an error of Shenavar's own (not signed in, a bad request) says
    /// nothing either way.
    fn contacted<T>(&self, r: &Result<T>) {
        let answered = match r {
            Ok(_) => Some(true),
            Err(AppError::Provider(ProviderError::Network(_))) => Some(false),
            Err(AppError::Provider(_)) => Some(true),
            Err(_) => None,
        };
        if let Some(a) = answered {
            *self.reachable.lock().expect("not poisoned") = Some(a);
        }
    }

    /// Whether the system answers now, between syncs (the profile's dot): the connection test of
    /// the saved address, without signing in or looking the user up (one GET of the login page).
    /// Returns the status, `reachable` updated. Signed out, it asks nothing.
    pub async fn ping(&self) -> Result<StatusDto> {
        let (base_url, signed_in) = {
            let config = self.config.read().await;
            (config.base_url.clone(), config.username.is_some())
        };
        if signed_in && !base_url.trim().is_empty() {
            let t = self.connection_test(&base_url, "").await;
            *self.reachable.lock().expect("not poisoned") = Some(t.reachable);
        }
        self.status().await
    }

    /// «مزاحم نشو»: while on, Shenavar shows no notification (the apps hold them back) and the
    /// profile's dot is red.
    pub async fn set_do_not_disturb(&self, on: bool) -> Result<StatusDto> {
        {
            let mut config = self.config.write().await;
            config.do_not_disturb = on;
            config.save(&self.paths.config)?;
        }
        self.status().await
    }

    fn record<T>(&self, what: &str, r: Result<T>) -> Result<T> {
        let mut last = self.last_error.lock().expect("not poisoned");
        match &r {
            Ok(_) => *last = None,
            Err(e) => {
                tracing::warn!(error = %e, "{what} failed");
                *last = Some(format!("{what}: {e}"));
            }
        }
        r
    }

    /// Setup's connection test of `base_url` (not saved) for `username` (may be empty). Opens
    /// its own throwaway session, so the logged-in one is untouched.
    pub async fn connection_test(&self, base_url: &str, username: &str) -> ConnectionTestDto {
        let mut out = ConnectionTestDto {
            version: dto::DTO_VERSION,
            reachable: false,
            problem: None,
            detail: None,
            user_known: None,
            tls_unchecked: self.config.read().await.accept_invalid_certs,
        };
        let url = match base_url.trim().parse::<url::Url>() {
            Ok(u) if matches!(u.scheme(), "http" | "https") => u,
            Ok(u) => {
                out.problem = Some(ConnectionProblem::BadUrl);
                out.detail = Some(format!("scheme {}", u.scheme()));
                return out;
            }
            Err(e) => {
                out.problem = Some(ConnectionProblem::BadUrl);
                out.detail = Some(e.to_string());
                return out;
            }
        };
        let timeout = std::time::Duration::from_secs(15);
        let system = self
            .system_of(base_url.trim(), out.tls_unchecked, timeout)
            .await;
        // The user presses it again; resending would only make a dead address slower to say so.
        let probe = match system {
            SystemKind::Es => {
                EsProvider::new(url)
                    .accepting_any_certificate(out.tls_unchecked)
                    .with_timeout(timeout)
                    .with_retries(0, std::time::Duration::ZERO)
                    .probe(Some(username))
                    .await
            }
            _ => {
                ElmoProvider::new(url)
                    .accepting_any_certificate(out.tls_unchecked)
                    .with_timeout(timeout)
                    .with_retries(0, std::time::Duration::ZERO)
                    .probe(Some(username))
                    .await
            }
        };
        match probe {
            Ok(p) => {
                out.reachable = true;
                out.user_known = p.user_known;
            }
            Err(e) => {
                out.problem = Some(match &e {
                    ProviderError::Network(m) if m.contains("certificate") => {
                        ConnectionProblem::Certificate
                    }
                    ProviderError::Network(_) => ConnectionProblem::Unreachable,
                    ProviderError::Server(_) => ConnectionProblem::Server,
                    _ => ConnectionProblem::NotElmo,
                });
                out.detail = Some(e.to_string());
            }
        }
        tracing::info!(base_url, reachable = out.reachable, problem = ?out.problem,
            detail = out.detail, user_known = out.user_known, "connection test");
        out
    }

    /// Logs in, keeps the password in the secret store and syncs once.
    pub async fn login(&self, username: &str, password: &str) -> Result<StatusDto> {
        self.login_with(username, password, false).await
    }

    /// `login`, ending the user's session elsewhere if `force` (the new system allows one
    /// session per user; ask the user before passing it, unless they chose once for all, config
    /// `close_other_session`, which then applies by itself).
    pub async fn login_with(
        &self,
        username: &str,
        password: &str,
        force: bool,
    ) -> Result<StatusDto> {
        let username = username.trim();
        if username.is_empty() || password.is_empty() {
            return Err(AppError::BadRequest(
                "username and password are required".into(),
            ));
        }
        let mut config = self.config().await;
        let detected = config.system == SystemKind::Auto;
        if detected {
            // Found out from the address (its name, else what it answers) for this login.
            config.system = self
                .system_of(
                    &config.base_url,
                    config.accept_invalid_certs,
                    std::time::Duration::from_secs(10),
                )
                .await;
        }
        let mut acct = account_for(&config, username, &self.store, &self.secrets, &self.paths)?;
        // The user chose once for all to end their session elsewhere: no need to ask again.
        let force = force || config.close_other_session;
        let r = acct
            .syncer
            .login_with(password, force)
            .await
            .map_err(AppError::from);
        self.contacted(&r);
        let session = self.record("login", r)?;
        tracing::info!(username, "logged in");
        acct.full_name = Some(session.full_name);
        *self.account.write().await = Some(acct);
        {
            let mut saved = self.config.write().await;
            saved.username = Some(username.to_owned());
            // Kept only now that it worked: a probe that failed must never fix the wrong
            // system for good. Every later start then knows without asking.
            if detected {
                saved.system = config.system;
            }
            saved.save(&self.paths.config)?;
        }
        if let Err(e) = self.sync().await {
            tracing::warn!(error = %e, "first sync after login failed");
        }
        self.status().await
    }

    /// A full logout: forgets the session, the stored password, the username and the cache
    /// (it isn't kept per user). The server still has everything; the next login syncs it back.
    pub async fn logout(&self) -> Result<()> {
        let loaded = self.account.write().await.take();
        let config = self.config().await;
        // Not loaded (e.g. a broken base URL), but a password may still be stored.
        let acct = loaded.or_else(|| {
            let u = config.username.as_deref()?;
            account_for(&config, u, &self.store, &self.secrets, &self.paths).ok()
        });
        if let Some(acct) = acct {
            acct.syncer.logout().await?;
        }
        let username = {
            let mut config = self.config.write().await;
            let username = config.username.take();
            config.save(&self.paths.config)?;
            username
        };
        self.links_forget()?;
        self.store.clear().await?;
        *self.last_error.lock().expect("not poisoned") = None;
        *self.reachable.lock().expect("not poisoned") = None;
        if let Some(username) = username {
            tracing::info!(username, "logged out; cache cleared");
        }
        Ok(())
    }

    /// Which system `base_url` is: the config's choice if it holds one, else what the address's
    /// name says, else (an IP, a mock) what the address answers. Nothing is asked of a named one.
    async fn system_of(
        &self,
        base_url: &str,
        accept_invalid: bool,
        timeout: std::time::Duration,
    ) -> SystemKind {
        let chosen = self.config.read().await.system;
        if chosen != SystemKind::Auto {
            return chosen;
        }
        if let Some(named) = SystemKind::named(base_url) {
            return named;
        }
        if asks_new_system(base_url, accept_invalid, timeout).await {
            SystemKind::Es
        } else {
            SystemKind::Elmo
        }
    }

    /// Points the app at another server (the mock, or the real one). Logs out.
    pub async fn set_base_url(&self, base_url: &str) -> Result<()> {
        let url: url::Url = base_url
            .parse()
            .map_err(|e| AppError::BadRequest(format!("base_url: {e}")))?;
        if !matches!(url.scheme(), "http" | "https") {
            return Err(AppError::BadRequest("base_url must be http(s)".into()));
        }
        self.logout().await?;
        let mut config = self.config.write().await;
        config.base_url = url.as_str().trim_end_matches('/').to_owned();
        // The other address may be the other system: found out again at the next login.
        config.system = SystemKind::Auto;
        config.save(&self.paths.config)?;
        Ok(())
    }

    /// Syncs the previous and current Jalali month (this covers the current pay period too),
    /// then, best effort, the server's daily results, work calendar and leave balance.
    /// Returns the number of punch and leave changes.
    pub async fn sync(&self) -> Result<usize> {
        let r = self.sync_inner().await;
        self.contacted(&r);
        self.record("sync", r)
    }

    async fn sync_inner(&self) -> Result<usize> {
        let mut acct = self.account().await?;
        let range = sync_range(self.now().0);
        let by_note = self
            .with_inputs(range, |i| {
                range
                    .days()
                    .filter(|&d| d < i.today && i.uses_noted(d))
                    .collect::<Vec<_>>()
            })
            .await?;
        let changes = acct.syncer.sync(range).await?;
        tracing::info!(changes = changes.len(), %range.start, %range.end, "synced");
        self.decided
            .lock()
            .expect("not poisoned")
            .extend(decisions(&changes));
        let differs = self.note_differs(&by_note).await?;
        self.differs.lock().expect("not poisoned").extend(differs);

        let elmo = acct.system.clone();
        let session = acct
            .syncer
            .with_session(|s| async move { Ok::<_, ProviderError>(s) })
            .await?;
        acct.full_name = Some(session.full_name.clone());
        *self.account.write().await = Some(acct.clone());

        let day_work = acct
            .syncer
            .with_session(|s| {
                let elmo = elmo.clone();
                async move { elmo.day_work(&s, range).await }
            })
            .await;
        match day_work {
            Ok(days) => {
                let days: Vec<store::SystemDay> = days
                    .iter()
                    .map(|d| store::SystemDay {
                        date: d.date,
                        presence: d.presence,
                        leave: d.leave,
                        mission: d.mission,
                        overtime: d.overtime,
                        deficit: d.deficit,
                    })
                    .collect();
                self.store.replace_system_days(range, &days).await?;
            }
            Err(e) => tracing::warn!(error = %e, "daily results not synced"),
        }

        let calendar = acct
            .syncer
            .with_session(|s| {
                let elmo = elmo.clone();
                async move { elmo.work_calendar(&s).await }
            })
            .await;
        match calendar {
            Ok(days) => {
                let days: Vec<store::CalendarDay> = days
                    .iter()
                    .map(|d| store::CalendarDay {
                        date: d.date,
                        workday: d.workday,
                    })
                    .collect();
                self.store.upsert_calendar(&days).await?;
            }
            Err(e) => tracing::warn!(error = %e, "work calendar not synced"),
        }

        let overtime = acct
            .syncer
            .with_session(|s| {
                let elmo = elmo.clone();
                async move { elmo.overtime_requests(&s, range).await }
            })
            .await;
        match overtime {
            Ok(rows) => {
                let permits: Vec<store::OvertimePermit> = rows
                    .into_iter()
                    .map(|(status, r)| store::OvertimePermit {
                        id: r.id,
                        date: r.date,
                        start: r.start,
                        end: r.end,
                        status,
                    })
                    .collect();
                let before = self.store.overtime(range).await?;
                let decided = permits.iter().filter_map(|p| {
                    let was = before.iter().find(|b| b.id == p.id)?;
                    (was.status == domain::ApprovalStatus::Pending
                        && p.status != domain::ApprovalStatus::Pending)
                        .then_some(Decision {
                            date: p.date,
                            what: Decided::Overtime {
                                start: p.start,
                                end: p.end,
                            },
                            approved: p.status == domain::ApprovalStatus::Approved,
                        })
                });
                self.decided.lock().expect("not poisoned").extend(decided);
                self.store.replace_overtime(range, &permits).await?;
            }
            Err(e) => tracing::warn!(error = %e, "overtime permits not synced"),
        }

        // The year's leaves before the synced months, once a day: the yearly sick-day count
        // (`Policy::sick_days_per_year`) needs all of them; the archive is only read.
        let today = self.now().0;
        let year_start = Date::from_jalali(today.jalali().year, 1, 1).expect("valid date");
        if year_start < range.start && self.store.year_leaves_read().await? != Some(today) {
            let before = DateRange {
                start: year_start,
                end: range.start.add_days(-1),
            };
            let leaves = acct
                .syncer
                .with_session(|s| {
                    let elmo = elmo.clone();
                    async move { elmo.leaves(&s, before).await }
                })
                .await;
            match leaves {
                Ok(leaves) => {
                    self.store.replace_leaves(before, &leaves).await?;
                    self.store.set_year_leaves_read(today).await?;
                }
                Err(e) => tracing::warn!(error = %e, "the year's leaves not synced"),
            }
        }

        let balance = acct
            .syncer
            .with_session(|s| {
                let elmo = elmo.clone();
                async move { elmo.leave_balance(&s).await }
            })
            .await;
        match balance {
            Ok(b) => {
                self.store
                    .set_leave_balance(store::LeaveBalance {
                        to_end_of_last_period: b.to_end_of_last_period,
                        to_end_of_year: b.to_end_of_year,
                    })
                    .await?
            }
            Err(e) => tracing::warn!(error = %e, "leave balance not synced"),
        }

        let home = acct
            .syncer
            .with_session(|s| {
                let elmo = elmo.clone();
                async move { elmo.home(&s).await }
            })
            .await;
        match home {
            Ok(h) => {
                let p = h.profile;
                let today = self.now().0;
                // Remembered for next time: the page names only the day's birthdays.
                let colleagues: Vec<String> = h
                    .birthdays
                    .iter()
                    .filter(|n| Some(*n) != p.full_name.as_ref())
                    .cloned()
                    .collect();
                self.store.add_seen_birthdays(today, &colleagues).await?;
                self.store
                    .set_profile(&store::Profile {
                        full_name: p.full_name,
                        personnel_no: p.personnel_no,
                        birth_date: p.birth_date,
                        part: p.part,
                        work_group: p.work_group,
                        job_title: p.job_title,
                        org_chart: p.org_chart,
                        phone: p.phone,
                        email: p.email,
                        birthdays: h.birthdays,
                        birthdays_on: Some(today),
                        occasions: h.occasions,
                    })
                    .await?
            }
            Err(e) => tracing::warn!(error = %e, "profile not synced"),
        }

        // The leave kinds the menus offer (the new system lists its own).
        let types = acct
            .syncer
            .with_session(|s| {
                let elmo = elmo.clone();
                async move { elmo.leave_types(&s).await }
            })
            .await;
        match types {
            Ok(t) => {
                // Kept for the next start too: away from the system no sync answers, and the
                // menus would offer nothing (report 1405/09/24).
                let saved: Vec<(String, String)> = t
                    .iter()
                    .map(crate::convert::leave_type)
                    .map(|d| (d.kind, d.name))
                    .collect();
                if let Err(e) = self.store.set_leave_types(&saved).await {
                    tracing::warn!(error = %e, "leave types not saved");
                }
                if let Some(a) = self.account.write().await.as_mut() {
                    a.leave_types = Some(t);
                }
            }
            Err(e) => tracing::warn!(error = %e, "leave types not synced"),
        }
        Ok(changes.len())
    }

    /// The requests the system decided on since this was last called, oldest first.
    pub fn take_decisions(&self) -> Vec<Decision> {
        std::mem::take(&mut *self.decided.lock().expect("not poisoned"))
    }

    /// The days whose punches came since this was last called and differ from the user's own note
    /// (`NoteDiffers`), oldest first.
    pub fn take_note_differs(&self) -> Vec<NoteDiffers> {
        std::mem::take(&mut *self.differs.lock().expect("not poisoned"))
    }

    /// Of `days`, which counted by the user's note until this sync, those the system now has
    /// other times for.
    async fn note_differs(&self, days: &[Date]) -> Result<Vec<NoteDiffers>> {
        let mut out = Vec::new();
        for &date in days {
            let d = self.day_figures(date).await?;
            let sides: Vec<_> = d
                .noted
                .iter()
                .filter_map(|n| {
                    // The device's own: a request of the user's says what they asked for.
                    let system = d.punches.iter().find(|p| {
                        p.kind == n.kind
                            && matches!(
                                p.source,
                                dto::PunchSource::Device | dto::PunchSource::Unlisted
                            )
                            && p.status != dto::Approval::Rejected
                    })?;
                    (system.at != n.at).then_some((
                        crate::convert::domain_punch_kind(n.kind),
                        n.at,
                        system.at,
                    ))
                })
                .collect();
            if !sides.is_empty() {
                let result = match d.day.state {
                    dto::DayState::Complete { breakdown, counted } => {
                        Some(counted.unwrap_or(breakdown).result)
                    }
                    _ => None,
                };
                out.push(NoteDiffers {
                    date,
                    sides,
                    result,
                });
            }
        }
        Ok(out)
    }

    /// Sends a request the system itself offers (manual in/out, leave, sick leave, overtime
    /// permit), as the user confirmed it. Never automatic: only the UI's confirm dialog calls
    /// this. Then syncs, so the request shows (pending) at once; also after an unconfirmed
    /// send, in case it registered after all.
    pub async fn submit(&self, req: Request) -> Result<RequestId> {
        req.check().map_err(AppError::BadRequest)?;
        if let Request::ManualPunch { date, at, .. } = &req {
            let (today, now) = self.now();
            if *date > today || (*date == today && *at > now) {
                return Err(AppError::BadRequest(
                    "a manual punch can't be later than now".into(),
                ));
            }
        }
        // A manual punch goes with Settings' reason unless it already has one (the new system
        // refuses a request with none).
        let req = match req {
            Request::ManualPunch {
                date,
                at,
                kind,
                note,
                reason,
            } if reason.trim().is_empty() => Request::ManualPunch {
                date,
                at,
                kind,
                note,
                reason: self.config.read().await.request_reason(),
            },
            other => other,
        };
        let acct = self.account().await?;
        tracing::info!(?req, "submitting request");
        let r = acct.syncer.submit(req).await.map_err(AppError::from);
        self.contacted(&r);
        let r = self.record("submit", r);
        if matches!(
            &r,
            Ok(_) | Err(AppError::Provider(ProviderError::Unconfirmed(_)))
        ) && let Err(e) = self.sync().await
        {
            tracing::warn!(error = %e, "sync after submit failed");
        }
        r
    }

    /// Withdraws a pending request (`ElmoProvider::withdraw`), then syncs.
    pub async fn withdraw(&self, w: provider::Withdrawal) -> Result<()> {
        let acct = self.account().await?;
        tracing::info!(?w, "withdrawing request");
        let elmo = acct.system.clone();
        let r = acct
            .syncer
            .with_session(|s| {
                let (elmo, w) = (elmo.clone(), w.clone());
                async move { elmo.withdraw(&s, &w).await }
            })
            .await
            .map_err(AppError::from);
        self.contacted(&r);
        let r = self.record("withdraw", r);
        if matches!(
            &r,
            Ok(()) | Err(AppError::Provider(ProviderError::Unconfirmed(_)))
        ) && let Err(e) = self.sync().await
        {
            tracing::warn!(error = %e, "sync after withdraw failed");
        }
        r
    }

    /// `submit` for a request from the UI, or `withdraw` for a withdrawal (its `id` is empty).
    pub async fn submit_dto(&self, req: &dto::RequestDto) -> Result<dto::SubmitDto> {
        if let Some(w) = crate::convert::request_withdrawal(req) {
            self.withdraw(w).await?;
            return Ok(dto::SubmitDto {
                version: dto::DTO_VERSION,
                id: String::new(),
            });
        }
        let req = crate::convert::request(req)
            .ok_or_else(|| AppError::BadRequest("unknown request type".into()))?;
        let id = self.submit(req).await?;
        Ok(dto::SubmitDto {
            version: dto::DTO_VERSION,
            id: id.0,
        })
    }

    /// The leave kinds a sync of an earlier run saved (`Store::leave_types`); `None` if none did.
    async fn saved_leave_types(&self) -> Option<Vec<dto::LeaveTypeDto>> {
        match self.store.leave_types().await {
            Ok(t) => t.map(|t| {
                t.into_iter()
                    .map(|(kind, name)| dto::LeaveTypeDto { kind, name })
                    .collect()
            }),
            Err(e) => {
                tracing::warn!(error = %e, "saved leave types unreadable");
                None
            }
        }
    }

    pub async fn status(&self) -> Result<StatusDto> {
        let config = self.config.read().await.clone();
        let acct = self.account.read().await.clone();
        let kind = config.system.resolve(&config.base_url);
        // Logged in: what the adapter says. Not yet: both systems file (the new one manual punches
        // only), and only the old one withdraws, so only it replaces a pending request.
        let can_submit = match &acct {
            Some(a) => a.system.capabilities().submit,
            None => true,
        };
        let can_withdraw = match &acct {
            Some(a) => a.system.capabilities().withdraw,
            None => kind != SystemKind::Es,
        };
        let can_modify = match &acct {
            Some(a) => a.system.capabilities().modify,
            None => kind == SystemKind::Es,
        };
        let logged_in = match &acct {
            Some(a) => a.syncer.has_credentials()?,
            None => false,
        };
        // What the system's own leave form lists, as of the last sync, else as the store kept it
        // from an earlier run: a restart away from the system (an update, off the office network)
        // never syncs, and the menus offered no leave at all then (report 1405/09/24). The new
        // system's empty list is its own answer (the account has no leave type set up), never a
        // reason to offer the old system's kinds (1405/09/09); only that answer is `listed`.
        // Before the system ever listed them, what each system is known to list.
        let synced = match acct.as_ref().and_then(|a| a.leave_types.clone()) {
            Some(t) => Some(t.iter().map(crate::convert::leave_type).collect()),
            None => self.saved_leave_types().await,
        };
        let leave_types_listed = kind == SystemKind::Es && synced.is_some();
        let leave_types: Vec<dto::LeaveTypeDto> = synced.unwrap_or_else(|| {
            provider::old_system_leave_types()
                .iter()
                .map(crate::convert::leave_type)
                .collect()
        });
        let can_overtime = match &acct {
            Some(a) => a.system.capabilities().overtime,
            None => kind != SystemKind::Es,
        };
        let can_mission = match &acct {
            Some(a) => a.system.capabilities().mission,
            None => kind == SystemKind::Es,
        };
        let (today, now) = self.now();
        let start_day = config.period_start_day.clamp(1, domain::MAX_PERIOD_START);
        let (py, pm) = today.period(start_day);
        let policy = self.effective_policy().await;
        let remote_weekdays = build::remote_weekdays(&policy);
        let office_dates = policy.office_dates;
        let remote_dates = self.remote_dates().await;
        let ruled = crate::policy::apply(&self.policy, &config.policy);
        let (quick_entry, quick_exit) = quick_times(&config, &ruled);
        let request_reason = config.request_reason();
        let close_other_session = config.close_other_session;
        let policy = crate::convert::policy(&self.effective_policy().await);
        Ok(StatusDto {
            version: dto::DTO_VERSION,
            app_version: env!("CARGO_PKG_VERSION").into(),
            base_url: config.base_url,
            username: config.username,
            full_name: acct.and_then(|a| a.full_name),
            logged_in,
            last_sync: self.store.last_sync().await?,
            last_error: self.last_error.lock().expect("not poisoned").clone(),
            today,
            now,
            notifications: config.notifications,
            notify_before_minutes: config.notify_before_minutes,
            notify_sync_failure: config.notify_sync_failure,
            notify_birthdays: config.notify_birthdays,
            notify_sound: config.notify_sound,
            notify_decisions: config.notify_decisions,
            sound_volume: config.sound_volume.clamp(1, 100),
            sound: config.sound.clone(),
            custom_sound_name: config.custom_sound_name.clone(),
            poll_minutes: config.poll_minutes.max(1),
            period_start_day: start_day,
            period: Some(domain::JalaliDate {
                year: py,
                month: pm,
                day: 1,
            }),
            remote_weekdays,
            remote_dates,
            office_dates,
            notify_remote: config.notify_remote,
            accept_invalid_certs: config.accept_invalid_certs,
            system: if kind == SystemKind::Es { "es" } else { "elmo" }.into(),
            can_submit,
            can_withdraw,
            can_modify,
            leave_types,
            leave_types_listed,
            can_overtime,
            request_reason,
            close_other_session,
            quick_entry,
            quick_exit,
            birthday_days_before: config.birthday_days_before.min(MAX_BIRTHDAY_DAYS),
            notify_own_birthday: config.notify_own_birthday,
            policy: Some(policy),
            women_day: config.women_day,
            notify_women_day: config.notify_women_day,
            women_day_remind_days: config.women_day_remind_days,
            utc_offset_minutes: config.utc_offset_minutes,
            tour_seen: config.tour_seen.clone(),
            disclaimer_accepted: config.disclaimer_accepted >= dto::DISCLAIMER_REVISION,
            birthday_popup: config.birthday_popup,
            can_mission,
            remote_as_mission: config.remote_as_mission,
            reachable: *self.reachable.lock().expect("not poisoned"),
            do_not_disturb: config.do_not_disturb,
        })
    }

    /// Whether a remote day goes to the new system as a mission («دورکاری») rather than its entry
    /// and exit: where the send dialog's switch starts. Nothing is sent from here.
    pub async fn set_remote_as_mission(&self, on: bool) -> Result<StatusDto> {
        {
            let mut config = self.config.write().await;
            config.remote_as_mission = on;
            config.save(&self.paths.config)?;
        }
        self.status().await
    }

    /// Whether the card for colleagues' birthdays opens by itself (Settings → اعلان و صدا).
    pub async fn set_birthday_popup(&self, on: bool) -> Result<StatusDto> {
        {
            let mut config = self.config.write().await;
            config.birthday_popup = on;
            config.save(&self.paths.config)?;
        }
        self.status().await
    }

    /// The user accepted the disclaimer of `revision` (`dto::DISCLAIMER_REVISION`): the apps open
    /// up, sync and notify. A revision older than the current one is refused, so an old screen can't
    /// accept a newer text it didn't show.
    pub async fn accept_disclaimer(&self, revision: u32) -> Result<StatusDto> {
        if revision < dto::DISCLAIMER_REVISION {
            return Err(AppError::BadRequest(format!(
                "disclaimer revision {revision} is older than {}",
                dto::DISCLAIMER_REVISION
            )));
        }
        {
            let mut config = self.config.write().await;
            config.disclaimer_accepted = config.disclaimer_accepted.max(revision);
            config.save(&self.paths.config)?;
        }
        self.status().await
    }

    /// The current disclaimer is accepted: until it is, nothing syncs or notifies in the
    /// background (the desktop's poll loop and tray).
    pub async fn disclaimer_accepted(&self) -> bool {
        self.config.read().await.disclaimer_accepted >= dto::DISCLAIMER_REVISION
    }

    /// The slides (welcome or news) of app version `version` were closed: they don't show again
    /// until another version runs.
    pub async fn set_tour_seen(&self, version: String) -> Result<StatusDto> {
        {
            let mut config = self.config.write().await;
            config.tour_seen = Some(version);
            config.save(&self.paths.config)?;
        }
        self.status().await
    }

    /// Keeps `version` as announced by a notification; false if it already was (once per version).
    pub async fn mark_update_notified(&self, version: &str) -> Result<bool> {
        let mut config = self.config.write().await;
        if config.update_notified.as_deref() == Some(version) {
            return Ok(false);
        }
        config.update_notified = Some(version.to_owned());
        config.save(&self.paths.config)?;
        Ok(true)
    }

    /// «ثبت سریع»'s entry and exit for a day with no times: an entry from 05:00 to the core
    /// start, an exit from the core end to 22:00, so the times it proposes never cost the
    /// core-hour penalty.
    pub async fn set_quick_times(&self, entry: Minutes, exit: Minutes) -> Result<StatusDto> {
        let p = &self.ruled_policy().await;
        if !(Minutes::hm(5, 0).max(p.count_from)..=p.core_start).contains(&entry) {
            return Err(AppError::BadRequest(format!(
                "quick entry {} must be between 05:00 (or the window's start) and the core start",
                entry.0
            )));
        }
        if !(p.core_end..=Minutes::hm(22, 0).min(p.count_until)).contains(&exit) {
            return Err(AppError::BadRequest(format!(
                "quick exit {} must be between the core end and 22:00 (or the window's end)",
                exit.0
            )));
        }
        {
            let mut config = self.config.write().await;
            config.quick_entry = entry.0;
            config.quick_exit = exit.0;
            config.save(&self.paths.config)?;
        }
        self.status().await
    }

    /// Whether signing in ends the user's session elsewhere instead of asking (the new system
    /// allows one session per user). Also for the session in use: its next login by itself, after
    /// the session ended, follows it at once.
    pub async fn set_close_other_session(&self, on: bool) -> Result<StatusDto> {
        {
            let mut config = self.config.write().await;
            config.close_other_session = on;
            config.save(&self.paths.config)?;
        }
        if let Some(acct) = self.account.read().await.as_ref() {
            acct.syncer.set_close_other_session(on);
        }
        self.status().await
    }

    /// Sets the reason put on every manual punch request (the new system refuses a request
    /// without one). One line of at most `store::MAX_REQUEST_REASON` characters; empty means the
    /// default again.
    pub async fn set_request_reason(&self, text: &str) -> Result<StatusDto> {
        let reason = text.split_whitespace().collect::<Vec<_>>().join(" ");
        if reason.chars().count() > store::MAX_REQUEST_REASON {
            return Err(AppError::BadRequest(text::errors::core::reason_too_long(
                store::MAX_REQUEST_REASON,
            )));
        }
        {
            let mut config = self.config.write().await;
            config.request_reason = if reason.is_empty() {
                store::DEFAULT_REQUEST_REASON.to_string()
            } else {
                reason
            };
            config.save(&self.paths.config)?;
        }
        self.status().await
    }

    /// «ثبت سریع» for period `month` of `year` (`build::quick_fill`): proposals only, for the
    /// confirm dialog; nothing is sent or stored.
    pub async fn quick_fill(&self, year: i32, month: u8) -> Result<dto::QuickFillDto> {
        let range = self.period_range(year, month).await?;
        let ruled = self.ruled_policy().await;
        let (entry, exit) = quick_times(&*self.config.read().await, &ruled);
        self.with_inputs(range, |i| build::quick_fill(i, range, entry, exit))
            .await
    }

    /// What `requests` would do once in the system (`build::preview_requests`), over every
    /// period they touch.
    pub async fn preview_requests(
        &self,
        requests: &[dto::RequestDto],
        strict: bool,
    ) -> Result<dto::RequestPreviewDto> {
        let start_day = self.period_start_day().await;
        let (today, _) = self.now();
        let mut periods: Vec<(i32, u8)> = requests
            .iter()
            .filter_map(build::request_date)
            .map(|d| d.period(start_day))
            .collect();
        periods.sort_unstable();
        periods.dedup();
        if periods.is_empty() {
            periods.push(today.period(start_day));
        }
        let mut ranges = Vec::new();
        for (y, m) in periods {
            ranges.push(((y, m), self.period_range(y, m).await?));
        }
        // A sick-leave request counts against its whole Jalali year.
        let sick_from = requests.iter().filter_map(|r| match r {
            dto::RequestDto::SickLeave { date, .. } => Some(build::jalali_year(*date).start),
            _ => None,
        });
        let all = DateRange {
            start: ranges
                .iter()
                .map(|(_, r)| r.start)
                .chain(sick_from)
                .min()
                .unwrap_or(today),
            end: ranges.iter().map(|(_, r)| r.end).max().unwrap_or(today),
        };
        self.with_inputs(all, |i| {
            build::preview_requests(i, &ranges, requests, strict)
        })
        .await
    }

    /// How many days ahead to remind of colleagues' birthdays (0 = on the day only), and
    /// whether to notify on the user's own.
    pub async fn set_birthday_options(&self, days_before: u32, own: bool) -> Result<StatusDto> {
        if days_before > MAX_BIRTHDAY_DAYS {
            return Err(AppError::BadRequest(format!(
                "birthdays {days_before} days ahead: at most {MAX_BIRTHDAY_DAYS}"
            )));
        }
        {
            let mut config = self.config.write().await;
            config.birthday_days_before = days_before;
            config.notify_own_birthday = own;
            config.save(&self.paths.config)?;
        }
        self.status().await
    }

    /// Remote days: the weekdays, the one-off dates, and whether to remind of remote days not
    /// yet entered in the system once it is reachable.
    pub async fn set_remote(
        &self,
        weekdays: Vec<Weekday>,
        dates: Option<Vec<Date>>,
        remind: bool,
    ) -> Result<StatusDto> {
        let ruled = self.ruled_policy().await;
        let policy_days = build::remote_weekdays(&ruled);
        let mut weekdays: Vec<Weekday> = build::remote_weekdays(&Policy {
            telework_days: weekdays,
            ..ruled
        });
        weekdays.dedup();
        {
            let mut config = self.config.write().await;
            let before = remote_marks(&config);
            // The policy's own days stay "the policy's": a later policy change still applies.
            config.remote_weekdays = (weekdays != policy_days).then_some(weekdays);
            if let Some(mut dates) = dates {
                dates.sort();
                dates.dedup();
                config.remote_dates = dates.iter().map(|&d| config_date(d)).collect();
            }
            config.notify_remote = remind;
            config.save(&self.paths.config)?;
            self.touch_remote(&before, &config).await?;
        }
        self.status().await
    }

    /// Stamps the days whose mark is not what it was, for the linked devices (`links`).
    async fn touch_remote(
        &self,
        before: &std::collections::BTreeMap<Date, bool>,
        config: &Config,
    ) -> Result<()> {
        let now = remote_marks(config);
        let mut days: Vec<Date> = before.keys().chain(now.keys()).copied().collect();
        days.sort();
        days.dedup();
        days.retain(|d| before.get(d) != now.get(d));
        Ok(self.store.touch_remote(&days).await?)
    }

    /// One date of the remote days' list put in or taken out, the others left as they are kept: the other device
    /// may have changed them since the screen read the list.
    pub async fn set_remote_date(&self, date: Date, on: bool) -> Result<StatusDto> {
        {
            let mut config = self.config.write().await;
            let before = remote_marks(&config);
            let mut marks = before.clone();
            if on {
                marks.insert(date, true);
            } else if marks.get(&date) == Some(&true) {
                marks.remove(&date);
            }
            set_remote_marks(&mut config, &marks);
            config.save(&self.paths.config)?;
            self.touch_remote(&before, &config).await?;
        }
        self.status().await
    }

    /// One work day remote, or at the office, whatever its weekday says («روز دورکاری» on the day
    /// itself). Going back to what the weekday says leaves nothing behind.
    pub async fn set_remote_day(&self, date: Date, remote: bool) -> Result<StatusDto> {
        let policy = self.effective_policy().await;
        let weekday = date.weekday();
        if !policy.work_days.contains(&weekday) {
            return Err(AppError::BadRequest(
                text::errors::core::NOT_A_WORK_DAY.into(),
            ));
        }
        let by_weekday = policy.telework_days.contains(&weekday);
        {
            let mut config = self.config.write().await;
            let before = remote_marks(&config);
            let mut marks = before.clone();
            match (remote, by_weekday) {
                (true, false) => marks.insert(date, true),
                (false, true) => marks.insert(date, false),
                _ => marks.remove(&date),
            };
            set_remote_marks(&mut config, &marks);
            config.save(&self.paths.config)?;
            self.touch_remote(&before, &config).await?;
        }
        tracing::info!(%date, remote, "a day's remote work set");
        self.status().await
    }

    /// Whether a start at login stays quietly in the tray.
    pub async fn set_start_hidden(&self, hidden: bool) -> Result<()> {
        let mut config = self.config.write().await;
        config.start_hidden = hidden;
        config.save(&self.paths.config)?;
        Ok(())
    }

    /// Whether closing the window keeps Shenavar in the tray.
    pub async fn set_close_to_tray(&self, on: bool) -> Result<()> {
        let mut config = self.config.write().await;
        config.close_to_tray = on;
        config.save(&self.paths.config)?;
        Ok(())
    }

    /// Who draws the window's title bar: Shenavar (`ours`) or the system.
    pub async fn set_title_bar(&self, ours: bool) -> Result<()> {
        let mut config = self.config.write().await;
        config.title_bar = if ours {
            store::TitleBar::Shenavar
        } else {
            store::TitleBar::System
        };
        config.save(&self.paths.config)?;
        Ok(())
    }

    /// Whether the window opens see-through from the next start on.
    pub async fn set_clear_window(&self, on: bool) -> Result<()> {
        let mut config = self.config.write().await;
        config.clear_window = on;
        config.save(&self.paths.config)?;
        Ok(())
    }

    /// True the first time only: whether to say that closing left Shenavar in the tray.
    pub async fn take_close_hint(&self) -> Result<bool> {
        let mut config = self.config.write().await;
        if config.close_hint_shown {
            return Ok(false);
        }
        config.close_hint_shown = true;
        config.save(&self.paths.config)?;
        Ok(true)
    }

    /// Where periods start: 1 for the Jalali month, 21 for the system's pay period, any day
    /// up to 29.
    pub async fn set_period_start_day(&self, day: u8) -> Result<StatusDto> {
        if !(1..=domain::MAX_PERIOD_START).contains(&day) {
            return Err(AppError::BadRequest(format!(
                "period start day {day}: expected 1 to {}",
                domain::MAX_PERIOD_START
            )));
        }
        {
            let mut config = self.config.write().await;
            config.period_start_day = day;
            config.save(&self.paths.config)?;
        }
        self.status().await
    }

    /// Turns the "time to leave" notification on or off.
    pub async fn set_notifications(&self, on: bool) -> Result<StatusDto> {
        {
            let mut config = self.config.write().await;
            config.notifications = on;
            config.save(&self.paths.config)?;
        }
        self.status().await
    }

    /// The punch clock's loudness, percent (1..=100).
    pub async fn set_sound_volume(&self, percent: u8) -> Result<StatusDto> {
        if !(1..=100).contains(&percent) {
            return Err(AppError::BadRequest(format!(
                "volume {percent}: expected 1 to 100"
            )));
        }
        {
            let mut config = self.config.write().await;
            config.sound_volume = percent;
            config.save(&self.paths.config)?;
        }
        self.status().await
    }

    /// The sound notifications play: a built-in one (`SOUNDS`), or `custom` once a file was
    /// picked (`set_custom_sound`).
    pub async fn set_sound(&self, id: &str) -> Result<StatusDto> {
        {
            let mut config = self.config.write().await;
            let known = SOUNDS.contains(&id) || (id == "custom" && config.custom_sound.is_some());
            if !known {
                return Err(AppError::BadRequest(format!("no sound {id:?}")));
            }
            config.sound = id.to_string();
            config.save(&self.paths.config)?;
        }
        self.status().await
    }

    /// The user's own sound, kept as `file` in `<data dir>/sounds/` (from `name`), and chosen.
    pub async fn set_custom_sound(&self, file: &str, name: &str) -> Result<StatusDto> {
        {
            let mut config = self.config.write().await;
            config.custom_sound = Some(file.to_string());
            config.custom_sound_name = Some(name.to_string());
            config.sound = "custom".into();
            config.save(&self.paths.config)?;
        }
        self.status().await
    }

    /// Minutes between background syncs (5 to 120). The next wait uses it.
    pub async fn set_poll_minutes(&self, minutes: u32) -> Result<StatusDto> {
        if !(5..=120).contains(&minutes) {
            return Err(AppError::BadRequest(format!(
                "sync every {minutes} minutes: expected 5 to 120"
            )));
        }
        {
            let mut config = self.config.write().await;
            config.poll_minutes = minutes;
            config.save(&self.paths.config)?;
        }
        self.status().await
    }

    /// Accept the server's certificate unchecked, or check it again. Rebuilds the connection
    /// (the next sync logs in again with the stored password); the cache is kept.
    pub async fn set_accept_invalid_certs(&self, on: bool) -> Result<StatusDto> {
        let config = {
            let mut config = self.config.write().await;
            config.accept_invalid_certs = on;
            config.save(&self.paths.config)?;
            config.clone()
        };
        tracing::warn!(on, "accept invalid TLS certificates");
        let mut account = self.account.write().await;
        if let (Some(old), Some(u)) = (account.as_ref(), config.username.as_deref()) {
            let mut acct = account_for(&config, u, &self.store, &self.secrets, &self.paths)?;
            acct.full_name = old.full_name.clone();
            *account = Some(acct);
        }
        drop(account);
        self.status().await
    }

    /// Whether to notify when the system decides on a request.
    pub async fn set_notify_decisions(&self, on: bool) -> Result<StatusDto> {
        {
            let mut config = self.config.write().await;
            config.notify_decisions = on;
            config.save(&self.paths.config)?;
        }
        self.status().await
    }

    /// Whether to notify of colleagues' birthdays.
    pub async fn set_notify_birthdays(&self, on: bool) -> Result<StatusDto> {
        {
            let mut config = self.config.write().await;
            config.notify_birthdays = on;
            config.save(&self.paths.config)?;
        }
        self.status().await
    }

    /// The colleagues whose birthday is today, once a day: when the home page read today greets
    /// someone besides the user (whose own birthday Today greets), and today's weren't given
    /// yet. Taking them marks the day given.
    pub async fn birthdays_reminder(&self) -> Result<Vec<String>> {
        if !self.config.read().await.notify_birthdays {
            return Ok(Vec::new());
        }
        let p = self.profile().await?;
        let names: Vec<String> = p
            .birthdays_today
            .into_iter()
            .filter(|n| Some(n) != p.full_name.as_ref())
            .collect();
        if names.is_empty() {
            return Ok(names);
        }
        let today = self.now().0.jalali();
        let day = format!("{}/{:02}/{:02}", today.year, today.month, today.day);
        let mut config = self.config.write().await;
        if config.birthdays_notified.as_deref() == Some(day.as_str()) {
            return Ok(Vec::new());
        }
        config.birthdays_notified = Some(day);
        config.save(&self.paths.config)?;
        Ok(names)
    }

    /// The colleagues whose remembered birthday comes within `birthday_days_before` days and
    /// that weren't reminded yet: `(days to it, name)`, soonest first. Each is reminded once,
    /// the first day Shenavar runs in that window (so a weekend doesn't lose it). Nothing when
    /// that is 0: the day itself is `birthdays_reminder`'s.
    pub async fn birthdays_ahead_reminder(&self) -> Result<Vec<(u32, String)>> {
        let (on, days) = {
            let c = self.config.read().await;
            (
                c.notify_birthdays,
                c.birthday_days_before.min(MAX_BIRTHDAY_DAYS),
            )
        };
        if !on || days == 0 {
            return Ok(Vec::new());
        }
        // `profile` lists the ones within `days` (1 = tomorrow), soonest first.
        let p = self.profile().await?;
        let key = |b: &dto::UpcomingBirthdayDto| {
            let j = b.jalali;
            format!("{}/{:02}/{:02} {}", j.year, j.month, j.day, b.name)
        };
        let today = self.now().0.jalali();
        let today_key = format!("{}/{:02}/{:02}", today.year, today.month, today.day);
        let mut config = self.config.write().await;
        let due: Vec<&dto::UpcomingBirthdayDto> = p
            .upcoming_birthdays
            .iter()
            .filter(|b| !config.birthdays_ahead_notified.contains(&key(b)))
            .collect();
        // Forget the ones whose day has come (the keys sort by date first).
        let before = config.birthdays_ahead_notified.len();
        config
            .birthdays_ahead_notified
            .retain(|k| k.get(..10).is_some_and(|d| d > today_key.as_str()));
        if due.is_empty() && config.birthdays_ahead_notified.len() == before {
            return Ok(Vec::new());
        }
        let out: Vec<(u32, String)> = due.iter().map(|b| (b.days, b.name.clone())).collect();
        config
            .birthdays_ahead_notified
            .extend(due.iter().map(|b| key(b)));
        config.save(&self.paths.config)?;
        Ok(out)
    }

    /// The age the user turns today, once on their birthday (`Some(None)` when the birth year
    /// is unknown); `None` on other days, or when it was notified or is turned off.
    pub async fn own_birthday_reminder(&self) -> Result<Option<Option<u32>>> {
        if !self.config.read().await.notify_own_birthday {
            return Ok(None);
        }
        let p = self.profile().await?;
        if p.days_to_birthday != Some(0) {
            return Ok(None);
        }
        let today = self.now().0.jalali();
        let day = format!("{}/{:02}/{:02}", today.year, today.month, today.day);
        let mut config = self.config.write().await;
        if config.own_birthday_notified.as_deref() == Some(day.as_str()) {
            return Ok(None);
        }
        config.own_birthday_notified = Some(day);
        config.save(&self.paths.config)?;
        Ok(Some(p.turns))
    }

    /// The women's day reminder (config `women_day`, `notify_women_day`): the current period
    /// has none yet (`build::leave_limits`) and ends within `women_day_remind_days`; once a
    /// period. Only after a sync, so an empty cache never looks like a period without one.
    /// The period's last day and the days left to it.
    pub async fn women_day_reminder(&self) -> Result<Option<(Date, u32)>> {
        let Some((end, left, key)) = self.women_day_open().await? else {
            return Ok(None);
        };
        let mut config = self.config.write().await;
        if config.women_day_notified.as_deref() == Some(key.as_str()) {
            return Ok(None);
        }
        config.women_day_notified = Some(key);
        config.save(&self.paths.config)?;
        Ok(Some((end, left)))
    }

    /// The lotus popup (1405/08/23): what `women_day_reminder` reminds of, as long as it holds
    /// and the popup wasn't closed for this period. Marks nothing, so a window opened from the
    /// tray later still shows it.
    pub async fn women_day_due(&self) -> Result<Option<dto::WomenDayDto>> {
        let Some((end, left, key)) = self.women_day_open().await? else {
            return Ok(None);
        };
        if self.config.read().await.women_day_closed.as_deref() == Some(key.as_str()) {
            return Ok(None);
        }
        Ok(Some(dto::WomenDayDto {
            version: dto::DTO_VERSION,
            end,
            jalali: end.jalali(),
            left,
            key,
        }))
    }

    /// The lotus popup was closed for the period `key` names (`WomenDayDto::key`).
    pub async fn close_women_day(&self, key: &str) -> Result<()> {
        let mut config = self.config.write().await;
        config.women_day_closed = Some(key.to_string());
        config.save(&self.paths.config)?;
        Ok(())
    }

    /// The current period's women's day is still to take and its end is near: the period's last
    /// day, the days left to it, and the period as `YYYY/MM`. `None` while it doesn't apply, the
    /// reminder is off, nothing was synced yet, or one is taken.
    async fn women_day_open(&self) -> Result<Option<(Date, u32, String)>> {
        let config = self.config.read().await.clone();
        if !config.women_day || !config.notify_women_day || self.store.last_sync().await?.is_none()
        {
            return Ok(None);
        }
        let today = self.now().0;
        let (y, m) = self.current_period().await;
        let period = self.period_range(y, m).await?;
        let left = DateRange {
            start: today,
            end: period.end,
        }
        .days()
        .count()
        .saturating_sub(1) as u32;
        if left > config.women_day_remind_days {
            return Ok(None);
        }
        let limits = self
            .with_inputs(period, |i| build::leave_limits(i, today))
            .await?;
        if limits.women_allowed == 0 || limits.women_used > 0 {
            return Ok(None);
        }
        Ok(Some((period.end, left, format!("{y}/{m:02}"))))
    }

    /// The women's day: whether it applies, whether to remind of it, and how many days before
    /// the period's end (at most 15).
    pub async fn set_women_day(
        &self,
        on: bool,
        notify: bool,
        days_before: u32,
    ) -> Result<StatusDto> {
        if days_before > 15 {
            return Err(AppError::BadRequest(format!(
                "women's day reminder {days_before} days ahead: at most 15"
            )));
        }
        {
            let mut config = self.config.write().await;
            config.women_day = on;
            config.notify_women_day = notify;
            config.women_day_remind_days = days_before;
            config.save(&self.paths.config)?;
        }
        self.status().await
    }

    /// Whether notifications sound like a punch clock.
    pub async fn set_notify_sound(&self, on: bool) -> Result<StatusDto> {
        {
            let mut config = self.config.write().await;
            config.notify_sound = on;
            config.save(&self.paths.config)?;
        }
        self.status().await
    }

    /// The other notifications: a heads-up `before_minutes` ahead of the leave time (0 = none,
    /// at most two hours), and one when syncing starts failing.
    pub async fn set_notify_options(
        &self,
        before_minutes: u32,
        sync_failure: bool,
    ) -> Result<StatusDto> {
        if before_minutes > 120 {
            return Err(AppError::BadRequest(format!(
                "heads-up {before_minutes} minutes before: at most 120"
            )));
        }
        {
            let mut config = self.config.write().await;
            config.notify_before_minutes = before_minutes;
            config.notify_sync_failure = sync_failure;
            config.save(&self.paths.config)?;
        }
        self.status().await
    }

    /// Official holidays in `range` (`build::holidays`: the server's work calendar, and the
    /// built-in list past what it has entered). Plus any listed in `config.toml`.
    pub async fn holidays(&self, range: DateRange) -> Result<Vec<Date>> {
        // A year either side: the last holiday the server has entered may be outside `range`.
        let around = DateRange {
            start: range.start.add_days(-366),
            end: range.end.add_days(366),
        };
        let calendar: Vec<(Date, bool)> = self
            .store
            .calendar(around)
            .await?
            .into_iter()
            .map(|d| (d.date, d.workday))
            .collect();
        let mut out = build::holidays(&self.ruled_policy().await, &calendar, range);
        let config = self.config.read().await;
        for h in &config.holidays {
            match parse_jalali(h) {
                Some(d) if range.contains(d) && !out.contains(&d) => out.push(d),
                Some(_) => {}
                None => tracing::warn!(holiday = h, "config holiday is not YYYY/MM/DD"),
            }
        }
        out.sort();
        Ok(out)
    }

    /// The days of `range` whose punches were fetched (`Store::synced`) and that the cached work
    /// calendar covers, so an empty work day there really is a day without punches, not one
    /// never fetched or a holiday not yet known.
    async fn known(&self, range: DateRange) -> Result<Vec<Date>> {
        let synced = self.store.synced().await?;
        Ok(self
            .store
            .calendar(range)
            .await?
            .into_iter()
            .map(|d| d.date)
            .filter(|&d| synced.iter().any(|r| r.contains(d)))
            .collect())
    }

    async fn with_inputs<T>(&self, range: DateRange, f: impl FnOnce(&Inputs) -> T) -> Result<T> {
        let noted = self.store.noted(range).await?;
        self.with_noted(range, noted, f).await
    }

    /// `with_inputs` with these noted times in place of the kept ones.
    async fn with_noted<T>(
        &self,
        range: DateRange,
        noted: Vec<domain::Punch>,
        f: impl FnOnce(&Inputs) -> T,
    ) -> Result<T> {
        let punches = self.store.punches(range).await?;
        let leaves = self.store.leaves(range).await?;
        let holidays = self.holidays(range).await?;
        let known = self.known(range).await?;
        let period_start_day = self.period_start_day().await;
        let policy = self.effective_policy().await;
        let remote_dates = self.remote_dates().await;
        let skipped = self.store.skipped_days(range).await?;
        let note_dates = self.store.day_note_dates(range).await?;
        let (today, now) = self.now();
        Ok(f(&Inputs {
            policy: &policy,
            punches: &punches,
            noted: &noted,
            leaves: &leaves,
            holidays: &holidays,
            known: &known,
            period_start_day,
            remote_dates: &remote_dates,
            skipped: &skipped,
            note_dates: &note_dates,
            today,
            now,
        }))
    }

    pub async fn today(&self) -> Result<TodayDto> {
        let (y, m) = self.current_period().await;
        let range = self.period_range(y, m).await?;
        self.with_inputs(range, build::today).await
    }

    /// Today imagined with these times (the simulator): never stored, never sent.
    pub async fn simulate(
        &self,
        arrival: Minutes,
        departure: Minutes,
    ) -> Result<dto::SimulationDto> {
        for at in [arrival, departure] {
            if !(Minutes::ZERO..Minutes::hm(24, 0)).contains(&at) {
                return Err(AppError::BadRequest(format!("time {} out of range", at.0)));
            }
        }
        let (y, m) = self.current_period().await;
        let range = self.period_range(y, m).await?;
        self.with_inputs(range, |i| build::simulate(i, arrival, departure))
            .await
    }

    /// A whole imagined day today (the simulator, asked 1405/09/25): several stays, hourly
    /// leaves, or a whole-day leave. Never stored, never sent. At most 8 stays and 4 leaves, each
    /// within the day, a leave and a closed stay ending after they start.
    pub async fn simulate_day(&self, day: dto::SimDayDto) -> Result<dto::SimulationDto> {
        let day_long = Minutes::ZERO..=Minutes::hm(24, 0);
        if day.stays.len() > 8 || day.leaves.len() > 4 {
            return Err(AppError::BadRequest("too many stays or leaves".into()));
        }
        for s in &day.stays {
            if !day_long.contains(&s.start)
                || s.end
                    .is_some_and(|e| !day_long.contains(&e) || e <= s.start)
            {
                return Err(AppError::BadRequest(format!(
                    "stay {}–{:?} out of range",
                    s.start.0,
                    s.end.map(|e| e.0)
                )));
            }
        }
        for l in &day.leaves {
            if !day_long.contains(&l.start) || !day_long.contains(&l.end) || l.end <= l.start {
                return Err(AppError::BadRequest(format!(
                    "leave {}–{} out of range",
                    l.start.0, l.end.0
                )));
            }
        }
        let (y, m) = self.current_period().await;
        let range = self.period_range(y, m).await?;
        self.with_inputs(range, |i| build::simulate_day(i, &day))
            .await
    }

    /// The help screen: the rules in effect and the required examples worked through them.
    pub async fn help(&self) -> HelpDto {
        build::help(&self.effective_policy().await)
    }

    /// Remote days of the last two months with times noted here but nothing in the system yet,
    /// with those times: what still has to be sent to the system.
    pub async fn remote_not_entered(&self) -> Result<Vec<(Date, Vec<domain::Punch>)>> {
        let range = sync_range(self.now().0);
        self.with_inputs(range, |i| build::remote_not_entered(i, range))
            .await
    }

    /// Writes period `month` (the Jalali month, or the period ending in it) to
    /// `<dir>/shenavar-YYYY-MM.xlsx` (`month_file`): the summary, one row per day with every term
    /// of the formula, the punches (which read back with `xlsx::import_punches`), the requests,
    /// and `_meta`.
    pub async fn export_month(&self, year: i32, month: u8, dir: &Path) -> Result<PathBuf> {
        self.export_month_to(year, month, &dir.join(month_file(year, month)))
            .await
    }

    /// `export_month`, to the file `path` (the one the user chose).
    pub async fn export_month_to(&self, year: i32, month: u8, path: &Path) -> Result<PathBuf> {
        let range = self.period_range(year, month).await?;
        self.export(range, path, xlsx::Sheets::default()).await
    }

    /// Writes `range` (at most a year) to `<dir>/shenavar-YYYYMMDD-YYYYMMDD.xlsx` (Jalali,
    /// `range_file`), with the summary and the sheets asked for.
    pub async fn export_range(
        &self,
        range: DateRange,
        sheets: dto::ExportSheets,
        dir: &Path,
    ) -> Result<PathBuf> {
        self.export_range_to(range, sheets, &dir.join(range_file(range)))
            .await
    }

    /// `export_range`, to the file `path` (the one the user chose).
    pub async fn export_range_to(
        &self,
        range: DateRange,
        sheets: dto::ExportSheets,
        path: &Path,
    ) -> Result<PathBuf> {
        let sheets = xlsx::Sheets {
            days: sheets.days,
            punches: sheets.punches,
            requests: sheets.requests,
            chart: sheets.chart,
        };
        if range.start > range.end || range.end.add_days(-366) > range.start {
            return Err(AppError::BadRequest(
                "range must be ordered and at most a year".into(),
            ));
        }
        self.export(range, path, sheets).await
    }

    async fn export(&self, range: DateRange, path: &Path, sheets: xlsx::Sheets) -> Result<PathBuf> {
        let overtime: Vec<_> = self
            .store
            .overtime(range)
            .await?
            .into_iter()
            .map(|o| xlsx::Overtime {
                date: o.date,
                start: o.start,
                end: o.end,
                status: o.status,
            })
            .collect();
        let (summary, counted, punches, leaves, waiting, period_start_day, daily_leave) = self
            .with_inputs(range, |i| {
                let within = |p: &&domain::Punch| range.contains(p.date);
                let counted: Vec<_> = i.counted().iter().filter(within).copied().collect();
                let punches: Vec<_> = i.punches.iter().filter(within).copied().collect();
                let leaves: Vec<_> = i
                    .leaves
                    .iter()
                    .filter(|l| range.contains(l.date))
                    .cloned()
                    .collect();
                (
                    i.evaluate(range),
                    counted,
                    punches,
                    leaves,
                    range.days().filter(|&d| i.waiting(d)).collect::<Vec<_>>(),
                    i.period_start_day,
                    i.policy.daily_leave,
                )
            })
            .await?;
        // The place is the user's to change, so they are told what to do there; the log has the reason.
        let unsaved = |e: String| {
            tracing::warn!(error = %e, "the workbook wasn't saved");
            AppError::BadRequest(text::files::problem::EXCEL_UNSAVED.into())
        };
        if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            std::fs::create_dir_all(dir).map_err(|e| unsaved(e.to_string()))?;
        }
        xlsx::export(
            path,
            &xlsx::Export {
                title: &xlsx::range_name(range, period_start_day),
                summary: &summary,
                counted: &counted,
                punches: &punches,
                leaves: &leaves,
                overtime: &overtime,
                waiting: &waiting,
                sheets,
                period_start_day,
                daily_leave,
            },
        )
        .map_err(|e| match e {
            xlsx::IoError::Save(e) => unsaved(e),
            e => e.into(),
        })?;
        tracing::info!(path = %path.display(), "exported");
        Ok(path.to_path_buf())
    }

    /// The system's own report of pay period `period` (1–12, named by the month it ends in) of
    /// `year`, as the bytes of a file: what «چاپ» on the system's period page opens. Read-only.
    pub async fn period_report(
        &self,
        year: i32,
        period: u8,
        format: dto::ReportFormat,
    ) -> Result<Vec<u8>> {
        if !(1..=12).contains(&period) {
            return Err(AppError::BadRequest(format!(
                "period {period}: from 1 to 12"
            )));
        }
        let acct = self.account().await?;
        let elmo = acct.system.clone();
        let format = match format {
            dto::ReportFormat::Pdf => provider::ReportFormat::Pdf,
            dto::ReportFormat::Word => provider::ReportFormat::Word,
        };
        tracing::info!(
            year,
            period,
            ?format,
            "asking for the system's period report"
        );
        let file = acct
            .syncer
            .with_session(|s| {
                let elmo = elmo.clone();
                async move { elmo.period_report(&s, year, period, format).await }
            })
            .await
            .map_err(AppError::from);
        // A failure is also the status's «last error», so a problem report carries it.
        let file = self.record("period report", file)?;
        tracing::info!(year, period, bytes = file.len(), "period report");
        Ok(file)
    }

    /// Reads a workbook for import (`sheet`, or the one that looks like times; `mapping`, or the
    /// columns its headers suggest) and says what each row would do. Stores nothing.
    pub async fn import_preview(
        &self,
        bytes: &[u8],
        sheet: Option<&str>,
        mapping: Option<dto::ImportMapping>,
    ) -> Result<dto::ImportPreviewDto> {
        if bytes.len() > IMPORT_MAX_BYTES {
            return Err(too_big());
        }
        let table = xlsx::table::read(bytes, sheet).map_err(unread)?;
        let col = |c: Option<u32>| c.map(|c| c as usize).filter(|&c| c < table.headers.len());
        let m = match mapping {
            Some(m) => xlsx::table::Mapping {
                date: col(m.date),
                arrival: col(m.arrival),
                departure: col(m.departure),
                kind: col(m.kind),
            },
            None => xlsx::table::suggest(&table.headers),
        };
        let rows = table.rows(m);
        let (today, _) = self.now();
        let dates = rows.iter().filter_map(|r| r.date.value());
        let range = DateRange {
            start: dates.clone().min().unwrap_or(today).min(today),
            end: dates.max().unwrap_or(today).max(today),
        };
        let judged = self
            .with_inputs(range, |i| build::import_rows(i, &rows))
            .await?;
        let idx = |c: Option<usize>| c.and_then(|c| u32::try_from(c).ok());
        let total_rows = u32::try_from(judged.len()).unwrap_or(u32::MAX);
        let (rows, hidden, approved_times) = build::shown_import_rows(judged);
        Ok(dto::ImportPreviewDto {
            version: dto::DTO_VERSION,
            sheets: table.sheets,
            sheet: table.sheet,
            columns: table.headers,
            mapping: dto::ImportMapping {
                date: idx(m.date),
                arrival: idx(m.arrival),
                departure: idx(m.departure),
                kind: idx(m.kind),
            },
            rows,
            total_rows,
            hidden,
            approved_times,
        })
    }

    /// The visible sheets of a picked workbook, read without their rows (`xlsx::table::sheets`).
    pub fn import_sheets(&self, bytes: &[u8]) -> Result<Vec<String>> {
        if bytes.len() > IMPORT_MAX_BYTES {
            return Err(too_big());
        }
        xlsx::table::sheets(bytes).map_err(unread)
    }

    /// Imports what `import_preview` judges importable: each such row's times become the day's
    /// noted times (local only, never sent), and a row marked دورکاری on an office weekday
    /// makes its date a remote day. Every row is checked before anything is stored, and the
    /// noted times are stored together.
    pub async fn import_apply(
        &self,
        bytes: &[u8],
        sheet: Option<&str>,
        mapping: Option<dto::ImportMapping>,
    ) -> Result<dto::ImportResultDto> {
        let preview = self.import_preview(bytes, sheet, mapping).await?;
        let rows: Vec<_> = preview
            .rows
            .iter()
            .filter(|r| matches!(r.check, dto::ImportCheck::Ok | dto::ImportCheck::Replaces))
            .collect();
        let new_remote: Vec<Date> = rows
            .iter()
            .filter(|r| r.adds_remote)
            .filter_map(|r| r.date)
            .collect();
        let days: Vec<(Date, Vec<(Minutes, PunchKind)>)> = rows
            .iter()
            .filter_map(|r| {
                let times = std::iter::once((r.arrival?, PunchKind::In))
                    .chain(r.departure.map(|d| (d, PunchKind::Out)))
                    .collect();
                Some((r.date?, times))
            })
            .collect();
        if !new_remote.is_empty() {
            let weekdays = self.effective_policy().await.telework_days;
            let remind = self.config.read().await.notify_remote;
            let mut dates = self.remote_dates().await;
            dates.extend(&new_remote);
            self.set_remote(weekdays, Some(dates), remind).await?;
        }
        self.store.set_noted_days(&days).await?;
        tracing::info!(
            noted = days.len(),
            remote_added = new_remote.len(),
            "imported"
        );
        Ok(dto::ImportResultDto {
            version: dto::DTO_VERSION,
            noted: u32::try_from(days.len()).unwrap_or(u32::MAX),
            remote_added: u32::try_from(new_remote.len()).unwrap_or(u32::MAX),
        })
    }

    /// The arrival the user typed for today (`None` forgets it, and the departure with it).
    /// A noted departure is kept while it is still after the arrival.
    pub async fn set_typed_arrival(&self, at: Option<Minutes>) -> Result<TodayDto> {
        let (date, _) = self.now();
        self.change_side(date, PunchKind::In, at, None).await?;
        self.today().await
    }

    /// Notes the time now as today's arrival or departure (the tray). A departure needs an
    /// arrival; a new arrival drops a departure before it.
    pub async fn note_now(&self, kind: PunchKind) -> Result<TodayDto> {
        let (date, now) = self.now();
        self.change_side(date, kind, Some(now), None).await?;
        self.today().await
    }

    /// One noted time of `date` alone, `None` to forget it: the other stays as it is kept, whatever the screen
    /// that asks last read (the other device may have brought it since). A new arrival drops only a departure
    /// before it, forgetting the arrival forgets both, and a departure takes the system's arrival when none is noted.
    pub async fn note_side(
        &self,
        date: Date,
        kind: PunchKind,
        at: Option<Minutes>,
    ) -> Result<DayDetailDto> {
        let one = DateRange {
            start: date,
            end: date,
        };
        let system = self.with_inputs(one, |i| i.system_arrival(date)).await?;
        self.change_side(date, kind, at, system).await?;
        self.day(date).await
    }

    async fn change_side(
        &self,
        date: Date,
        kind: PunchKind,
        at: Option<Minutes>,
        system: Option<Minutes>,
    ) -> Result<()> {
        let now = self.now();
        self.store
            .change_noted(date, |[arrived, left]| {
                let (arrival, departure) = match (kind, at) {
                    (PunchKind::In, None) => (None, None),
                    (PunchKind::In, Some(at)) => (Some(at), left.filter(|l| *l > at)),
                    (PunchKind::Out, None) => (arrived, None),
                    (PunchKind::Out, Some(at)) => (arrived.or(system), Some(at)),
                };
                check_times(date, now, arrival, departure).map(|()| [arrival, departure])
            })
            .await??;
        tracing::info!(%date, ?kind, noted = at.is_some(), "a time noted");
        Ok(())
    }

    /// The arrival and departure the user notes for `date` (both `None` forgets them): any day
    /// up to today. Kept on this machine only and never sent; the day counts them until the
    /// system has a punch for it, and never when the system has one.
    pub async fn note(
        &self,
        date: Date,
        arrival: Option<Minutes>,
        departure: Option<Minutes>,
    ) -> Result<DayDetailDto> {
        let times = self.check_note(date, arrival, departure)?;
        self.store.set_noted(date, &times).await?;
        tracing::info!(%date, noted = times.len(), "times noted");
        self.day(date).await
    }

    /// What `date` would say with these times noted, before they are (the window that asks for a
    /// time): refused for the same reasons as [`Self::note`]. Nothing is kept or sent.
    pub async fn preview_note(
        &self,
        date: Date,
        arrival: Option<Minutes>,
        departure: Option<Minutes>,
    ) -> Result<dto::NotePreviewDto> {
        let times = self.check_note(date, arrival, departure)?;
        let one = DateRange {
            start: date,
            end: date,
        };
        let (today, _) = self.now();
        let noted: Vec<domain::Punch> = times
            .into_iter()
            .map(|(at, kind)| domain::Punch {
                date,
                at,
                kind,
                status: domain::ApprovalStatus::Pending,
                source: domain::PunchSource::Manual,
            })
            .collect();
        self.with_noted(one, noted, |i| {
            let state = build::day_detail(i, date, None).day.state;
            dto::NotePreviewDto {
                version: dto::DTO_VERSION,
                leave_at: match (date == today).then(|| build::today(i).exit) {
                    Some(dto::ExitState::LeaveAt { at, .. }) => Some(at),
                    _ => None,
                },
                result: match state {
                    dto::DayState::Complete { breakdown, .. } => Some(breakdown.result),
                    _ => None,
                },
            }
        })
        .await
    }

    /// The times to keep for `date`, or why they can't be.
    fn check_note(
        &self,
        date: Date,
        arrival: Option<Minutes>,
        departure: Option<Minutes>,
    ) -> Result<Vec<(Minutes, PunchKind)>> {
        check_times(date, self.now(), arrival, departure)?;
        Ok(arrival
            .map(|a| (a, PunchKind::In))
            .into_iter()
            .chain(departure.map(|d| (d, PunchKind::Out)))
            .collect())
    }

    /// Period `month` of `year`: the Jalali month, or the period ending in it.
    pub async fn month(&self, year: i32, month: u8) -> Result<MonthDto> {
        let range = self.period_range(year, month).await?;
        self.with_inputs(range, |i| build::month(i, year, month))
            .await?
            .ok_or_else(|| AppError::BadRequest(format!("no month {year}/{month}")))
    }

    pub async fn day(&self, date: Date) -> Result<DayDetailDto> {
        let mut day = self.day_figures(date).await?;
        day.note = self.store.day_note(date).await?;
        if day.day.skipped {
            let start = self.config.read().await.period_start_day;
            let (year, month) = date.period(start.clamp(1, domain::MAX_PERIOD_START));
            let month = self.month(year, month).await?;
            let own = match day.day.state {
                dto::DayState::Complete { breakdown, counted } => {
                    counted.unwrap_or(breakdown).result
                }
                dto::DayState::Incomplete {
                    counted: Some(b), ..
                } => b.result,
                _ => domain::Minutes::ZERO,
            };
            let without = month.totals.balance;
            day.left_out = Some(dto::LeftOutDto {
                month: month.month,
                with: without + own,
                without,
            });
        }
        Ok(day)
    }

    /// Keeps the user's own note on `date` (any day, a future one too), or forgets it when the text
    /// is blank. On this machine only: no request, log or problem report has it.
    pub async fn set_day_note(&self, date: Date, text: &str) -> Result<DayDetailDto> {
        let text = text.trim();
        if text.chars().count() > dto::DAY_NOTE_MAX {
            return Err(AppError::BadRequest(format!(
                "a note holds {} characters",
                dto::DAY_NOTE_MAX
            )));
        }
        self.store
            .set_day_note(date, (!text.is_empty()).then_some(text))
            .await?;
        tracing::info!(%date, kept = !text.is_empty(), "day note");
        self.day(date).await
    }

    /// Leaves these days out of the balance, or puts them back. Shenavar's own figures only: the
    /// system isn't told, and a problem on such a day stays one.
    pub async fn set_skipped(&self, dates: &[Date], skipped: bool) -> Result<()> {
        self.store.set_skipped(dates, skipped).await?;
        tracing::info!(days = dates.len(), skipped, "days left out of the balance");
        Ok(())
    }

    /// Keeps a notification in the bell's list, whether or not the system shows it.
    pub async fn add_notice(
        &self,
        kind: dto::NoticeKind,
        title: &str,
        text: &str,
        about: Option<Date>,
    ) -> Result<()> {
        let (day, minute) = self.now();
        let kind = serde_json::to_value(kind).ok();
        self.store
            .add_notice(&store::NewNotice {
                day,
                minute,
                kind: kind
                    .as_ref()
                    .and_then(|k| k.as_str())
                    .unwrap_or("unknown")
                    .to_owned(),
                title: title.to_owned(),
                text: text.to_owned(),
                about,
            })
            .await?;
        Ok(())
    }

    /// The notifications given, newest first.
    pub async fn notices(&self) -> Result<dto::NoticesDto> {
        let items = self.store.notices().await?;
        Ok(dto::NoticesDto {
            version: dto::DTO_VERSION,
            today: self.now().0,
            items: items
                .into_iter()
                .map(|n| dto::NoticeDto {
                    id: n.id,
                    kind: serde_json::from_value(n.is.kind.into())
                        .unwrap_or(dto::NoticeKind::Unknown),
                    title: n.is.title,
                    text: n.is.text,
                    date: n.is.day,
                    jalali: n.is.day.jalali(),
                    at: n.is.minute,
                    about: n.is.about,
                    read: n.read,
                })
                .collect(),
        })
    }

    /// Marks one notification read, or all of them; the list as it is then.
    pub async fn read_notices(&self, id: Option<i64>) -> Result<dto::NoticesDto> {
        self.store.read_notices(id).await?;
        self.notices().await
    }

    /// [`Self::day`] without the user's own note (for the problem report).
    pub(crate) async fn day_figures(&self, date: Date) -> Result<DayDetailDto> {
        let one = DateRange {
            start: date,
            end: date,
        };
        let system = self
            .store
            .system_days(one)
            .await?
            .first()
            .map(|d| SystemDay {
                presence: d.presence,
                leave: d.leave,
                mission: d.mission,
                overtime: d.overtime,
                deficit: d.deficit,
            });
        self.with_inputs(one, |i| build::day_detail(i, date, system))
            .await
    }

    pub async fn issues(&self, range: DateRange) -> Result<IssuesDto> {
        self.with_inputs(range, |i| build::issues(i, range)).await
    }

    /// The profile page as of the last sync that read it.
    pub async fn profile(&self) -> Result<dto::ProfileDto> {
        let p = self.store.profile().await?;
        let seen = self.store.seen_birthdays().await?;
        let ahead = {
            let c = self.config.read().await;
            if c.notify_birthdays {
                c.birthday_days_before.min(MAX_BIRTHDAY_DAYS)
            } else {
                0
            }
        };
        Ok(build::profile(p.as_ref(), &seen, self.now().0, ahead))
    }

    pub async fn leaves(&self, range: DateRange) -> Result<LeavesDto> {
        let balance = self
            .store
            .leave_balance()
            .await?
            .map(|b| dto::LeaveBalance {
                to_end_of_last_period: b.to_end_of_last_period,
                to_end_of_year: b.to_end_of_year,
            });
        let overtime = self.store.overtime(range).await?;
        let mut dto = self
            .with_inputs(range, |i| build::leaves(i, range, balance, &overtime))
            .await?;
        // Today's period and Jalali year, whatever range is shown.
        let today = self.now().0;
        let (y, m) = self.current_period().await;
        let period = self.period_range(y, m).await?;
        let year = build::jalali_year(today);
        let around = DateRange {
            start: year.start.min(period.start),
            end: year.end.max(period.end),
        };
        let mut limits = self
            .with_inputs(around, |i| build::leave_limits(i, today))
            .await?;
        limits.year_known =
            year.start >= sync_range(today).start || self.store.year_leaves_read().await?.is_some();
        dto.limits = Some(limits);
        Ok(dto)
    }

    /// `from`..`to` as given to `issues` and `leaves` (see `parse_date`); a missing end defaults
    /// to the current period's. At most a year.
    pub async fn range(&self, from: Option<&str>, to: Option<&str>) -> Result<DateRange> {
        let (y, m) = self.current_period().await;
        let month = self.period_range(y, m).await?;
        let r = DateRange {
            start: from.map_or(Ok(month.start), parse_date)?,
            end: to.map_or(Ok(month.end), parse_date)?,
        };
        if r.start > r.end || r.end.add_days(-366) > r.start {
            return Err(AppError::BadRequest(
                "range must be ordered and at most a year".into(),
            ));
        }
        Ok(r)
    }
}

/// A stored sign-in at an address whose name doesn't say which system it is (the old site, an IP,
/// a mock): ask the address once, at startup, and keep a yes in `config.toml`. Unreachable (away
/// from the office) or the old site stays `Auto`, and is asked again at the next login: only a yes
/// is kept, so being offline never fixes the wrong system. An address that answered as the old
/// site is noted (`old_site_at`) and not asked again at startup, so the window doesn't wait on it.
pub async fn settle_system(config: &mut Config, path: &Path) -> Result<()> {
    if config.system != SystemKind::Auto
        || config.username.is_none()
        || SystemKind::named(&config.base_url).is_some()
        || config.old_site_at.as_deref() == Some(config.base_url.as_str())
    {
        return Ok(());
    }
    let Ok(url) = config.base_url.parse::<url::Url>() else {
        return Ok(());
    };
    let answer = EsProvider::new(url)
        .accepting_any_certificate(config.accept_invalid_certs)
        .with_timeout(std::time::Duration::from_secs(5))
        .answers_new_system()
        .await;
    match answer {
        Some(true) => {
            config.system = SystemKind::Es;
            config.old_site_at = None;
        }
        Some(false) => config.old_site_at = Some(config.base_url.clone()),
        None => return Ok(()),
    }
    config.save(path)?;
    Ok(())
}

/// Whether the address answers like the new system's app (it serves `config.json`). `false` for
/// the old site, and also when nothing answers: only a yes is ever trusted.
async fn asks_new_system(
    base_url: &str,
    accept_invalid: bool,
    timeout: std::time::Duration,
) -> bool {
    let Ok(url) = base_url.parse::<url::Url>() else {
        return false;
    };
    EsProvider::new(url)
        .accepting_any_certificate(accept_invalid)
        .with_timeout(timeout)
        .is_new_system()
        .await
}

fn account_for(
    config: &Config,
    username: &str,
    store: &Store,
    secrets: &Arc<dyn SecretStore>,
    paths: &Paths,
) -> Result<Account> {
    let url: url::Url = config
        .base_url
        .parse()
        .map_err(|e| AppError::BadRequest(format!("base_url: {e}")))?;
    let system: Arc<dyn AttendanceSystem> = match config.system.resolve(&config.base_url) {
        SystemKind::Es => {
            Arc::new(EsProvider::new(url).accepting_any_certificate(config.accept_invalid_certs))
        }
        _ => Arc::new(
            ElmoProvider::new(url)
                .accepting_any_certificate(config.accept_invalid_certs)
                .with_answers_in(answers_dir(paths)),
        ),
    };
    let provider: Arc<dyn AttendanceProvider> = system.clone();
    Ok(Account {
        system,
        syncer: Arc::new(
            Syncer::new(provider, store.clone(), secrets.clone(), username)
                .with_close_other_session(config.close_other_session),
        ),
        full_name: None,
        leave_types: None,
    })
}

/// From the first day of the previous Jalali month to the last day of this one. Covers every
/// past day of the current period, whatever day periods start on (they start in the previous
/// month at the earliest).
/// The furthest ahead a colleague's birthday is reminded.
pub const MAX_BIRTHDAY_DAYS: u32 = 30;

/// «ثبت سریع»'s entry and exit from the config, kept clear of the core-hour penalty: the entry
/// no later than the core start, the exit no earlier than the core end.
/// The quick-fill entry and exit chosen, kept inside what the policy can count: entry from the
/// window's start to the core start, exit from the core end to the window's end.
fn quick_times(config: &store::Config, policy: &Policy) -> (Minutes, Minutes) {
    let (earliest, latest) = build::quick_limits(policy);
    (
        Minutes(config.quick_entry)
            .min(policy.core_start)
            .max(earliest),
        Minutes(config.quick_exit).max(policy.core_end).min(latest),
    )
}

pub fn sync_range(today: Date) -> DateRange {
    let j = today.jalali();
    let (py, pm) = if j.month == 1 {
        (j.year - 1, 12)
    } else {
        (j.year, j.month - 1)
    };
    DateRange {
        start: DateRange::jalali_month(py, pm).expect("valid month").start,
        end: DateRange::jalali_month(j.year, j.month)
            .expect("valid month")
            .end,
    }
}

fn wire_format(f: dto::ReportFormat) -> provider_elmosanat::wire::ReportFormat {
    match f {
        dto::ReportFormat::Pdf => provider_elmosanat::wire::ReportFormat::Pdf,
        dto::ReportFormat::Word => provider_elmosanat::wire::ReportFormat::Word,
    }
}

/// The name a saved system report starts with: `shenavar-report-1405-07.pdf`.
pub fn report_file(year: i32, period: u8, format: dto::ReportFormat) -> String {
    format!(
        "shenavar-report-{year}-{period:02}.{}",
        wire_format(format).extension()
    )
}

/// The name an export of period `month` of `year` starts with: `shenavar-1405-07.xlsx`.
pub fn month_file(year: i32, month: u8) -> String {
    format!("shenavar-{year}-{month:02}.xlsx")
}

/// The name an export of `range` starts with: `shenavar-14050621-14050720.xlsx` (Jalali).
pub fn range_file(range: DateRange) -> String {
    let (s, e) = (range.start.jalali(), range.end.jalali());
    format!(
        "shenavar-{}{:02}{:02}-{}{:02}{:02}.xlsx",
        s.year, s.month, s.day, e.year, e.month, e.day
    )
}

fn too_big() -> AppError {
    AppError::BadRequest(text::files::problem::EXCEL_TOO_BIG.into())
}

/// Why a picked workbook can't be read, in words for its user; the log has the reader's own.
fn unread(e: xlsx::IoError) -> AppError {
    tracing::warn!(error = %e, "the workbook wasn't read");
    AppError::BadRequest(
        match e {
            xlsx::IoError::Locked => text::files::problem::EXCEL_LOCKED,
            _ => text::files::problem::EXCEL_UNREAD,
        }
        .into(),
    )
}

/// ISO `2026-10-04`, or Jalali `1405/07/12`. An ISO year before 1900 is refused: `1405-07-12`
/// is a valid Gregorian date, and almost certainly a Jalali date with the wrong separator.
pub fn parse_date(s: &str) -> Result<Date> {
    if s.contains('/') {
        return parse_jalali(s).ok_or_else(|| AppError::BadRequest(format!("bad date {s:?}")));
    }
    let d: Date = s.parse().map_err(AppError::BadRequest)?;
    if d.year < 1900 {
        return Err(AppError::BadRequest(format!(
            "{s:?}: ISO dates only; write Jalali as YYYY/MM/DD"
        )));
    }
    Ok(d)
}

/// `"1405/07/13"` → date.
pub fn parse_jalali(s: &str) -> Option<Date> {
    let mut it = s.trim().split('/').map(str::parse::<i32>);
    let (y, m, d) = (it.next()?.ok()?, it.next()?.ok()?, it.next()?.ok()?);
    if it.next().is_some() {
        return None;
    }
    Date::from_jalali(y, u8::try_from(m).ok()?, u8::try_from(d).ok()?)
}

/// Where the server's answers to submitted requests are kept, sanitized: next to the database,
/// outside the log folder, so problem reports never carry them.
pub fn answers_dir(paths: &Paths) -> PathBuf {
    paths
        .db
        .parent()
        .map_or_else(|| PathBuf::from("answers"), |d| d.join("answers"))
}

fn policy_path(paths: &Paths) -> PathBuf {
    paths.config.with_file_name("policy.toml")
}

/// Key material for the encrypted-file fallback when no OS keyring exists.
fn machine_secret() -> String {
    let id = std::fs::read_to_string("/etc/machine-id").unwrap_or_default();
    let user = std::env::var("USER")
        .or_else(|_| std::env::var("USERNAME"))
        .unwrap_or_default();
    format!("{}:{user}", id.trim())
}

/// Whether a day's noted times can stand, `now` being today and its clock time. Forgetting always can (e.g. a
/// remote weekday the user since turned off).
fn check_times(
    date: Date,
    (today, now): (Date, Minutes),
    arrival: Option<Minutes>,
    departure: Option<Minutes>,
) -> Result<()> {
    let bad = |why: String| Err(AppError::BadRequest(why));
    if arrival.is_some() && date > today {
        return bad(format!(
            "{date}: times can be noted only for a day up to today"
        ));
    }
    for at in arrival.iter().chain(departure.iter()) {
        if !(Minutes::ZERO..Minutes::hm(24, 0)).contains(at) {
            return bad(format!("time {} out of range", at.0));
        }
    }
    match (arrival, departure) {
        (None, Some(_)) => bad("a departure needs an arrival".into()),
        (Some(a), Some(d)) if d <= a => bad("the departure must be after the arrival".into()),
        (_, Some(d)) if date == today && d > now => {
            bad("today's departure can't be later than now".into())
        }
        _ => Ok(()),
    }
}

/// A date as the config writes it.
/// The days the user marked one by one: remote, or at the office on a weekday that is remote.
pub(crate) fn remote_marks(config: &Config) -> std::collections::BTreeMap<Date, bool> {
    let of = |dates: &[String], remote| config_dates(dates).into_iter().map(move |d| (d, remote));
    of(&config.office_dates, false)
        .chain(of(&config.remote_dates, true))
        .collect()
}

pub(crate) fn set_remote_marks(
    config: &mut Config,
    marks: &std::collections::BTreeMap<Date, bool>,
) {
    let of = |remote| {
        let days = marks.iter().filter(move |(_, r)| **r == remote);
        days.map(|(d, _)| config_date(*d)).collect()
    };
    config.remote_dates = of(true);
    config.office_dates = of(false);
}

fn config_date(d: Date) -> String {
    let j = d.jalali();
    format!("{}/{:02}/{:02}", j.year, j.month, j.day)
}

/// Dates from the config, in order; a malformed one is logged and skipped.
fn config_dates(written: &[String]) -> Vec<Date> {
    let mut out: Vec<Date> = written
        .iter()
        .filter_map(|s| {
            let d = parse_jalali(s);
            if d.is_none() {
                tracing::warn!(date = s, "a date in the config is not YYYY/MM/DD");
            }
            d
        })
        .collect();
    out.sort();
    out.dedup();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sync_range_spans_two_months() {
        let r = sync_range(Date::from_jalali(1405, 7, 19).unwrap());
        assert_eq!(r.start, Date::from_jalali(1405, 6, 1).unwrap());
        assert_eq!(r.end, Date::from_jalali(1405, 7, 30).unwrap());
        let r = sync_range(Date::from_jalali(1405, 1, 5).unwrap());
        assert_eq!(r.start, Date::from_jalali(1404, 12, 1).unwrap());
    }

    #[test]
    fn jalali_strings() {
        assert_eq!(parse_jalali("1405/07/13"), Date::from_jalali(1405, 7, 13));
        assert_eq!(parse_jalali("1405/7/13/1"), None);
        assert_eq!(parse_jalali("13"), None);
    }
}
