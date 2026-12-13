//! Stateful simulation of Elm-o-Sanat: WebForms pages rendered from the personas, sessions,
//! a fake clock, requests and admin endpoints. Pages come from `provider_elmosanat::render`,
//! names from `provider_elmosanat::wire`, so the fake has the real server's shape.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, Uri, header};
use axum::middleware::{self, Next};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Form, Json, Router};
use domain::{
    ApprovalStatus, Date, DateRange, Leave, LeaveKind, Minutes, Punch, PunchKind, PunchSource,
    Weekday,
};
use provider::MockData;
use provider_elmosanat::pages::{
    CalendarDay, DayWork, LeaveBalance, LeaveRequest, LeaveType, OvertimeRequest, ProcessState,
    PunchRequest, ReportKind, ReportRow,
};
use provider_elmosanat::wire::{self, SearchKind, button, field, grid_target, security};
use provider_elmosanat::{login, render};
use serde::Deserialize;

use crate::{personas, report};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FaultMode {
    #[default]
    None,
    /// Every page returns 500.
    ServerError,
    /// App pages return 200 with a truncated page (no grid).
    Malformed,
    /// App pages redirect to the login page as if the session expired.
    Expire,
    /// A grid's Next button leaves it on the same page.
    StuckPager,
}

#[derive(Debug, Clone, Copy, PartialEq, Default, Deserialize)]
#[serde(default)]
pub struct Faults {
    pub latency_ms: u64,
    /// 0.0–1.0: chance that a page returns 500.
    pub fail_rate: f64,
    pub mode: FaultMode,
    /// The next this many pages answer 503, as a gateway does while the server is out of reach
    /// (for the client's retries). Counts down as requests come in.
    pub unavailable_next: u32,
}

#[derive(Debug, Clone)]
pub struct SimConfig {
    pub session_ttl: Duration,
    pub password: String,
    pub faults: Faults,
    /// The fake "now": date and clock time.
    pub now: (Date, Minutes),
}

impl Default for SimConfig {
    fn default() -> Self {
        SimConfig {
            session_ttl: Duration::from_secs(30 * 60),
            password: "demo".into(),
            faults: Faults::default(),
            // 19 Mehr 1405, 14:12: the day the designs show.
            now: (Date::new(2026, 10, 11).expect("valid"), Minutes::hm(14, 12)),
        }
    }
}

/// Personas that log in with SHA-256 (type 1); the rest use the old XOR encoding (type 0).
const SHA256_USERS: [&str; 2] = ["late", "multi"];

fn user_encryption(user: &str) -> u8 {
    if SHA256_USERS.contains(&user) {
        security::SHA256
    } else {
        security::OLD_ENCODING
    }
}

/// Request ids of manual punches: they have none in `MockData`, so the index stands in.
fn punch_id(index: usize) -> String {
    (100_000 + index).to_string()
}

#[derive(Clone)]
enum Target {
    Punch(usize),
    /// One request for several days is one leave per day.
    Leaves(Vec<usize>),
    Overtime(usize),
}

struct Sim {
    cfg: SimConfig,
    users: HashMap<String, MockData>,
    /// Session cookie → (user once logged in, last use).
    sessions: HashMap<String, (Option<String>, Instant)>,
    requests: HashMap<String, (String, Target)>,
    /// Overtime permit requests per user (personas have none).
    overtime: HashMap<String, Vec<(OvertimeRequest, ApprovalStatus)>>,
    /// Punches submitted as requests: visible whatever the fake clock says.
    submitted: HashSet<(String, usize)>,
    /// (user, path) → the archive grid's page, from 0. A GET starts it over; Search keeps it.
    grid_page: HashMap<(String, String), usize>,
    /// (user, path) → the request id a row click selected, which «حذف برگه» withdraws.
    selected: HashMap<(String, String), String>,
    /// Punch requests withdrawn (user, index): gone from every page.
    withdrawn: HashSet<(String, usize)>,
    /// (user, `clientGuid`) the period report's page gave out: an export must name one.
    report_guids: HashSet<(String, String)>,
    /// Users who opened a period detail page this session: the report's page fails (500) for the
    /// others, as the real one does for a session that never went there.
    detail_seen: HashSet<String>,
    next_id: u32,
    now: (Date, Minutes),
    faults: Faults,
    rng: fastrand::Rng,
}

impl Sim {
    fn new(cfg: SimConfig) -> Sim {
        Sim {
            users: personas::all()
                .into_iter()
                .map(|p| (p.username.clone(), p))
                .collect(),
            sessions: HashMap::new(),
            requests: HashMap::new(),
            overtime: HashMap::new(),
            submitted: HashSet::new(),
            selected: HashMap::new(),
            withdrawn: HashSet::new(),
            report_guids: HashSet::new(),
            detail_seen: HashSet::new(),
            grid_page: HashMap::new(),
            next_id: 90_001,
            now: cfg.now,
            faults: cfg.faults,
            rng: fastrand::Rng::new(),
            cfg,
        }
    }

