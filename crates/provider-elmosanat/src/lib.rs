//! HTTP adapter for the Elm-o-Sanat attendance system. Talks only to `base_url`, so it works
//! unchanged against `mock-elmosanat` or the real server.
//!
//! The server is ASP.NET WebForms: every read is "load the page, post its form back with the
//! View/Search button as `__EVENTTARGET`", and the answer is HTML. See `wire` for the names and
//! `docs/elmosanat-real-api.md` for how they were found.

pub mod html;
pub mod login;
pub mod pages;
pub mod render;
pub mod wire;

use std::collections::HashSet;
use std::path::PathBuf;
use std::time::Duration;

use async_trait::async_trait;
use domain::{ApprovalStatus, Date, DateRange, Leave, LeaveKind, Punch, PunchKind, PunchSource};
use provider::{
    AttendanceProvider, AttendanceSystem, Capabilities, Credentials, ProviderError, Request,
    RequestId, Result, Session,
};
pub use provider::{Probe, Withdrawal};
use reqwest::{Method, StatusCode, header, redirect};
use url::Url;

use crate::html::Form;
use crate::pages::{LeaveType, ProcessState};
use crate::wire::{SearchKind, button, field};

/// The intermediate certificate the real server leaves out of its TLS chain.
const CERTUM_INTERMEDIATE: &[u8] = include_bytes!("../certs/certum-dv-tls-g2-r39-ca.pem");

/// Archive pages filter on a date we can't see (request or leave date), so they are searched
/// over a wider window than asked for and filtered afterwards.
const ARCHIVE_BEFORE: i32 = 31;
const ARCHIVE_AFTER: i32 = 62;

pub struct ElmoProvider {
    base: Url,
    http: reqwest::Client,
    timeout: Duration,
    /// How many times a request that got no answer is sent again (`Resend`), and the wait
    /// before the first of them, doubling after each.
    retries: u32,
    retry_delay: Duration,
    /// Where the server's answers to submitted requests are kept, sanitized (`html::sanitize`).
    answers: Option<PathBuf>,
}

impl ElmoProvider {
    pub fn new(base: Url) -> Self {
        ElmoProvider {
            base,
            http: client(false),
            timeout: Duration::from_secs(30),
            retries: 2,
            retry_delay: Duration::from_secs(1),
            answers: None,
        }
    }

    /// Accepts any TLS certificate, unchecked (the user's Settings switch, off by default).
    pub fn accepting_any_certificate(mut self, on: bool) -> Self {
        if on {
            self.http = client(true);
        }
        self
    }

