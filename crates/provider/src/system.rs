//! What the app reads from an attendance system beyond punches, leaves and requests, as one
//! trait: both Elm-o-Sanat systems (the WebForms one and the new JSON one) implement it, so
//! `app-core` holds an `Arc<dyn AttendanceSystem>` and never names an adapter.
//!
//! The data types here are neutral: neither system's wire format shows through them.

use async_trait::async_trait;
use domain::{ApprovalStatus, Date, DateRange, Minutes, PunchKind};
use serde::{Deserialize, Serialize};

use crate::{AttendanceProvider, ProviderError, Result, Session};

/// One row of the system's own day results: presence, leave, overtime and deficit. Deficit and
/// overtime are gross, never netted against each other.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DayWork {
    pub date: Date,
    pub presence: Minutes,
    pub mission: Minutes,
    pub leave: Minutes,
    pub overtime: Minutes,
    pub deficit: Minutes,
}

/// One day of the work calendar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CalendarDay {
    pub date: Date,
    /// `false` for holidays (days off the system itself flags).
    pub workday: bool,
}

/// Remaining leave quota.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LeaveBalance {
    /// Remaining to the end of the previous period.
    pub to_end_of_last_period: Minutes,
    /// Remaining to the end of the year.
    pub to_end_of_year: Minutes,
}

/// An overtime permit request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OvertimeRequest {
    pub id: String,
    pub date: Date,
    pub start: Minutes,
    pub end: Minutes,
}

/// The signed-in user's details. Only what the app shows; identity fields (national code, …) are
/// never read. Empty values are `None`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Profile {
    pub full_name: Option<String>,
    pub personnel_no: Option<String>,
    pub birth_date: Option<Date>,
    /// The user's part («قسمت»).
    pub part: Option<String>,
    /// The user's work group («گروه کاری»).
    pub work_group: Option<String>,
    /// The job position («پست سازمانی»; the new system only).
    pub job_title: Option<String>,
    /// The phone number the system has («شماره تماس»; the new system only). Never logged.
    pub phone: Option<String>,
    /// The e-mail address the system has («پست الکترونیکی»; the new system only). Never logged.
    pub email: Option<String>,
    /// The organization chart unit («چارت سازمانی»; the new system's «اطلاعات پرسنل» only).
    pub org_chart: Option<String>,
}

/// The profile, the colleagues the system greets on their birthday today, and today's
/// occasions as its home page names them.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Home {
    pub profile: Profile,
    pub birthdays: Vec<String>,
    /// Today's description as the new system's navbar shows it
    /// (`NavbarNotification/GetCalendarDayDescription`), non-empty lines only. The old system has
    /// none.
    pub occasions: Vec<String>,
}

/// What a connection test found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Probe {
    /// The server knows the personnel number; `None` if none was given or the system can't say
    /// without a password.
    pub user_known: Option<bool>,
}

/// A pending request to withdraw (or to edit: `Request::Edit` names the request the same way).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Withdrawal {
    /// A manual punch request, by what it asks for (the cache keeps no punch request ids).
    Punch {
        date: Date,
        at: Minutes,
        kind: PunchKind,
    },
    /// A leave by its request number (`Leave::id`; a day suffix `@…` is dropped: the whole
    /// leave goes, every day of it) and its first day.
    Leave { id: String, date: Date },
    /// A telework mission (the new system), by what it asks for: its day and hours.
    Mission {
        date: Date,
        start: Minutes,
        end: Minutes,
    },
}

impl Withdrawal {
    /// The (first) day of the request it names.
    pub fn date(&self) -> Date {
        match self {
            Withdrawal::Punch { date, .. }
            | Withdrawal::Leave { date, .. }
            | Withdrawal::Mission { date, .. } => *date,
        }
    }
}

/// How Shenavar counts a kind of leave a system offers, and which request files it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LeaveSort {
    /// Hours of entitled leave (`Request::HourlyLeave`).
    Hourly,
    /// A whole day of entitled leave (`Request::DailyLeave`).
    Daily,
    /// Sick leave with pay (`Request::SickLeave`).
    Sick,
    /// The women's day off (`Request::WomenLeave`).
    Women,
    /// Sick leave without pay (`Request::UnpaidLeave { sick: true }`).
    UnpaidSick,
    /// Unpaid leave (`Request::UnpaidLeave { sick: false }`).
    Unpaid,
}

impl LeaveSort {
    /// What a request asks for, if it is a leave.
    pub fn of(req: &crate::Request) -> Option<LeaveSort> {
        use crate::Request as R;
        Some(match req {
            R::HourlyLeave { .. } => LeaveSort::Hourly,
            R::DailyLeave { .. } => LeaveSort::Daily,
            R::SickLeave { .. } => LeaveSort::Sick,
            R::WomenLeave { .. } => LeaveSort::Women,
            R::UnpaidLeave { sick: true, .. } => LeaveSort::UnpaidSick,
            R::UnpaidLeave { sick: false, .. } => LeaveSort::Unpaid,
            R::ManualPunch { .. }
            | R::OvertimePermit { .. }
            | R::Mission { .. }
            | R::Edit { .. } => return None,
        })
    }

