//! `es-replay` mode: the new system's JSON API (`eslic.example.com/api/`), served from the answers
//! captured at the office in `fixtures/elmosanat-es-json/` (see `docs/elmosanat-es-api.md`).
//!
//! - `GET /config.json` names this server as the API, as the real SPA's does for the real one.
//! - `POST /api/Auth/Login`: any user and password logs in, except the password `wrong` (401) and
//!   `taken` (202, "signed in elsewhere", unless `IsForceToLogOut` is true). Tokens last
//!   `ttl`; `POST /api/Auth/ReloginWithToken` trades the refresh token for new ones (they rotate).
//! - Every other route needs `Authorization: ETSBearer <token>` (else 401) and is answered with
//!   the capture of the same route, method and query (every captured query value equal, nothing
//!   extra). A period's daily results that were not captured answer an empty list; any other
//!   route that was not captured answers 404.
//! - Filing is live, not replayed: `POST RegisterIo/AddIo` accepts only the body of the «+» of
//!   «تردد و کارکرد» (any other, like the «درخواست ها» dialog's, answers the 417 the real server
//!   gave) and adds a pending row to the archive; `GET IoSheetsArchive/GetIoSheetsArchiveGridData`
//!   answers those rows for any range; `GET RegisterIo/GetIoGroupPeriodRule` says any day takes a
//!   request. A request without a reason gets the real server's refusal («علت درخواست نمی تواند
//!   خالی باشد»). `GET /__admin/archive` shows the rows and `GET /__admin/reasons` their reasons.
//! - Leaves likewise (1405/09/07): `POST EmployeePanelVacation/AddVacation` accepts only the body
//!   Shenavar builds from the site's code (`provider_es::map::add_vacation_body`; the «درخواست ها»
//!   dialog's, or any other, answers 417) for a type the employee may file, and adds a pending row
//!   to the leave archive (`GetVacationRegisterationSheetsGridData`, any range), its fields as the
//!   site's grid and edit dialog name them: the real row has never been seen. The type's rule
//!   (`WebGetVacationGroupPeriodRuleForVacationRegistration`) is requestable for any type.
//!   `GET /__admin/leave-archive` shows the rows. `POST /__admin/add-io/{mode}` acts on the next
//!   good filing of either kind.
//! - Missions likewise (1405/09/07): `POST RegisterMission/AddMission` accepts only the body
//!   Shenavar builds from the mission form's code (`provider_es::map::add_mission_body`) for an
//!   hourly kind the capture lists, and adds a pending row to the mission archive
//!   (`MissionSheetsArchive/GetMissionSheetsArchiveGridData`, any range), shaped like the real one,
//!   which also starts it (the user's own «دورکاری» of 1405/08/26). The kinds
//!   (`WebGetMissionListByEmployeeIdForMissionRegistration`) are the captured ones on any day, and
//!   every kind's rule is requestable. `GET /__admin/mission-archive` shows the rows.
//! - The overtime-permit archive (`POST DailyExtraWorkPermission/GetExtraWorkRegisterationSheets`)
//!   answers its captured rows for any range (none were ever captured: the account has no
//!   overtime type). Filing overtime isn't built.
//! - Dev only: `POST /__admin/expire-access` (access tokens die, refresh tokens live: the adapter
//!   must refresh) and `POST /__admin/expire-sessions` (both die: the adapter must log in again).

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::Context;
use axum::Router;
use axum::body::Body;
use axum::extract::{Json, Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use provider_es::wire;
use serde::Deserialize;
use serde_json::{Value, json};

/// The employee id the captures carry (scrubbed to this value).
const EMPLOYEE_ID: i64 = 100001;
const USER_ID: i64 = 200001;

#[derive(Deserialize)]
struct Index {
    captures: Vec<Entry>,
}

#[derive(Deserialize)]
struct Entry {
    route: String,
    method: String,
    #[serde(default)]
    query: Option<serde_json::Map<String, Value>>,
    file: String,
}

/// One captured answer.
pub struct Capture {
    route: String,
    method: String,
    query: Vec<(String, String)>,
    status: u16,
    body: String,
}

/// What `load` reads; give it to `es_replay_router`.
pub struct EsTable {
    captures: Vec<Capture>,
}

/// A captured query value as the request would send it: numbers as they are, booleans lowercase.
fn query_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Bool(b) => b.to_string(),
        other => other.to_string(),
    }
}

pub fn load(dir: &Path) -> anyhow::Result<EsTable> {
    let index: Index = serde_json::from_str(
        &std::fs::read_to_string(dir.join("index.json")).context("index.json")?,
    )
    .context("index.json")?;
    let mut captures = Vec::new();
    for e in index.captures {
        // The SPA's own `/config.json` is in the index too; this server makes its own.
        if e.route.starts_with('/') {
            continue;
        }
        let file: Value = serde_json::from_str(
            &std::fs::read_to_string(dir.join(&e.file)).with_context(|| e.file.clone())?,
        )
        .with_context(|| e.file.clone())?;
        captures.push(Capture {
            route: e.route.to_ascii_lowercase(),
            method: e.method.to_ascii_uppercase(),
            query: e
                .query
                .unwrap_or_default()
                .iter()
                .map(|(k, v)| (k.clone(), query_text(v)))
                .collect(),
            status: file["status"].as_u64().unwrap_or(200) as u16,
            body: file["response"].to_string(),
        });
    }
    Ok(EsTable { captures })
}