    /// Keeps the server's answer to each submitted request in `dir`, sanitized: what a real
    /// submit returns was never captured, and this is how it gets captured.
    pub fn with_answers_in(mut self, dir: PathBuf) -> Self {
        self.answers = Some(dir);
        self
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Sends a request that got no answer up to `retries` more times, waiting `delay` before
    /// the first retry and twice as long before each next one. `0` sends each request once.
    pub fn with_retries(mut self, retries: u32, delay: Duration) -> Self {
        self.retries = retries;
        self.retry_delay = delay;
        self
    }

    pub fn base_url(&self) -> &Url {
        &self.base
    }

    fn url(&self, path: &str) -> Url {
        self.base.join(path).expect("wire paths are valid")
    }

    /// One request, sent again while it gets no answer and `resend` allows it (`Resend`).
    async fn raw(
        &self,
        method: Method,
        path: &str,
        query: &[(&str, &str)],
        cookies: &str,
        form: Option<&[(String, String)]>,
        resend: Resend,
    ) -> Result<Reply> {
        self.retrying(path, resend, || {
            self.send(method.clone(), path, query, cookies, form)
        })
        .await
    }

    /// `once`, run again while it gets no answer and `resend` allows it, waiting `retry_delay`
    /// (doubling) between the tries.
    async fn retrying<T, F, Fut>(&self, path: &str, resend: Resend, mut once: F) -> Result<T>
    where
        T: Answered,
        F: FnMut() -> Fut,
        Fut: std::future::Future<Output = std::result::Result<T, Failure>>,
    {
        let mut delay = self.retry_delay;
        let mut attempt = 0;
        loop {
            let result = once().await;
            let again = match &result {
                Ok(r) => resend == Resend::Yes && is_unavailable(r.status()),
                Err(Failure {
                    error,
                    before_sending,
                }) => resend == Resend::Yes || (*before_sending && error.is_connect()),
            };
            if !again || attempt >= self.retries {
                return result.map_err(|f| network(f.error));
            }
            attempt += 1;
            // The path only: the login form carries the encoded password.
            match &result {
                Ok(r) => tracing::warn!(
                    path,
                    status = r.status().as_u16(),
                    attempt,
                    "no answer; trying again"
                ),
                Err(f) => {
                    tracing::warn!(path, error = %f.error, attempt, "no answer; trying again")
                }
            }
            tokio::time::sleep(delay).await;
            delay *= 2;
        }
    }

    async fn send(
        &self,
        method: Method,
        path: &str,
        query: &[(&str, &str)],
        cookies: &str,
        form: Option<&[(String, String)]>,
    ) -> std::result::Result<Reply, Failure> {
        let res = self
            .request(method, path, query, cookies, form)
            .send()
            .await
            .map_err(|error| Failure {
                error,
                before_sending: true,
            })?;
        let status = res.status();
        let location = res
            .headers()
            .get(header::LOCATION)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        let set_cookies = res
            .headers()
            .get_all(header::SET_COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .filter_map(|v| {
                let (k, val) = v.split(';').next()?.trim().split_once('=')?;
                Some((k.to_owned(), val.to_owned()))
            })
            .collect();
        let body = res.text().await.map_err(|error| Failure {
            error,
            before_sending: false,
        })?;
        Ok(Reply {
            status,
            location,
            set_cookies,
            body,
        })
    }

    fn request(
        &self,
        method: Method,
        path: &str,
        query: &[(&str, &str)],
        cookies: &str,
        form: Option<&[(String, String)]>,
    ) -> reqwest::RequestBuilder {
        let mut req = self
            .http
            .request(method, self.url(path))
            .timeout(self.timeout);
        if !query.is_empty() {
            req = req.query(query);
        }
        if !cookies.is_empty() {
            req = req.header(header::COOKIE, cookies);
        }
        if let Some(form) = form {
            req = req.form(form);
        }
        req
    }

    /// A request whose answer is kept as bytes, not text (a file, or the page that names it).
    async fn send_file(
        &self,
        method: Method,
        path: &str,
        cookies: &str,
        form: Option<&[(String, String)]>,
    ) -> std::result::Result<FileReply, Failure> {
        // What a browser sends. Not what the report page needed (that was the detail page first:
        // `open_period_detail`), but these requests are replayed from a browser, so they look like
        // one. The export is a form post, so it names the page as its referrer.
        let mut req = self
            .request(method.clone(), path, &[], cookies, form)
            .header(header::USER_AGENT, BROWSER_USER_AGENT)
            .header(
                header::ACCEPT,
                "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
            )
            .header(header::ACCEPT_LANGUAGE, "en-US,en;q=0.9");
        if method == Method::POST {
            let page = self.url(path);
            req = req
                .header(header::REFERER, page.as_str())
                .header(header::ORIGIN, page.origin().ascii_serialization());
        }
        let res = req.send().await.map_err(|error| Failure {
            error,
            before_sending: true,
        })?;
        let status = res.status();
        let location = res
            .headers()
            .get(header::LOCATION)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        let content_type = res
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        let bytes = res.bytes().await.map_err(|error| Failure {
            error,
            before_sending: false,
        })?;
        Ok(FileReply {
            status,
            location,
            content_type,
            bytes: bytes.to_vec(),
        })
    }

    /// An app page. A redirect to the login page (or the login page itself) means the session is gone.
    async fn page(
        &self,
        s: &Session,
        method: Method,
        path: &str,
        form: Option<&[(String, String)]>,
    ) -> Result<String> {
        self.page_sent(s, method, path, form, Resend::Yes).await
    }

    async fn page_sent(
        &self,
        s: &Session,
        method: Method,
        path: &str,
        form: Option<&[(String, String)]>,
        resend: Resend,
    ) -> Result<String> {
        let r = self.raw(method, path, &[], &s.token, form, resend).await?;
        if r.status.is_redirection() {
            return match &r.location {
                Some(l) if l.contains(wire::LOGIN.trim_start_matches('/')) => {
                    Err(ProviderError::SessionExpired)
                }
                other => Err(ProviderError::Malformed(format!(
                    "unexpected redirect to {other:?}"
                ))),
            };
        }
        if r.status == StatusCode::UNAUTHORIZED {
            return Err(ProviderError::SessionExpired);
        }
        if !r.status.is_success() {
            return Err(ProviderError::Server(r.status.as_u16()));
        }
        if html::is_login_page(&r.body) {
            return Err(ProviderError::SessionExpired);
        }
        Ok(r.body)
    }

    async fn form(&self, s: &Session, path: &str) -> Result<Form> {
        let page = self.page(s, Method::GET, path, None).await?;
        Form::parse(&page).map_err(ProviderError::Malformed)
    }

    /// Presses `target`. Submit files a request and Delete withdraws one, so they are sent
    /// again only if they never left.
    async fn postback(&self, s: &Session, path: &str, form: &Form, target: &str) -> Result<String> {
        let resend = if target == button::SUBMIT || target == button::DELETE {
            Resend::IfNotSent
        } else {
            Resend::Yes
        };
        self.page_sent(s, Method::POST, path, Some(&form.postback(target)), resend)
            .await
    }

    /// Loads `path`, fills the date range and presses View.
    async fn view(&self, s: &Session, path: &str, range: DateRange) -> Result<String> {
        let mut form = self.form(s, path).await?;
        form.set(field::BEGIN_DATE, &wire::jalali(range.start))
            .set(field::END_DATE, &wire::jalali(range.end));
        self.postback(s, path, &form, button::VIEW).await
    }

    /// Searches an archive page once per status filter, chaining each postback from the
    /// previous answer, and reads every page of the grid. Returns every row with the status its
    /// filter stands for. A pager that misbehaves is an error: a partial list would replace what
    /// is cached.
    async fn archive<T>(
        &self,
        s: &Session,
        path: &str,
        grid: &str,
        range: DateRange,
        parse: impl Fn(&str) -> std::result::Result<Vec<T>, String>,
    ) -> Result<Vec<(ApprovalStatus, T)>> {
        let mut form = self.form(s, path).await?;
        let mut out = Vec::new();
        for kind in SearchKind::EACH {
            form.set(
                field::BEGIN_DATE,
                &wire::jalali(range.start.add_days(-ARCHIVE_BEFORE)),
            )
            .set(
                field::END_DATE,
                &wire::jalali(range.end.add_days(ARCHIVE_AFTER)),
            )
            .set(field::SEARCH_KIND, kind.value());
            let mut page = self.postback(s, path, &form, button::SEARCH).await?;
            if html::pager(&page, grid).is_some_and(|p| p.page != 1) {
                return Err(ProviderError::Malformed(format!(
                    "{path}: search did not start on the first page"
                )));
            }
            let status = kind.status().expect("EACH has no All");
            let mut paged = false;
            loop {
                out.extend(
                    parse(&page)
                        .map_err(ProviderError::Malformed)?
                        .into_iter()
                        .map(|row| (status, row)),
                );
                form = Form::parse(&page).map_err(ProviderError::Malformed)?;
                let Some(at) = html::pager(&page, grid).filter(|p| p.page < p.pages) else {
                    break;
                };
                page = self.postback(s, path, &form, &at.next).await?;
                paged = true;
                // Next was pressed once, but may have been sent twice (a lost answer is resent),
                // and the server keeps the grid's page per session: only the next page will do.
                if let Some(p) = html::pager(&page, grid).filter(|p| p.page != at.page + 1) {
                    return Err(ProviderError::Malformed(format!(
                        "{path}: Next went from page {} to {}",
                        at.page, p.page
                    )));
                }
            }
            // The next Search could stay on this page of the grid: start from a fresh one.
            if paged {
                form = self.form(s, path).await?;
            }
        }
        Ok(out)
    }

    /// The system's own daily results (gross deficit and overtime), for cross-checking `rules`.
    pub async fn day_work(&self, s: &Session, range: DateRange) -> Result<Vec<pages::DayWork>> {
        let page = self.view(s, wire::DAY_WORK, range).await?;
        pages::day_work(&page).map_err(ProviderError::Malformed)
    }

    /// The current year's work calendar: which days are workdays and which are holidays.
    pub async fn work_calendar(&self, s: &Session) -> Result<Vec<pages::CalendarDay>> {
        let form = self.form(s, wire::ADD_LEAVE).await?;
        let page = self
            .postback(s, wire::ADD_LEAVE, &form, button::WORK_CALENDAR)
            .await?;
        pages::work_calendar(&page).map_err(ProviderError::Malformed)
    }

    /// Remaining leave quota, as the leave form shows it.
    pub async fn leave_balance(&self, s: &Session) -> Result<pages::LeaveBalance> {
        let page = self.page(s, Method::GET, wire::ADD_LEAVE, None).await?;
        pages::leave_balance(&page).map_err(ProviderError::Malformed)
    }

    /// The system's own report of pay period `period` (1–12, named by the month it ends in) of
    /// `year`, as a file: what «چاپ» on the period detail page opens (`wire::PERIOD_REPORT`). The
    /// detail page is opened first, the way the system's pages lead there (`open_period_detail`);
    /// the report's page then names the report, and its export is posted back to the same URL.
    /// Read-only: only View buttons are pressed, so it is sent again like any read. When the
    /// system refuses, what it said is in the log and, sanitized, in `answers/`.
    pub async fn period_report(
        &self,
        s: &Session,
        year: i32,
        period: u8,
        format: wire::ReportFormat,
    ) -> Result<ReportFile> {
        let path = self.open_period_detail(s, year, period).await?;
        let page = self
            .report_answer(s, Method::GET, &path, None, "page")
            .await?;
        let text = String::from_utf8_lossy(&page.bytes);
        if html::is_login_page(&text) {
            return Err(ProviderError::SessionExpired);
        }
        let guid = pages::report_guid(&text).map_err(|e| {
            self.report_refused("page", &page, &text);
            ProviderError::Malformed(e)
        })?;
        let form = vec![
            (
                wire::report::COMPONENT.to_owned(),
                wire::report::VIEWER.to_owned(),
            ),
            (
                wire::report::ACTION.to_owned(),
                wire::report::EXPORT.to_owned(),
            ),
            (
                wire::report::PARAMETERS.to_owned(),
                wire::report::parameters(&guid, format),
            ),
        ];
        let r = self
            .report_answer(s, Method::POST, &path, Some(&form), "export")
            .await?;
        if !r.bytes.starts_with(format.magic()) {
            // The login page, or an error page, instead of the file.
            let text = String::from_utf8_lossy(&r.bytes);
            if html::is_login_page(&text) {
                return Err(ProviderError::SessionExpired);
            }
            let said = self.report_refused("export", &r, &text);
            return Err(ProviderError::Malformed(format!(
                "the report did not come back as a {} file ({}, {} bytes): {said}",
                format.extension(),
                r.content_type.as_deref().unwrap_or("no content type"),
                r.bytes.len()
            )));
        }
        Ok(ReportFile {
            format,
            bytes: r.bytes,
        })
    }

    /// Opens the detail page of pay period `period` of `year` as a browser gets there: the summary
    /// page, the year and period chosen, «نمایش کارکرد», then «مشاهده جزئیات», which redirects to
    /// it. The server builds that link (base64 of the period, the personnel number, the year) and,
    /// it seems, readies the report in the session: without this page the report answers 500.
    /// Returns where the page's «چاپ» leads (path and query), or the report's usual address if the
    /// page has no such link.
    async fn open_period_detail(&self, s: &Session, year: i32, period: u8) -> Result<String> {
        let mut form = self.form(s, wire::PERIOD_WORK).await?;
        check_fields(&form, wire::PERIOD_WORK, &[field::PERIOD, field::YEARS])?;
        let year_text = year.to_string();
        if form.get(field::YEARS) != Some(year_text.as_str()) {
            form.set(field::YEARS, &year_text);
            let page = self
                .postback(s, wire::PERIOD_WORK, &form, button::YEARS)
                .await?;
            form = Form::parse(&page).map_err(ProviderError::Malformed)?;
        }
        form.set(field::PERIOD, &period.to_string());
        let shown = self
            .postback(s, wire::PERIOD_WORK, &form, button::SHOW_PERIOD_WORK)
            .await?;
        if !html::has_control(&shown, button::PERIOD_WORK_DETAIL) {
            return Err(ProviderError::Refused(format!(
                "سامانه برای دوره {period} سال {year} کارکردی نشان نداد"
            )));
        }
        let fields = Form::parse(&shown)
            .map_err(ProviderError::Malformed)?
            .postback(button::PERIOD_WORK_DETAIL);
        let r = self
            .raw(
                Method::POST,
                wire::PERIOD_WORK,
                &[],
                &s.token,
                Some(&fields),
                Resend::Yes,
            )
            .await?;
        let (detail_path, detail) = match (&r.location, r.status) {
            (Some(to), status) if status.is_redirection() => {
                if to.contains(wire::LOGIN.trim_start_matches('/')) {
                    return Err(ProviderError::SessionExpired);
                }
                let to = self.same_site(wire::PERIOD_WORK, to)?;
                let page = self.page(s, Method::GET, &to, None).await?;
                (to, page)
            }
            (_, status) if status.is_success() => {
                if html::is_login_page(&r.body) {
                    return Err(ProviderError::SessionExpired);
                }
                (wire::PERIOD_WORK.to_owned(), r.body)
            }
            (_, status) => return Err(ProviderError::Server(status.as_u16())),
        };
        tracing::info!(
            page = detail_path.split('?').next().unwrap_or(""),
            "opened the period detail page"
        );
        match pages::print_link(&detail) {
            Some(href) => self.same_site(&detail_path, &href),
            None => {
                tracing::warn!("the period detail page has no print link; using the usual address");
                Ok(wire::report::path(year, period))
            }
        }
    }

    /// `href`, written on the page at `from` (a path on this server), as a path and query on this
    /// server; a link to anywhere else is refused.
    fn same_site(&self, from: &str, href: &str) -> Result<String> {
        let url = self
            .url(from)
            .join(href)
            .map_err(|e| ProviderError::Malformed(format!("a bad link {href:?}: {e}")))?;
        if url.origin() != self.base.origin() {
            return Err(ProviderError::Malformed(format!(
                "a link off the server: {:?}",
                url.host_str()
            )));
        }
        Ok(url[url::Position::BeforePath..].to_owned())
    }

    /// One request of the period report, with the usual meaning of a redirect to the login page
    /// (the session is gone) and of a status that isn't a success (logged with what it said).
    async fn report_answer(
        &self,
        s: &Session,
        method: Method,
        path: &str,
        form: Option<&[(String, String)]>,
        what: &str,
    ) -> Result<FileReply> {
        tracing::debug!(%method, path, what, "asking the system's report");
        let r = self
            .retrying(path, Resend::Yes, || {
                self.send_file(method.clone(), path, &s.token, form)
            })
            .await?;
        if r.status.is_redirection() {
            return match &r.location {
                Some(l) if l.contains(wire::LOGIN.trim_start_matches('/')) => {
                    Err(ProviderError::SessionExpired)
                }
                other => {
                    let to = other.as_deref().map(|l| l.split('?').next().unwrap_or(l));
                    tracing::warn!(
                        what,
                        status = r.status.as_u16(),
                        ?to,
                        "the system's report redirected"
                    );
                    Err(ProviderError::Malformed(format!(
                        "unexpected redirect to {to:?}"
                    )))
                }
            };
        }
        if r.status == StatusCode::UNAUTHORIZED {
            return Err(ProviderError::SessionExpired);
        }
        if !r.status.is_success() {
            self.report_refused(what, &r, &String::from_utf8_lossy(&r.bytes));
            return Err(ProviderError::Server(r.status.as_u16()));
        }
        tracing::info!(
            what,
            status = r.status.as_u16(),
            content_type = r.content_type.as_deref().unwrap_or(""),
            bytes = r.bytes.len(),
            "the system's report answered"
        );
        Ok(r)
    }

    /// Logs what the system answered when its report was not what was asked for, keeps the answer
    /// (sanitized) in `answers/`, and returns the short text of it.
    fn report_refused(&self, what: &str, r: &FileReply, text: &str) -> String {
        let said = html::text_snippet(text, 300);
        tracing::warn!(
            what,
            status = r.status.as_u16(),
            content_type = r.content_type.as_deref().unwrap_or(""),
            bytes = r.bytes.len(),
            answer = %said,
            "the system's report was refused"
        );
        if !r.bytes.is_empty() && r.bytes.len() < 512 * 1024 {
            self.keep_answer(wire::PERIOD_REPORT, text);
        }
        said
    }

    /// The profile page (`HOME`, where login lands): the user's details and today's birthdays.
    pub async fn home(&self, s: &Session) -> Result<pages::Home> {
        let page = self.page(s, Method::GET, wire::HOME, None).await?;
        pages::home(&page).map_err(ProviderError::Malformed)
    }

    /// The connection test: the login page from a fresh jar (no session is touched), then the
    /// password-encoding lookups the login page itself makes, for `username` if given. Never
    /// posts a password, so it never counts as a failed login.
    pub async fn probe(&self, username: Option<&str>) -> Result<Probe> {
        let mut jar = Jar::default();
        let r = self
            .raw(Method::GET, wire::LOGIN, &[], "", None, Resend::Yes)
            .await?;
        if !r.status.is_success() {
            return Err(ProviderError::Server(r.status.as_u16()));
        }
        if !html::is_login_page(&r.body) {
            return Err(ProviderError::Malformed(
                "no login form at this address".into(),
            ));
        }
        jar.take(&r);
        let user_known = match username.map(str::trim).filter(|u| !u.is_empty()) {
            Some(u) => Some(self.encryption(&jar.header(), u).await?.0.success),
            None => None,
        };
        Ok(Probe { user_known })
    }

    async fn security(&self, cookies: &str, query: &[(&str, &str)]) -> Result<String> {
        let r = self
            .raw(
                Method::GET,
                wire::SECURITY,
                query,
                cookies,
                None,
                Resend::Yes,
            )
            .await?;
        if !r.status.is_success() {
            return Err(ProviderError::Server(r.status.as_u16()));
        }
        Ok(r.body)
    }

    async fn encryption(
        &self,
        cookies: &str,
        username: &str,
    ) -> Result<(wire::UserEncryption, u8)> {
        let user = self
            .security(
                cookies,
                &[
                    ("methodName", wire::security::USER_ENCRYPTION),
                    ("userName", username),
                    ("isChangingDb", "false"),
                ],
            )
            .await?;
        let user: wire::UserEncryption = serde_json::from_str(&user)
            .map_err(|e| ProviderError::Malformed(format!("encryption type: {e}")))?;
        let system = self
            .security(
                cookies,
                &[("methodName", wire::security::SYSTEM_ENCRYPTION)],
            )
            .await?;
        let system = system
            .trim()
            .parse()
            .map_err(|_| ProviderError::Malformed(format!("system encryption {system:?}")))?;
        Ok((user, system))
    }

    /// Manual punch requests, with the status each archive filter stands for.
    pub async fn punch_requests(
        &self,
        s: &Session,
        range: DateRange,
    ) -> Result<Vec<(ApprovalStatus, pages::PunchRequest)>> {
        let rows = self
            .archive(
                s,
                wire::PUNCH_REQUESTS,
                wire::grid::PUNCH_REQUESTS,
                range,
                pages::punch_requests,
            )
            .await?;
        Ok(rows
            .into_iter()
            .filter(|(_, r)| range.contains(r.date))
            .collect())
    }

    /// Overtime permit requests, with the status each archive filter stands for.
    pub async fn overtime_requests(
        &self,
        s: &Session,
        range: DateRange,
    ) -> Result<Vec<(ApprovalStatus, pages::OvertimeRequest)>> {
        let rows = self
            .archive(
                s,
                wire::OVERTIME_REQUESTS,
                wire::grid::OVERTIME,
                range,
                pages::overtime_requests,
            )
            .await?;
        Ok(rows
            .into_iter()
            .filter(|(_, r)| range.contains(r.date))
            .collect())
    }

    /// Presses Submit on `form`, at most once per request: if `find` already sees it (an
    /// identical one pending), that one is returned and nothing is sent. After sending, `find`
    /// must see it; if it doesn't, or the archive can't be read, or the post itself failed in a
    /// way that may have reached the server, the result is `Unconfirmed` (with the server's
    /// message, if it gave one), never a refusal: retrying could file a duplicate.
    async fn submit_once(
        &self,
        s: &Session,
        path: &str,
        form: &Form,
        find: Lookup,
    ) -> Result<RequestId> {
        if let Some(id) = self.find_pending(s, find).await? {
            tracing::info!(
                id,
                path,
                "an identical request is pending; not sending it again"
            );
            return Ok(RequestId(id));
        }
        let answer = match self.postback(s, path, form, button::SUBMIT).await {
            Ok(page) => page,
            // The login redirect means the form wasn't processed.
            Err(e @ ProviderError::SessionExpired) => return Err(e),
            Err(e) => return Err(ProviderError::Unconfirmed(e.to_string())),
        };
        self.keep_answer(path, &answer);
        match self.find_pending(s, find).await {
            Ok(Some(id)) => Ok(RequestId(id)),
            Ok(None) => Err(ProviderError::Unconfirmed(
                server_message(&answer).unwrap_or_default(),
            )),
            Err(e) => Err(ProviderError::Unconfirmed(format!(
                "could not read the archive: {e}"
            ))),
        }
    }

    /// Withdraws a pending request («حذف برگه»): finds it among the archive's open requests,
    /// clicks its row, and presses delete only if the selected row is that request (its id, and
    /// for a punch the date, time and direction the panel shows). Then reads the archive again:
    /// gone is done; still there is `Refused` (with the server's message, if any); the delete or
    /// the re-read failing is `Unconfirmed` (look in the system before trying again). A leave
    /// goes whole, every day of it.
    pub async fn withdraw(&self, s: &Session, w: &Withdrawal) -> Result<()> {
        let (path, grid, target, id, date) = match w {
            Withdrawal::Punch { date, at, kind } => {
                let find = Lookup::Punch {
                    date: *date,
                    at: *at,
                    kind: *kind,
                };
                let Some(id) = self.find_pending(s, find).await? else {
                    return Err(ProviderError::Refused(
                        "no such request is waiting in the system".into(),
                    ));
                };
                (
                    wire::PUNCH_REQUESTS,
                    wire::grid::PUNCH_REQUESTS,
                    wire::grid_target::PUNCH_REQUESTS,
                    id,
                    *date,
                )
            }
            Withdrawal::Leave { id, date } => (
                wire::LEAVE_LIST,
                wire::grid::LEAVES,
                wire::grid_target::LEAVES,
                leave_id(id).to_owned(),
                *date,
            ),
            // The old system has no mission form at all.
            Withdrawal::Mission { .. } => {
                return Err(ProviderError::Unsupported(
                    "the old system has no mission".into(),
                ));
            }
        };
        let ids = |page: &str| -> Result<Vec<String>> {
            let ids = if path == wire::LEAVE_LIST {
                pages::leave_requests(page).map(|r| r.into_iter().map(|l| l.id).collect())
            } else {
                pages::punch_requests(page).map(|r| r.into_iter().map(|p| p.id).collect())
            };
            ids.map_err(ProviderError::Malformed)
        };
        let Some((page, index)) = self.locate(s, path, grid, date, &id, ids).await? else {
            return Err(ProviderError::Refused(format!(
                "request {id} is not among the open requests"
            )));
        };
        let form = Form::parse(&page).map_err(ProviderError::Malformed)?;
        let selected = self
            .page(
                s,
                Method::POST,
                path,
                Some(&form.postback_with(target, &wire::row_click(index))),
            )
            .await?;
        let shown = if path == wire::LEAVE_LIST {
            pages::selected_leave(&selected)
        } else {
            pages::selected_punch_request(&selected)
        };
        let is_it = shown.can_delete
            && shown.id.as_deref() == Some(id.as_str())
            && match w {
                Withdrawal::Punch { date, at, kind } => {
                    shown.date == Some(*date) && shown.at == Some(*at) && shown.kind == Some(*kind)
                }
                Withdrawal::Leave { .. } => shown.page_no.as_deref() == Some(id.as_str()),
                Withdrawal::Mission { .. } => false,
            };
        if !is_it {
            tracing::warn!(
                id,
                ?shown,
                "the selected row is not the request; not deleting"
            );
            return Err(ProviderError::Refused(format!(
                "the system didn't select request {id}; nothing was deleted"
            )));
        }
        let form = Form::parse(&selected).map_err(ProviderError::Malformed)?;
        let answer = match self.postback(s, path, &form, button::DELETE).await {
            Ok(page) => page,
            Err(e @ ProviderError::SessionExpired) => return Err(e),
            Err(e) => return Err(ProviderError::Unconfirmed(e.to_string())),
        };
        self.keep_answer(path, &answer);
        match self.locate(s, path, grid, date, &id, ids).await {
            Ok(None) => {
                tracing::info!(id, path, "request withdrawn");
                Ok(())
            }
            Ok(Some(_)) => Err(ProviderError::Refused(
                server_message(&answer)
                    .unwrap_or_else(|| "the request is still waiting in the system".into()),
            )),
            Err(e) => Err(ProviderError::Unconfirmed(format!(
                "could not read the archive: {e}"
            ))),
        }
    }

    /// Searches `path`'s open requests around `date` and pages through `grid` until a row whose
    /// id (`ids`) is `id`: that page, and the row's index on it.
    async fn locate(
        &self,
        s: &Session,
        path: &str,
        grid: &str,
        date: Date,
        id: &str,
        ids: impl Fn(&str) -> Result<Vec<String>>,
    ) -> Result<Option<(String, usize)>> {
        let mut form = self.form(s, path).await?;
        form.set(
            field::BEGIN_DATE,
            &wire::jalali(date.add_days(-ARCHIVE_BEFORE)),
        )
        .set(field::END_DATE, &wire::jalali(date.add_days(ARCHIVE_AFTER)))
        .set(field::SEARCH_KIND, SearchKind::InProgress.value());
        let mut page = self.postback(s, path, &form, button::SEARCH).await?;
        loop {
            if let Some(i) = ids(&page)?.iter().position(|x| x == id) {
                return Ok(Some((page, i)));
            }
            let Some(at) = html::pager(&page, grid).filter(|p| p.page < p.pages) else {
                return Ok(None);
            };
            form = Form::parse(&page).map_err(ProviderError::Malformed)?;
            page = self.postback(s, path, &form, &at.next).await?;
            if let Some(p) = html::pager(&page, grid).filter(|p| p.page != at.page + 1) {
                return Err(ProviderError::Malformed(format!(
                    "{path}: Next went from page {} to {}",
                    at.page, p.page
                )));
            }
        }
    }

    /// The pending request `find` describes, by its id.
    async fn find_pending(&self, s: &Session, find: Lookup) -> Result<Option<String>> {
        let pending = ApprovalStatus::Pending;
        Ok(match find {
            Lookup::Leave { days, kind } => self
                .leaves(s, days)
                .await?
                .into_iter()
                .find(|l| l.status == pending && l.date == days.start && l.kind == kind)
                .map(|l| l.id),
            Lookup::Punch { date, at, kind } => {
                let day = DateRange {
                    start: date,
                    end: date,
                };
                self.punch_requests(s, day)
                    .await?
                    .into_iter()
                    .find(|(st, r)| *st == pending && r.at == at && r.kind == kind)
                    .map(|(_, r)| r.id)
            }
            Lookup::Overtime { date, start, end } => {
                let day = DateRange {
                    start: date,
                    end: date,
                };
                self.overtime_requests(s, day)
                    .await?
                    .into_iter()
                    .find(|(st, r)| {
                        *st == pending && r.date == date && r.start == start && r.end == end
                    })
                    .map(|(_, r)| r.id)
            }
        })
    }

    fn keep_answer(&self, path: &str, page: &str) {
        let Some(dir) = &self.answers else {
            return;
        };
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let name = path
            .rsplit('/')
            .next()
            .unwrap_or("page")
            .replace(".aspx", "");
        let file = dir.join(format!("{secs}-{name}.answer.html"));
        let kept =
            std::fs::create_dir_all(dir).and_then(|()| std::fs::write(&file, html::sanitize(page)));
        match kept {
            Ok(()) => tracing::info!(file = %file.display(), "kept the server's answer"),
            Err(e) => tracing::warn!(error = %e, "could not keep the server's answer"),
        }
    }

    /// The leave form with `leave_type` chosen (choosing posts back), checked for `needs`.
    async fn leave_form(&self, s: &Session, leave_type: &str, needs: &[&str]) -> Result<Form> {
        let mut form = self.form(s, wire::ADD_LEAVE).await?;
        form.set(field::LEAVE_TYPE, leave_type);
        let page = self
            .postback(s, wire::ADD_LEAVE, &form, button::LEAVE_TYPE)
            .await?;
        let form = Form::parse(&page).map_err(ProviderError::Malformed)?;
        check_fields(&form, wire::ADD_LEAVE, needs)?;
        Ok(form)
    }
}

/// No redirects (a 302 to the login page means the session is gone). Trusts the system roots
/// plus the intermediate the server leaves out, or, if `accept_any`, every certificate.
fn client(accept_any: bool) -> reqwest::Client {
    client_with(accept_any, cfg!(target_os = "android"))
}

/// `bundled_roots`: Mozilla's roots built in take the system's place. On Android the system's
/// verifier needs a JNI setup the phone app doesn't do (the first TLS handshake panics without
/// it), and it can't take the intermediate anyway.
fn client_with(accept_any: bool, bundled_roots: bool) -> reqwest::Client {
    // A host that drops packets (the server away from the office) fails within the connect
    // timeout, not the whole request timeout, on each try.
    let builder = || {
        reqwest::Client::builder()
            .redirect(redirect::Policy::none())
            .connect_timeout(Duration::from_secs(10))
    };
    if accept_any {
        tracing::warn!("TLS certificates are not checked (Settings)");
        return builder()
            .danger_accept_invalid_certs(true)
            .build()
            .expect("TLS client");
    }
    let intermediate = reqwest::Certificate::from_pem(CERTUM_INTERMEDIATE).ok();
    if bundled_roots {
        return builder()
            .tls_certs_only(mozilla_roots().chain(intermediate))
            .build()
            .expect("TLS client");
    }
    intermediate
        .and_then(|c| builder().tls_certs_merge([c]).build().ok())
        .unwrap_or_else(|| {
            tracing::warn!("could not add the Certum intermediate; using system roots only");
            builder().build().expect("default TLS client")
        })
}

/// Mozilla's trusted roots (the `webpki-root-certs` crate), as Android's own store mostly is.
fn mozilla_roots() -> impl Iterator<Item = reqwest::Certificate> {
    webpki_root_certs::TLS_SERVER_ROOT_CERTS
        .iter()
        .filter_map(|c| reqwest::Certificate::from_der(c).ok())
}

/// Whether a request that got no answer may be sent again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Resend {
    /// Reads (pages, View, Search, the pager) and login: on a network error, or a 502, 503 or
    /// 504 from whatever stands in front of the server.
    Yes,
    /// Submit files a request: only when the connection never opened, so the server never saw
    /// it. A timeout or a lost answer may have filed it (`submit_once` says `Unconfirmed`).
    IfNotSent,
}

/// A request that failed: `before_sending` while connecting and sending, else reading the answer.
struct Failure {
    error: reqwest::Error,
    before_sending: bool,
}

/// A gateway or proxy that couldn't reach the server, or the server not taking requests.
fn is_unavailable(status: StatusCode) -> bool {
    matches!(
        status,
        StatusCode::BAD_GATEWAY | StatusCode::SERVICE_UNAVAILABLE | StatusCode::GATEWAY_TIMEOUT
    )
}

/// A request that didn't get an answer, with its causes: reqwest's own message names only
/// the URL, while the cause says what failed (refused, timed out, an untrusted certificate).
fn network(e: reqwest::Error) -> ProviderError {
    let mut msg = e.to_string();
    let mut cause = std::error::Error::source(&e);
    while let Some(c) = cause {
        msg = format!("{msg}: {c}");
        cause = c.source();
    }
    ProviderError::Network(msg)
}

/// A leave's request number: `Leave::id` without the `@1405/07/12` a multi-day leave's days
/// carry.
fn leave_id(id: &str) -> &str {
    id.split('@').next().unwrap_or(id)
}

/// What a submitted request looks like in its archive, to find it there.
#[derive(Debug, Clone, Copy)]
enum Lookup {
    /// On `days.start`, the first day.
    Leave { days: DateRange, kind: LeaveKind },
    Punch {
        date: Date,
        at: domain::Minutes,
        kind: PunchKind,
    },
    Overtime {
        date: Date,
        start: domain::Minutes,
        end: domain::Minutes,
    },
}

/// Refuses to fill a form that lacks a field (the server changed, or a form never captured
/// differs from what was assumed).
fn check_fields(form: &Form, path: &str, needs: &[&str]) -> Result<()> {
    match needs.iter().find(|f| !form.has(f)) {
        Some(missing) => Err(ProviderError::Malformed(format!(
            "{path} has no field {missing}"
        ))),
        None => Ok(()),
    }
}

struct Reply {
    status: StatusCode,
    location: Option<String>,
    set_cookies: Vec<(String, String)>,
    body: String,
}

/// Says what it is, in the form browsers do, for the requests that need one (`send_file`).
const BROWSER_USER_AGENT: &str = concat!(
    "Mozilla/5.0 (compatible; Shenavar/",
    env!("CARGO_PKG_VERSION"),
    ")"
);

/// An answer that is a file.
struct FileReply {
    status: StatusCode,
    location: Option<String>,
    content_type: Option<String>,
    bytes: Vec<u8>,
}

/// What `retrying` needs of an answer.
trait Answered {
    fn status(&self) -> StatusCode;
}

impl Answered for Reply {
    fn status(&self) -> StatusCode {
        self.status
    }
}

impl Answered for FileReply {
    fn status(&self) -> StatusCode {
        self.status
    }
}

/// The system's report of a pay period as a file (`ElmoProvider::period_report`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReportFile {
    pub format: wire::ReportFormat,
    pub bytes: Vec<u8>,
}

