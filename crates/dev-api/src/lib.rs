//! HTTP routes over `AppCore`, under `/api`. Every response body is a `dto` type; errors are
//! `ErrorDto`. Request bodies (the login password) are never logged.

use std::path::PathBuf;
use std::sync::Arc;

use app_core::{AppCore, AppError};
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use domain::DateRange;
use dto::ErrorCode;
use serde::Deserialize;

#[derive(Clone)]
pub struct Api {
    pub app: Arc<AppCore>,
    pub log_dir: PathBuf,
}

pub struct ApiError(AppError);

impl From<AppError> for ApiError {
    fn from(e: AppError) -> Self {
        ApiError(e)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let status = match self.0.code() {
            ErrorCode::NotLoggedIn | ErrorCode::BadCredentials => StatusCode::UNAUTHORIZED,
            ErrorCode::BadRequest => StatusCode::BAD_REQUEST,
            ErrorCode::Network | ErrorCode::Server => StatusCode::BAD_GATEWAY,
            _ => StatusCode::INTERNAL_SERVER_ERROR,
        };
        (status, Json(self.0.to_dto())).into_response()
    }
}

type ApiResult<T> = Result<Json<T>, ApiError>;

pub fn router(api: Api) -> Router {
    Router::new()
        .route("/api/status", get(status))
        .route("/api/login", post(login))
        .route("/api/logout", post(logout))
        .route("/api/sync", post(sync))
        .route("/api/base-url", post(base_url))
        .route("/api/today", get(today))
        .route("/api/month/{year}/{month}", get(month))
        .route("/api/day/{*date}", get(day))
        .route("/api/quick-fill/{year}/{month}", get(quick_fill))
        .route("/api/issues", get(issues))
        .route("/api/leaves", get(leaves))
        .route("/api/profile", get(profile))
        .route("/api/requests", post(submit))
        // Beyond the reads: a request as the desktop's confirm dialog sends it, a batch's
        // preview, and noting a day's times, so a client over HTTP can try the write paths.
        .route("/api/request", post(submit_dto))
        .route("/api/preview", post(preview))
        .route("/api/note", post(note))
        .route("/api/diagnostics", post(diagnostics))
        // The desktop's «ورود در گوشی»: a QR code a phone on the LAN can sign in with.
        .route(
            "/api/pair",
            post(pair_start).get(pair_status).delete(pair_stop),
        )
        .route("/api/links", get(links).delete(unlink))
        .with_state(api)
}

async fn status(State(api): State<Api>) -> ApiResult<dto::StatusDto> {
    Ok(Json(api.app.status().await?))
}

#[derive(Deserialize)]
struct Login {
    username: String,
    password: String,
}

async fn login(State(api): State<Api>, Json(b): Json<Login>) -> ApiResult<dto::StatusDto> {
    Ok(Json(api.app.login(&b.username, &b.password).await?))
}

async fn links(State(api): State<Api>) -> Json<dto::LinksDto> {
    Json(api.app.links())
}

#[derive(Deserialize)]
struct Unlink {
    id: String,
}

async fn unlink(State(api): State<Api>, Json(b): Json<Unlink>) -> ApiResult<dto::LinksDto> {
    Ok(Json(api.app.unlink(&b.id).await?))
}

async fn pair_start(State(api): State<Api>) -> ApiResult<dto::PairOfferDto> {
    Ok(Json(api.app.pair_start().await?))
}

async fn pair_status(State(api): State<Api>) -> Json<dto::PairStatusDto> {
    Json(api.app.pair_status())
}

async fn pair_stop(State(api): State<Api>) -> Json<dto::PairStatusDto> {
    api.app.pair_stop();
    Json(api.app.pair_status())
}

async fn logout(State(api): State<Api>) -> ApiResult<dto::StatusDto> {
    api.app.logout().await?;
    Ok(Json(api.app.status().await?))
}

async fn sync(State(api): State<Api>) -> ApiResult<dto::StatusDto> {
    // A failed sync is reported in `last_error`; the cache is unchanged.
    let _ = api.app.sync().await;
    Ok(Json(api.app.status().await?))
}