#[derive(Default)]
struct Tokens {
    access: HashMap<String, Instant>,
    refresh: HashSet<String>,
    issued: u64,
}

struct State_ {
    table: EsTable,
    ttl: Duration,
    tokens: Mutex<Tokens>,
    /// The punch-request archive: the rows `RegisterIo/AddIo` added (the captured archive was
    /// empty), oldest first.
    archive: Mutex<Vec<Value>>,
    /// The `RequestReason` each archive row was filed with (the real archive row has none), in
    /// the same order; `GET /__admin/reasons`.
    reasons: Mutex<Vec<String>>,
    /// What the next good `AddIo` does (once): `swallow` answers 200 and stores nothing, `lose`
    /// stores the row and answers 502, anything else is the normal thing. Dev only
    /// (`POST /__admin/add-io/{mode}`): the adapter must settle both by looking in the archive.
    add_mode: Mutex<String>,
    /// The leave-request archive: the rows `AddVacation` added, oldest first.
    leave_archive: Mutex<Vec<Value>>,
    /// The mission archive: the captured rows, then those `AddMission` added.
    mission_archive: Mutex<Vec<Value>>,
}

type Shared = Arc<State_>;

/// The router. `ttl`: how long an access token lives (the real one: 30 minutes).
pub fn es_replay_router(table: EsTable, ttl: Duration) -> Router {
    let missions = captured_data(&table, wire::MISSION_ARCHIVE);
    let state: Shared = Arc::new(State_ {
        table,
        ttl,
        tokens: Mutex::new(Tokens::default()),
        archive: Mutex::new(Vec::new()),
        reasons: Mutex::new(Vec::new()),
        add_mode: Mutex::new(String::new()),
        mission_archive: Mutex::new(missions),
        leave_archive: Mutex::new(Vec::new()),
    });
    Router::new()
        .route("/__admin/archive", get(admin_archive))
        .route("/__admin/reasons", get(admin_reasons))
        .route("/__admin/leave-archive", get(admin_leave_archive))
        .route("/__admin/mission-archive", get(admin_mission_archive))
        .route("/__admin/add-io/{mode}", post(admin_add_io))
        .route("/config.json", get(config))
        .route("/api/Home/Test", get(|| async { "<html>ok</html>" }))
        .route("/api/Auth/Login", post(login))
        .route("/api/Auth/ReloginWithToken", post(relogin))
        .route("/__admin/expire-access", post(expire_access))
        .route("/__admin/expire-sessions", post(expire_sessions))
        .fallback(api)
        .with_state(state)
}

fn envelope(status: StatusCode, message: &str, data: Value) -> Response {
    (
        status,
        [(header::CONTENT_TYPE, "application/json")],
        json!({ "Message": message, "Data": data }).to_string(),
    )
        .into_response()
}

async fn config(headers: HeaderMap) -> Response {
    let host = headers
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .unwrap_or("127.0.0.1");
    (
        [(header::CONTENT_TYPE, "application/json")],
        json!({ "baseUrl": format!("http://{host}/") }).to_string(),
    )
        .into_response()
}

/// A fresh token pair, remembered.
fn issue(st: &State_) -> (String, String) {
    let mut t = st.tokens.lock().expect("not poisoned");
    t.issued += 1;
    let (access, refresh) = (
        format!("access-{}", t.issued),
        format!("refresh-{}", t.issued),
    );
    t.access.insert(access.clone(), Instant::now());
    t.refresh.insert(refresh.clone());
    (access, refresh)
}

async fn login(State(st): State<Shared>, Json(body): Json<Value>) -> Response {
    let user = body["username"].as_str().unwrap_or("").trim();
    let pass = body["password"].as_str().unwrap_or("");
    if user.is_empty() || pass.is_empty() || pass == "wrong" {
        return envelope(
            StatusCode::UNAUTHORIZED,
            "نام کاربری یا رمز عبور اشتباه است",
            Value::Null,
        );
    }
    if pass == "taken" && body["IsForceToLogOut"] != json!(true) {
        return envelope(
            StatusCode::ACCEPTED,
            "این کاربر در حال حاضر وارد سامانه شده است",
            Value::Null,
        );
    }
    let (access, refresh) = issue(&st);
    envelope(
        StatusCode::OK,
        "",
        json!({
            "AuthInfo": {
                "AccessToken": access,
                "RefreshToken": refresh,
                "ExpireDateTime": "2099-01-01T00:00:00",
                "UserId": USER_ID,
            },
            "UserInfo": { "BusinessPartnerId": EMPLOYEE_ID, "UserName": user },
            "IsShowRegion": false,
        }),
    )
}

