//! `domain` / `rules` values → `dto` values. One-way: the UI never sends these back.

use domain::{ApprovalStatus, Leave, Punch};
use rules::{DayBreakdown, DayOutcome, DayStatus, IncompleteReason, IssueKind};

pub fn approval(s: ApprovalStatus) -> dto::Approval {
    match s {
        ApprovalStatus::Pending => dto::Approval::Pending,
        ApprovalStatus::Approved => dto::Approval::Approved,
        ApprovalStatus::Rejected => dto::Approval::Rejected,
    }
}

pub fn day_kind(k: rules::DayKind) -> dto::DayKind {
    match k {
        rules::DayKind::Work => dto::DayKind::Work,
        rules::DayKind::Telework => dto::DayKind::Telework,
        rules::DayKind::Weekend => dto::DayKind::Weekend,
        rules::DayKind::Holiday => dto::DayKind::Holiday,
    }
}

pub fn punch_kind(k: domain::PunchKind) -> dto::PunchKind {
    match k {
        domain::PunchKind::In => dto::PunchKind::In,
        domain::PunchKind::Out => dto::PunchKind::Out,
    }
}

/// The other way, for a request the UI asks about (`build::preview_requests`).
pub fn domain_punch_kind(k: dto::PunchKind) -> domain::PunchKind {
    match k {
        dto::PunchKind::In => domain::PunchKind::In,
        dto::PunchKind::Out => domain::PunchKind::Out,
    }
}

pub fn punch(p: &Punch) -> dto::PunchDto {
    dto::PunchDto {
        at: p.at,
        kind: punch_kind(p.kind),
        status: approval(p.status),
        source: match p.source {
            domain::PunchSource::Device => dto::PunchSource::Device,
            domain::PunchSource::Manual => dto::PunchSource::Manual,
            domain::PunchSource::Unlisted => dto::PunchSource::Unlisted,
            domain::PunchSource::Mission => dto::PunchSource::Mission,
        },
    }
}

pub fn leave(l: &Leave) -> dto::LeaveDto {
    dto::LeaveDto {
        id: l.id.clone(),
        date: l.date,
        jalali: l.date.jalali(),
        kind: match l.kind {
            domain::LeaveKind::Hourly { start, end } => dto::LeaveKind::Hourly { start, end },
            domain::LeaveKind::Daily => dto::LeaveKind::Daily,
            domain::LeaveKind::Sick => dto::LeaveKind::Sick,
            domain::LeaveKind::Women => dto::LeaveKind::Women,
            domain::LeaveKind::Unpaid => dto::LeaveKind::Unpaid,
        },
        status: approval(l.status),
    }
}

pub fn breakdown(b: &DayBreakdown) -> dto::Breakdown {
    dto::Breakdown {
        presence: b.presence,
        leave: b.leave,
        late: b.late,
        early: b.early,
        worked: b.worked,
        result: b.result,
        outside: b.outside,
        bridged: b.bridged,
        doubled: b.doubled,
        deficit: b.deficit,
    }
}

pub fn reason(r: IncompleteReason) -> dto::IncompleteReason {
    match r {
        IncompleteReason::NoPunches => dto::IncompleteReason::NoPunches,
        IncompleteReason::UnpairedPunch => dto::IncompleteReason::UnpairedPunch,
        IncompleteReason::InvalidLeave => dto::IncompleteReason::InvalidLeave,
    }
}

pub fn day_state(s: &DayStatus) -> dto::DayState {
    match s {
        DayStatus::Future => dto::DayState::Future,
        DayStatus::InProgress => dto::DayState::InProgress,
        DayStatus::Off => dto::DayState::Off,
        DayStatus::DailyLeave => dto::DayState::DailyLeave,
        DayStatus::Done(DayOutcome::Complete(b)) => dto::DayState::Complete {
            breakdown: breakdown(b),
            counted: None,
        },
        DayStatus::Done(DayOutcome::Incomplete(r)) => dto::DayState::Incomplete {
            reason: reason(*r),
            counted: None,
        },
    }
}