#[derive(Default)]
struct Jar(Vec<(String, String)>);

impl Jar {
    fn take(&mut self, r: &Reply) {
        for (k, v) in &r.set_cookies {
            match self.0.iter_mut().find(|(name, _)| name == k) {
                Some(slot) => slot.1 = v.clone(),
                None => self.0.push((k.clone(), v.clone())),
            }
        }
    }

    fn header(&self) -> String {
        self.0
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("; ")
    }

    fn has_session(&self) -> bool {
        self.0.iter().any(|(k, _)| k == wire::SESSION_COOKIE)
    }
}

fn encode(password: &str, kind: u8) -> Result<String> {
    if kind == wire::security::SHA256 {
        return Ok(login::eos_hash(password));
    }
    login::eos_encode(password).map_err(|c| {
        ProviderError::Refused(format!(
            "the system cannot encode the character {c:?} in this password"
        ))
    })
}

/// The server's message on a page answering a submit (success or refusal), if it shows one.
fn server_message(page: &str) -> Option<String> {
    let doc = scraper::Html::parse_document(page);
    let sel = scraper::Selector::parse(r#"span[id*="lbl"], span[style*="Red"], font[color="Red"]"#)
        .expect("static selector");
    doc.select(&sel)
        .filter(|e| {
            let id = e.value().attr("id").unwrap_or("");
            id != wire::id::FULL_NAME && id != wire::id::PERSONNEL_NO && !id.contains("remain")
        })
        .map(|e| wire::normalize(&e.text().collect::<String>()))
        .rfind(|t| t.chars().any(char::is_alphabetic))
}

/// The punch report's rows (what the system counts) and the manual punch requests of its
/// archives, as punches. The report is the truth for what is approved: an approved request
/// belongs in it, and admins change or remove invalid ones, so an archive row that says approved
/// but isn't in the report is not trusted: it is `Pending` (counts, marked) and `Unlisted`, to be
/// warned of. Open and rejected requests exist only in the archive, so they come from there.
fn merge_punches(
    rows: &[pages::ReportRow],
    requests: Vec<(ApprovalStatus, pages::PunchRequest)>,
    range: DateRange,
) -> Vec<Punch> {
    let manual: HashSet<_> = requests
        .iter()
        .map(|(_, r)| (r.date, r.at, r.kind))
        .collect();
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for row in rows.iter().filter(|r| range.contains(r.date)) {
        let Some((kind, at)) = row.punch() else {
            continue;
        };
        let key = (row.date, at, kind);
        seen.insert(key);
        out.push(Punch {
            date: row.date,
            at,
            kind,
            status: match row.state {
                ProcessState::Transferred => ApprovalStatus::Approved,
                ProcessState::NotTransferred | ProcessState::Other => ApprovalStatus::Pending,
            },
            source: if manual.contains(&key) {
                PunchSource::Manual
            } else {
                PunchSource::Device
            },
        });
    }
    for (status, r) in requests {
        let key = (r.date, r.at, r.kind);
        if seen.insert(key) {
            let (status, source) = match status {
                ApprovalStatus::Approved => (ApprovalStatus::Pending, PunchSource::Unlisted),
                other => (other, PunchSource::Manual),
            };
            out.push(Punch {
                date: r.date,
                at: r.at,
                kind: r.kind,
                status,
                source,
            });
        }
    }
    out.sort_by_key(|p| (p.date, p.at));
    out
}

#[async_trait]
impl AttendanceProvider for ElmoProvider {
    async fn login(&self, creds: &Credentials) -> Result<Session> {
        // A fresh jar: requesting the login page with a live session would end it.
        let mut jar = Jar::default();
        let r = self
            .raw(Method::GET, wire::LOGIN, &[], "", None, Resend::Yes)
            .await?;
        if !r.status.is_success() {
            return Err(ProviderError::Server(r.status.as_u16()));
        }
        jar.take(&r);
        let mut form = Form::parse(&r.body).map_err(ProviderError::Malformed)?;

        let (user, system) = self.encryption(&jar.header(), &creds.username).await?;
        // Like the page: if the user lookup fails, post anyway and let the server say why.
        let pass = if user.success {
            encode(&creds.password, user.result)?
        } else {
            String::new()
        };
        form.set(field::USERNAME, &creds.username)
            .set(field::ENCRYPTED_PASS, &pass)
            .set(field::ENCRYPTED_NEW_PASS, &encode(&creds.password, system)?)
            .set(field::SUBMIT_CLICKED, "true");
        let r = self
            .raw(
                Method::POST,
                wire::LOGIN,
                &[],
                &jar.header(),
                Some(form.fields()),
                // A wrong password is an answer (the login page again), never sent twice.
                Resend::Yes,
            )
            .await?;
        jar.take(&r);
        let home = match (&r.location, r.status) {
            (Some(l), s) if s.is_redirection() && l.contains("eosWinkartWeb") => l.clone(),
            (_, s) if s.is_success() && html::is_login_page(&r.body) => {
                return Err(ProviderError::InvalidCredentials);
            }
            (_, s) if s.is_success() || s.is_redirection() => {
                return Err(ProviderError::Malformed(
                    "login answered with an unknown page".into(),
                ));
            }
            (_, s) => return Err(ProviderError::Server(s.as_u16())),
        };
        if !jar.has_session() {
            return Err(ProviderError::Malformed(
                "login set no session cookie".into(),
            ));
        }
        let mut session = Session {
            token: jar.header(),
            full_name: creds.username.clone(),
        };
        let page = self.page(&session, Method::GET, &home, None).await?;
        if let Some(name) = pages::full_name(&page) {
            session.full_name = name;
        }
        tracing::debug!(user = %creds.username, "logged in");
        Ok(session)
    }

    async fn punches(&self, s: &Session, range: DateRange) -> Result<Vec<Punch>> {
        let report = self.view(s, wire::PUNCH_REPORT, range).await?;
        let rows = pages::punch_report(&report).map_err(ProviderError::Malformed)?;
        let requests = self.punch_requests(s, range).await?;
        Ok(merge_punches(&rows, requests, range))
    }

    async fn leaves(&self, s: &Session, range: DateRange) -> Result<Vec<Leave>> {
        let rows = self
            .archive(
                s,
                wire::LEAVE_LIST,
                wire::grid::LEAVES,
                range,
                pages::leave_requests,
            )
            .await?;
        let mut out = Vec::new();
        for (status, l) in rows {
            match (l.kind, l.start_time, l.end_time) {
                (LeaveType::Hourly | LeaveType::Other(_), Some(start), Some(end)) => {
                    if range.contains(l.start_date) {
                        out.push(Leave {
                            id: l.id,
                            date: l.start_date,
                            kind: LeaveKind::Hourly { start, end },
                            status,
                        });
                    }
                }
                (LeaveType::Hourly, _, _) => {
                    return Err(ProviderError::Malformed(format!(
                        "hourly leave {} without times",
                        l.id
                    )));
                }
                // Daily, sick and women's leave: one entry per day.
                (kind, _, _) => {
                    let kind = match kind {
                        LeaveType::Sick => LeaveKind::Sick,
                        LeaveType::Women => LeaveKind::Women,
                        _ => LeaveKind::Daily,
                    };
                    let days = DateRange {
                        start: l.start_date,
                        end: l.end_date.max(l.start_date),
                    };
                    let many = days.start != days.end;
                    for d in days.days().filter(|d| range.contains(*d)) {
                        out.push(Leave {
                            id: if many {
                                format!("{}@{}", l.id, wire::jalali(d))
                            } else {
                                l.id.clone()
                            },
                            date: d,
                            kind,
                            status,
                        });
                    }
                }
            }
        }
        out.sort_by(|a, b| (a.date, &a.id).cmp(&(b.date, &b.id)));
        Ok(out)
    }

    /// Submits a request form, then finds the new request in the "in progress" archive to learn
    /// its id: the server's answer doesn't carry one, so success is judged only by the request
    /// showing up.
    async fn submit(&self, s: &Session, req: Request) -> Result<RequestId> {
        req.check().map_err(ProviderError::Refused)?;
        let days = req.days();
        let whole_day = match req {
            Request::SickLeave { .. } => (wire::LEAVE_TYPE_SICK, LeaveKind::Sick),
            Request::WomenLeave { .. } => (wire::LEAVE_TYPE_WOMEN, LeaveKind::Women),
            _ => (wire::LEAVE_TYPE_DAILY, LeaveKind::Daily),
        };
        match req {
            Request::HourlyLeave {
                date,
                start,
                end,
                note,
            } => {
                let mut form = self
                    .leave_form(
                        s,
                        wire::LEAVE_TYPE_HOURLY,
                        &[field::BEGIN_DATE, field::BEGIN_TIME, field::END_TIME],
                    )
                    .await?;
                form.set(field::BEGIN_DATE, &wire::jalali(date))
                    .set(field::END_DATE, &wire::jalali(date))
                    .set(field::BEGIN_TIME, &wire::clock(start))
                    .set(field::END_TIME, &wire::clock(end))
                    .set(field::LEAVE_NOTE, &note);
                self.submit_once(
                    s,
                    wire::ADD_LEAVE,
                    &form,
                    Lookup::Leave {
                        days,
                        kind: LeaveKind::Hourly { start, end },
                    },
                )
                .await
            }
            Request::DailyLeave { note, .. }
            | Request::SickLeave { note, .. }
            | Request::WomenLeave { note, .. } => {
                let (leave_type, kind) = whole_day;
                let mut form = self
                    .leave_form(s, leave_type, &[field::BEGIN_DATE, field::END_DATE])
                    .await?;
                form.set(field::BEGIN_DATE, &wire::jalali(days.start))
                    .set(field::END_DATE, &wire::jalali(days.end))
                    .set(field::LEAVE_NOTE, &note);
                self.submit_once(s, wire::ADD_LEAVE, &form, Lookup::Leave { days, kind })
                    .await
            }
            Request::ManualPunch {
                date,
                at,
                kind,
                note,
                ..
            } => {
                let mut form = self.form(s, wire::ADD_PUNCH).await?;
                check_fields(
                    &form,
                    wire::ADD_PUNCH,
                    &[field::BEGIN_DATE, field::BEGIN_TIME, field::DIRECTION],
                )?;
                form.set(field::BEGIN_DATE, &wire::jalali(date))
                    .set(field::BEGIN_TIME, &wire::clock(at))
                    .set(
                        field::DIRECTION,
                        match kind {
                            PunchKind::In => wire::DIRECTION_IN,
                            PunchKind::Out => wire::DIRECTION_OUT,
                        },
                    )
                    .set(field::PUNCH_NOTE, &note);
                self.submit_once(s, wire::ADD_PUNCH, &form, Lookup::Punch { date, at, kind })
                    .await
            }
            // The old system's leave form has no unpaid type.
            Request::UnpaidLeave { .. } => Err(ProviderError::Unsupported(
                "the old system has no unpaid leave".into(),
            )),
            // Its request forms have no mission (1405/09/07).
            Request::Mission { .. } => Err(ProviderError::Unsupported(
                "the old system files no missions".into(),
            )),
            // The old system edits by filing a new request and withdrawing the old one; the
            // adapter itself only files (`Request::Edit` is planned by `send`).
            Request::Edit { .. } => Err(ProviderError::Unsupported(
                "the old system has no edit in place".into(),
            )),
            Request::OvertimePermit {
                date,
                start,
                end,
                note,
            } => {
                let mut form = self.form(s, wire::ADD_OVERTIME).await?;
                check_fields(
                    &form,
                    wire::ADD_OVERTIME,
                    &[
                        field::BEGIN_DATE,
                        field::END_DATE,
                        field::BEGIN_TIME,
                        field::END_TIME,
                        field::PUNCH_NOTE,
                    ],
                )?;
                form.set(field::BEGIN_DATE, &wire::jalali(date))
                    .set(field::END_DATE, &wire::jalali(date))
                    .set(field::BEGIN_TIME, &wire::clock(start))
                    .set(field::END_TIME, &wire::clock(end))
                    .set(field::PUNCH_NOTE, &note);
                self.submit_once(
                    s,
                    wire::ADD_OVERTIME,
                    &form,
                    Lookup::Overtime { date, start, end },
                )
                .await
            }
        }
    }
}

/// The WebForms system as the app uses it: every method is the inherent one of the same name.
#[async_trait]
impl AttendanceSystem for ElmoProvider {
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            mission: false,
            ..Capabilities::ALL
        }
    }

    async fn day_work(&self, s: &Session, range: DateRange) -> Result<Vec<provider::DayWork>> {
        ElmoProvider::day_work(self, s, range).await
    }

    async fn work_calendar(&self, s: &Session) -> Result<Vec<provider::CalendarDay>> {
        ElmoProvider::work_calendar(self, s).await
    }

    async fn leave_balance(&self, s: &Session) -> Result<provider::LeaveBalance> {
        ElmoProvider::leave_balance(self, s).await
    }

    async fn home(&self, s: &Session) -> Result<provider::Home> {
        ElmoProvider::home(self, s).await
    }

    async fn overtime_requests(
        &self,
        s: &Session,
        range: DateRange,
    ) -> Result<Vec<(ApprovalStatus, provider::OvertimeRequest)>> {
        ElmoProvider::overtime_requests(self, s, range).await
    }

    async fn withdraw(&self, s: &Session, w: &Withdrawal) -> Result<()> {
        ElmoProvider::withdraw(self, s, w).await
    }

    async fn period_report(
        &self,
        s: &Session,
        year: i32,
        period: u8,
        format: provider::ReportFormat,
    ) -> Result<Vec<u8>> {
        let format = match format {
            provider::ReportFormat::Pdf => wire::ReportFormat::Pdf,
            provider::ReportFormat::Word => wire::ReportFormat::Word,
        };
        ElmoProvider::period_report(self, s, year, period, format)
            .await
            .map(|f| f.bytes)
    }
}