async fn relogin(State(st): State<Shared>, Json(body): Json<Value>) -> Response {
    let refresh = body["RefreshToken"].as_str().unwrap_or("");
    let known = st
        .tokens
        .lock()
        .expect("not poisoned")
        .refresh
        .remove(refresh);
    if !known || body["UserId"] != json!(USER_ID) {
        return envelope(StatusCode::UNAUTHORIZED, "نشست معتبر نیست", Value::Null);
    }
    let (access, refresh) = issue(&st);
    envelope(
        StatusCode::OK,
        "",
        json!({ "AccessToken": access, "RefreshToken": refresh, "ExpireDateTime": "2099-01-01T00:00:00" }),
    )
}

async fn expire_access(State(st): State<Shared>) -> StatusCode {
    st.tokens.lock().expect("not poisoned").access.clear();
    StatusCode::NO_CONTENT
}

async fn expire_sessions(State(st): State<Shared>) -> StatusCode {
    let mut t = st.tokens.lock().expect("not poisoned");
    t.access.clear();
    t.refresh.clear();
    StatusCode::NO_CONTENT
}

/// Whether `headers` carry an access token that was issued and hasn't run out.
fn authorized(st: &State_, headers: &HeaderMap) -> bool {
    let Some(token) = headers
        .get(header::AUTHORIZATION)
        .and_then(|h| h.to_str().ok())
        .and_then(|h| h.strip_prefix("ETSBearer "))
    else {
        return false;
    };
    st.tokens
        .lock()
        .expect("not poisoned")
        .access
        .get(token)
        .is_some_and(|at| at.elapsed() < st.ttl)
}

/// Dev only: the archive's rows, to see what was filed.
async fn admin_archive(State(st): State<Shared>) -> Response {
    (
        [(header::CONTENT_TYPE, "application/json")],
        Value::Array(st.archive.lock().expect("not poisoned").clone()).to_string(),
    )
        .into_response()
}

/// Dev only: the leave archive's rows.
async fn admin_mission_archive(State(st): State<Shared>) -> Response {
    (
        [(header::CONTENT_TYPE, "application/json")],
        Value::Array(st.mission_archive.lock().expect("not poisoned").clone()).to_string(),
    )
        .into_response()
}

/// The rows (`Data`, a list) of the first capture of `route`, if any.
fn captured_data(table: &EsTable, route: &str) -> Vec<Value> {
    table
        .captures
        .iter()
        .find(|c| c.route == route.to_ascii_lowercase())
        .and_then(|c| serde_json::from_str::<Value>(&c.body).ok())
        .and_then(|v| v["Data"].as_array().cloned())
        .unwrap_or_default()
}

async fn admin_leave_archive(State(st): State<Shared>) -> Response {
    (
        [(header::CONTENT_TYPE, "application/json")],
        Value::Array(st.leave_archive.lock().expect("not poisoned").clone()).to_string(),
    )
        .into_response()
}

/// Dev only: the reason each filed request carried.
async fn admin_reasons(State(st): State<Shared>) -> Response {
    (
        [(header::CONTENT_TYPE, "application/json")],
        json!(st.reasons.lock().expect("not poisoned").clone()).to_string(),
    )
        .into_response()
}

/// Dev only: what the next good `AddIo` does (`swallow`, `lose`, or `normal`).
async fn admin_add_io(
    State(st): State<Shared>,
    axum::extract::Path(mode): axum::extract::Path<String>,
) -> StatusCode {
    *st.add_mode.lock().expect("not poisoned") = mode;
    StatusCode::NO_CONTENT
}

/// What the real server answered to a body it didn't understand (the «درخواست ها» dialog's).
fn unhandled() -> Response {
    envelope(
        StatusCode::EXPECTATION_FAILED,
        "بروز خطای کنترل نشده در سرور",
        Value::Null,
    )
}