    /// How a leave of this kind counts once read back.
    pub fn kind(self, start: Minutes, end: Minutes) -> domain::LeaveKind {
        use domain::LeaveKind as K;
        match self {
            LeaveSort::Hourly => K::Hourly { start, end },
            LeaveSort::Daily => K::Daily,
            LeaveSort::Sick => K::Sick,
            LeaveSort::Women => K::Women,
            LeaveSort::UnpaidSick | LeaveSort::Unpaid => K::Unpaid,
        }
    }
}

/// A kind of leave the system files, as it names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeaveType {
    pub sort: LeaveSort,
    /// The system's own name for it.
    pub name: String,
}

/// The old system's leave form: hourly, and the three whole-day types (2, 3, 4).
pub fn old_system_leave_types() -> Vec<LeaveType> {
    [
        (LeaveSort::Hourly, "ساعتی"),
        (LeaveSort::Daily, "استحقاقی روزانه"),
        (LeaveSort::Sick, "استعلاجی"),
        (LeaveSort::Women, "استعلاجی خانم ها"),
    ]
    .into_iter()
    .map(|(sort, name)| LeaveType {
        sort,
        name: name.into(),
    })
    .collect()
}

/// The file format of a system's period report.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReportFormat {
    Pdf,
    Word,
}

/// What a system can do, so the UI hides or disables what cannot work instead of failing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Capabilities {
    /// Files requests. A system may file only some kinds (the new one: manual punches) and
    /// answers `Unsupported`, before sending anything, for the rest.
    pub submit: bool,
    /// Withdraws pending requests. Without it nothing may replace a request: a replacement files
    /// the new one and then withdraws the old one, so both would stay (`StatusDto::can_withdraw`).
    pub withdraw: bool,
    /// Saves the system's own period report.
    pub period_report: bool,
    /// Files overtime permits (`StatusDto::can_overtime`). The archive is read either way: a
    /// system without one answers nothing (`overtime_requests`).
    pub overtime: bool,
    /// Files a remote day as a mission (`Request::Mission`): the new system only.
    pub mission: bool,
    /// Edits a pending leave or mission in place (`Request::Edit`), the system's own edit: the
    /// new system only. Without it an edit files the new request and then withdraws the old one.
    pub modify: bool,
}

impl Capabilities {
    /// Everything works.
    pub const ALL: Capabilities = Capabilities {
        submit: true,
        withdraw: true,
        period_report: true,
        overtime: true,
        mission: true,
        modify: true,
    };
    /// Reads only.
    pub const READ_ONLY: Capabilities = Capabilities {
        submit: false,
        withdraw: false,
        period_report: false,
        overtime: false,
        mission: false,
        modify: false,
    };
}

/// An attendance system as the app uses it: punches, leaves and requests
/// (`AttendanceProvider`) plus the reads around them. Methods a system lacks default to
/// `ProviderError::Unsupported` (or, for archives, to nothing), and `capabilities` says so.
#[async_trait]
pub trait AttendanceSystem: AttendanceProvider {
    fn capabilities(&self) -> Capabilities;

    /// The system's own daily results, for cross-checking `rules`.
    async fn day_work(&self, s: &Session, range: DateRange) -> Result<Vec<DayWork>>;

    /// Which days are work days and which holidays.
    async fn work_calendar(&self, s: &Session) -> Result<Vec<CalendarDay>>;

    async fn leave_balance(&self, s: &Session) -> Result<LeaveBalance>;

    async fn home(&self, s: &Session) -> Result<Home>;

    /// Overtime permit requests, with the status each stands for. None where the system has none.
    async fn overtime_requests(
        &self,
        _s: &Session,
        _range: DateRange,
    ) -> Result<Vec<(ApprovalStatus, OvertimeRequest)>> {
        Ok(Vec::new())
    }

    /// The kinds of leave the system files, in its own order. The old system's form is fixed.
    async fn leave_types(&self, _s: &Session) -> Result<Vec<LeaveType>> {
        Ok(old_system_leave_types())
    }

    async fn withdraw(&self, _s: &Session, _w: &Withdrawal) -> Result<()> {
        Err(ProviderError::Unsupported("withdrawing a request".into()))
    }

    /// The system's own report of pay period `period` (1–12, named by the month it ends in) of
    /// `year`, as a file's bytes.
    async fn period_report(
        &self,
        _s: &Session,
        _year: i32,
        _period: u8,
        _format: ReportFormat,
    ) -> Result<Vec<u8>> {
        Err(ProviderError::Unsupported("the period report".into()))
    }
}