#[derive(Deserialize)]
struct BaseUrl {
    base_url: String,
}

async fn base_url(State(api): State<Api>, Json(b): Json<BaseUrl>) -> ApiResult<dto::StatusDto> {
    api.app.set_base_url(&b.base_url).await?;
    Ok(Json(api.app.status().await?))
}

async fn today(State(api): State<Api>) -> ApiResult<dto::TodayDto> {
    Ok(Json(api.app.today().await?))
}

async fn month(
    State(api): State<Api>,
    Path((year, month)): Path<(i32, u8)>,
) -> ApiResult<dto::MonthDto> {
    Ok(Json(api.app.month(year, month).await?))
}

/// «ثبت سریع» for a period: proposals only, nothing sent.
async fn quick_fill(
    State(api): State<Api>,
    Path((year, month)): Path<(i32, u8)>,
) -> ApiResult<dto::QuickFillDto> {
    Ok(Json(api.app.quick_fill(year, month).await?))
}

async fn day(State(api): State<Api>, Path(date): Path<String>) -> ApiResult<dto::DayDetailDto> {
    let date = app_core::service::parse_date(&date)?;
    Ok(Json(api.app.day(date).await?))
}

/// `?from=…&to=…` (ISO or Jalali dates); default: the current period.
#[derive(Deserialize)]
struct RangeQuery {
    from: Option<String>,
    to: Option<String>,
}

impl RangeQuery {
    async fn range(&self, app: &AppCore) -> Result<DateRange, ApiError> {
        Ok(app.range(self.from.as_deref(), self.to.as_deref()).await?)
    }
}

async fn issues(State(api): State<Api>, Query(q): Query<RangeQuery>) -> ApiResult<dto::IssuesDto> {
    let range = q.range(&api.app).await?;
    Ok(Json(api.app.issues(range).await?))
}

async fn leaves(State(api): State<Api>, Query(q): Query<RangeQuery>) -> ApiResult<dto::LeavesDto> {
    let range = q.range(&api.app).await?;
    Ok(Json(api.app.leaves(range).await?))
}

async fn profile(State(api): State<Api>) -> ApiResult<dto::ProfileDto> {
    Ok(Json(api.app.profile().await?))
}

async fn submit(
    State(api): State<Api>,
    Json(req): Json<provider::Request>,
) -> ApiResult<serde_json::Value> {
    let id = api.app.submit(req).await?;
    Ok(Json(
        serde_json::json!({ "version": dto::DTO_VERSION, "id": id.0 }),
    ))
}

/// One request from a confirm dialog (`dto::RequestDto`, a withdrawal too), as the Tauri app's
/// `submit` command takes it.
async fn submit_dto(
    State(api): State<Api>,
    Json(req): Json<dto::RequestDto>,
) -> ApiResult<dto::SubmitDto> {
    Ok(Json(api.app.submit_dto(&req).await?))
}

#[derive(Deserialize)]
struct Preview {
    requests: Vec<dto::RequestDto>,
    #[serde(default)]
    strict: bool,
}

/// What a batch would do once in the system: each request's check, each day and period after.
async fn preview(
    State(api): State<Api>,
    Json(b): Json<Preview>,
) -> ApiResult<dto::RequestPreviewDto> {
    Ok(Json(api.app.preview_requests(&b.requests, b.strict).await?))
}

#[derive(Deserialize)]
struct Note {
    date: String,
    arrival: Option<domain::Minutes>,
    departure: Option<domain::Minutes>,
}

/// A day's noted arrival and departure (both absent forgets them): kept by the core, never sent.
async fn note(State(api): State<Api>, Json(b): Json<Note>) -> ApiResult<dto::DayDetailDto> {
    let date = app_core::service::parse_date(&b.date)?;
    Ok(Json(api.app.note(date, b.arrival, b.departure).await?))
}

async fn diagnostics(State(api): State<Api>) -> ApiResult<dto::DiagnosticsDto> {
    Ok(Json(
        app_core::diagnostics::send(
            &api.app,
            &api.log_dir,
            Default::default(),
            dto::ReportVia::Email,
        )
        .await?,
    ))
}