/// `RegisterIo/AddIo`, strictly as the «+» of «تردد و کارکرد» sends it
/// (`fixtures/elmosanat-es-json/write/RegisterIo.AddIo.json`): any other shape, the dialog's
/// `OrgDateTimeInText…` one or one with coordinates, gets the 417 the real server gave. A good
/// body adds a pending row (state 0 «ثبت اولیه») and answers without an id, like the real one.
fn add_io(st: &State_, body: &Value) -> Response {
    let id = EMPLOYEE_ID.to_string();
    let text = |k: &str| body[k].as_str();
    let want = [
        "DateTime",
        "Type",
        "PersistBy",
        "PersistByMe",
        "useCurrentDateTime",
        "hasMobile",
        "RequestReason",
        "Description",
        "Employees",
    ];
    let keys_ok = body
        .as_object()
        .is_some_and(|o| o.len() == want.len() && want.iter().all(|k| o.contains_key(*k)));
    let employee_ok = body["Employees"].as_array().is_some_and(|e| {
        e.len() == 1
            && ["key", "value", "text"]
                .iter()
                .all(|k| e[0][*k] == json!(id))
    });
    let stamp = text("DateTime").and_then(|t| {
        let (date, clock) = t.split_once(' ')?;
        let digits = |s: &str, shape: &str| {
            s.len() == shape.len()
                && s.chars()
                    .zip(shape.chars())
                    .all(|(c, p)| if p == 'd' { c.is_ascii_digit() } else { c == p })
        };
        (digits(date, "dddd/dd/dd") && digits(clock, "dd:dd:dd")).then_some((date, clock))
    });
    let kind = match body["Type"].as_i64() {
        Some(1) => "ورود",
        Some(2) => "خروج",
        _ => "",
    };
    let ok = keys_ok
        && employee_ok
        && stamp.is_some()
        && !kind.is_empty()
        && text("PersistBy") == Some(id.as_str())
        && body["PersistByMe"] == json!(true)
        && body["useCurrentDateTime"] == json!(false)
        && body["hasMobile"] == json!(false)
        && text("RequestReason").is_some()
        && text("Description").is_some();
    let (true, Some((date, clock))) = (ok, stamp) else {
        return unhandled();
    };
    // The real server refuses a request without a reason, naming the punch it was for (the user
    // saw this on 1405/08/27): «خروج در تاریخ24/08/1405 05:00:00 ب.ظ، علت درخواست نمی تواند خالی باشد.»
    let reason = text("RequestReason").unwrap_or_default().trim().to_string();
    if reason.is_empty() {
        let hour: u32 = clock[..2].parse().unwrap_or(0);
        let (d, m, y) = (&date[8..], &date[5..7], &date[..4]);
        let message = format!(
            "{kind} در تاریخ{d}/{m}/{y} {:02}:{} {}، علت درخواست نمی تواند خالی باشد.",
            if hour.is_multiple_of(12) {
                12
            } else {
                hour % 12
            },
            &clock[3..],
            if hour >= 12 { "ب.ظ" } else { "ق.ظ" },
        );
        return envelope(StatusCode::EXPECTATION_FAILED, &message, Value::Null);
    }
    // A fault asked for, once.
    let mode = std::mem::take(&mut *st.add_mode.lock().expect("not poisoned"));
    if mode != "swallow" {
        st.reasons.lock().expect("not poisoned").push(reason);
        let mut archive = st.archive.lock().expect("not poisoned");
        let next = archive.len() as i64 + 1;
        archive.push(json!({
            "Id": 4000 + next,
            "LocalizedFinalDateInText": date,
            "FinalTimeInText": &clock[..5],
            "AcceptanceState": 0,
            "LocalizedFinalRecordIOTypeInText": kind,
            "LocalizedPersistOnDateInText": "14:00 , 1405/08/23 ",
            "LocalizedAcceptanceStateInText": "ثبت اولیه",
        }));
    }
    if mode == "lose" {
        return envelope(StatusCode::BAD_GATEWAY, "", Value::Null);
    }
    envelope(
        StatusCode::OK,
        "عملیات مورد نظر با موفقیت انجام شد",
        Value::Null,
    )
}