    fn token(&mut self) -> String {
        format!("{:016x}{:016x}", self.rng.u64(..), self.rng.u64(..))
    }

    fn viewstate(&mut self) -> String {
        format!("/wE{:016x}", self.rng.u64(..))
    }

    /// The logged-in user behind the request's session cookie, if the session is alive.
    fn user_for(&mut self, headers: &HeaderMap) -> Option<String> {
        let token = cookie(headers)?;
        let ttl = self.cfg.session_ttl;
        let (user, at) = self.sessions.get_mut(&token)?;
        if at.elapsed() >= ttl {
            return None;
        }
        *at = Instant::now();
        user.clone()
    }

    fn visible(&self, user: &str, i: usize, p: &Punch) -> bool {
        if self.withdrawn.contains(&(user.to_owned(), i)) {
            return false;
        }
        self.submitted.contains(&(user.to_owned(), i))
            || p.date < self.now.0
            || (p.date == self.now.0 && p.at <= self.now.1)
    }

    fn punches(&self, user: &str) -> impl Iterator<Item = (usize, &Punch)> {
        self.users[user]
            .punches
            .iter()
            .enumerate()
            .filter(move |(i, p)| self.visible(user, *i, p))
    }
}

fn cookie(headers: &HeaderMap) -> Option<String> {
    let cookies = headers.get(header::COOKIE)?.to_str().ok()?;
    cookies.split(';').find_map(|c| {
        let (k, v) = c.trim().split_once('=')?;
        (k == wire::SESSION_COOKIE).then(|| v.to_owned())
    })
}

type Shared = Arc<Mutex<Sim>>;

fn lock(s: &Shared) -> std::sync::MutexGuard<'_, Sim> {
    s.lock().expect("sim state poisoned")
}

fn to_login(page: &str) -> Response {
    let to = format!("{}?ReturnUrl=%2feosWinkartWeb%2f{page}", wire::LOGIN);
    (StatusCode::FOUND, [(header::LOCATION, to)]).into_response()
}

fn server_error() -> Response {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Html("<h1>Server Error in '/' Application.</h1>"),
    )
        .into_response()
}

/// The sim-mode router: the pages in `wire` plus `/__admin`.
pub fn sim_router(cfg: SimConfig) -> Router {
    let state: Shared = Arc::new(Mutex::new(Sim::new(cfg)));
    let site = Router::new()
        .route(wire::LOGIN, get(login_get).post(login_post))
        .route(wire::SECURITY, get(security_handler))
        .route(wire::PERIOD_REPORT, get(report_get).post(report_post))
        .route("/eosWinkartWeb/{page}", get(page_get).post(page_post))
        .route_layer(middleware::from_fn_with_state(state.clone(), faults));
    let admin = Router::new()
        .route("/__admin/approve/{id}", post(approve))
        .route("/__admin/reject/{id}", post(reject))
        .route("/__admin/clock", post(set_clock))
        .route("/__admin/reset", post(reset))
        .route("/__admin/faults", post(set_faults))
        .route("/__admin/expire-sessions", post(expire_sessions));
    site.merge(admin).with_state(state)
}

async fn faults(State(s): State<Shared>, req: axum::extract::Request, next: Next) -> Response {
    let (f, roll, unavailable) = {
        let mut sim = lock(&s);
        let unavailable = sim.faults.unavailable_next > 0;
        if unavailable {
            sim.faults.unavailable_next -= 1;
        }
        (sim.faults, sim.rng.f64(), unavailable)
    };
    if f.latency_ms > 0 {
        tokio::time::sleep(Duration::from_millis(f.latency_ms)).await;
    }
    let path = req.uri().path().to_owned();
    let is_login = path == wire::LOGIN || path == wire::SECURITY;
    if unavailable {
        return (StatusCode::SERVICE_UNAVAILABLE, "Service Unavailable").into_response();
    }
    if f.mode == FaultMode::ServerError || roll < f.fail_rate {
        return server_error();
    }
    match f.mode {
        FaultMode::Malformed if !is_login => {
            Html(r#"<html><body><form id="form1"><input type="hidden" name="__VIEWSTATE" value="x" /><table id="ctl00_Conte"#)
                .into_response()
        }
        FaultMode::Expire if !is_login => to_login(path.rsplit('/').next().unwrap_or("")),
        _ => next.run(req).await,
    }
}

/// `GET /eosLogin.aspx`: ends any session the cookie names and starts an anonymous one.
async fn login_get(State(s): State<Shared>, headers: HeaderMap) -> Response {
    let mut sim = lock(&s);
    if let Some(old) = cookie(&headers) {
        sim.sessions.remove(&old);
    }
    let token = sim.token();
    sim.sessions.insert(token.clone(), (None, Instant::now()));
    let vs = sim.viewstate();
    let set = format!("{}={token}; path=/; HttpOnly", wire::SESSION_COOKIE);
    (
        [(header::SET_COOKIE, set)],
        Html(render::login_page(&vs, None)),
    )
        .into_response()
}

#[derive(Deserialize)]
struct SecurityQuery {
    #[serde(rename = "methodName")]
    method: String,
    #[serde(rename = "userName", default)]
    user: String,
}

async fn security_handler(State(s): State<Shared>, Query(q): Query<SecurityQuery>) -> Response {
    let sim = lock(&s);
    match q.method.as_str() {
        security::SYSTEM_ENCRYPTION => Json(security::OLD_ENCODING).into_response(),
        security::USER_ENCRYPTION => Json(match sim.users.contains_key(&q.user) {
            true => wire::UserEncryption {
                success: true,
                result: user_encryption(&q.user),
                message: None,
            },
            false => wire::UserEncryption {
                success: false,
                result: 0,
                // The real server says nothing more (1405/07/29).
                message: None,
            },
        })
        .into_response(),
        _ => Json(serde_json::json!({"IsActvieSecurity": false})).into_response(),
    }
}

type Fields = Vec<(String, String)>;

fn value<'a>(f: &'a Fields, name: &str) -> &'a str {
    f.iter()
        .find(|(k, _)| k == name)
        .map_or("", |(_, v)| v.as_str())
}

