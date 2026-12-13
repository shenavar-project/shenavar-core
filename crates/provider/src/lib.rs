//! The port between Shenavar and an attendance system, plus an in-process fake.

mod mock;
mod system;

use std::fmt;

use async_trait::async_trait;
use domain::{Date, DateRange, Leave, Minutes, Punch, PunchKind};
use serde::{Deserialize, Serialize};

pub use mock::{MockData, MockProvider};
pub use system::{
    AttendanceSystem, CalendarDay, Capabilities, DayWork, Home, LeaveBalance, LeaveSort, LeaveType,
    OvertimeRequest, Probe, Profile, ReportFormat, Withdrawal, old_system_leave_types,
};

pub type Result<T> = std::result::Result<T, ProviderError>;

#[async_trait]
pub trait AttendanceProvider: Send + Sync {
    async fn login(&self, creds: &Credentials) -> Result<Session>;
    async fn punches(&self, s: &Session, range: DateRange) -> Result<Vec<Punch>>;
    async fn leaves(&self, s: &Session, range: DateRange) -> Result<Vec<Leave>>;
    async fn submit(&self, s: &Session, req: Request) -> Result<RequestId>;
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ProviderError {
    #[error("username or password is wrong")]
    InvalidCredentials,
    #[error("session expired")]
    SessionExpired,
    #[error("network error: {0}")]
    Network(String),
    #[error("server error {0}")]
    Server(u16),
    #[error("unexpected response: {0}")]
    Malformed(String),
    #[error("request refused: {0}")]
    Refused(String),
    /// The form was sent, but the new request isn't in the archive: it may or may not exist.
    /// Never retry blindly; look in the system first. Holds the server's message, if any.
    #[error("request sent but not confirmed: {0}")]
    Unconfirmed(String),
    /// This system can't do it (yet): the message says what.
    #[error("not supported by this system: {0}")]
    Unsupported(String),
    /// The user is already signed in elsewhere, and signing in here would end that session. Ask
    /// before trying again with `Credentials::force`.
    #[error("another session is open: {0}")]
    SessionTaken(String),
}

/// Login credentials. The password never appears in `Debug` output.
#[derive(Clone)]
pub struct Credentials {
    pub username: String,
    pub password: String,
    /// End the user's session elsewhere if there is one (only the new system has the notion).
    /// Off unless the user confirmed it, or chose once for all (`Config::close_other_session`).
    pub force: bool,
}

impl Credentials {
    pub fn new(username: impl Into<String>, password: impl Into<String>) -> Self {
        Credentials {
            username: username.into(),
            password: password.into(),
            force: false,
        }
    }
}

impl fmt::Debug for Credentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Credentials")
            .field("username", &self.username)
            .field("password", &"***")
            .finish()
    }
}

/// An authenticated session. Lives in memory only; the token never appears in `Debug` output.
#[derive(Clone)]
pub struct Session {
    pub token: String,
    pub full_name: String,
}

impl fmt::Debug for Session {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Session")
            .field("token", &"***")
            .field("full_name", &self.full_name)
            .finish()
    }
}