/// `EmployeePanelVacation/AddVacation`, strictly with the body `map::add_vacation_body` builds
/// (its keys exactly, the employee's id as a string, ASCII dates, times only for an hourly type)
/// for one of the types the capture lists. A good one adds a pending row and answers without an
/// id; an empty reason gets the refusal the real server gives a punch request without one.
fn add_vacation(st: &State_, body: &Value) -> Response {
    let id = EMPLOYEE_ID.to_string();
    let want = [
        "VacationId",
        "VacationKind",
        "VacationTypeId",
        "VacationName",
        "BeginDate",
        "EndDate",
        "BeginTime",
        "EndTime",
        "RequestReason",
        "Description",
        "AlternateVacationJobPositionId",
        "PersistBy",
        "PersistByMe",
        "Employees",
        "AttachedFiles",
    ];
    let keys_ok = body
        .as_object()
        .is_some_and(|o| o.len() == want.len() && want.iter().all(|k| o.contains_key(*k)));
    let employee_ok = body["Employees"].as_array().is_some_and(|e| {
        e.len() == 1
            && ["key", "value", "text"]
                .iter()
                .all(|k| e[0][*k] == json!(id))
    });
    let shaped = |v: &Value, shape: &str| {
        v.as_str().is_some_and(|s| {
            s.len() == shape.len()
                && s.chars()
                    .zip(shape.chars())
                    .all(|(c, p)| if p == 'd' { c.is_ascii_digit() } else { c == p })
        })
    };
    let types = provider_es::map::builtin_leave_types();
    let t = types
        .iter()
        .find(|t| body["VacationId"].as_i64() == Some(t.id));
    let times_ok = match t {
        Some(t) if t.hourly => {
            body["VacationKind"] == json!(0)
                && shaped(&body["BeginTime"], "dd:dd")
                && shaped(&body["EndTime"], "dd:dd")
        }
        Some(_) => {
            body["VacationKind"] == json!(1)
                && body["BeginTime"].is_null()
                && body["EndTime"].is_null()
        }
        None => false,
    };
    let ok = keys_ok
        && employee_ok
        && times_ok
        && t.is_some_and(|t| {
            body["VacationTypeId"].as_i64() == Some(t.quota)
                && body["VacationName"].as_str() == Some(t.name.as_str())
        })
        && shaped(&body["BeginDate"], "dddd/dd/dd")
        && shaped(&body["EndDate"], "dddd/dd/dd")
        && body["PersistBy"].as_str() == Some(id.as_str())
        && body["PersistByMe"] == json!(true)
        && body["AlternateVacationJobPositionId"].is_null()
        && body["AttachedFiles"] == json!([])
        && body["RequestReason"].is_string()
        && body["Description"].is_string();
    let (true, Some(t)) = (ok, t) else {
        return unhandled();
    };
    if body["RequestReason"]
        .as_str()
        .unwrap_or_default()
        .trim()
        .is_empty()
    {
        return envelope(
            StatusCode::EXPECTATION_FAILED,
            "علت درخواست نمی تواند خالی باشد.",
            Value::Null,
        );
    }
    let mode = std::mem::take(&mut *st.add_mode.lock().expect("not poisoned"));
    if mode != "swallow" {
        let mut archive = st.leave_archive.lock().expect("not poisoned");
        let next = 5000 + archive.len() as i64 + 1;
        archive.push(json!({
            "Id": next,
            "VacationRegistraionId": next,
            "VacationId": t.id,
            "Name": t.name,
            "LocalizedBeginDateInText": body["BeginDate"],
            "LocalizedEndDateInText": body["EndDate"],
            "BeginTime": body["BeginTime"],
            "EndTime": body["EndTime"],
            "AcceptanceState": 0,
            "LocalizedAcceptanceStateInText": "ثبت اولیه",
        }));
    }
    if mode == "lose" {
        return envelope(StatusCode::BAD_GATEWAY, "", Value::Null);
    }
    envelope(
        StatusCode::OK,
        "عملیات مورد نظر با موفقیت انجام شد",
        Value::Null,
    )
}

/// `RegisterMission/AddMission`, strictly with the body `map::add_mission_body` builds (its keys
/// exactly, the employee's id as a string, ASCII date and times, one day) for an hourly kind the
/// capture lists. A good one adds a pending row shaped like the real archive's and answers without
/// an id.
fn add_mission(st: &State_, body: &Value) -> Response {
    let want = [
        "MissionId",
        "OperationType",
        "MissionRegistrationId",
        "MissionType",
        "BeginDate",
        "EndDate",
        "BeginTime",
        "EndTime",
        "RequestReason",
        "MissionSubject",
        "Description",
        "DistanceOfSource",
        "MissionResidenceTypeId",
        "MissionTransportTypeId",
        "InitialMissionCost",
        "MissionTransportTypeReturnTimeId",
        "MissionMembersTypeId",
        "PersistBy",
        "MissionRegistrationDetails",
        "EmployeeIds",
        "SelectedEmployeeIds",
        "PersistByMe",
        "missionRegistrationCostDetails",
        "AttachedFiles",
    ];
    let keys_ok = body
        .as_object()
        .is_some_and(|o| o.len() == want.len() && want.iter().all(|k| o.contains_key(*k)));
    let shaped = |v: &Value, shape: &str| {
        v.as_str().is_some_and(|s| {
            s.len() == shape.len()
                && s.chars()
                    .zip(shape.chars())
                    .all(|(c, p)| if p == 'd' { c.is_ascii_digit() } else { c == p })
        })
    };
    let kinds = st.table_kinds();
    let kind = kinds.iter().find(|k| {
        k["Id"].as_i64().is_some() && k["Id"] == body["MissionId"] && k["MissionType"] == json!(0)
    });
    let ok = keys_ok
        && kind.is_some()
        && body["OperationType"] == json!("add")
        && body["MissionRegistrationId"] == json!(0)
        && body["MissionType"] == json!(0)
        && shaped(&body["BeginDate"], "dddd/dd/dd")
        && body["EndDate"] == body["BeginDate"]
        && shaped(&body["BeginTime"], "dd:dd")
        && shaped(&body["EndTime"], "dd:dd")
        && body["BeginTime"].as_str() < body["EndTime"].as_str()
        && body["PersistBy"].as_str() == Some(EMPLOYEE_ID.to_string().as_str())
        && body["PersistByMe"] == json!(true)
        && body["AttachedFiles"] == json!([])
        && body["RequestReason"].is_string()
        && body["Description"].is_string();
    let (true, Some(kind)) = (ok, kind) else {
        return unhandled();
    };
    let mode = std::mem::take(&mut *st.add_mode.lock().expect("not poisoned"));
    if mode != "swallow" {
        let mut archive = st.mission_archive.lock().expect("not poisoned");
        let next = 100 + archive.len() as i64 + 1;
        let (day, from, to) = (
            body["BeginDate"].as_str().unwrap_or_default(),
            body["BeginTime"].as_str().unwrap_or_default(),
            body["EndTime"].as_str().unwrap_or_default(),
        );
        archive.push(json!({
            "Id": next,
            "MissionRegisterationId": next,
            "LocalizedBeginDateInText": format!("{from} - {day}"),
            "LocalizedEndDateInText": format!("{to} - {day}"),
            "BeginTimeInText": from,
            "EndTimeInText": to,
            "LocalizedAcceptanceStateInText": "ثبت اولیه",
            "Name": kind["Name"],
            "TimeInText": format!("{from} - {to}"),
            "MissionTypeHourly": true,
            "MissionType": 0,
            "AcceptanceState": 0,
            "Editable": true,
        }));
    }
    if mode == "lose" {
        return envelope(StatusCode::BAD_GATEWAY, "", Value::Null);
    }
    envelope(
        StatusCode::OK,
        "عملیات مورد نظر با موفقیت انجام شد",
        Value::Null,
    )
}