/// `POST /eosLogin.aspx`: the encoded password must match; success redirects to the home page.
async fn login_post(
    State(s): State<Shared>,
    headers: HeaderMap,
    Form(f): Form<Fields>,
) -> Response {
    let mut sim = lock(&s);
    if value(&f, field::VIEWSTATE).is_empty() {
        return server_error();
    }
    let user = value(&f, field::USERNAME).to_owned();
    let expected = sim.users.contains_key(&user).then(|| {
        let password = sim.cfg.password.clone();
        match user_encryption(&user) {
            security::SHA256 => Some(login::eos_hash(&password)),
            _ => login::eos_encode(&password).ok(),
        }
    });
    let ok = matches!(expected, Some(Some(e)) if e == value(&f, field::ENCRYPTED_PASS))
        && value(&f, field::SUBMIT_CLICKED) == "true";
    if !ok {
        let vs = sim.viewstate();
        return Html(render::login_page(
            &vs,
            Some("اسم کاربری یا رمز ورود صحیح نمی باشد"),
        ))
        .into_response();
    }
    let token = match cookie(&headers).filter(|t| sim.sessions.contains_key(t)) {
        Some(t) => t,
        None => sim.token(),
    };
    sim.sessions
        .insert(token.clone(), (Some(user), Instant::now()));
    let set = format!("{}={token}; path=/; HttpOnly", wire::SESSION_COOKIE);
    (
        StatusCode::FOUND,
        [
            (header::LOCATION, wire::HOME.to_owned()),
            (header::SET_COOKIE, set),
        ],
    )
        .into_response()
}

fn page_path(page: &str) -> String {
    format!("/eosWinkartWeb/{page}")
}

fn today_text(sim: &Sim) -> String {
    wire::jalali(sim.now.0)
}