#[cfg(test)]
mod tests {
    use domain::{ApprovalStatus, Date, DateRange, Minutes, PunchKind, PunchSource};

    use super::{merge_punches, server_message};
    use crate::pages::{self, ProcessState};

    #[test]
    fn the_phones_client_takes_the_intermediate_with_mozillas_roots() {
        // Android's own verifier panics at the first handshake (it needs a JNI setup) and
        // refuses extra roots, so the phone checks against these, the intermediate among them.
        super::client_with(false, true);
    }

    #[test]
    fn the_server_message_is_not_the_validator_mark() {
        // How the real answer ends (1405/08/11).
        let page = r#"<span id="ctl00_ContentPlaceHolder1_lblError">درخواست تکراری است</span>
            <font face="Tahoma" color="Red" size="1">*</font>"#;
        assert_eq!(server_message(page).unwrap(), "درخواست تکراری است");
    }

    fn req(date: Date, h: i32, kind: PunchKind) -> pages::PunchRequest {
        pages::PunchRequest {
            id: "1".into(),
            date,
            at: Minutes::hm(h, 0),
            kind,
        }
    }

    fn row(date: Date, h: i32, kind: PunchKind) -> pages::ReportRow {
        let at = Some(Minutes::hm(h, 0));
        pages::ReportRow {
            date,
            kind: match kind {
                PunchKind::In => pages::ReportKind::In,
                PunchKind::Out => pages::ReportKind::Out,
            },
            start: at.filter(|_| kind == PunchKind::In),
            end: at.filter(|_| kind == PunchKind::Out),
            end_date: None,
            state: ProcessState::Transferred,
        }
    }