/// `EmployeePanelVacation/ModifyVacation`, with the body `map::modify_vacation_body` builds for a
/// row the archive holds. The row is changed in place: a whole day's times are `"00:00"`, and the
/// group comes back as the archive gave it. Never captured: the body follows the site's edit
/// dialog (1405/09/09).
fn modify_vacation(st: &State_, body: &Value) -> Response {
    let want = [
        "Id",
        "GroupGuid",
        "RegionId",
        "Group",
        "EmployeeId",
        "EmployeeIds",
        "RemoveAttechedPicture",
        "VacationRegistrationId",
        "AttachedPictureContentType",
        "VacationId",
        "VacationKind",
        "VacationTypeId",
        "BeginDate",
        "EndDate",
        "BeginTime",
        "EndTime",
        "RequestDate",
        "RequestReason",
        "Description",
        "DontConfirmReq",
    ];
    let keys_ok = body
        .as_object()
        .is_some_and(|o| o.len() == want.len() && want.iter().all(|k| o.contains_key(*k)));
    let shaped = |v: &Value, shape: &str| {
        v.as_str().is_some_and(|s| {
            s.len() == shape.len()
                && s.chars()
                    .zip(shape.chars())
                    .all(|(c, p)| if p == 'd' { c.is_ascii_digit() } else { c == p })
        })
    };
    let Some(id) = body["Id"].as_i64() else {
        return unhandled();
    };
    let types = provider_es::map::builtin_leave_types();
    let t = types
        .iter()
        .find(|t| body["VacationId"].as_i64() == Some(t.id));
    let ok = keys_ok
        && t.is_some_and(|t| {
            body["VacationTypeId"].as_i64() == Some(t.quota)
                && body["VacationKind"] == json!(if t.hourly { 0 } else { 1 })
        })
        && shaped(&body["BeginDate"], "dddd/dd/dd")
        && shaped(&body["EndDate"], "dddd/dd/dd")
        && body["BeginTime"].as_str().is_some_and(|s| s.len() == 5)
        && body["EndTime"].as_str().is_some_and(|s| s.len() == 5)
        && shaped(&body["RequestDate"], "dddd/dd/dd")
        && body["EmployeeId"].as_i64() == Some(EMPLOYEE_ID)
        && body["RequestReason"]
            .as_str()
            .is_some_and(|s| !s.trim().is_empty())
        && body["Description"].is_string();
    let (true, Some(t)) = (ok, t) else {
        return unhandled();
    };
    let mut archive = st.leave_archive.lock().expect("not poisoned");
    let Some(row) = archive
        .iter_mut()
        .find(|r| r["Id"].as_i64() == Some(id) || r["VacationRegistraionId"].as_i64() == Some(id))
    else {
        return envelope(StatusCode::NOT_FOUND, "", Value::Null);
    };
    row["VacationId"] = json!(t.id);
    row["Name"] = json!(t.name);
    row["LocalizedBeginDateInText"] = body["BeginDate"].clone();
    row["LocalizedEndDateInText"] = body["EndDate"].clone();
    row["BeginTime"] = body["BeginTime"].clone();
    row["EndTime"] = body["EndTime"].clone();
    envelope(
        StatusCode::OK,
        "عملیات مورد نظر با موفقیت انجام شد",
        Value::Null,
    )
}

