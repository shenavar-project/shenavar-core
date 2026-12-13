//! Read-only contract suite. Runs against whatever `ELMO_BASE_URL` points to:
//!
//! ```sh
//! cargo run -p mock-elmosanat -- --mode sim &
//! ELMO_BASE_URL=http://127.0.0.1:8787 cargo test -p provider-elmosanat --test contract
//! ```
//!
//! At the office, point it at the real server (`ELMO_BASE_URL=https://eos.example.com`) with your
//! own `ELMO_USER` / `ELMO_PASS`. Everything here only presses View/Search and the grids' pager.
//! It NEVER submits requests and never tries a wrong password (that could lock the account). Skipped (passes) when `ELMO_BASE_URL` is unset.

use domain::{ApprovalStatus, DateRange};
use provider::{AttendanceProvider, Credentials};
use provider_elmosanat::ElmoProvider;

fn setup() -> Option<(ElmoProvider, Credentials)> {
    let base = std::env::var("ELMO_BASE_URL").ok()?;
    let user = std::env::var("ELMO_USER").unwrap_or_else(|_| "punctual".into());
    let pass = std::env::var("ELMO_PASS").unwrap_or_else(|_| "demo".into());
    Some((
        ElmoProvider::new(base.parse().expect("ELMO_BASE_URL is a URL")),
        Credentials::new(user, pass),
    ))
}

/// The Jalali month containing `ELMO_MONTH` (`1405/07`), default Mehr 1405.
fn month() -> DateRange {
    let m = std::env::var("ELMO_MONTH").unwrap_or_else(|_| "1405/07".into());
    let (y, m) = m.split_once('/').expect("ELMO_MONTH is YYYY/MM");
    DateRange::jalali_month(y.parse().unwrap(), m.parse().unwrap()).expect("valid month")
}

#[tokio::test]
async fn login_then_read_a_month() {
    let Some((p, creds)) = setup() else {
        eprintln!("ELMO_BASE_URL not set; skipping contract tests");
        return;
    };
    let s = p.login(&creds).await.expect("login");
    let range = month();
    let punches = p.punches(&s, range).await.expect("punches parse");
    let leaves = p.leaves(&s, range).await.expect("leaves parse");
    assert!(
        punches.iter().all(|x| range.contains(x.date)),
        "server returned punches outside the range"
    );
    assert!(
        leaves.iter().all(|x| range.contains(x.date)),
        "server returned leaves outside the range"
    );
    eprintln!(
        "{} punches, {} leaves in {:?}",
        punches.len(),
        leaves.len(),
        range
    );
}

/// A year of requests is more than a page of the archive grid. On the real server, read the
/// numbers with `--nocapture` and `ELMO_MONTH=1405/01`: past 20 in one status means the pager
/// works there (1405/01–07/25 held 130 requests). A pager that misbehaves fails the read.
#[tokio::test]
async fn archives_read_past_the_first_page() {
    let Some((p, creds)) = setup() else {
        return;
    };
    let s = p.login(&creds).await.expect("login");
    let start = month().start;
    let year = DateRange {
        start,
        end: start.add_days(364),
    };
    let rows = p.punch_requests(&s, year).await.expect("requests parse");
    let count = |status| rows.iter().filter(|(st, _)| *st == status).count();
    eprintln!(
        "punch requests in a year from {start:?}: {} approved, {} open, {} rejected",
        count(ApprovalStatus::Approved),
        count(ApprovalStatus::Pending),
        count(ApprovalStatus::Rejected),
    );
}

/// Setup's connection test: no password is sent.
#[tokio::test]
async fn connection_test_knows_the_user() {
    let Some((p, creds)) = setup() else { return };
    let probe = p.probe(Some(&creds.username)).await.expect("probe");
    assert_eq!(probe.user_known, Some(true));
}

#[tokio::test]
async fn one_day_range_is_respected() {
    let Some((p, creds)) = setup() else { return };
    let s = p.login(&creds).await.expect("login");
    let day = month().start;
    let range = DateRange {
        start: day,
        end: day,
    };
    let punches = p.punches(&s, range).await.expect("punches parse");
    assert!(punches.iter().all(|x| x.date == day));
}

#[tokio::test]
async fn system_results_calendar_and_balance() {
    let Some((p, creds)) = setup() else { return };
    let s = p.login(&creds).await.expect("login");
    let range = month();
    let days = p.day_work(&s, range).await.expect("day work parses");
    assert!(days.iter().all(|d| range.contains(d.date)));
    let calendar = p.work_calendar(&s).await.expect("work calendar parses");
    assert!(
        calendar.len() >= 365,
        "a whole year, got {}",
        calendar.len()
    );
    assert!(calendar.iter().any(|d| d.workday) && calendar.iter().any(|d| !d.workday));
    let balance = p.leave_balance(&s).await.expect("leave balance parses");
    let home = p.home(&s).await.expect("profile page parses");
    assert!(home.profile.personnel_no.is_some());
    // Counts only: the profile and the birthday names are personal.
    eprintln!(
        "{} day results, {} calendar days, balance {:?}, profile: birth date {}, work group {}, {} birthdays",
        days.len(),
        calendar.len(),
        balance,
        home.profile.birth_date.is_some(),
        home.profile.work_group.is_some(),
        home.birthdays.len(),
    );
}

/// The overtime archive's columns are found by header; the office run checks them on the real
/// page (only Search is pressed).
#[tokio::test]
async fn overtime_archive_parses() {
    let Some((p, creds)) = setup() else { return };
    let s = p.login(&creds).await.expect("login");
    let range = month();
    let permits = p
        .overtime_requests(&s, range)
        .await
        .expect("overtime archive parses");
    assert!(permits.iter().all(|(_, r)| range.contains(r.date)));
    eprintln!("{} overtime permits", permits.len());
}

/// The system's own report of a pay period, as a PDF and as a Word file (read-only: the page is
/// loaded and its export posted back; nothing is filed). Set `ELMO_REPORT` (`1405/7`) for another
/// period than the one `ELMO_MONTH` ends in. The real report holds the user's name: only sizes are
/// printed.
#[tokio::test]
async fn period_report_exports() {
    use provider_elmosanat::wire::ReportFormat;
    let Some((p, creds)) = setup() else { return };
    let s = p.login(&creds).await.expect("login");
    let (year, period) = match std::env::var("ELMO_REPORT") {
        Ok(v) => {
            let (y, m) = v.split_once('/').expect("ELMO_REPORT is YEAR/PERIOD");
            (y.parse().unwrap(), m.parse().unwrap())
        }
        Err(_) => month().start.period(21),
    };
    for format in ReportFormat::EACH {
        let file = p
            .period_report(&s, year, period, format)
            .await
            .expect("the report exports");
        assert!(file.bytes.starts_with(format.magic()));
        eprintln!(
            "period {year}/{period}: {} bytes of {}",
            file.bytes.len(),
            format.extension()
        );
    }
}

#[tokio::test]
async fn a_dead_session_is_reported_as_expired() {
    let Some((p, creds)) = setup() else { return };
    let mut s = p.login(&creds).await.expect("login");
    s.token = format!("{}=0", provider_elmosanat::wire::SESSION_COOKIE);
    assert_eq!(
        p.punches(&s, month()).await.unwrap_err(),
        provider::ProviderError::SessionExpired
    );
}