async fn page_get(
    State(s): State<Shared>,
    Path(page): Path<String>,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let mut sim = lock(&s);
    let Some(user) = sim.user_for(&headers) else {
        return to_login(&page);
    };
    let name = sim.users[&user].full_name.clone();
    let vs = sim.viewstate();
    let today = today_text(&sim);
    let year = sim.now.0.jalali().year;
    let (first, last) = (format!("{year}/01/01"), format!("{year}/12/29"));
    sim.grid_page.remove(&(user.clone(), page_path(&page)));
    let html = match page_path(&page).as_str() {
        wire::HOME => {
            let users: Vec<&MockData> = sim.users.values().collect();
            render::home(&name, &vs, &personas::home(&users, &user, sim.now.0))
        }
        wire::PUNCH_REPORT => render::punch_report(&name, &vs, &today, &today, &[]),
        wire::DAY_WORK => render::day_work(&name, &vs, &today, &today, &[]),
        wire::LEAVE_LIST => {
            render::leave_list(&name, &vs, &first, &last, SearchKind::InProgress, 0, &[])
        }
        wire::PUNCH_REQUESTS => {
            render::punch_requests(&name, &vs, &first, &last, SearchKind::InProgress, 0, &[])
        }
        wire::ADD_LEAVE => render::leave_form(&name, &vs, "0", balance(&sim, &user), None, None),
        wire::ADD_PUNCH => render::punch_form(&name, &vs, None),
        wire::OVERTIME_REQUESTS => {
            render::overtime_requests(&name, &vs, &first, &last, SearchKind::InProgress, 0, &[])
        }
        wire::ADD_OVERTIME => render::overtime_form(&name, &vs, None),
        wire::PERIOD_WORK => {
            let (y, p) = sim.now.0.period(21);
            render::period_work(&name, &vs, y, p, false)
        }
        wire::PERIOD_WORK_DETAIL => {
            let Some((y, p)) = report::parse_detail_query(uri.query()) else {
                return server_error();
            };
            sim.detail_seen.insert(user);
            render::period_work_detail(&name, &vs, y, p)
        }
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    Html(html).into_response()
}

const REPORT_PAGE: &str = "reports/rpPersonelPeriodWorkDetail.aspx";

/// `GET` of the period report: the viewer's page, with a fresh `clientGuid`.
async fn report_get(State(s): State<Shared>, uri: Uri, headers: HeaderMap) -> Response {
    let mut sim = lock(&s);
    let Some(user) = sim.user_for(&headers) else {
        return to_login(REPORT_PAGE);
    };
    if !sim.detail_seen.contains(&user) {
        return server_error();
    }
    let guid = format!("{:032x}", sim.rng.u128(..));
    sim.report_guids.insert((user, guid.clone()));
    report::page(uri.query(), &guid)
}

/// `POST` of the period report: the viewer's export, as a file. Needs a `clientGuid` the page gave.
async fn report_post(
    State(s): State<Shared>,
    uri: Uri,
    headers: HeaderMap,
    Form(f): Form<HashMap<String, String>>,
) -> Response {
    let mut sim = lock(&s);
    let Some(user) = sim.user_for(&headers) else {
        return to_login(REPORT_PAGE);
    };
    report::export(uri.query(), &f, |guid| {
        sim.report_guids.contains(&(user.clone(), guid.to_owned()))
    })
}

async fn page_post(
    State(s): State<Shared>,
    Path(page): Path<String>,
    headers: HeaderMap,
    Form(f): Form<Fields>,
) -> Response {
    let mut sim = lock(&s);
    let Some(user) = sim.user_for(&headers) else {
        return to_login(&page);
    };
    if value(&f, field::VIEWSTATE).is_empty() {
        return server_error();
    }
    let name = sim.users[&user].full_name.clone();
    let vs = sim.viewstate();
    let target = value(&f, field::EVENT_TARGET).to_owned();
    let (begin, end) = (value(&f, field::BEGIN_DATE), value(&f, field::END_DATE));
    let range = || -> Option<DateRange> {
        Some(DateRange {
            start: wire::parse_jalali(begin).ok()?,
            end: wire::parse_jalali(end).ok()?,
        })
    };
    let path = page_path(&page);
    // Next searches again, a page on.
    let grid_page = (user.clone(), path.clone());
    let target = if render::is_next_page(&target) {
        if sim.faults.mode != FaultMode::StuckPager {
            *sim.grid_page.entry(grid_page.clone()).or_default() += 1;
        }
        button::SEARCH.to_owned()
    } else {
        target
    };
    let on_page = sim.grid_page.get(&grid_page).copied().unwrap_or(0);
    let html = match (path.as_str(), target.as_str()) {
        (wire::PERIOD_WORK, button::SHOW_PERIOD_WORK | button::YEARS) => {
            let Some((y, p)) =
                report::period_work_choice(value(&f, field::YEARS), value(&f, field::PERIOD))
            else {
                return server_error();
            };
            render::period_work(&name, &vs, y, p, target == button::SHOW_PERIOD_WORK)
        }
        (wire::PERIOD_WORK, button::PERIOD_WORK_DETAIL) => {
            let Some((y, p)) =
                report::period_work_choice(value(&f, field::YEARS), value(&f, field::PERIOD))
            else {
                return server_error();
            };
            let to = report::detail_location(y, p, "999");
            return (StatusCode::FOUND, [(header::LOCATION, to)]).into_response();
        }
        (wire::PUNCH_REPORT, button::VIEW) => {
            let rows = range()
                .map(|r| report_rows(&sim, &user, r))
                .unwrap_or_default();
            render::punch_report(&name, &vs, begin, end, &rows)
        }
        (wire::DAY_WORK, button::VIEW) => {
            let rows = range()
                .map(|r| day_work_rows(&sim, &user, r))
                .unwrap_or_default();
            render::day_work(&name, &vs, begin, end, &rows)
        }
        (wire::LEAVE_LIST, button::SEARCH) => {
            let kind =
                SearchKind::from_value(value(&f, field::SEARCH_KIND)).unwrap_or(SearchKind::All);
            let rows = range()
                .map(|r| leave_rows(&sim, &user, r, kind))
                .unwrap_or_default();
            render::leave_list(&name, &vs, begin, end, kind, on_page, &rows)
        }
        (wire::PUNCH_REQUESTS, button::SEARCH) => {
            let kind =
                SearchKind::from_value(value(&f, field::SEARCH_KIND)).unwrap_or(SearchKind::All);
            let rows = range()
                .map(|r| punch_request_rows(&sim, &user, r, kind))
                .unwrap_or_default();
            render::punch_requests(&name, &vs, begin, end, kind, on_page, &rows)
        }
        // A row click: the search's rows again, that one selected with its details.
        (wire::PUNCH_REQUESTS, grid_target::PUNCH_REQUESTS) => {
            let kind =
                SearchKind::from_value(value(&f, field::SEARCH_KIND)).unwrap_or(SearchKind::All);
            let rows = range()
                .map(|r| punch_request_rows(&sim, &user, r, kind))
                .unwrap_or_default();
            let i = row_clicked(&f);
            if let Some(r) = i.and_then(|i| rows.get(on_page * render::PAGE_SIZE + i)) {
                sim.selected.insert(grid_page.clone(), r.id.clone());
            }
            render::punch_requests_selected(&name, &vs, begin, end, kind, on_page, &rows, i)
        }
        (wire::PUNCH_REQUESTS, button::DELETE) => {
            if let Some(id) = sim.selected.remove(&grid_page) {
                withdraw_punch(&mut sim, &user, &id);
            }
            let kind =
                SearchKind::from_value(value(&f, field::SEARCH_KIND)).unwrap_or(SearchKind::All);
            let rows = range()
                .map(|r| punch_request_rows(&sim, &user, r, kind))
                .unwrap_or_default();
            render::punch_requests(&name, &vs, begin, end, kind, on_page, &rows)
        }
        (wire::LEAVE_LIST, grid_target::LEAVES) => {
            let kind =
                SearchKind::from_value(value(&f, field::SEARCH_KIND)).unwrap_or(SearchKind::All);
            let rows = range()
                .map(|r| leave_rows(&sim, &user, r, kind))
                .unwrap_or_default();
            let i = row_clicked(&f);
            if let Some(r) = i.and_then(|i| rows.get(on_page * render::PAGE_SIZE + i)) {
                sim.selected.insert(grid_page.clone(), r.id.clone());
            }
            render::leave_list_selected(&name, &vs, begin, end, kind, on_page, &rows, i)
        }
        (wire::LEAVE_LIST, button::DELETE) => {
            if let Some(id) = sim.selected.remove(&grid_page) {
                // Only an open leave can be withdrawn, and it goes whole.
                if let Some(u) = sim.users.get_mut(&user) {
                    u.leaves
                        .retain(|l| !(l.id == id && l.status == ApprovalStatus::Pending));
                }
            }
            let kind =
                SearchKind::from_value(value(&f, field::SEARCH_KIND)).unwrap_or(SearchKind::All);
            let rows = range()
                .map(|r| leave_rows(&sim, &user, r, kind))
                .unwrap_or_default();
            render::leave_list(&name, &vs, begin, end, kind, on_page, &rows)
        }
        (wire::OVERTIME_REQUESTS, button::SEARCH) => {
            let kind =
                SearchKind::from_value(value(&f, field::SEARCH_KIND)).unwrap_or(SearchKind::All);
            let rows: Vec<OvertimeRequest> = range()
                .map(|r| {
                    sim.overtime
                        .get(&user)
                        .into_iter()
                        .flatten()
                        .filter(|(o, st)| r.contains(o.date) && matches_kind(*st, kind))
                        .map(|(o, _)| o.clone())
                        .collect()
                })
                .unwrap_or_default();
            render::overtime_requests(&name, &vs, begin, end, kind, on_page, &rows)
        }
        (wire::ADD_OVERTIME, button::SUBMIT) => {
            let message = match submit_overtime(&mut sim, &user, &f) {
                Ok(()) => "درخواست با موفقیت ثبت شد".to_owned(),
                Err(e) => e,
            };
            render::overtime_form(&name, &vs, Some(&message))
        }
        (wire::ADD_LEAVE, button::LEAVE_TYPE) => render::leave_form(
            &name,
            &vs,
            value(&f, field::LEAVE_TYPE),
            balance(&sim, &user),
            None,
            None,
        ),
        (wire::ADD_LEAVE, button::WORK_CALENDAR) => {
            let year = calendar(sim.now.0.jalali().year);
            render::leave_form(&name, &vs, "0", balance(&sim, &user), Some(&year), None)
        }
        (wire::ADD_LEAVE, button::SUBMIT) => {
            let message = match submit_leave(&mut sim, &user, &f) {
                Ok(()) => "درخواست با موفقیت ثبت شد".to_owned(),
                Err(e) => e,
            };
            let ty = value(&f, field::LEAVE_TYPE);
            render::leave_form(&name, &vs, ty, balance(&sim, &user), None, Some(&message))
        }
        (wire::ADD_PUNCH, button::SUBMIT) => {
            let message = match submit_punch(&mut sim, &user, &f) {
                Ok(()) => "درخواست با موفقیت ثبت شد".to_owned(),
                Err(e) => e,
            };
            render::punch_form(&name, &vs, Some(&message))
        }
        _ => return server_error(),
    };
    Html(html).into_response()
}

/// The row a grid's row click names (`wire::row_click`), on the page shown.
fn row_clicked(f: &Fields) -> Option<usize> {
    value(f, field::EVENT_ARGUMENT)
        .strip_prefix("RowClick;")?
        .parse()
        .ok()
}

/// Withdraws the punch request `id` if it is still open (manual and pending).
fn withdraw_punch(sim: &mut Sim, user: &str, id: &str) {
    let found = sim.punches(user).find_map(|(i, p)| {
        (punch_id(i) == id
            && p.source == PunchSource::Manual
            && p.status == ApprovalStatus::Pending)
            .then_some(i)
    });
    if let Some(i) = found {
        sim.withdrawn.insert((user.to_owned(), i));
    }
}

/// `PUNCH_REPORT` rows: device punches (unprocessed while pending), approved manual punches
/// and approved leaves. Open or rejected requests appear only in the archives.
fn report_rows(sim: &Sim, user: &str, range: DateRange) -> Vec<ReportRow> {
    let mut rows: Vec<(Minutes, ReportRow)> = Vec::new();
    for (_, p) in sim.punches(user).filter(|(_, p)| range.contains(p.date)) {
        let state = match (p.source, p.status) {
            (_, ApprovalStatus::Approved) => ProcessState::Transferred,
            (PunchSource::Device, ApprovalStatus::Pending) => ProcessState::NotTransferred,
            _ => continue,
        };
        let (kind, start, end) = match p.kind {
            PunchKind::In => (ReportKind::In, Some(p.at), None),
            PunchKind::Out => (ReportKind::Out, None, Some(p.at)),
        };
        rows.push((
            p.at,
            ReportRow {
                date: p.date,
                kind,
                start,
                end,
                end_date: (p.kind == PunchKind::Out).then_some(p.date),
                state,
            },
        ));
    }
    for l in sim.users[user]
        .leaves
        .iter()
        .filter(|l| l.status == ApprovalStatus::Approved && range.contains(l.date))
    {
        let (kind, start, end, at) = match l.kind {
            LeaveKind::Hourly { start, end } => {
                (ReportKind::HourlyLeave, Some(start), Some(end), start)
            }
            LeaveKind::Daily | LeaveKind::Sick | LeaveKind::Women | LeaveKind::Unpaid => {
                (ReportKind::DailyLeave, None, None, Minutes::ZERO)
            }
        };
        rows.push((
            at,
            ReportRow {
                date: l.date,
                kind,
                start,
                end,
                end_date: Some(l.date),
                state: ProcessState::Transferred,
            },
        ));
    }
    rows.sort_by_key(|(at, r)| (r.date, *at));
    rows.into_iter().map(|(_, r)| r).collect()
}

fn is_workday(d: Date) -> bool {
    !matches!(d.weekday(), Weekday::Thursday | Weekday::Friday)
}

/// The system's way of scoring a day (1405, `docs/elmosanat-real-api.md`): presence inside
/// 08:00–17:00, overtime outside it, deficit = 9:00 − presence − leave; never netted.
/// Days with an unpaired punch, and days after "now", have no row.
fn day_work_rows(sim: &Sim, user: &str, range: DateRange) -> Vec<DayWork> {
    let (open, close, full) = (Minutes::hm(8, 0), Minutes::hm(17, 0), Minutes::hm(9, 0));
    let mut out = Vec::new();
    for date in range.days().filter(|d| *d < sim.now.0) {
        let mut ins: Vec<Minutes> = Vec::new();
        let mut outs: Vec<Minutes> = Vec::new();
        for (_, p) in sim.punches(user) {
            if p.date == date && p.status != ApprovalStatus::Rejected {
                match p.kind {
                    PunchKind::In => ins.push(p.at),
                    PunchKind::Out => outs.push(p.at),
                }
            }
        }
        if ins.len() != outs.len() {
            continue;
        }
        ins.sort();
        outs.sort();
        let mut union: Vec<(Minutes, Minutes)> = Vec::new();
        for (a, b) in ins.into_iter().zip(outs) {
            match union.last_mut() {
                Some(last) if a <= last.1 => last.1 = last.1.max(b),
                _ => union.push((a, b)),
            }
        }
        let worked: Minutes = union.iter().map(|(a, b)| *b - *a).sum();
        let inside: Minutes = union
            .iter()
            .map(|(a, b)| (*b).min(close) - (*a).max(open))
            .filter(|m| m.0 > 0)
            .sum();
        let leave: Minutes = sim.users[user]
            .leaves
            .iter()
            .filter(|l| l.date == date && l.status == ApprovalStatus::Approved)
            .map(|l| match l.kind {
                LeaveKind::Hourly { start, end } => end - start,
                LeaveKind::Daily | LeaveKind::Sick | LeaveKind::Women | LeaveKind::Unpaid => full,
            })
            .sum();
        let (presence, overtime, deficit) = if is_workday(date) {
            let deficit = Minutes((full - inside - leave).0.max(0));
            (inside, worked - inside, deficit)
        } else {
            (Minutes::ZERO, worked, Minutes::ZERO)
        };
        out.push(DayWork {
            date,
            presence,
            mission: Minutes::ZERO,
            leave,
            overtime,
            deficit,
        });
    }
    out
}

fn matches_kind(status: ApprovalStatus, kind: SearchKind) -> bool {
    match kind {
        SearchKind::All => true,
        SearchKind::Returned | SearchKind::Suspended => false,
        k => k.status() == Some(status),
    }
}

fn leave_rows(sim: &Sim, user: &str, range: DateRange, kind: SearchKind) -> Vec<LeaveRequest> {
    sim.users[user]
        .leaves
        .iter()
        .filter(|l| range.contains(l.date) && matches_kind(l.status, kind))
        .map(|l| {
            let (ty, start, end) = match l.kind {
                LeaveKind::Hourly { start, end } => (LeaveType::Hourly, Some(start), Some(end)),
                LeaveKind::Daily => (LeaveType::Daily, None, None),
                LeaveKind::Sick => (LeaveType::Sick, None, None),
                LeaveKind::Women => (LeaveType::Women, None, None),
                // The old system has no unpaid leave (it refuses the request), so none is stored.
                LeaveKind::Unpaid => (LeaveType::Daily, None, None),
            };
            LeaveRequest {
                id: l.id.clone(),
                kind: ty,
                start_date: l.date,
                start_time: start,
                end_date: l.date,
                end_time: end,
            }
        })
        .collect()
}

fn punch_request_rows(
    sim: &Sim,
    user: &str,
    range: DateRange,
    kind: SearchKind,
) -> Vec<PunchRequest> {
    let mut rows: Vec<PunchRequest> = sim
        .punches(user)
        .filter(|(_, p)| {
            p.source == PunchSource::Manual
                && range.contains(p.date)
                && matches_kind(p.status, kind)
        })
        .map(|(i, p)| PunchRequest {
            id: punch_id(i),
            date: p.date,
            at: p.at,
            kind: p.kind,
        })
        .collect();
    // Newest day first, as the real grid.
    rows.sort_by_key(|r| std::cmp::Reverse(r.date));
    rows
}

/// A fixed quota minus approved leave, enough for the page to have plausible numbers.
fn balance(sim: &Sim, user: &str) -> LeaveBalance {
    let used: Minutes = sim.users[user]
        .leaves
        .iter()
        .filter(|l| l.status == ApprovalStatus::Approved)
        .map(|l| match l.kind {
            LeaveKind::Hourly { start, end } => end - start,
            LeaveKind::Daily => Minutes::hm(9, 0),
            // Sick leave, the women's day and unpaid leave use no quota.
            LeaveKind::Sick | LeaveKind::Women | LeaveKind::Unpaid => Minutes::ZERO,
        })
        .sum();
    LeaveBalance {
        to_end_of_last_period: Minutes::hm(120, 0) - used,
        to_end_of_year: Minutes::hm(208, 0) - used,
    }
}

/// Every day of the Jalali `year`; Thursdays and Fridays are holidays.
fn calendar(year: i32) -> Vec<CalendarDay> {
    let start = Date::from_jalali(year, 1, 1).expect("valid year");
    let end = Date::from_jalali(year + 1, 1, 1)
        .expect("valid year")
        .add_days(-1);
    DateRange { start, end }
        .days()
        .map(|date| CalendarDay {
            date,
            workday: is_workday(date),
        })
        .collect()
}

fn next_id(sim: &mut Sim) -> String {
    let id = sim.next_id.to_string();
    sim.next_id += 1;
    id
}

fn submit_leave(sim: &mut Sim, user: &str, f: &Fields) -> Result<(), String> {
    let bad_date = || "تاریخ را صحیح وارد نمایید".to_owned();
    let date = wire::parse_jalali(value(f, field::BEGIN_DATE)).map_err(|_| bad_date())?;
    let mut last = date;
    let kind = match value(f, field::LEAVE_TYPE) {
        wire::LEAVE_TYPE_HOURLY => {
            let time = |name| {
                wire::parse_clock(value(f, name)).map_err(|_| "ساعت را صحیح وارد نمایید".to_owned())
            };
            let (start, end) = (time(field::BEGIN_TIME)?, time(field::END_TIME)?);
            if start >= end {
                return Err("ساعت پایان باید بعد از ساعت شروع باشد".into());
            }
            LeaveKind::Hourly { start, end }
        }
        t @ (wire::LEAVE_TYPE_DAILY | wire::LEAVE_TYPE_SICK | wire::LEAVE_TYPE_WOMEN) => {
            last = wire::parse_jalali(value(f, field::END_DATE)).map_err(|_| bad_date())?;
            if last < date {
                return Err("تاریخ پایان باید بعد از تاریخ شروع باشد".into());
            }
            match t {
                wire::LEAVE_TYPE_SICK => LeaveKind::Sick,
                wire::LEAVE_TYPE_WOMEN => LeaveKind::Women,
                _ => LeaveKind::Daily,
            }
        }
        _ => return Err("نوع مرخصی را انتخاب کنید".into()),
    };
    let id = next_id(sim);
    let data = sim.users.get_mut(user).expect("session user exists");
    let days = DateRange {
        start: date,
        end: last,
    };
    let many = date != last;
    let mut indexes = Vec::new();
    for (n, d) in days.days().enumerate() {
        data.leaves.push(Leave {
            id: if many {
                format!("{id}-{n}")
            } else {
                id.clone()
            },
            date: d,
            kind,
            status: ApprovalStatus::Pending,
        });
        indexes.push(data.leaves.len() - 1);
    }
    sim.requests
        .insert(id, (user.to_owned(), Target::Leaves(indexes)));
    Ok(())
}

fn submit_overtime(sim: &mut Sim, user: &str, f: &Fields) -> Result<(), String> {
    let date = wire::parse_jalali(value(f, field::BEGIN_DATE))
        .map_err(|_| "تاریخ را صحیح وارد نمایید".to_owned())?;
    let time =
        |name| wire::parse_clock(value(f, name)).map_err(|_| "ساعت را صحیح وارد نمایید".to_owned());
    let (start, end) = (time(field::BEGIN_TIME)?, time(field::END_TIME)?);
    if start >= end {
        return Err("ساعت پایان باید بعد از ساعت شروع باشد".into());
    }
    let id = next_id(sim);
    let list = sim.overtime.entry(user.to_owned()).or_default();
    list.push((
        OvertimeRequest {
            id: id.clone(),
            date,
            start,
            end,
        },
        ApprovalStatus::Pending,
    ));
    let i = list.len() - 1;
    sim.requests
        .insert(id, (user.to_owned(), Target::Overtime(i)));
    Ok(())
}

fn submit_punch(sim: &mut Sim, user: &str, f: &Fields) -> Result<(), String> {
    let date = wire::parse_jalali(value(f, field::BEGIN_DATE))
        .map_err(|_| "تاریخ را صحیح وارد نمایید".to_owned())?;
    let at = wire::parse_clock(value(f, field::BEGIN_TIME))
        .map_err(|_| "ساعت را صحیح وارد نمایید".to_owned())?;
    let kind = match value(f, field::DIRECTION) {
        wire::DIRECTION_OUT => PunchKind::Out,
        _ => PunchKind::In,
    };
    let data = sim.users.get_mut(user).expect("session user exists");
    // Seen for open requests only; what the real server says for a decided one is unknown.
    let same = |p: &Punch| {
        p.status == ApprovalStatus::Pending
            && p.source == PunchSource::Manual
            && p.date == date
            && p.at == at
            && p.kind == kind
    };
    if data.punches.iter().any(same) {
        return Err("درخواست تکراری است".to_owned());
    }
    data.punches.push(Punch {
        date,
        at,
        kind,
        status: ApprovalStatus::Pending,
        source: PunchSource::Manual,
    });
    let i = data.punches.len() - 1;
    sim.submitted.insert((user.to_owned(), i));
    sim.requests
        .insert(punch_id(i), (user.to_owned(), Target::Punch(i)));
    Ok(())
}

fn decide(s: &Shared, id: &str, status: ApprovalStatus) -> Response {
    let mut sim = lock(s);
    let Some((user, target)) = sim.requests.get(id) else {
        return (StatusCode::NOT_FOUND, "no such request").into_response();
    };
    let (user, target) = (user.clone(), target.clone());
    if let Target::Overtime(i) = target {
        if let Some(o) = sim.overtime.get_mut(&user).and_then(|l| l.get_mut(i)) {
            o.1 = status;
        }
        return StatusCode::OK.into_response();
    }
    let data = sim.users.get_mut(&user).expect("request user exists");
    match target {
        Target::Punch(i) => data.punches[i].status = status,
        Target::Leaves(days) => {
            for i in days {
                data.leaves[i].status = status;
            }
        }
        Target::Overtime(_) => {}
    }
    StatusCode::OK.into_response()
}

async fn approve(State(s): State<Shared>, Path(id): Path<String>) -> Response {
    decide(&s, &id, ApprovalStatus::Approved)
}

async fn reject(State(s): State<Shared>, Path(id): Path<String>) -> Response {
    decide(&s, &id, ApprovalStatus::Rejected)
}

#[derive(Deserialize)]
struct ClockBody {
    /// Gregorian `YYYY-MM-DD`.
    date: Date,
    /// `HH:MM`.
    time: String,
}

async fn set_clock(State(s): State<Shared>, Json(body): Json<ClockBody>) -> Response {
    match wire::parse_clock(&body.time) {
        Ok(t) => {
            lock(&s).now = (body.date, t);
            StatusCode::OK.into_response()
        }
        Err(e) => (StatusCode::BAD_REQUEST, e).into_response(),
    }
}

async fn reset(State(s): State<Shared>) -> Response {
    let mut sim = lock(&s);
    let cfg = sim.cfg.clone();
    *sim = Sim::new(cfg);
    StatusCode::OK.into_response()
}

async fn set_faults(State(s): State<Shared>, Json(f): Json<Faults>) -> Response {
    lock(&s).faults = f;
    StatusCode::OK.into_response()
}

async fn expire_sessions(State(s): State<Shared>) -> Response {
    lock(&s).sessions.clear();
    StatusCode::OK.into_response()
}
