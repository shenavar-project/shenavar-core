//! Classifying calendar days and evaluating a whole month.

use domain::{ApprovalStatus, Date, DateRange, HourlyLeave, Leave, LeaveKind, Minutes, Punch};

use crate::{DayBreakdown, DayOutcome, IncompleteReason, Policy, compute_day};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DayKind {
    Work,
    Telework,
    Weekend,
    Holiday,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DayStatus {
    /// After today, or today with nothing punched yet.
    Future,
    /// Today, clocked in.
    InProgress,
    /// Weekend or holiday.
    Off,
    /// A full-day leave: result 0, `Policy::daily_leave` of quota.
    DailyLeave,
    Done(DayOutcome),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DayEval {
    pub date: Date,
    pub kind: DayKind,
    pub status: DayStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IssueKind {
    UnpairedPunch,
    NoPunches,
    InvalidLeave,
    WorkOnDayOff,
    PendingRequest,
    RejectedRequest,
    /// The same leave twice on one day: a submission the new system filed twice when it
    /// hiccuped. Counted once (`compute_day`), and shown so the user can withdraw one.
    DuplicateLeave,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Issue {
    pub date: Date,
    pub kind: IssueKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MonthSummary {
    pub days: Vec<DayEval>,
    /// Signed sum of complete days; positive = deficit.
    pub balance: Minutes,
    /// Hourly leave on complete days plus `daily_leave` per full-day leave.
    pub leave_used: Minutes,
    pub issues: Vec<Issue>,
}

pub fn classify(policy: &Policy, date: Date, holidays: &[Date]) -> DayKind {
    let weekday = date.weekday();
    if holidays.contains(&date) {
        DayKind::Holiday
    } else if !policy.work_days.contains(&weekday) {
        DayKind::Weekend
    } else if policy.telework_days.contains(&weekday) {
        DayKind::Telework
    } else {
        DayKind::Work
    }
}

/// Evaluates every day of `range`. `punches` and `leaves` may cover more than the range.
///
/// `known` are the days whose punches and work calendar the caller holds. Only there does a past
/// work day with no punches cost the whole day (`Policy::no_punches_deficit`); elsewhere an
/// empty day may just be one never fetched, so it stays `Incomplete(NoPunches)`.
pub fn evaluate_month(
    policy: &Policy,
    range: DateRange,
    punches: &[Punch],
    leaves: &[Leave],
    today: Date,
    holidays: &[Date],
    known: &[Date],
) -> MonthSummary {
    let mut summary = MonthSummary {
        days: Vec::new(),
        balance: Minutes::ZERO,
        leave_used: Minutes::ZERO,
        issues: Vec::new(),
    };
    for date in range.days() {
        let day_punches: Vec<Punch> = punches.iter().filter(|p| p.date == date).copied().collect();
        let day_leaves: Vec<&Leave> = leaves.iter().filter(|l| l.date == date).collect();
        let kind = classify(policy, date, holidays);
        let mut status = evaluate_day(policy, kind, date, today, &day_punches, &day_leaves);
        let absent = status == DayStatus::Done(DayOutcome::Incomplete(IncompleteReason::NoPunches))
            && day_leaves
                .iter()
                .all(|l| l.status == ApprovalStatus::Rejected);
        if absent && policy.no_punches_deficit && known.contains(&date) {
            status = DayStatus::Done(DayOutcome::Complete(absent_day(policy)));
        }

        let mut issue = |kind| {
            if !summary.issues.contains(&Issue { date, kind }) {
                summary.issues.push(Issue { date, kind });
            }
        };
        let statuses = day_punches
            .iter()
            .map(|p| p.status)
            .chain(day_leaves.iter().map(|l| l.status));
        for s in statuses {
            match s {
                ApprovalStatus::Pending => issue(IssueKind::PendingRequest),
                ApprovalStatus::Rejected => issue(IssueKind::RejectedRequest),
                ApprovalStatus::Approved => {}
            }
        }
        if has_duplicate_leave(&day_leaves) {
            issue(IssueKind::DuplicateLeave);
        }
        if absent {
            issue(IssueKind::NoPunches);
        }
        match status {
            DayStatus::Off if day_punches.iter().any(counts) => issue(IssueKind::WorkOnDayOff),
            // Sick leave and the women's day don't use the quota.
            DayStatus::DailyLeave
                if !day_leaves.iter().any(|l| is_whole_day(l, LeaveKind::Daily)) => {}
            DayStatus::DailyLeave => summary.leave_used += policy.daily_leave,
            DayStatus::Done(DayOutcome::Complete(b)) => {
                summary.balance += b.result;
                summary.leave_used += b.leave;
            }
            DayStatus::Done(DayOutcome::Incomplete(reason)) => issue(match reason {
                IncompleteReason::NoPunches => IssueKind::NoPunches,
                IncompleteReason::UnpairedPunch => IssueKind::UnpairedPunch,
                IncompleteReason::InvalidLeave => IssueKind::InvalidLeave,
            }),
            _ => {}
        }
        summary.days.push(DayEval { date, kind, status });
    }
    summary
}

/// A work day with nothing at all: every term is zero, so the result is the whole `required`.
fn absent_day(policy: &Policy) -> DayBreakdown {
    DayBreakdown {
        presence: Minutes::ZERO,
        leave: Minutes::ZERO,
        late: Minutes::ZERO,
        early: Minutes::ZERO,
        worked: Minutes::ZERO,
        outside: Minutes::ZERO,
        bridged: Minutes::ZERO,
        doubled: Minutes::ZERO,
        deficit: policy.required,
        result: policy.required,
    }
}

/// Two leaves of the same kind and times on one day: the new system filed one request twice
/// when a submission hiccuped. The day counts it once; the user is told (asked 1405/09/11).
fn has_duplicate_leave(leaves: &[&Leave]) -> bool {
    let mut seen: Vec<(&Leave, Option<(Minutes, Minutes)>)> = Vec::new();
    for l in leaves
        .iter()
        .filter(|l| l.status != ApprovalStatus::Rejected)
    {
        let times = l.as_hourly().map(|h| (h.start, h.end));
        if seen.iter().any(|(k, t)| k.kind == l.kind && *t == times) {
            return true;
        }
        seen.push((l, times));
    }
    false
}

/// A whole-day leave of `kind` that counts (not rejected).
fn is_whole_day(l: &Leave, kind: LeaveKind) -> bool {
    l.kind == kind && l.status != ApprovalStatus::Rejected
}

fn counts(p: &Punch) -> bool {
    p.status != ApprovalStatus::Rejected
}

fn evaluate_day(
    policy: &Policy,
    kind: DayKind,
    date: Date,
    today: Date,
    punches: &[Punch],
    leaves: &[&Leave],
) -> DayStatus {
    if matches!(kind, DayKind::Weekend | DayKind::Holiday) {
        return DayStatus::Off;
    }
    if date > today {
        return DayStatus::Future;
    }
    // Daily, sick or the women's day: result 0 whatever the punches.
    let daily = leaves
        .iter()
        .any(|l| l.kind.is_whole_day() && l.status != ApprovalStatus::Rejected);
    if daily {
        return DayStatus::DailyLeave;
    }
    if date == today {
        if !punches.iter().any(counts) {
            return DayStatus::Future;
        }
        if crate::open_entry(punches).is_some() {
            return DayStatus::InProgress;
        }
    }
    let hourly: Vec<HourlyLeave> = leaves.iter().filter_map(|l| l.as_hourly()).collect();
    DayStatus::Done(compute_day(policy, punches, &hourly))
}
