//! Replay mode: serves the real pages captured in `fixtures/elmosanat-html/`.
//!
//! `index.json` lists each capture's page, method, `__EVENTTARGET` and inputs. A GET is matched
//! by path; a POST by path + `__EVENTTARGET`, preferring the capture whose inputs all equal the
//! posted ones. Login always succeeds (passwords are never captured), and any app page that was
//! not captured answers with the first captured page, so the client can read the user's name.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use axum::Router;
use axum::extract::State;
use axum::http::{Method, StatusCode, header};
use axum::response::{Html, IntoResponse, Json, Response};
use axum::routing::get;
use provider_elmosanat::render;
use provider_elmosanat::wire::{self, field, security};
use serde::Deserialize;

use crate::report;

#[derive(Deserialize)]
struct Index {
    captures: Vec<Entry>,
}

#[derive(Deserialize)]
struct Entry {
    page: String,
    method: String,
    #[serde(default)]
    event_target: Option<String>,
    #[serde(default)]
    inputs: HashMap<String, String>,
    file: String,
}

/// One captured page.
pub struct Capture {
    method: String,
    event_target: Option<String>,
    /// Field names without the `ctl00$ContentPlaceHolder1$` prefix, as `index.json` writes them.
    inputs: HashMap<String, String>,
    body: String,
}

/// The `clientGuid` replay's report page gives, and its export accepts.
const REPORT_GUID: &str = "0123456789abcdef0123456789abcdef";

/// The one session replay hands out; app pages without it redirect to the login page.
const SESSION: &str = "replay";

/// Captures by request path.
pub type Table = HashMap<String, Vec<Capture>>;

/// `mergeIOInDates.aspx` → `/eosWinkartWeb/mergeIOInDates.aspx`; `../eosLogin.aspx` → `/eosLogin.aspx`.
fn path_of(page: &str) -> String {
    match page.strip_prefix("../") {
        Some(root) => format!("/{root}"),
        None => format!("/eosWinkartWeb/{page}"),
    }
}

/// Loads `index.json` and every page it names from `dir`.
pub fn load(dir: &Path) -> anyhow::Result<Table> {
    let index: Index = serde_json::from_str(&std::fs::read_to_string(dir.join("index.json"))?)?;
    let mut table = Table::new();
    for e in index.captures {
        let body = std::fs::read_to_string(dir.join(&e.file))?;
        table.entry(path_of(&e.page)).or_default().push(Capture {
            method: e.method.to_uppercase(),
            event_target: e.event_target,
            inputs: e.inputs,
            body,
        });
    }
    Ok(table)
}

pub fn replay_router(table: Table) -> Router {
    Router::new()
        .route(wire::SECURITY, get(security_handler))
        .fallback(serve)
        .with_state(Arc::new(table))
}

#[derive(Deserialize)]
struct SecurityQuery {
    #[serde(rename = "methodName")]
    method: String,
}

async fn security_handler(
    axum::extract::Query(q): axum::extract::Query<SecurityQuery>,
) -> Response {
    match q.method.as_str() {
        security::USER_ENCRYPTION => Json(wire::UserEncryption {
            success: true,
            result: security::OLD_ENCODING,
            message: None,
        })
        .into_response(),
        _ => Json(security::OLD_ENCODING).into_response(),
    }
}

fn posted<'a>(form: &'a [(String, String)], name: &str) -> Option<&'a str> {
    form.iter()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.as_str())
}

fn pick<'a>(
    caps: &'a [Capture],
    method: &Method,
    form: &[(String, String)],
) -> Option<&'a Capture> {
    if method == Method::GET {
        return caps.iter().find(|c| c.method == "GET");
    }
    let target = posted(form, field::EVENT_TARGET);
    let same: Vec<&Capture> = caps
        .iter()
        .filter(|c| c.method == "POST" && c.event_target.as_deref() == target)
        .collect();
    let all_inputs_match = |c: &&&Capture| {
        c.inputs.iter().all(|(k, v)| {
            posted(form, &format!("ctl00$ContentPlaceHolder1${k}")) == Some(v.as_str())
        })
    };
    if let Some(exact) = same.iter().find(all_inputs_match) {
        return Some(exact);
    }
    // Only the first page of an archive was captured: the rest read as empty.
    if target.is_some_and(render::is_next_page) {
        return caps.iter().find(|c| c.method == "GET");
    }
    // The archives were captured with the "all" filter, and every row in them is «تائيد نهايي».
    // Serve them for "approved" too, and the empty GET page for every other status.
    if target == Some(wire::button::SEARCH) {
        let kind = posted(form, field::SEARCH_KIND).and_then(wire::SearchKind::from_value);
        if kind != Some(wire::SearchKind::Approved) {
            return caps.iter().find(|c| c.method == "GET");
        }
    }
    same.first().copied()
}

