//! Adapter for the new Elm-o-Sanat (`es.example.com`): a JSON API (`eslic.example.com/api/`) behind
//! a React app. Everything known about it is in `docs/elmosanat-es-api.md`; the answers it reads
//! are in `fixtures/elmosanat-es-json/`.
//!
//! Reads: login, punches, leaves, daily results, work calendar, balance and profile (with the work
//! group from «کارکرد» and today's description from the navbar), the leave types the employee may
//! file, the punch- and leave-request archives' open requests (so a pending request counts), and
//! the overtime-permit archive (its hourly permits; the row was never seen filled). Writes (`submit`): **manual punches**, from the body the «+» of
//! «تردد و کارکرد» sends, recorded from the user's own filing on 1405/08/27, and **leaves**
//! (1405/09/07), from the «+» → مرخصی form's body as the site's code builds it (never watched:
//! the user's first real leave is its test; `docs/elmosanat-es-api.md`, Write paths). Overtime
//! permits, editing and withdrawing are not built, and `capabilities` says so. A request is found
//! again by diffing the archive's ids, never by the answer (it carries none), and the write is
//! never sent twice. The system refuses a request with an empty reason, so one is always sent
//! (Settings' default reason for a punch; the note, else the type's name, for a leave).
//!
//! Auth: `Authorization: ETSBearer <JWT>`, valid 30 minutes, refreshed once on a 401 with the
//! rotating refresh token. Tokens live in memory only. A rejected login is never retried, and
//! never "probed": the account locks after five failures.

pub mod json;
pub mod map;
pub mod wire;

use std::collections::{HashMap, HashSet};
use std::error::Error as _;
use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use domain::{ApprovalStatus, Date, DateRange, Leave, Minutes, Punch, PunchKind, jalali_month_len};
use provider::{
    AttendanceProvider, AttendanceSystem, Capabilities, Credentials, DayWork, Home, LeaveBalance,
    LeaveSort, LeaveType, OvertimeRequest, Probe, ProviderError, Request, RequestId, Result,
    Session, Withdrawal,
};
use reqwest::{Method, StatusCode, header, redirect};
use serde::de::DeserializeOwned;
use url::Url;

use crate::json::{
    ArchiveRow, DailyData, DayRow, Envelope, ExtraWorkRow, IoRange, IoRule, LeaveRow, LoginData,
    MissionRow, MissionRule, MissionType, PeriodRow, RefreshData, RemainVacation, SpaConfig,
    UserProfile, VacationType, WorkingYears,
};
use crate::map::EsLeaveType;

/// How many times a filed request is looked for in the archive before it is called unconfirmed,
/// and how long to wait between looks (the archive may lag a moment behind the write).
const CONFIRM_LOOKS: u32 = 3;
const CONFIRM_WAIT: Duration = Duration::from_millis(700);

/// Today by the computer's clock (UTC: a day's edge only widens a window). `None` for a date
/// the calendar can't make, which never happens for a real clock.
fn today() -> Option<Date> {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    // Days since 1970-01-01 to a civil date (Howard Hinnant's algorithm).
    let z = secs.div_euclid(86_400) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    Date::new(year as i32, month as u8, day as u8)
}

/// The archive's date range for `range`: whole Jalali years from the earlier of the range's year
/// and `this_year` to the later one. Which date `beginDate`/`endDate` filter on (the punch's day
/// or the day it was filed) isn't known, and a request for an old day is filed today, so the
/// window covers both; the rows are then picked by their punch's day.
pub fn archive_window(range: DateRange, this_year: i32) -> (Date, Date) {
    let first = range.start.jalali().year.min(this_year);
    let last = range.end.jalali().year.max(this_year);
    let day = |y, m, d| Date::from_jalali(y, m, d).expect("a real Jalali date");
    (day(first, 1, 1), day(last, 12, jalali_month_len(last, 12)))
}

/// How long a period's daily results are reused: a sync asks for punches, leaves and day results
/// in a row, and the three read the same answer.
const DAYS_TTL: Duration = Duration::from_secs(30);

/// Each period's «کارکرد», with when it was read.
type DaysCache = HashMap<i64, (Instant, Arc<Vec<DayRow>>)>;

/// A pay period (21st to 20th, named by the month it ends in).
#[derive(Debug, Clone, Copy)]
struct Period {
    /// A database id, not the period's number.
    id: i64,
    start: Date,
    stop: Date,
}

#[derive(Default)]
struct Auth {
    access: Option<String>,
    refresh: Option<String>,
    user_id: Option<i64>,
    /// The employee's own id (`BusinessPartnerId`), for the reads that take it.
    employee_id: Option<i64>,
}

#[derive(Clone)]
struct Years {
    /// `(Jalali year, working-year id)`.
    list: Vec<(i32, i64)>,
    current: Option<i32>,
}

pub struct EsProvider {
    /// What the user typed: the app (`https://es.example.com`) or the API's own host.
    base: Url,
    http: reqwest::Client,
    timeout: Duration,
    retries: u32,
    retry_delay: Duration,
    /// The API's root (ends in `api/`), found once from `config.json`.
    api: tokio::sync::OnceCell<Url>,
    auth: Mutex<Auth>,
    /// One refresh at a time: the refresh token rotates, so a second one would be refused.
    refresh_lock: tokio::sync::Mutex<()>,
    years: Mutex<Option<Years>>,
    periods: Mutex<HashMap<i32, Arc<Vec<Period>>>>,
    days: Mutex<DaysCache>,
    /// The leave types the employee may file, read once per sign-in (`leave_types`).
    leave_types: Mutex<Option<Arc<Vec<EsLeaveType>>>>,
}

impl EsProvider {
    pub fn new(base: Url) -> Self {
        EsProvider {
            base,
            http: client(false),
            timeout: Duration::from_secs(30),
            retries: 2,
            retry_delay: Duration::from_secs(1),
            api: tokio::sync::OnceCell::new(),
            auth: Mutex::new(Auth::default()),
            refresh_lock: tokio::sync::Mutex::new(()),
            years: Mutex::new(None),
            periods: Mutex::new(HashMap::new()),
            days: Mutex::new(HashMap::new()),
            leave_types: Mutex::new(None),
        }
    }

