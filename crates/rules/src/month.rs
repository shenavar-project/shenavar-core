//! Classifying calendar days and evaluating a whole month.

use domain::{ApprovalStatus, Date, DateRange, HourlyLeave, Leave, LeaveKind, Minutes, Punch};

use domain::PunchKind;

use crate::{
    DayBreakdown, DayOutcome, IncompleteReason, Policy, compute_day, count_problem_day, long_gaps,
};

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
    /// What the balance counts for a past day in place of its own figure (asked 1405/09/25): with
    /// a punch that doesn't pair or a leave that doesn't fit (`Incomplete(UnpairedPunch |
    /// InvalidLeave)`), what the day does have (`count_problem_day`); with a `LateEntry` while
    /// `Policy::late_entry_absent`, the whole `required` (`absent_day`). `None` on every other day.
    pub counted: Option<DayBreakdown>,
    /// `counted` is the whole day because the entry came after the core start with no leave
    /// reaching it (`IssueKind::LateEntry` on a past day, `Policy::late_entry_absent`).
    pub late_absent: bool,
    /// The user left the day out of the balance (`MonthSummary::skip`): its work and its required
    /// time both.
    pub skipped: bool,
}

impl DayEval {
    /// The breakdown the balance counted for this day: `counted`, else a complete day's own.
    /// `None` for a day outside the balance (off, ahead, today unfinished, a whole-day leave, a
    /// day not synced, one the user left out).
    pub fn figure(&self) -> Option<DayBreakdown> {
        if self.skipped {
            return None;
        }
        self.counted.or(match self.status {
            DayStatus::Done(DayOutcome::Complete(b)) => Some(b),
            _ => None,
        })
    }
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
    /// The day's first entry is after `Policy::core_start`: such a day needs a leave (asked
    /// 1405/09/25, "if we come to the office after 10:00, we should take a day off no matter
    /// what"). An hourly leave reaching the entry clears it, one ending before it doesn't; a
    /// whole-day leave does. While `Policy::late_entry_absent`, a past such day counts the whole
    /// `required` until then (`DayEval::counted`).
    LateEntry,
    /// A break longer than `Policy::gap_free` within the floating hours with no hourly leave over
    /// it (`long_gaps`): it needs a leave (asked 1405/09/25). Only a warning, while
    /// `Policy::gap_needs_leave`: the gap is deducted in full either way.
    LongGap,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Issue {
    pub date: Date,
    pub kind: IssueKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MonthSummary {
    pub days: Vec<DayEval>,
    /// Signed sum of each day's `DayEval::figure` (complete days and past problem days);
    /// positive = deficit.
    pub balance: Minutes,
    /// Hourly leave on the days counted plus `daily_leave` per full-day leave.
    pub leave_used: Minutes,
    pub issues: Vec<Issue>,
}

impl MonthSummary {
    /// Leaves `dates` out of the balance, as the user asked for them: neither their work nor their
    /// required time counts. The days' own figures, issues and leave stay as they are, for the
    /// system still has them.
    pub fn skip(&mut self, dates: &[Date]) {
        for d in self.days.iter_mut().filter(|d| dates.contains(&d.date)) {
            if let Some(b) = d.figure() {
                self.balance = self.balance - b.result;
            }
            d.skipped = true;
        }
    }
}

pub fn classify(policy: &Policy, date: Date, holidays: &[Date]) -> DayKind {
    let weekday = date.weekday();
    if holidays.contains(&date) {
        DayKind::Holiday
    } else if !policy.work_days.contains(&weekday) {
        DayKind::Weekend
    } else if policy.telework_days.contains(&weekday) && !policy.office_dates.contains(&date) {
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
        // A past day with a problem counts what it does have; today may still be completed.
        let mut counted = match status {
            DayStatus::Done(DayOutcome::Incomplete(
                IncompleteReason::UnpairedPunch | IncompleteReason::InvalidLeave,
            )) if date < today => {
                let hourly: Vec<HourlyLeave> =
                    day_leaves.iter().filter_map(|l| l.as_hourly()).collect();
                count_problem_day(policy, &day_punches, &hourly)
            }
            _ => None,
        };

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
            DayStatus::Done(DayOutcome::Incomplete(reason)) => issue(match reason {
                IncompleteReason::NoPunches => IssueKind::NoPunches,
                IncompleteReason::UnpairedPunch => IssueKind::UnpairedPunch,
                IncompleteReason::InvalidLeave => IssueKind::InvalidLeave,
            }),
            _ => {}
        }
        // The hourly leave the day uses, filed whatever the balance takes for the day.
        let leave = match status {
            DayStatus::Done(DayOutcome::Complete(b)) => b.leave,
            _ => counted.map_or(Minutes::ZERO, |b| b.leave),
        };
        let mut late_absent = false;
        if late_entry(policy, kind, &status, &day_punches, &day_leaves) {
            issue(IssueKind::LateEntry);
            // The day needs a leave: until one is filed it counts as absent (asked 1405/09/25).
            // Today may still get its leave, so only a past day.
            if policy.late_entry_absent && date < today {
                counted = Some(absent_day(policy));
                late_absent = true;
            }
        }
        if policy.gap_needs_leave && works_on(kind, &status) {
            let hourly: Vec<HourlyLeave> =
                day_leaves.iter().filter_map(|l| l.as_hourly()).collect();
            if !long_gaps(policy, &day_punches, &hourly).is_empty() {
                issue(IssueKind::LongGap);
            }
        }
        let eval = DayEval {
            date,
            kind,
            status,
            counted,
            late_absent,
            skipped: false,
        };
        if let Some(b) = eval.figure() {
            summary.balance += b.result;
            summary.leave_used += leave;
        }
        summary.days.push(eval);
    }
    summary
}

/// A work or remote day, not a whole-day leave, whose first entry (the earliest In that counts, a
/// mission's start included) is after the core start, with no hourly leave reaching it. Days
/// ahead are `Future`, so never.
///
/// An hourly leave (not rejected) that starts before the entry and ends at it, or later, clears it;
/// one that ends before the entry doesn't (asked 1405/09/25: "if the day-off is the exact time
/// that user enters, the problem goes away, but if it's before that, it has a problem").
fn late_entry(
    policy: &Policy,
    kind: DayKind,
    status: &DayStatus,
    punches: &[Punch],
    leaves: &[&Leave],
) -> bool {
    let Some(first) = punches
        .iter()
        .filter(|p| counts(p) && p.kind == PunchKind::In)
        .map(|p| p.at)
        .min()
    else {
        return false;
    };
    let reached = leaves
        .iter()
        .filter(|l| l.status != ApprovalStatus::Rejected)
        .filter_map(|l| l.as_hourly())
        .any(|l| l.start < first && l.end >= first);
    works_on(kind, status) && first > policy.core_start && !reached
}

/// A work or remote day up to today that isn't a whole-day leave: one whose punches may need a
/// leave (`LateEntry`, `LongGap`).
fn works_on(kind: DayKind, status: &DayStatus) -> bool {
    matches!(kind, DayKind::Work | DayKind::Telework)
        && !matches!(
            status,
            DayStatus::DailyLeave | DayStatus::Future | DayStatus::Off
        )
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