/// Requests the attendance system itself offers. Each starts `Pending` on the server.
/// Crosses the IPC boundary: add variants and `#[serde(default)]` fields, never reshape.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Request {
    HourlyLeave {
        date: Date,
        start: Minutes,
        end: Minutes,
        note: String,
    },
    /// «استحقاقی روزانه», from `date` through `until` (one day when absent).
    DailyLeave {
        date: Date,
        #[serde(default)]
        until: Option<Date>,
        note: String,
    },
    ManualPunch {
        date: Date,
        at: Minutes,
        kind: PunchKind,
        note: String,
        /// Why, as the system's «علت درخواست» asks for it: the new system refuses a request
        /// without one. Settings' default reason (`Config::request_reason`), put here by
        /// `AppCore::submit` when empty; the old system ignores it.
        #[serde(default)]
        reason: String,
    },
    /// «استعلاجی»: whole days, `date` through `until`.
    SickLeave {
        date: Date,
        #[serde(default)]
        until: Option<Date>,
        note: String,
    },
    /// «استعلاجی خانم ها» (the women's day off): whole days, `date` through `until`.
    WomenLeave {
        date: Date,
        #[serde(default)]
        until: Option<Date>,
        note: String,
    },
    /// «مجوز اضافه کار»: permission for overtime on `date`, `start..end`.
    OvertimePermit {
        date: Date,
        start: Minutes,
        end: Minutes,
        note: String,
    },
    /// Unpaid leave, whole days `date` through `until` (the new system only): «مرخصی بدون حقوق
    /// روزانه», or with `sick` «مرخصی استعلاجی روزانه بدون حقوق».
    UnpaidLeave {
        date: Date,
        #[serde(default)]
        until: Option<Date>,
        note: String,
        #[serde(default)]
        sick: bool,
    },
    /// A telework mission («ماموریت», the new system's kind «دورکاری»): one day, `start..end`, in
    /// place of a remote day's entry and exit requests (1405/09/07). The adapter picks the kind.
    Mission {
        date: Date,
        start: Minutes,
        end: Minutes,
        note: String,
    },
    /// The pending request `old` names, edited in place to ask for `new` instead: the system's
    /// own edit (`Capabilities::modify`; the new system, leaves and missions, 1405/09/09).
    Edit {
        old: crate::Withdrawal,
        new: Box<Request>,
    },
}

impl Request {
    /// The (first) day it is for.
    pub fn date(&self) -> Date {
        match self {
            Request::HourlyLeave { date, .. }
            | Request::DailyLeave { date, .. }
            | Request::ManualPunch { date, .. }
            | Request::SickLeave { date, .. }
            | Request::WomenLeave { date, .. }
            | Request::OvertimePermit { date, .. }
            | Request::UnpaidLeave { date, .. }
            | Request::Mission { date, .. } => *date,
            Request::Edit { new, .. } => new.date(),
        }
    }

    /// The days it covers.
    pub fn days(&self) -> DateRange {
        if let Request::Edit { new, .. } = self {
            return new.days();
        }
        let start = self.date();
        let end = match self {
            Request::DailyLeave { until, .. }
            | Request::SickLeave { until, .. }
            | Request::WomenLeave { until, .. }
            | Request::UnpaidLeave { until, .. } => until.unwrap_or(start),
            _ => start,
        };
        DateRange { start, end }
    }

    /// What's wrong with it before anything is sent (times out of the day, an end before the
    /// start), in English for logs; the UI checks the same in Persian.
    pub fn check(&self) -> std::result::Result<(), String> {
        let day = Minutes::ZERO..Minutes::hm(24, 0);
        let span = |start: Minutes, end: Minutes| {
            if !day.contains(&start) || !day.contains(&end) {
                Err("time out of the day".to_string())
            } else if start >= end {
                Err("must end after it starts".to_string())
            } else {
                Ok(())
            }
        };
        match self {
            Request::Edit { old, new } => match (old, new.as_ref()) {
                (crate::Withdrawal::Leave { .. }, n) if LeaveSort::of(n).is_some() => n.check(),
                (crate::Withdrawal::Mission { .. }, n @ Request::Mission { .. }) => n.check(),
                _ => Err("only a leave or a mission is edited in place".into()),
            },
            Request::HourlyLeave { start, end, .. }
            | Request::OvertimePermit { start, end, .. }
            | Request::Mission { start, end, .. } => span(*start, *end),
            Request::ManualPunch { at, .. } if !day.contains(at) => {
                Err("time out of the day".into())
            }
            Request::DailyLeave { date, until, .. }
            | Request::SickLeave { date, until, .. }
            | Request::WomenLeave { date, until, .. }
            | Request::UnpaidLeave { date, until, .. }
                if until.is_some_and(|u| u < *date || u.add_days(-31) > *date) =>
            {
                Err("the last day must be on or after the first, within a month".into())
            }
            _ => Ok(()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RequestId(pub String);