/// `RegisterMission/ModifyMission`: the add body with `OperationType: "edit"` and the row's
/// registration id. The archive's row takes the new day and hours.
fn modify_mission(st: &State_, body: &Value) -> Response {
    let Some(registration) = body["MissionRegistrationId"].as_i64() else {
        return unhandled();
    };
    let kinds = st.table_kinds();
    let kind = kinds.iter().find(|k| {
        k["Id"].as_i64().is_some() && k["Id"] == body["MissionId"] && k["MissionType"] == json!(0)
    });
    let shaped = |v: &Value, shape: &str| {
        v.as_str().is_some_and(|s| {
            s.len() == shape.len()
                && s.chars()
                    .zip(shape.chars())
                    .all(|(c, p)| if p == 'd' { c.is_ascii_digit() } else { c == p })
        })
    };
    let ok = registration > 0
        && kind.is_some()
        && body["OperationType"] == json!("edit")
        && body["MissionLocationId"].is_null()
        && body["MissionType"] == json!(0)
        && shaped(&body["BeginDate"], "dddd/dd/dd")
        && body["EndDate"] == body["BeginDate"]
        && shaped(&body["BeginTime"], "dd:dd")
        && shaped(&body["EndTime"], "dd:dd")
        && body["BeginTime"].as_str() < body["EndTime"].as_str()
        && body["RequestReason"]
            .as_str()
            .is_some_and(|s| !s.trim().is_empty());
    let (true, Some(kind)) = (ok, kind) else {
        return unhandled();
    };
    let mut archive = st.mission_archive.lock().expect("not poisoned");
    let Some(row) = archive.iter_mut().find(|r| {
        r["Id"].as_i64() == Some(registration)
            || r["MissionRegisterationId"].as_i64() == Some(registration)
    }) else {
        return envelope(StatusCode::NOT_FOUND, "", Value::Null);
    };
    let (day, from, to) = (
        body["BeginDate"].as_str().unwrap_or_default(),
        body["BeginTime"].as_str().unwrap_or_default(),
        body["EndTime"].as_str().unwrap_or_default(),
    );
    row["LocalizedBeginDateInText"] = json!(format!("{from} - {day}"));
    row["LocalizedEndDateInText"] = json!(format!("{to} - {day}"));
    row["BeginTimeInText"] = json!(from);
    row["EndTimeInText"] = json!(to);
    row["TimeInText"] = json!(format!("{from} - {to}"));
    row["Name"] = kind["Name"].clone();
    envelope(
        StatusCode::OK,
        "عملیات مورد نظر با موفقیت انجام شد",
        Value::Null,
    )
}

impl State_ {
    /// The mission kinds the capture lists.
    fn table_kinds(&self) -> Vec<Value> {
        captured_data(&self.table, wire::MISSION_TYPES)
    }
}