async fn serve(
    State(table): State<Arc<Table>>,
    method: Method,
    uri: axum::http::Uri,
    headers: axum::http::HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    let path = uri.path();
    let form: Vec<(String, String)> = url::form_urlencoded::parse(&body).into_owned().collect();
    let session = format!("{}={SESSION}", wire::SESSION_COOKIE);
    let has_session = headers
        .get(header::COOKIE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|c| c.split(';').any(|kv| kv.trim() == session));
    if path.starts_with("/eosWinkartWeb/") && !has_session {
        let to = format!("{}?ReturnUrl={}", wire::LOGIN, path.replace('/', "%2f"));
        return (StatusCode::FOUND, [(header::LOCATION, to)]).into_response();
    }
    // «مشاهده جزئیات» and the detail page were never captured: replay makes them, so the
    // report's route can be followed.
    if path == wire::PERIOD_WORK
        && method == Method::POST
        && posted(&form, field::EVENT_TARGET) == Some(wire::button::PERIOD_WORK_DETAIL)
    {
        let choice = report::period_work_choice(
            posted(&form, field::YEARS).unwrap_or(""),
            posted(&form, field::PERIOD).unwrap_or(""),
        );
        return match choice {
            Some((y, p)) => (
                StatusCode::FOUND,
                [(header::LOCATION, report::detail_location(y, p, "999"))],
            )
                .into_response(),
            None => (StatusCode::INTERNAL_SERVER_ERROR, "Runtime Error").into_response(),
        };
    }
    if path == wire::PERIOD_WORK_DETAIL {
        return match report::parse_detail_query(uri.query()) {
            Some((y, p)) => {
                Html(render::period_work_detail("کاربر نمونه", "/wEreplay", y, p)).into_response()
            }
            None => (StatusCode::INTERNAL_SERVER_ERROR, "Runtime Error").into_response(),
        };
    }
    // The period report is never captured (a binary with the user's name): replay generates it.
    if path == wire::PERIOD_REPORT {
        return if method == Method::GET {
            report::page(uri.query(), REPORT_GUID)
        } else {
            let fields = form.iter().cloned().collect();
            report::export(uri.query(), &fields, |guid| guid == REPORT_GUID)
        };
    }
    if path == wire::LOGIN && method == Method::POST {
        return (
            StatusCode::FOUND,
            [
                (header::LOCATION, wire::HOME.to_owned()),
                (
                    header::SET_COOKIE,
                    format!("{}={SESSION}; path=/", wire::SESSION_COOKIE),
                ),
            ],
        )
            .into_response();
    }
    if let Some(c) = table.get(path).and_then(|caps| pick(caps, &method, &form)) {
        let mut res = Html(c.body.clone()).into_response();
        if path == wire::LOGIN {
            let set = format!("{}={SESSION}; path=/", wire::SESSION_COOKIE);
            res.headers_mut()
                .insert(header::SET_COOKIE, set.parse().expect("ascii"));
        }
        return res;
    }
    let any_named_page = || {
        table
            .values()
            .flatten()
            .find(|c| c.method == "GET" && c.body.contains(wire::id::FULL_NAME))
    };
    if path == wire::HOME
        && let Some(any) = any_named_page()
    {
        return Html(any.body.clone()).into_response();
    }
    (StatusCode::NOT_FOUND, "no captured page").into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use provider_elmosanat::pages;

    fn fixtures() -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/elmosanat-html")
    }

    #[test]
    fn paths_follow_the_site_layout() {
        assert_eq!(path_of("ioList.aspx"), "/eosWinkartWeb/ioList.aspx");
        assert_eq!(path_of("../eosLogin.aspx"), "/eosLogin.aspx");
    }

    #[test]
    fn post_prefers_the_capture_with_matching_inputs() {
        let table = load(&fixtures()).unwrap();
        let caps = &table["/eosWinkartWeb/mergeIOInDates.aspx"];
        let post = |begin: &str| {
            vec![
                (
                    field::EVENT_TARGET.to_owned(),
                    wire::button::VIEW.to_owned(),
                ),
                (field::BEGIN_DATE.to_owned(), begin.to_owned()),
                (field::END_DATE.to_owned(), "1405/07/25".to_owned()),
            ]
        };
        let long = pick(caps, &Method::POST, &post("1404/01/01")).unwrap();
        assert_eq!(pages::punch_report(&long.body).unwrap().len(), 753);
        let mehr = pick(caps, &Method::POST, &post("1405/07/01")).unwrap();
        assert_eq!(pages::punch_report(&mehr.body).unwrap().len(), 32);
        let get = pick(caps, &Method::GET, &[]).unwrap();
        assert!(pages::punch_report(&get.body).unwrap().is_empty());
    }
}