/// A day of `evaluate_month` as the screens get it: its state, and on a past problem day (an
/// incomplete one, or one entered after the core start) what the balance counted for it.
pub fn day_eval_state(e: &rules::DayEval) -> dto::DayState {
    let counted = e.counted.as_ref().map(breakdown);
    match day_state(&e.status) {
        dto::DayState::Incomplete { reason, .. } => dto::DayState::Incomplete { reason, counted },
        dto::DayState::Complete { breakdown, .. } => dto::DayState::Complete { breakdown, counted },
        other => other,
    }
}

/// A request as the user confirmed it → what the provider sends. `None` for one this build
/// doesn't know (a newer UI).
pub fn request(r: &dto::RequestDto) -> Option<provider::Request> {
    use dto::RequestDto as R;
    let kind = |k: dto::PunchKind| match k {
        dto::PunchKind::In => domain::PunchKind::In,
        dto::PunchKind::Out => domain::PunchKind::Out,
    };
    Some(match r.clone() {
        R::ManualPunch {
            date,
            at,
            kind: k,
            note,
        } => provider::Request::ManualPunch {
            date,
            at,
            kind: kind(k),
            note,
            // `AppCore::submit` puts the configured reason here.
            reason: String::new(),
        },
        R::HourlyLeave {
            date,
            start,
            end,
            note,
        } => provider::Request::HourlyLeave {
            date,
            start,
            end,
            note,
        },
        R::DailyLeave { date, until, note } => provider::Request::DailyLeave { date, until, note },
        R::SickLeave { date, until, note } => provider::Request::SickLeave { date, until, note },
        R::WomenLeave { date, until, note } => provider::Request::WomenLeave { date, until, note },
        R::OvertimePermit {
            date,
            start,
            end,
            note,
        } => provider::Request::OvertimePermit {
            date,
            start,
            end,
            note,
        },
        R::UnpaidLeave {
            date,
            until,
            note,
            sick,
        } => provider::Request::UnpaidLeave {
            date,
            until,
            note,
            sick,
        },
        R::Mission {
            date,
            start,
            end,
            note,
        } => provider::Request::Mission {
            date,
            start,
            end,
            note,
        },
        R::Edit { old, new } => provider::Request::Edit {
            old: withdrawal(&old)?,
            new: Box::new(request(&new)?),
        },
        // Withdrawals aren't filed: `AppCore::submit_dto` withdraws them.
        R::WithdrawPunch { .. }
        | R::WithdrawLeave { .. }
        | R::WithdrawMission { .. }
        | R::Unknown => return None,
    })
}

/// A pending request named for withdrawal or edit → the provider's.
pub fn withdrawal(w: &dto::WithdrawalDto) -> Option<provider::Withdrawal> {
    use dto::WithdrawalDto as W;
    let kind = |k: dto::PunchKind| match k {
        dto::PunchKind::In => domain::PunchKind::In,
        dto::PunchKind::Out => domain::PunchKind::Out,
    };
    Some(match w.clone() {
        W::Punch { date, at, kind: k } => provider::Withdrawal::Punch {
            date,
            at,
            kind: kind(k),
        },
        W::Leave { id, date } => provider::Withdrawal::Leave { id, date },
        W::Mission { date, start, end } => provider::Withdrawal::Mission { date, start, end },
        W::Unknown => return None,
    })
}

/// The withdrawal a `RequestDto` names, if it is one.
pub fn request_withdrawal(r: &dto::RequestDto) -> Option<provider::Withdrawal> {
    use dto::RequestDto as R;
    match r {
        R::WithdrawPunch { date, at, kind } => Some(provider::Withdrawal::Punch {
            date: *date,
            at: *at,
            kind: match kind {
                dto::PunchKind::In => domain::PunchKind::In,
                dto::PunchKind::Out => domain::PunchKind::Out,
            },
        }),
        R::WithdrawLeave { id, date, .. } => Some(provider::Withdrawal::Leave {
            id: id.clone(),
            date: *date,
        }),
        R::WithdrawMission { date, start, end } => Some(provider::Withdrawal::Mission {
            date: *date,
            start: *start,
            end: *end,
        }),
        _ => None,
    }
}