async fn api(State(st): State<Shared>, req: Request<Body>) -> Response {
    let path = req.uri().path().to_string();
    let Some(route) = path.strip_prefix("/api/") else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if !authorized(&st, req.headers()) {
        return envelope(
            StatusCode::UNAUTHORIZED,
            "شما مجوز دسترسی به اجرای این برنامه را ندارید",
            Value::Null,
        );
    }
    let route = route.to_ascii_lowercase();
    let method = req.method().as_str().to_ascii_uppercase();
    // The routes filing needs are live, not replayed: the archive grows with each good `AddIo`,
    // and any day takes a request.
    let is = |r: &str| route == r.to_ascii_lowercase();
    if method == "GET" && is(wire::IO_ARCHIVE) {
        let rows = st.archive.lock().expect("not poisoned").clone();
        return envelope(StatusCode::OK, "", Value::Array(rows));
    }
    if method == "GET" && is(wire::IO_RULE) {
        return envelope(
            StatusCode::OK,
            "",
            json!({ "IsCoordinateRequiredByMobile": false, "IsRequestable": true, "SendEmail": false }),
        );
    }
    if method == "GET" && is(wire::LEAVE_ARCHIVE) {
        let rows = st.leave_archive.lock().expect("not poisoned").clone();
        return envelope(StatusCode::OK, "", Value::Array(rows));
    }
    if method == "GET" && is(wire::LEAVE_RULE) {
        return envelope(
            StatusCode::OK,
            "",
            json!({ "IsAlternateJobPositionRequired": false, "IsAttachmentable": false,
                    "IsRequestable": true, "VacationActivation": true, "SendEmail": false }),
        );
    }
    if method == "GET" && is(wire::MISSION_ARCHIVE) {
        let rows = st.mission_archive.lock().expect("not poisoned").clone();
        return envelope(StatusCode::OK, "", Value::Array(rows));
    }
    // The overtime archive's captured rows (none: the account has no overtime type) for any range,
    // like the other archives, so a sync's range needn't be the captured year.
    if method == "POST" && is(wire::OVERTIME_ARCHIVE) {
        let rows = captured_data(&st.table, wire::OVERTIME_ARCHIVE);
        return envelope(StatusCode::OK, "", Value::Array(rows));
    }
    if method == "GET" && is(wire::MISSION_TYPES) {
        return envelope(StatusCode::OK, "", Value::Array(st.table_kinds()));
    }
    if method == "GET" && is(wire::MISSION_RULE) {
        return envelope(
            StatusCode::OK,
            "",
            json!({ "IsAttachmentable": false, "IsRequestable": true, "MissionActivation": true }),
        );
    }
    if method == "POST" && is(wire::ADD_MISSION) {
        let Ok(bytes) = axum::body::to_bytes(req.into_body(), 64 * 1024).await else {
            return unhandled();
        };
        return match serde_json::from_slice::<Value>(&bytes) {
            Ok(body) => add_mission(&st, &body),
            Err(_) => unhandled(),
        };
    }
    if method == "POST" && is(wire::ADD_LEAVE) {
        let Ok(bytes) = axum::body::to_bytes(req.into_body(), 64 * 1024).await else {
            return unhandled();
        };
        return match serde_json::from_slice::<Value>(&bytes) {
            Ok(body) => add_vacation(&st, &body),
            Err(_) => unhandled(),
        };
    }
    if method == "POST" && is(wire::ADD_IO) {
        let Ok(bytes) = axum::body::to_bytes(req.into_body(), 64 * 1024).await else {
            return unhandled();
        };
        return match serde_json::from_slice::<Value>(&bytes) {
            Ok(body) => add_io(&st, &body),
            Err(_) => unhandled(),
        };
    }
    if method == "GET" && is(wire::USER_INFO) {
        // «اطلاعات پرسنل», written by hand (never captured): the seven fields the card shows,
        // beside the sensitive ones the adapter must never keep.
        return envelope(
            StatusCode::OK,
            "",
            json!({
                "UserInfo": { "EmployeeInfo": {
                    "FullName": "نام نمونه",
                    "EmployeeCode": 1000,
                    "JobPositionName": "",
                    "OrganizationChartName": "فناوری اطلاعات",
                    "WorkgroupName": "عمومی",
                    "MobileNumber": "09120000000",
                    "Email": "user@example.com",
                    "NationalCode": "0000000000",
                    "Password": "***",
                }}
            }),
        );
    }
    if method == "POST"
        && (is(wire::REMOVE_LEAVE) || is(wire::REMOVE_IO) || is(wire::REMOVE_MISSION))
    {
        let Ok(bytes) = axum::body::to_bytes(req.into_body(), 64 * 1024).await else {
            return unhandled();
        };
        let Ok(body) = serde_json::from_slice::<Value>(&bytes) else {
            return unhandled();
        };
        let Some(id) = body["Id"].as_i64() else {
            return unhandled();
        };
        let archive = if is(wire::REMOVE_LEAVE) {
            &st.leave_archive
        } else if is(wire::REMOVE_IO) {
            &st.archive
        } else {
            &st.mission_archive
        };
        archive
            .lock()
            .expect("not poisoned")
            .retain(|r| r["Id"].as_i64() != Some(id));
        return envelope(
            StatusCode::OK,
            "عملیات مورد نظر با موفقیت انجام شد",
            Value::Null,
        );
    }
    if method == "POST" && (is(wire::MODIFY_LEAVE) || is(wire::MODIFY_MISSION)) {
        let Ok(bytes) = axum::body::to_bytes(req.into_body(), 64 * 1024).await else {
            return unhandled();
        };
        let Ok(body) = serde_json::from_slice::<Value>(&bytes) else {
            return unhandled();
        };
        if is(wire::MODIFY_LEAVE) {
            modify_vacation(&st, &body);
        } else {
            modify_mission(&st, &body);
        }
        return envelope(
            StatusCode::OK,
            "عملیات مورد نظر با موفقیت انجام شد",
            Value::Null,
        );
    }
    let mut asked: Vec<(String, String)> = req
        .uri()
        .query()
        .map(|q| {
            url::form_urlencoded::parse(q.as_bytes())
                .map(|(k, v)| (k.into_owned(), v.into_owned()))
                .collect()
        })
        .unwrap_or_default();
    asked.sort();
    let hit = st.table.captures.iter().find(|c| {
        let mut wanted = c.query.clone();
        wanted.sort();
        c.route == route
            && c.method == method
            && wanted.len() == asked.len()
            && wanted.iter().zip(&asked).all(|((ck, cv), (ak, av))| {
                ck.eq_ignore_ascii_case(ak) && cv.eq_ignore_ascii_case(av)
            })
    });
    match hit {
        Some(c) => (
            StatusCode::from_u16(c.status).unwrap_or(StatusCode::OK),
            [(header::CONTENT_TYPE, "application/json")],
            c.body.clone(),
        )
            .into_response(),
        // A period nobody captured has no days to show.
        None if route == wire::DAILY.to_ascii_lowercase() => envelope(
            StatusCode::OK,
            "",
            json!({ "DailyFunctionalities": [], "SummaryInfo": null, "isReportHasExport": false }),
        ),
        None => {
            tracing::warn!(%route, %method, query = ?asked, "not captured");
            envelope(StatusCode::NOT_FOUND, "این مسیر ضبط نشده است", Value::Null)
        }
    }
}