    /// Accepts any TLS certificate, unchecked (the user's Settings switch, off by default).
    pub fn accepting_any_certificate(mut self, on: bool) -> Self {
        if on {
            self.http = client(true);
        }
        self
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Sends a read that got no answer up to `retries` more times, waiting `delay` before the
    /// first retry and twice as long before each next one. Logins are never sent again.
    pub fn with_retries(mut self, retries: u32, delay: Duration) -> Self {
        self.retries = retries;
        self.retry_delay = delay;
        self
    }

    pub fn base_url(&self) -> &Url {
        &self.base
    }

    // ---- transport

    /// One request, sent again while it gets no answer and `resend` allows it (reads only).
    async fn send(
        &self,
        method: Method,
        url: Url,
        body: Option<&serde_json::Value>,
        token: Option<&str>,
        resend: bool,
    ) -> Result<(StatusCode, String)> {
        let attempts = if resend { self.retries + 1 } else { 1 };
        let mut delay = self.retry_delay;
        for attempt in 1..=attempts {
            let last = attempt == attempts;
            let mut req = self
                .http
                .request(method.clone(), url.clone())
                .timeout(self.timeout);
            if let Some(t) = token {
                req = req.header(header::AUTHORIZATION, format!("ETSBearer {t}"));
            }
            if let Some(b) = body {
                req = req.json(b);
            }
            match req.send().await {
                Ok(r) => {
                    let status = r.status();
                    if !last && matches!(status.as_u16(), 502..=504) {
                        tokio::time::sleep(delay).await;
                        delay *= 2;
                        continue;
                    }
                    let text = r
                        .text()
                        .await
                        .map_err(|e| ProviderError::Network(describe(&e)))?;
                    return Ok((status, text));
                }
                Err(e) if !last && (e.is_connect() || e.is_timeout()) => {
                    tracing::debug!(error = %describe(&e), attempt, "no answer; sending again");
                    tokio::time::sleep(delay).await;
                    delay *= 2;
                }
                Err(e) => return Err(ProviderError::Network(describe(&e))),
            }
        }
        Err(ProviderError::Network("no answer".into()))
    }

    /// The API's root. The app (`es.`) names it in `config.json`; an address that already is the
    /// API's host (`eslic.`) is used as it is. Without a `config.json` (404) the address itself
    /// is the API, which is how the local mock serves.
    async fn api(&self) -> Result<&Url> {
        self.api
            .get_or_try_init(|| async {
                let host = self.base.host_str().unwrap_or("");
                let mut root = if host.starts_with("eslic.") {
                    self.base.clone()
                } else {
                    let url = self
                        .base
                        .join(wire::CONFIG)
                        .map_err(|e| ProviderError::Malformed(e.to_string()))?;
                    let (status, text) = self.send(Method::GET, url, None, None, true).await?;
                    match status.as_u16() {
                        200..=299 => {
                            let c: SpaConfig = serde_json::from_str(&text).map_err(|e| {
                                ProviderError::Malformed(format!("config.json: {e}"))
                            })?;
                            Url::parse(&c.base_url).map_err(|e| {
                                ProviderError::Malformed(format!("config.json baseUrl: {e}"))
                            })?
                        }
                        404 => self.base.clone(),
                        code => return Err(ProviderError::Server(code)),
                    }
                };
                if !root.path().ends_with('/') {
                    let path = format!("{}/", root.path());
                    root.set_path(&path);
                }
                root.join("api/")
                    .map_err(|e| ProviderError::Malformed(e.to_string()))
            })
            .await
    }

    async fn route(&self, route: &str, query: &[(&str, String)]) -> Result<Url> {
        let mut url = self
            .api()
            .await?
            .join(route)
            .map_err(|e| ProviderError::Malformed(e.to_string()))?;
        if !query.is_empty() {
            url.query_pairs_mut()
                .extend_pairs(query.iter().map(|(k, v)| (*k, v.as_str())));
        }
        Ok(url)
    }

    /// The access token in use: the refreshed one if there is one, else the session's.
    fn token(&self, s: &Session) -> String {
        self.auth
            .lock()
            .expect("not poisoned")
            .access
            .clone()
            .unwrap_or_else(|| s.token.clone())
    }

    /// Trades the refresh token for new tokens, once for everyone waiting on a 401 (`stale` is
    /// the access token that was refused). A refusal is `SessionExpired`: the syncer logs in
    /// again with the stored password.
    async fn refresh(&self, stale: &str) -> Result<()> {
        let _one_at_a_time = self.refresh_lock.lock().await;
        let (refresh, user_id, current) = {
            let a = self.auth.lock().expect("not poisoned");
            (a.refresh.clone(), a.user_id, a.access.clone())
        };
        if current.as_deref().is_some_and(|c| c != stale) {
            return Ok(()); // someone else already did
        }
        let (Some(refresh), Some(user_id)) = (refresh, user_id) else {
            return Err(ProviderError::SessionExpired);
        };
        let url = self.route(wire::REFRESH, &[]).await?;
        let body = serde_json::json!({ "UserId": user_id, "RefreshToken": refresh });
        let (status, text) = self
            .send(Method::POST, url, Some(&body), Some(stale), true)
            .await?;
        let data = status
            .is_success()
            .then(|| serde_json::from_str::<Envelope<RefreshData>>(&text).ok())
            .flatten()
            .and_then(|e| e.data);
        let Some(data) = data else {
            tracing::info!(status = status.as_u16(), "token refresh refused");
            return Err(ProviderError::SessionExpired);
        };
        let mut a = self.auth.lock().expect("not poisoned");
        a.access = Some(data.access);
        a.refresh = Some(data.refresh);
        Ok(())
    }

    /// A read of `route`, as the signed-in user, with its `Data`.
    async fn read<T: DeserializeOwned>(
        &self,
        s: &Session,
        method: Method,
        route: &str,
        query: &[(&str, String)],
        body: Option<serde_json::Value>,
    ) -> Result<T> {
        let mut refreshed = false;
        loop {
            let token = self.token(s);
            let url = self.route(route, query).await?;
            let (status, text) = self
                .send(method.clone(), url, body.as_ref(), Some(&token), true)
                .await?;
            match status.as_u16() {
                200..=299 => return data_of(&text),
                401 if !refreshed => {
                    refreshed = true;
                    self.refresh(&token).await?;
                }
                401 => return Err(ProviderError::SessionExpired),
                403 => return Err(ProviderError::Refused(message_of(&text))),
                code => return Err(ProviderError::Server(code)),
            }
        }
    }

    async fn get<T: DeserializeOwned>(
        &self,
        s: &Session,
        route: &str,
        query: &[(&str, String)],
    ) -> Result<T> {
        self.read(s, Method::GET, route, query, None).await
    }

    /// A write to `route`. **Never sent twice**: a lost answer may still have been a filed request,
    /// so a network error comes back as it is for the caller to settle by looking in the archive.
    /// The one exception is a 401, which means nothing was processed: refresh and send once more.
    async fn write(
        &self,
        s: &Session,
        route: &str,
        body: &serde_json::Value,
    ) -> Result<(StatusCode, String)> {
        let mut refreshed = false;
        loop {
            let token = self.token(s);
            let url = self.route(route, &[]).await?;
            let (status, text) = self
                .send(Method::POST, url, Some(body), Some(&token), false)
                .await?;
            if status.as_u16() == 401 {
                if refreshed {
                    return Err(ProviderError::SessionExpired);
                }
                refreshed = true;
                self.refresh(&token).await?;
                continue;
            }
            return Ok((status, text));
        }
    }

    /// The punch-request archive over `archive_window` of `range` (every row, whatever its state).
    async fn archive(&self, s: &Session, range: DateRange) -> Result<Vec<ArchiveRow>> {
        let this_year = today().map_or(range.end.jalali().year, |d| d.jalali().year);
        let (from, to) = archive_window(range, this_year);
        self.get(
            s,
            wire::IO_ARCHIVE,
            &[
                ("beginDate", wire::jalali_text(from)),
                ("endDate", wire::jalali_text(to)),
                ("requestState", String::new()),
            ],
        )
        .await
    }

    /// The id of the request that appeared in the archive for this punch since `known` (the ids
    /// before the write), looking up to `looks` times. `None`: nothing new.
    async fn new_request(
        &self,
        s: &Session,
        known: &HashSet<i64>,
        punch: (Date, Minutes, PunchKind),
        looks: u32,
    ) -> Result<Option<i64>> {
        let day = DateRange {
            start: punch.0,
            end: punch.0,
        };
        for look in 1..=looks {
            let rows = self.archive(s, day).await?;
            let found = rows
                .iter()
                .filter(|r| {
                    !known.contains(&r.id) && map::is_request_for(r, punch.0, punch.1, punch.2)
                })
                .map(|r| r.id)
                .max();
            if found.is_some() || look == looks {
                return Ok(found);
            }
            tokio::time::sleep(CONFIRM_WAIT).await;
        }
        Ok(None)
    }

    /// The leave types, read once per sign-in while the system lists any. An empty list is the
    /// system's own answer (the account has no leave type set up, 1405/09/08): it is **not** kept,
    /// so the next sync asks again, and the built-in list never stands in for it — that would file
    /// a type the system didn't offer. A failed read is empty too (logged), never the built-in list.
    async fn es_leave_types(&self, s: &Session) -> Arc<Vec<EsLeaveType>> {
        if let Some(t) = self.leave_types.lock().expect("not poisoned").clone() {
            return t;
        }
        match self
            .get::<Vec<VacationType>>(s, wire::LEAVE_TYPES, &[])
            .await
        {
            Ok(rows) => {
                let t = Arc::new(map::leave_types_of(&rows));
                tracing::info!(
                    read = rows.len(),
                    filed = t.len(),
                    "the leave types the system lists"
                );
                if t.is_empty() {
                    // The account has none: ask again next sync (HR may set them up), and offer
                    // nothing meanwhile.
                    return t;
                }
                *self.leave_types.lock().expect("not poisoned") = Some(t.clone());
                t
            }
            Err(e) => {
                tracing::warn!(error = %e, "the leave types weren't read; none offered this time");
                Arc::new(Vec::new())
            }
        }
    }

    /// The leave-request archive over `archive_window` of `range` (every row, whatever its state).
    async fn leave_archive(&self, s: &Session, range: DateRange) -> Result<Vec<LeaveRow>> {
        let this_year = today().map_or(range.end.jalali().year, |d| d.jalali().year);
        let (from, to) = archive_window(range, this_year);
        self.get(
            s,
            wire::LEAVE_ARCHIVE,
            &[
                ("beginDate", wire::jalali_text(from)),
                ("endDate", wire::jalali_text(to)),
                ("requestState", String::new()),
            ],
        )
        .await
    }

    /// The id of the leave request that appeared in the archive since `known`, looking up to
    /// `looks` times: a new row of this type whose first day is `days.start`. `None`: nothing new.
    async fn new_leave(
        &self,
        s: &Session,
        known: &HashSet<i64>,
        types: &[EsLeaveType],
        sort: LeaveSort,
        days: DateRange,
        looks: u32,
    ) -> Result<Option<i64>> {
        for look in 1..=looks {
            let rows = self.leave_archive(s, days).await?;
            let found = rows
                .iter()
                .filter_map(|r| map::leave_request_of(r, types).ok())
                .filter(|r| !known.contains(&r.id) && r.sort == sort && r.days.start == days.start)
                .map(|r| r.id)
                .max();
            if found.is_some() || look == looks {
                return Ok(found);
            }
            tokio::time::sleep(CONFIRM_WAIT).await;
        }
        Ok(None)
    }

    /// Files a leave as the «+» → مرخصی form does (`map::add_vacation_body`), and finds it again
    /// in the leave archive, as `submit` does a punch:
    ///
    /// - The type must be one the system lists for the employee, and its rule must not say
    ///   `IsRequestable: false`.
    /// - A pending request of the same type, days (and times) is returned and nothing is sent;
    ///   an approved one is refused. An archive row it can't read (the real rows were never seen)
    ///   stops it: nothing is sent rather than risk filing the leave twice.
    /// - After the write, whatever it answered, the archive is read again: a new row of this type
    ///   starting that day is the request. None on a 2xx or a lost answer is `Unconfirmed`, none
    ///   on another 4xx is `Refused` with the server's words, none on a 5xx is `Server`.
    async fn submit_leave(
        &self,
        s: &Session,
        sort: LeaveSort,
        days: DateRange,
        times: Option<(Minutes, Minutes)>,
        note: &str,
    ) -> Result<RequestId> {
        let types = self.es_leave_types(s).await;
        let Some(t) = types.iter().find(|t| t.sort == sort).cloned() else {
            return Err(ProviderError::Refused(format!(
                "the system offers no {sort:?} leave to this account"
            )));
        };
        let rule: IoRule = self
            .get(s, wire::LEAVE_RULE, &[("vacationId", t.id.to_string())])
            .await?;
        if rule.requestable == Some(false) {
            return Err(ProviderError::Refused(format!(
                "the system takes no request for «{}» now",
                t.name
            )));
        }
        let employee = self.employee_id(s).await?;
        let before = self.leave_archive(s, days).await?;
        // Can't tell whether it is already there: send nothing rather than file it twice.
        map::leave_archive_readable(&before, &types, sort, days).map_err(|why| {
            ProviderError::Refused(format!(
                "{why}; look in the system and file the leave there"
            ))
        })?;
        for row in before
            .iter()
            .filter(|r| map::is_leave_request_for(r, &types, sort, days, times))
        {
            let Ok(r) = map::leave_request_of(row, &types) else {
                continue;
            };
            match r.status {
                ApprovalStatus::Pending => return Ok(RequestId(r.id.to_string())),
                ApprovalStatus::Approved => {
                    return Err(ProviderError::Refused(
                        "an approved leave for those days already exists".into(),
                    ));
                }
                ApprovalStatus::Rejected => {}
            }
        }
        let known: HashSet<i64> = before
            .iter()
            .filter_map(|r| r.id.or(r.registration_id))
            .collect();
        // The system refuses an empty reason (it did for a punch): the note, else the type's name.
        let reason = match note.trim() {
            "" => t.name.clone(),
            n => n.to_string(),
        };
        let body = map::add_vacation_body(employee, &t, days, times, &reason, note);
        tracing::info!(?days, ?times, ?sort, id = t.id, "filing a leave request");
        let sent = self.write(s, wire::ADD_LEAVE, &body).await;
        let looks = match &sent {
            Ok((status, _)) if status.is_success() => CONFIRM_LOOKS,
            _ => 1,
        };
        let found = match self.new_leave(s, &known, &types, sort, days, looks).await {
            Ok(found) => found,
            Err(e) => {
                return Err(match sent {
                    Err(ProviderError::SessionExpired) => ProviderError::SessionExpired,
                    _ => ProviderError::Unconfirmed(format!(
                        "the leave archive couldn't be read afterwards: {e}"
                    )),
                });
            }
        };
        if let Some(id) = found {
            return Ok(RequestId(id.to_string()));
        }
        settle(sent)
    }

    /// The mission archive over `archive_window` of `range` (every row, whatever its state).
    async fn mission_archive(&self, s: &Session, range: DateRange) -> Result<Vec<MissionRow>> {
        let this_year = today().map_or(range.end.jalali().year, |d| d.jalali().year);
        let (from, to) = archive_window(range, this_year);
        self.get(
            s,
            wire::MISSION_ARCHIVE,
            &[
                ("beginDate", wire::jalali_text(from)),
                ("endDate", wire::jalali_text(to)),
                ("requestState", String::new()),
            ],
        )
        .await
    }

    /// The id of the mission that appeared in the archive on `date` since `known`, looking up to
    /// `looks` times. `None`: nothing new.
    async fn new_mission(
        &self,
        s: &Session,
        known: &HashSet<i64>,
        date: Date,
        looks: u32,
    ) -> Result<Option<i64>> {
        let day = DateRange {
            start: date,
            end: date,
        };
        for look in 1..=looks {
            let rows = self.mission_archive(s, day).await?;
            let found = rows
                .iter()
                .filter_map(map::mission_of)
                .filter(|m| !known.contains(&m.id) && m.date == date)
                .map(|m| m.id)
                .max();
            if found.is_some() || look == looks {
                return Ok(found);
            }
            tokio::time::sleep(CONFIRM_WAIT).await;
        }
        Ok(None)
    }

    /// Files a remote day as a telework mission (`map::telework_mission`: «دورکاری», hourly) the
    /// way the mission form does (`map::add_mission_body`), and finds it again in the mission
    /// archive, as `submit` does a punch:
    ///
    /// - The kind must be one the system lists for the employee on that day, and its rule must not
    ///   say `IsRequestable: false` or `MissionActivation: false`.
    /// - A pending mission with the same day and times is returned and nothing is sent; one that
    ///   isn't refused and overlaps the times is refused (never two on a day by accident).
    /// - After the write, whatever it answered, the archive is read again: a new mission on that
    ///   day is the request. None on a 2xx or a lost answer is `Unconfirmed`, none on another 4xx
    ///   is `Refused` with the server's words, none on a 5xx is `Server`.
    async fn submit_mission(
        &self,
        s: &Session,
        date: Date,
        (start, end): (Minutes, Minutes),
        note: &str,
    ) -> Result<RequestId> {
        let types: Vec<MissionType> = self
            .get(
                s,
                wire::MISSION_TYPES,
                &[("beginDate", wire::jalali_text(date))],
            )
            .await?;
        let Some(t) = map::telework_mission(&types).cloned() else {
            return Err(ProviderError::Refused(
                "the system offers no hourly telework mission to this account".into(),
            ));
        };
        let rule: MissionRule = self
            .get(
                s,
                wire::MISSION_RULE,
                &[
                    ("missionId", t.id.to_string()),
                    ("beginDate", wire::jalali_text(date)),
                ],
            )
            .await?;
        if rule.requestable == Some(false) || rule.active == Some(false) {
            return Err(ProviderError::Refused(format!(
                "the system takes no «{}» mission for that day",
                t.name
            )));
        }
        let employee = self.employee_id(s).await?;
        let day = DateRange {
            start: date,
            end: date,
        };
        let before = self.mission_archive(s, day).await?;
        for m in before.iter().filter_map(map::mission_of) {
            if m.date != date || m.status == ApprovalStatus::Rejected {
                continue;
            }
            if (m.start, m.end, m.status) == (start, end, ApprovalStatus::Pending) {
                return Ok(RequestId(m.id.to_string()));
            }
            if m.start < end && start < m.end {
                return Err(ProviderError::Refused(
                    "a mission for those hours of that day already exists".into(),
                ));
            }
        }
        let known: HashSet<i64> = before
            .iter()
            .filter_map(|r| r.id.or(r.registration_id))
            .collect();
        let reason = match note.trim() {
            "" => t.name.clone(),
            n => n.to_string(),
        };
        let body = map::add_mission_body(employee, &t, date, (start, end), &reason, note);
        tracing::info!(?date, ?start, ?end, id = t.id, "filing a telework mission");
        let sent = self.write(s, wire::ADD_MISSION, &body).await;
        let looks = match &sent {
            Ok((status, _)) if status.is_success() => CONFIRM_LOOKS,
            _ => 1,
        };
        let found = match self.new_mission(s, &known, date, looks).await {
            Ok(found) => found,
            Err(e) => {
                return Err(match sent {
                    Err(ProviderError::SessionExpired) => ProviderError::SessionExpired,
                    _ => ProviderError::Unconfirmed(format!(
                        "the mission archive couldn't be read afterwards: {e}"
                    )),
                });
            }
        };
        if let Some(id) = found {
            return Ok(RequestId(id.to_string()));
        }
        settle(sent)
    }

    // ---- withdrawing and editing (1405/09/09)

    /// The pending leave request `id` names (its `@day` suffix dropped), from the archive: a row
    /// that is still open (not approved, not refused). `None`: nothing is sent.
    fn open_leave(rows: &[LeaveRow], types: &[EsLeaveType], id: &str) -> Option<LeaveRow> {
        let want = id.split('@').next().unwrap_or(id);
        rows.iter()
            .find(|r| {
                let rid = r.id.or(r.registration_id).map(|i| i.to_string());
                rid.as_deref() == Some(want)
                    && map::leave_request_of(r, types)
                        .is_ok_and(|a| a.status == ApprovalStatus::Pending)
            })
            .cloned()
    }

    /// Withdraws a pending request: a leave whole (every day of it), a manual punch, or a
    /// telework mission. The id always comes from the request's own archive and only while it is
    /// still open — `RemoveIoSheet` takes any punch id, a device punch's too. After the write,
    /// whatever it answered, the archive is read again: the row gone is success, still there after
    /// a 2xx or a lost answer is `Unconfirmed`, another answer `Refused`, a 5xx `Server`.
    async fn remove_request(&self, s: &Session, w: &Withdrawal) -> Result<()> {
        match w {
            Withdrawal::Leave { id, date } => {
                let types = self.es_leave_types(s).await;
                let day = DateRange {
                    start: *date,
                    end: *date,
                };
                let before = self.leave_archive(s, day).await?;
                let Some(row) = Self::open_leave(&before, &types, id) else {
                    return Err(ProviderError::Refused(
                        "that leave request isn't open in the system any more".into(),
                    ));
                };
                let row_id = row.id.or(row.registration_id).unwrap_or(0);
                tracing::info!(id = row_id, "deleting a leave request");
                let sent = self
                    .write(s, wire::REMOVE_LEAVE, &map::remove_body(row_id))
                    .await;
                self.confirm_removal(
                    sent,
                    || async {
                        let after = self.leave_archive(s, day).await?;
                        Ok(!after
                            .iter()
                            .any(|r| r.id.or(r.registration_id) == Some(row_id)))
                    },
                    "the leave archive",
                )
                .await
            }
            Withdrawal::Punch { date, at, kind } => {
                let day = DateRange {
                    start: *date,
                    end: *date,
                };
                let before = self.archive(s, day).await?;
                let mut found = before.iter().filter(|r| {
                    map::is_request_for(r, *date, *at, *kind)
                        && map::approval(r.state) == ApprovalStatus::Pending
                });
                let (Some(row), None) = (found.next(), found.next()) else {
                    return Err(ProviderError::Refused(
                        "the punch request isn't open in the system any more".into(),
                    ));
                };
                let row_id = row.id;
                tracing::info!(id = row_id, ?date, ?at, ?kind, "deleting a punch request");
                let sent = self
                    .write(s, wire::REMOVE_IO, &map::remove_body(row_id))
                    .await;
                self.confirm_removal(
                    sent,
                    || async {
                        let after = self.archive(s, day).await?;
                        Ok(!after.iter().any(|r| r.id == row_id))
                    },
                    "the punch archive",
                )
                .await
            }
            Withdrawal::Mission { date, start, end } => {
                let day = DateRange {
                    start: *date,
                    end: *date,
                };
                let before = self.mission_archive(s, day).await?;
                let mut found = before.iter().filter(|r| {
                    map::mission_of(r).is_some_and(|m| {
                        m.date == *date
                            && m.start == *start
                            && m.end == *end
                            && m.status == ApprovalStatus::Pending
                    })
                });
                let (Some(row), None) = (found.next(), found.next()) else {
                    return Err(ProviderError::Refused(
                        "the mission isn't open in the system any more".into(),
                    ));
                };
                let row_id = row.id.or(row.registration_id).unwrap_or(0);
                tracing::info!(id = row_id, ?date, ?start, ?end, "deleting a mission");
                let sent = self
                    .write(s, wire::REMOVE_MISSION, &map::remove_body(row_id))
                    .await;
                self.confirm_removal(
                    sent,
                    || async {
                        let after = self.mission_archive(s, day).await?;
                        Ok(!after
                            .iter()
                            .any(|r| r.id.or(r.registration_id) == Some(row_id)))
                    },
                    "the mission archive",
                )
                .await
            }
        }
    }

    /// After a removal: `gone` reads the archive again and says whether the row has left. A few
    /// looks while the write clearly went in (the archive may lag), one otherwise.
    async fn confirm_removal<F, Fut>(
        &self,
        sent: Result<(StatusCode, String)>,
        gone: F,
        what: &'static str,
    ) -> Result<()>
    where
        F: Fn() -> Fut,
        Fut: Future<Output = Result<bool>>,
    {
        let looks = match &sent {
            Ok((status, _)) if status.is_success() => CONFIRM_LOOKS,
            _ => 1,
        };
        for look in 1..=looks {
            match gone().await {
                Ok(true) => return Ok(()),
                Ok(false) => {}
                Err(ProviderError::SessionExpired) => return Err(ProviderError::SessionExpired),
                Err(e) if look == looks => {
                    return Err(match sent {
                        Err(ProviderError::SessionExpired) => ProviderError::SessionExpired,
                        _ => ProviderError::Unconfirmed(format!(
                            "{what} couldn't be read afterwards: {e}"
                        )),
                    });
                }
                Err(_) => {}
            }
            if look < looks {
                tokio::time::sleep(CONFIRM_WAIT).await;
            }
        }
        settle_removal(sent)
    }

    /// Edits a pending leave or mission in place with the system's own edit (the user's choice,
    /// 1405/09/09): the archive is read again and the same row now asking for the new days/hours
    /// is success. Never watched being sent: the first real edit is its test.
    async fn edit_request(
        &self,
        s: &Session,
        old: &Withdrawal,
        new: &Request,
    ) -> Result<RequestId> {
        match (old, new) {
            (Withdrawal::Leave { id, date }, n) => {
                let Some(sort) = LeaveSort::of(n) else {
                    return Err(ProviderError::Refused(
                        "only a leave or a mission is edited in place".into(),
                    ));
                };
                let types = self.es_leave_types(s).await;
                let Some(t) = types.iter().find(|t| t.sort == sort).cloned() else {
                    return Err(ProviderError::Refused(format!(
                        "the system offers no {sort:?} leave to this account"
                    )));
                };
                let day = DateRange {
                    start: *date,
                    end: *date,
                };
                let before = self.leave_archive(s, day).await?;
                let Some(row) = Self::open_leave(&before, &types, id) else {
                    return Err(ProviderError::Refused(
                        "that leave request isn't open in the system any more".into(),
                    ));
                };
                let (times, note) = leave_request_parts(n);
                let employee = self.employee_id(s).await?;
                let today = today().unwrap_or(*date);
                let reason = match note.trim() {
                    "" => t.name.clone(),
                    x => x.to_string(),
                };
                let days = n.days();
                let body = map::modify_vacation_body(
                    employee, &row, &t, days, times, &reason, &note, today,
                );
                let row_id = row.id.or(row.registration_id).unwrap_or(0);
                tracing::info!(id = row_id, ?sort, ?days, ?times, "editing a leave request");
                let sent = self.write(s, wire::MODIFY_LEAVE, &body).await;
                let edited = self
                    .confirm_edit(
                        sent,
                        || async {
                            let after = self.leave_archive(s, day).await?;
                            Ok(after
                                .iter()
                                .find(|r| r.id.or(r.registration_id) == Some(row_id))
                                .and_then(|r| map::leave_request_of(r, &types).ok())
                                .is_some_and(|a| {
                                    a.sort == sort && a.days == days && a.times == times
                                }))
                        },
                        "the leave archive",
                    )
                    .await;
                edited.map(|()| RequestId(row_id.to_string()))
            }
            (
                Withdrawal::Mission { date, start, end },
                Request::Mission {
                    date: nd,
                    start: ns,
                    end: ne,
                    note,
                },
            ) => {
                let day = DateRange {
                    start: *date,
                    end: *date,
                };
                let before = self.mission_archive(s, day).await?;
                let mut found = before.iter().filter(|r| {
                    map::mission_of(r).is_some_and(|m| {
                        m.date == *date
                            && m.start == *start
                            && m.end == *end
                            && m.status == ApprovalStatus::Pending
                    })
                });
                let (Some(row), None) = (found.next(), found.next()) else {
                    return Err(ProviderError::Refused(
                        "the mission isn't open in the system any more".into(),
                    ));
                };
                let types: Vec<MissionType> = self
                    .get(
                        s,
                        wire::MISSION_TYPES,
                        &[("beginDate", wire::jalali_text(*nd))],
                    )
                    .await?;
                let Some(t) = map::telework_mission(&types).cloned() else {
                    return Err(ProviderError::Refused(
                        "the system offers no hourly telework mission to this account".into(),
                    ));
                };
                let registration = row.registration_id.or(row.id).unwrap_or(0);
                let user = self.user_id()?;
                let reason = match note.trim() {
                    "" => t.name.clone(),
                    x => x.to_string(),
                };
                let body = map::modify_mission_body(
                    user,
                    &t,
                    registration,
                    *nd,
                    (*ns, *ne),
                    &reason,
                    note,
                );
                tracing::info!(id = registration, ?nd, ?ns, ?ne, "editing a mission");
                let sent = self.write(s, wire::MODIFY_MISSION, &body).await;
                let edited = self
                    .confirm_edit(
                        sent,
                        || async {
                            let after = self.mission_archive(s, day).await?;
                            Ok(after.iter().find_map(map::mission_of).is_some_and(|m| {
                                m.id == registration
                                    && m.date == *nd
                                    && m.start == *ns
                                    && m.end == *ne
                            }))
                        },
                        "the mission archive",
                    )
                    .await;
                edited.map(|()| RequestId(registration.to_string()))
            }
            _ => Err(ProviderError::Refused(
                "only a leave or a mission is edited in place".into(),
            )),
        }
    }

    /// After an edit: `done` reads the archive again and says whether the row now asks for the new
    /// request. Same looks and settling as `confirm_removal`.
    async fn confirm_edit<F, Fut>(
        &self,
        sent: Result<(StatusCode, String)>,
        done: F,
        what: &'static str,
    ) -> Result<()>
    where
        F: Fn() -> Fut,
        Fut: Future<Output = Result<bool>>,
    {
        let looks = match &sent {
            Ok((status, _)) if status.is_success() => CONFIRM_LOOKS,
            _ => 1,
        };
        for look in 1..=looks {
            match done().await {
                Ok(true) => return Ok(()),
                Ok(false) => {}
                Err(ProviderError::SessionExpired) => return Err(ProviderError::SessionExpired),
                Err(e) if look == looks => {
                    return Err(match sent {
                        Err(ProviderError::SessionExpired) => ProviderError::SessionExpired,
                        _ => ProviderError::Unconfirmed(format!(
                            "{what} couldn't be read afterwards: {e}"
                        )),
                    });
                }
                Err(_) => {}
            }
            if look < looks {
                tokio::time::sleep(CONFIRM_WAIT).await;
            }
        }
        settle_edit(sent)
    }

    // ---- what the reads share

    async fn employee_id(&self, s: &Session) -> Result<i64> {
        if let Some(id) = self.auth.lock().expect("not poisoned").employee_id {
            return Ok(id);
        }
        let p: UserProfile = self.get(s, wire::PROFILE, &[]).await?;
        let id = p
            .employee_id
            .ok_or_else(|| ProviderError::Malformed("the profile has no employee id".into()))?;
        self.auth.lock().expect("not poisoned").employee_id = Some(id);
        Ok(id)
    }

    /// The user id the login answer carries (`Auth.user_id`): the mission edit sends it as
    /// `PersistBy`.
    fn user_id(&self) -> Result<i64> {
        self.auth
            .lock()
            .expect("not poisoned")
            .user_id
            .ok_or_else(|| ProviderError::Malformed("the session has no user id".into()))
    }

    /// «اطلاعات پرسنل»: `Auth/GetUserInfo`, read into the seven fields the card shows. The answer
    /// carries a password placeholder, the national code and every permission, so it is never
    /// logged, kept or put in an error: a failure is only the status code, and an unreadable
    /// answer says just that. `None` from `map::personnel_of` is the same refusal.
    async fn personnel(&self, s: &Session) -> Result<map::Personnel> {
        let mut refreshed = false;
        loop {
            let token = self.token(s);
            let url = self.route(wire::USER_INFO, &[]).await?;
            let (status, text) = self
                .send(Method::GET, url, None, Some(&token), true)
                .await?;
            match status.as_u16() {
                200..=299 => {
                    return map::personnel_of(&text).ok_or_else(|| {
                        ProviderError::Malformed("personnel info unreadable".into())
                    });
                }
                401 if !refreshed => {
                    refreshed = true;
                    self.refresh(&token).await?;
                }
                401 => return Err(ProviderError::SessionExpired),
                code => {
                    tracing::warn!(code, "personnel info unreadable");
                    return Err(ProviderError::Server(code));
                }
            }
        }
    }

    async fn years(&self, s: &Session) -> Result<Years> {
        if let Some(y) = self.years.lock().expect("not poisoned").clone() {
            return Ok(y);
        }
        let e = self.employee_id(s).await?;
        let data: WorkingYears = self
            .get(s, wire::WORKING_YEARS, &[("employeeId", e.to_string())])
            .await?;
        let year_of = |text: &str| -> Option<i32> {
            wire::ascii_digits(text)
                .chars()
                .take_while(char::is_ascii_digit)
                .collect::<String>()
                .parse()
                .ok()
        };
        let list: Vec<(i32, i64)> = data
            .years
            .iter()
            .filter_map(|w| Some((year_of(&w.text)?, w.id)))
            .collect();
        let current = data
            .current
            .and_then(|id| list.iter().find(|(_, w)| *w == id).map(|(y, _)| *y));
        let years = Years { list, current };
        *self.years.lock().expect("not poisoned") = Some(years.clone());
        Ok(years)
    }

    /// The periods of Jalali `year` (none for a year the system doesn't have).
    async fn periods(&self, s: &Session, year: i32) -> Result<Arc<Vec<Period>>> {
        if let Some(p) = self.periods.lock().expect("not poisoned").get(&year) {
            return Ok(p.clone());
        }
        let years = self.years(s).await?;
        let Some(&(_, working_year)) = years.list.iter().find(|(y, _)| *y == year) else {
            return Ok(Arc::new(Vec::new()));
        };
        let rows: Vec<PeriodRow> = self
            .get(
                s,
                wire::PERIODS,
                &[("workingYearId", working_year.to_string())],
            )
            .await?;
        let periods = rows
            .iter()
            .map(|r| {
                let date = |t: &str| {
                    wire::parse_jalali(t)
                        .ok_or_else(|| ProviderError::Malformed(format!("period date {t:?}")))
                };
                Ok(Period {
                    id: r.id,
                    start: date(&r.start)?,
                    stop: date(&r.stop)?,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let periods = Arc::new(periods);
        self.periods
            .lock()
            .expect("not poisoned")
            .insert(year, periods.clone());
        Ok(periods)
    }

    /// «کارکرد» of one period, reused for `DAYS_TTL`.
    async fn period_days(&self, s: &Session, p: Period) -> Result<Arc<Vec<DayRow>>> {
        if let Some((at, rows)) = self.days.lock().expect("not poisoned").get(&p.id)
            && at.elapsed() < DAYS_TTL
        {
            return Ok(rows.clone());
        }
        let e = self.employee_id(s).await?;
        let data: DailyData = self
            .get(
                s,
                wire::DAILY,
                &[
                    ("periodId", p.id.to_string()),
                    ("employeeId", e.to_string()),
                    ("SelectedEmployeeOfManagerId", e.to_string()),
                    ("IsReportHasExport", "false".into()),
                ],
            )
            .await?;
        let rows = Arc::new(data.days);
        self.days
            .lock()
            .expect("not poisoned")
            .insert(p.id, (Instant::now(), rows.clone()));
        Ok(rows)
    }

    /// «کارکرد» of every period that touches `range`.
    async fn days_in(&self, s: &Session, range: DateRange) -> Result<Vec<Arc<Vec<DayRow>>>> {
        let (first, last) = (range.start.jalali().year, range.end.jalali().year);
        let mut out = Vec::new();
        for year in first..=last {
            for p in self.periods(s, year).await?.iter() {
                if p.start <= range.end && p.stop >= range.start {
                    out.push(self.period_days(s, *p).await?);
                }
            }
        }
        Ok(out)
    }

    /// Whether the address is the new system: its app serves `config.json` naming the API. The
    /// old site has no such file. Used to tell the two apart when the address's name doesn't.
    pub async fn is_new_system(&self) -> bool {
        self.answers_new_system().await == Some(true)
    }

    /// `is_new_system`, telling "answered, but not the new system" (`Some(false)`) from no
    /// answer at all (`None`: away from the office, a timeout).
    pub async fn answers_new_system(&self) -> Option<bool> {
        let url = self.base.join(wire::CONFIG).ok()?;
        match self.send(Method::GET, url, None, None, false).await {
            Ok((status, text)) if status.is_success() => {
                Some(serde_json::from_str::<SpaConfig>(&text).is_ok())
            }
            Ok(_) => Some(false),
            Err(_) => None,
        }
    }

    /// The connection test: is the API reachable. Needs no password and no account, so it never
    /// counts as a failed login. Whether the user exists can't be known without logging in.
    pub async fn probe(&self, _username: Option<&str>) -> Result<Probe> {
        let url = self.route(wire::REACHABLE, &[]).await?;
        let (status, _) = self.send(Method::GET, url, None, None, true).await?;
        if !status.is_success() {
            return Err(ProviderError::Server(status.as_u16()));
        }
        Ok(Probe { user_known: None })
    }
}

#[async_trait]
impl AttendanceProvider for EsProvider {
    async fn login(&self, creds: &Credentials) -> Result<Session> {
        let url = self.route(wire::LOGIN, &[]).await?;
        let body = serde_json::json!({
            "username": wire::ascii_digits(creds.username.trim()),
            "password": wire::ascii_digits(creds.password.trim()),
            "CaptchaText": null,
            "LoginType": 0,
            "IsForceToLogOut": creds.force,
        });
        // Never sent again: a lost answer may still have counted as a try.
        let (status, text) = self
            .send(Method::POST, url, Some(&body), None, false)
            .await?;
        match status.as_u16() {
            200..=201 => {}
            // Signed in elsewhere; asks before ending that session.
            202 => return Err(ProviderError::SessionTaken(message_of(&text))),
            402 => {
                return Err(ProviderError::Refused(
                    "the system's licence is not active".into(),
                ));
            }
            500..=599 => return Err(ProviderError::Server(status.as_u16())),
            // A wrong API address or a moved route is not a rejected password: dropping the
            // stored one for it would sign the user out on every background sync.
            404 | 405 | 410 => return Err(ProviderError::Server(status.as_u16())),
            // Wrong password (400, 401 or 403; the real code was never seen), a locked account, or
            // a captcha (after two failures): every one is a refusal, and trying again only adds
            // failures, so the stored password is dropped.
            code => {
                tracing::warn!(code, "login refused");
                return Err(ProviderError::InvalidCredentials);
            }
        }
        let data: LoginData = data_of(&text)?;
        {
            let mut a = self.auth.lock().expect("not poisoned");
            a.access = Some(data.auth.access.clone());
            a.refresh = (!data.auth.refresh.is_empty()).then(|| data.auth.refresh.clone());
            a.user_id = data.auth.user_id;
            a.employee_id = data.user.and_then(|u| u.employee_id);
        }
        // Another account on the same provider must not reuse the last one's periods.
        self.years.lock().expect("not poisoned").take();
        self.periods.lock().expect("not poisoned").clear();
        self.days.lock().expect("not poisoned").clear();
        self.leave_types.lock().expect("not poisoned").take();
        let session = Session {
            token: data.auth.access,
            full_name: String::new(),
        };
        let name = match self.get::<UserProfile>(&session, wire::PROFILE, &[]).await {
            Ok(p) => {
                if let Some(id) = p.employee_id {
                    self.auth.lock().expect("not poisoned").employee_id = Some(id);
                }
                format!("{} {}", p.first_name.trim(), p.last_name.trim())
                    .trim()
                    .to_owned()
            }
            Err(e) => {
                tracing::warn!(error = %e, "the profile wasn't read after login");
                String::new()
            }
        };
        Ok(Session {
            full_name: if name.is_empty() {
                creds.username.trim().to_owned()
            } else {
                name
            },
            ..session
        })
    }

    async fn punches(&self, s: &Session, range: DateRange) -> Result<Vec<Punch>> {
        let mut out = Vec::new();
        for rows in self.days_in(s, range).await? {
            out.extend(map::punches_of(&rows, range)?);
        }
        // Requests still open (or refused) aren't in «کارکرد»: they come from the archive, so a
        // pending one counts like an approved one. Not reading it must not stop a sync.
        match self.archive(s, range).await {
            Ok(rows) => match map::open_requests_of(&rows, range, &out) {
                Ok(open) => out.extend(open),
                Err(e) => {
                    tracing::warn!(error = %e, "the request archive wasn't understood; open requests are left out")
                }
            },
            Err(ProviderError::SessionExpired) => return Err(ProviderError::SessionExpired),
            Err(e) => {
                tracing::warn!(error = %e, "the request archive wasn't read; open requests are left out")
            }
        }
        // Missions are presence too, and «کارکرد» lists them only as a flag: from their archive,
        // every state, so a pending one counts. Not reading it must not stop a sync.
        match self.mission_archive(s, range).await {
            Ok(rows) => out.extend(map::mission_punches_of(&rows, range)),
            Err(ProviderError::SessionExpired) => return Err(ProviderError::SessionExpired),
            Err(e) => {
                tracing::warn!(error = %e, "the mission archive wasn't read; missions are left out")
            }
        }
        out.sort_by_key(|p| (p.date, p.at));
        Ok(out)
    }

    async fn leaves(&self, s: &Session, range: DateRange) -> Result<Vec<Leave>> {
        let mut out = Vec::new();
        let periods = self.days_in(s, range).await?;
        for rows in &periods {
            out.extend(map::leaves_of(rows, range)?);
        }
        // Leave requests still open (or refused) aren't in «کارکرد»: they come from the archive,
        // so a pending one counts like an approved one. Not reading it must not stop a sync
        // (approved hourly leaves are then missing, as before 1405/09/18).
        match self.leave_archive(s, range).await {
            Ok(rows) => {
                let types = self.es_leave_types(s).await;
                // «کارکرد» has a whole-day leave's minutes, not its kind: the approved row names it.
                map::name_whole_day_leaves(&mut out, &rows, &types);
                // Nor an hourly leave's times: approved ones come from the archive, where «کارکرد»
                // agrees (one filed on the system's own site counted nowhere before).
                let days: Vec<&DayRow> = periods.iter().flat_map(|p| p.iter()).collect();
                out.extend(map::approved_hourly_leaves_of(&rows, &types, &days, range));
                for l in map::open_leaves_of(&rows, &types, range) {
                    // A day «کارکرد» already covers keeps its own entry.
                    if !out
                        .iter()
                        .any(|o: &Leave| o.date == l.date && o.kind == l.kind)
                    {
                        out.push(l);
                    }
                }
            }
            Err(ProviderError::SessionExpired) => return Err(ProviderError::SessionExpired),
            Err(e) => {
                tracing::warn!(error = %e, "the leave archive wasn't read; open leave requests are left out")
            }
        }
        out.sort_by(|a, b| (a.date, &a.id).cmp(&(b.date, &b.id)));
        Ok(out)
    }

    /// Files a manual punch request (the only kind built) as the «+» of «تردد و کارکرد» does, and
    /// finds it again in the archive: the answer carries no id.
    ///
    /// - A pending request for the same day, time and direction is returned as it is and nothing
    ///   is sent (never filed twice); an approved one is refused.
    /// - After the write, whatever it answered, the archive is read again: a new row for this
    ///   punch is the request, so it counts as filed even if the answer was an error or never
    ///   came. None on a 2xx or a lost answer is `Unconfirmed` (look in the system before trying
    ///   again), none on another 4xx is `Refused` with the server's words.
    async fn submit(&self, s: &Session, req: Request) -> Result<RequestId> {
        req.check().map_err(ProviderError::Refused)?;
        if let Request::Edit { old, new } = &req {
            return self.edit_request(s, old, new).await;
        }
        if let Some(sort) = LeaveSort::of(&req) {
            let (times, note) = leave_request_parts(&req);
            return self.submit_leave(s, sort, req.days(), times, &note).await;
        }
        if let Request::Mission {
            date,
            start,
            end,
            note,
        } = &req
        {
            return self.submit_mission(s, *date, (*start, *end), note).await;
        }
        let Request::ManualPunch {
            date,
            at,
            kind,
            note,
            reason,
        } = req
        else {
            return Err(ProviderError::Unsupported(
                "filing overtime permits in the new system isn't built".into(),
            ));
        };
        // The system refuses a request without a reason (it said so): don't send a doomed one.
        let reason = reason.trim();
        if reason.is_empty() {
            return Err(ProviderError::Refused(
                "the new system needs a reason for the request".into(),
            ));
        }
        let employee = self.employee_id(s).await?;
        // The form asks first whether the day takes a request.
        let rule: IoRule = self
            .get(
                s,
                wire::IO_RULE,
                &[
                    ("date", wire::jalali_text(date)),
                    ("SelectedEmployeeOfManagerId", employee.to_string()),
                ],
            )
            .await?;
        if rule.requestable == Some(false) {
            return Err(ProviderError::Refused(
                "the system takes no punch request for that day".into(),
            ));
        }
        let day = DateRange {
            start: date,
            end: date,
        };
        let before = self.archive(s, day).await?;
        for row in before
            .iter()
            .filter(|r| map::is_request_for(r, date, at, kind))
        {
            match map::approval(row.state) {
                ApprovalStatus::Pending => return Ok(RequestId(row.id.to_string())),
                ApprovalStatus::Approved => {
                    return Err(ProviderError::Refused(
                        "an approved request for that time already exists".into(),
                    ));
                }
                ApprovalStatus::Rejected => {}
            }
        }
        let known: HashSet<i64> = before.iter().map(|r| r.id).collect();
        let body = map::add_io_body(employee, date, at, kind, reason, &note);
        tracing::info!(?date, ?at, ?kind, "filing a manual punch request");
        let sent = self.write(s, wire::ADD_IO, &body).await;
        // Looked for once if the write didn't clearly go in, a few times if it did (the archive
        // may lag a moment).
        let looks = match &sent {
            Ok((status, _)) if status.is_success() => CONFIRM_LOOKS,
            _ => 1,
        };
        let found = match self.new_request(s, &known, (date, at, kind), looks).await {
            Ok(found) => found,
            // Can't look: the write may or may not be in.
            Err(e) => {
                return Err(match sent {
                    Err(ProviderError::SessionExpired) => ProviderError::SessionExpired,
                    _ => ProviderError::Unconfirmed(format!(
                        "the archive couldn't be read afterwards: {e}"
                    )),
                });
            }
        };
        if let Some(id) = found {
            return Ok(RequestId(id.to_string()));
        }
        settle(sent)
    }
}

/// A write whose request isn't in the archive afterwards: a 2xx or a lost answer is
/// `Unconfirmed` (look in the system before trying again), a 5xx `Server`, another answer
/// `Refused` with the server's words.
fn settle(sent: Result<(StatusCode, String)>) -> Result<RequestId> {
    match sent {
        Ok((status, text)) if status.is_success() => {
            Err(ProviderError::Unconfirmed(match message_of(&text) {
                m if m.is_empty() => "the system accepted it but it isn't in the archive".into(),
                m => m,
            }))
        }
        Ok((status, _)) if status.is_server_error() => Err(ProviderError::Server(status.as_u16())),
        Ok((status, text)) => Err(ProviderError::Refused(match message_of(&text) {
            m if m.is_empty() => format!("the system answered {}", status.as_u16()),
            m => m,
        })),
        Err(ProviderError::Network(m)) => Err(ProviderError::Unconfirmed(m)),
        Err(e) => Err(e),
    }
}

/// A removal whose row is still in the archive afterwards: as `settle`, without an id.
fn settle_removal(sent: Result<(StatusCode, String)>) -> Result<()> {
    match sent {
        Ok((status, text)) if status.is_success() => {
            Err(ProviderError::Unconfirmed(match message_of(&text) {
                m if m.is_empty() => {
                    "the system accepted it but the request is still in the archive".into()
                }
                m => m,
            }))
        }
        Ok((status, _)) if status.is_server_error() => Err(ProviderError::Server(status.as_u16())),
        Ok((status, text)) => Err(ProviderError::Refused(match message_of(&text) {
            m if m.is_empty() => format!("the system answered {}", status.as_u16()),
            m => m,
        })),
        Err(ProviderError::Network(m)) => Err(ProviderError::Unconfirmed(m)),
        Err(e) => Err(e),
    }
}

/// An edit whose row doesn't ask for the new request afterwards: as `settle`, without an id.
fn settle_edit(sent: Result<(StatusCode, String)>) -> Result<()> {
    settle_removal(sent)
}

/// What a leave request asks for: its times (an hourly leave's) and its note.
fn leave_request_parts(req: &Request) -> (Option<(Minutes, Minutes)>, String) {
    match req {
        Request::HourlyLeave {
            start, end, note, ..
        } => (Some((*start, *end)), note.clone()),
        Request::DailyLeave { note, .. }
        | Request::SickLeave { note, .. }
        | Request::WomenLeave { note, .. }
        | Request::UnpaidLeave { note, .. } => (None, note.clone()),
        _ => (None, String::new()),
    }
}

#[async_trait]
impl AttendanceSystem for EsProvider {
    fn capabilities(&self) -> Capabilities {
        // Manual punches, leaves and telework missions are filed; a pending leave or mission is
        // edited in place, and a pending request (leave whole, punch, mission) is withdrawn
        // (1405/09/09). Overtime permits (the account's overtime type list is empty) and the
        // period report aren't built.
        Capabilities {
            submit: true,
            withdraw: true,
            period_report: false,
            overtime: false,
            mission: true,
            modify: true,
        }
    }

    async fn leave_types(&self, s: &Session) -> Result<Vec<LeaveType>> {
        Ok(self
            .es_leave_types(s)
            .await
            .iter()
            .map(EsLeaveType::public)
            .collect())
    }

    async fn day_work(&self, s: &Session, range: DateRange) -> Result<Vec<DayWork>> {
        let mut out = Vec::new();
        for rows in self.days_in(s, range).await? {
            out.extend(map::day_work_of(&rows, range)?);
        }
        out.sort_by_key(|d| d.date);
        Ok(out)
    }

    async fn work_calendar(&self, s: &Session) -> Result<Vec<provider::CalendarDay>> {
        let years = self.years(s).await?;
        let Some(year) = years.current else {
            return Ok(Vec::new());
        };
        let last = jalali_month_len(year, 12);
        let range: IoRange = self
            .get(
                s,
                wire::IO_RANGE,
                &[
                    ("fromDate", format!("{year}/01/01")),
                    ("toDate", format!("{year}/12/{last:02}")),
                ],
            )
            .await?;
        map::calendar_of(&range)
    }

    async fn leave_balance(&self, s: &Session) -> Result<LeaveBalance> {
        let r: RemainVacation = self.get(s, wire::LEAVE_BALANCE, &[]).await?;
        map::balance_of(&r)
    }

    async fn overtime_requests(
        &self,
        s: &Session,
        range: DateRange,
    ) -> Result<Vec<(ApprovalStatus, OvertimeRequest)>> {
        let this_year = today().map_or(range.end.jalali().year, |d| d.jalali().year);
        let (from, to) = archive_window(range, this_year);
        let rows: Vec<ExtraWorkRow> = self
            .read(
                s,
                Method::POST,
                wire::OVERTIME_ARCHIVE,
                &[
                    ("beginDate", wire::jalali_text(from)),
                    ("endDate", wire::jalali_text(to)),
                    ("requestState", String::new()),
                ],
                Some(serde_json::json!({})),
            )
            .await?;
        Ok(map::overtimes_of(&rows, range))
    }

    async fn withdraw(&self, s: &Session, w: &Withdrawal) -> Result<()> {
        self.remove_request(s, w).await
    }

    async fn home(&self, s: &Session) -> Result<Home> {
        let profile: UserProfile = self.get(s, wire::PROFILE, &[]).await?;
        // The rest is a nicety: a failure here must not hide the profile.
        let post = |route| {
            self.read::<Vec<serde_json::Value>>(
                s,
                Method::POST,
                route,
                &[],
                Some(serde_json::json!({})),
            )
        };
        let birthdays = optional(post(wire::BIRTHDAYS_TODAY).await, "today's birthdays")?
            .map_or_else(Vec::new, |rows| map::birthday_names(&rows));
        let occasions = optional(post(wire::DAY_DESCRIPTION).await, "today's description")?
            .map_or_else(Vec::new, |rows| map::day_notes(&rows));
        // «اطلاعات پرسنل» (the avatar menu) over the profile: its values win where it has one.
        // Its failure is the profile's, not the sync's.
        let personnel = optional(self.personnel(s).await, "personnel info")?;
        // The work group is on «کارکرد»'s days, not in the profile: today's period, which the sync
        // has usually just read (`DAYS_TTL`).
        let work_group = match today() {
            Some(t) => optional(
                self.days_in(s, DateRange { start: t, end: t }).await,
                "the work group",
            )?
            .and_then(|periods| periods.iter().find_map(|rows| map::work_group_of(rows, t))),
            None => None,
        };
        let mut home = map::home_of(&profile, work_group, birthdays, occasions);
        if let Some(p) = &personnel {
            map::apply_personnel(&mut home.profile, p);
        }
        Ok(home)
    }
}

/// A read whose failure must not hide the rest of an answer: `None`, logged, except an expired
/// session, which still ends the sync.
fn optional<T>(r: Result<T>, what: &'static str) -> Result<Option<T>> {
    match r {
        Ok(v) => Ok(Some(v)),
        Err(ProviderError::SessionExpired) => Err(ProviderError::SessionExpired),
        Err(e) => {
            tracing::warn!(error = %e, what, "not read");
            Ok(None)
        }
    }
}

/// `Data` of an answer, or why there is none.
fn data_of<T: DeserializeOwned>(text: &str) -> Result<T> {
    let e: Envelope<T> = serde_json::from_str(text)
        .map_err(|e| ProviderError::Malformed(format!("not the expected answer: {e}")))?;
    e.data
        .ok_or_else(|| ProviderError::Malformed(format!("no Data in the answer: {}", e.message)))
}

/// The server's own words for what went wrong, if the answer has them.
fn message_of(text: &str) -> String {
    serde_json::from_str::<Envelope<serde_json::Value>>(text)
        .map(|e| e.message)
        .unwrap_or_default()
}

/// The error and its causes, so «an untrusted certificate» isn't hidden behind «error sending
/// request».
fn describe(e: &reqwest::Error) -> String {
    let mut out = e.to_string();
    let mut cause = e.source();
    while let Some(c) = cause {
        out.push_str(": ");
        out.push_str(&c.to_string());
        cause = c.source();
    }
    out
}

/// The HTTP client. Redirects aren't followed: an API answers where it is asked.
fn client(accept_any: bool) -> reqwest::Client {
    client_with(accept_any, cfg!(target_os = "android"))
}

/// `bundled_roots`: check certificates against Mozilla's roots built in, not the system's
/// verifier. On Android that verifier needs a JNI setup the phone app doesn't do, and without
/// it the first TLS handshake panics ("the core stopped unexpectedly" on the login).
fn client_with(accept_any: bool, bundled_roots: bool) -> reqwest::Client {
    if accept_any {
        tracing::warn!("TLS certificates are not checked (Settings)");
    }
    let builder = reqwest::Client::builder()
        .redirect(redirect::Policy::none())
        .danger_accept_invalid_certs(accept_any);
    let builder = if bundled_roots {
        builder.tls_certs_only(mozilla_roots())
    } else {
        builder
    };
    builder.build().expect("TLS client")
}

/// Mozilla's trusted roots (the `webpki-root-certs` crate), as Android's own store mostly is.
fn mozilla_roots() -> impl Iterator<Item = reqwest::Certificate> {
    webpki_root_certs::TLS_SERVER_ROOT_CERTS
        .iter()
        .filter_map(|c| reqwest::Certificate::from_der(c).ok())
}

#[cfg(test)]
mod tests {
    use super::client_with;

    #[test]
    fn the_phones_client_checks_against_mozillas_roots() {
        // Android's own verifier panics at the first handshake (it needs a JNI setup), so the
        // phone checks against these: each must load, or the client couldn't be built.
        client_with(false, true);
        // es.example.com's chain ends at Certum's root (1405/09/21).
        let certum = webpki_root_certs::TLS_SERVER_ROOT_CERTS
            .iter()
            .any(|c| c.windows(25).any(|w| w == b"Certum Trusted Network CA"));
        assert!(certum);
    }
}