/// A kind of leave the system files, as the UI's `kind=` names it.
pub fn leave_type(t: &provider::LeaveType) -> dto::LeaveTypeDto {
    use provider::LeaveSort as S;
    dto::LeaveTypeDto {
        kind: match t.sort {
            S::Hourly => "hourly",
            S::Daily => "daily",
            S::Sick => "sick",
            S::Women => "women",
            S::UnpaidSick => "unpaid_sick",
            S::Unpaid => "unpaid",
        }
        .into(),
        name: t.name.clone(),
    }
}

pub fn issue_kind(k: IssueKind) -> dto::IssueKind {
    match k {
        IssueKind::UnpairedPunch => dto::IssueKind::UnpairedPunch,
        IssueKind::NoPunches => dto::IssueKind::NoPunches,
        IssueKind::InvalidLeave => dto::IssueKind::InvalidLeave,
        IssueKind::WorkOnDayOff => dto::IssueKind::WorkOnDayOff,
        IssueKind::PendingRequest => dto::IssueKind::PendingRequest,
        IssueKind::RejectedRequest => dto::IssueKind::RejectedRequest,
        IssueKind::DuplicateLeave => dto::IssueKind::DuplicateLeave,
        IssueKind::LateEntry => dto::IssueKind::LateEntry,
        IssueKind::LongGap => dto::IssueKind::LongGap,
    }
}

/// The rules Settings can change, as `p` has them.
pub fn rule_set(p: &rules::Policy) -> dto::RuleSetDto {
    dto::RuleSetDto {
        fixed_shortage_double: p.fixed_shortage_double,
        required: p.required,
        work_days: p.work_days.clone(),
        float_start: p.float_start,
        core_start: p.core_start,
        core_end: p.core_end,
        float_end: p.float_end,
        count_from: p.count_from,
        count_until: p.count_until,
        evening_leave_enabled: p.evening_leave_enabled,
        core_double: p.core_double,
        daily_leave: p.daily_leave,
        no_punches_deficit: p.no_punches_deficit,
        women_days_per_period: p.women_days_per_period,
        sick_days_per_year: p.sick_days_per_year,
        gap_free: p.gap_free,
        hourly_leave_max: p.hourly_leave_max,
        late_entry_absent: p.late_entry_absent,
        gap_needs_leave: p.gap_needs_leave,
    }
}

/// `base` with the rules of `r` in their place (the rest, like telework days, kept).
pub fn with_rule_set(base: &rules::Policy, r: &dto::RuleSetDto) -> rules::Policy {
    rules::Policy {
        required: r.required,
        work_days: r.work_days.clone(),
        float_start: r.float_start,
        core_start: r.core_start,
        core_end: r.core_end,
        float_end: r.float_end,
        count_from: r.count_from,
        count_until: r.count_until,
        evening_leave_enabled: r.evening_leave_enabled,
        core_double: r.core_double,
        fixed_shortage_double: r.fixed_shortage_double,
        daily_leave: r.daily_leave,
        no_punches_deficit: r.no_punches_deficit,
        women_days_per_period: r.women_days_per_period,
        sick_days_per_year: r.sick_days_per_year,
        gap_free: r.gap_free,
        hourly_leave_max: r.hourly_leave_max,
        late_entry_absent: r.late_entry_absent,
        gap_needs_leave: r.gap_needs_leave,
        ..base.clone()
    }
}

pub fn policy(p: &rules::Policy) -> dto::PolicyBounds {
    dto::PolicyBounds {
        required: p.required,
        float_start: p.float_start,
        core_start: p.core_start,
        core_end: p.core_end,
        float_end: p.float_end,
        evening_leave_enabled: p.evening_leave_enabled,
        core_double: p.core_double,
        daily_leave: p.daily_leave,
        no_punches_deficit: p.no_punches_deficit,
        count_from: p.count_from,
        count_until: p.count_until,
        women_days_per_period: p.women_days_per_period,
        sick_days_per_year: p.sick_days_per_year,
        gap_free: p.gap_free,
        hourly_leave_max: p.hourly_leave_max,
        late_entry_absent: p.late_entry_absent,
        gap_needs_leave: p.gap_needs_leave,
    }
}