    fn day() -> Date {
        Date::from_jalali(1405, 8, 12).unwrap()
    }

    fn week() -> DateRange {
        DateRange {
            start: day().add_days(-3),
            end: day().add_days(3),
        }
    }

    #[test]
    fn an_approved_request_the_report_lacks_is_pending_and_unlisted() {
        let requests = vec![(ApprovalStatus::Approved, req(day(), 17, PunchKind::Out))];
        let p = merge_punches(&[row(day(), 8, PunchKind::In)], requests, week());
        assert_eq!(p.len(), 2);
        assert_eq!(
            p[1].status,
            ApprovalStatus::Pending,
            "never trusted as approved"
        );
        assert_eq!(p[1].source, PunchSource::Unlisted);
    }

    #[test]
    fn an_approved_request_the_report_lists_stays_approved_and_manual() {
        let requests = vec![(ApprovalStatus::Approved, req(day(), 17, PunchKind::Out))];
        let rows = [row(day(), 8, PunchKind::In), row(day(), 17, PunchKind::Out)];
        let p = merge_punches(&rows, requests, week());
        assert_eq!(p.len(), 2);
        assert_eq!(p[1].status, ApprovalStatus::Approved);
        assert_eq!(p[1].source, PunchSource::Manual);
    }

    #[test]
    fn open_and_rejected_requests_come_from_the_archive_as_before() {
        let requests = vec![
            (ApprovalStatus::Pending, req(day(), 8, PunchKind::In)),
            (ApprovalStatus::Rejected, req(day(), 17, PunchKind::Out)),
        ];
        let p = merge_punches(&[], requests, week());
        assert_eq!(p[0].status, ApprovalStatus::Pending);
        assert_eq!(p[1].status, ApprovalStatus::Rejected);
        assert!(p.iter().all(|x| x.source == PunchSource::Manual));
    }

    #[test]
    fn a_changed_time_leaves_the_old_approved_request_unlisted() {
        // The admin moved the exit to 18:00: the report shows 18:00, the archive still says 17:00.
        let requests = vec![(ApprovalStatus::Approved, req(day(), 17, PunchKind::Out))];
        let rows = [row(day(), 8, PunchKind::In), row(day(), 18, PunchKind::Out)];
        let p = merge_punches(&rows, requests, week());
        assert_eq!(p.len(), 3);
        assert_eq!(
            p.iter()
                .filter(|x| x.source == PunchSource::Unlisted)
                .count(),
            1
        );
    }
}
