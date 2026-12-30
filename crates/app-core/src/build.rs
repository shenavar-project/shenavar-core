//! Pure DTO builders: cached punches and leaves in, screen data out.
//!
//! Nothing here reads a clock, a file or the network. `today` and `now` come from the caller
//! (the mock server has its own fake clock), and so do the holidays and the range, so the
//! open questions (pay period vs Jalali month, where holidays come from) are the caller's choice.

use domain::HourlyLeave;
use domain::{
    ApprovalStatus, Date, DateRange, Leave, LeaveKind, Minutes, Punch, PunchKind, PunchSource,
    Weekday,
};
use dto::{
    DayDetailDto, DaySummary, ExampleDto, ExitState, HelpDto, IssueDto, IssuesDto, LeaveBalance,
    LeavesDto, MonthDto, SystemDay, TimeNote, TodayDto, Totals,
};
use rules::{DayOutcome, DayStatus, MonthSummary, Policy};

use crate::convert;

/// The work days a device's punches may take to reach the system before an empty office day counts
/// as one with no punches ([`Inputs::waiting`]).
const ARRIVES_WITHIN: usize = 2;

/// Everything a builder reads.
#[derive(Debug, Clone, Copy)]
pub struct Inputs<'a> {
    /// With the user's remote weekdays as `telework_days`.
    pub policy: &'a Policy,
    /// The system's punches. May cover more days than asked for; builders filter.
    pub punches: &'a [Punch],
    /// Times the user noted in Shenavar (`Store::noted`). A day counts them only when it can
    /// have them (`can_note`) and the system has no punch for it (`uses_noted`).
    pub noted: &'a [Punch],
    pub leaves: &'a [Leave],
    pub holidays: &'a [Date],
    /// The days whose punches were fetched and whose work calendar is cached: only there does a
    /// work day with no punches cost the whole day (`rules::evaluate_month`).
    pub known: &'a [Date],
    /// Periods run from this day of one Jalali month to the day before it in the next
    /// (`DateRange::period`); 1 = the Jalali month.
    pub period_start_day: u8,
    /// One-off remote (telework) days, besides the policy's telework weekdays. The formula is
    /// the same; they are marked, and can have noted times.
    pub remote_dates: &'a [Date],
    /// The days the user left out of the balance (`rules::MonthSummary::skip`).
    pub skipped: &'a [Date],
    /// The days with a note of the user's, to mark them.
    pub note_dates: &'a [Date],
    pub today: Date,
    /// Clock time "now", minutes since midnight.
    pub now: Minutes,
}

impl Inputs<'_> {
    /// The rules over `range`, with noted times standing in for the system's punches where
    /// they count, and one-off remote dates marked.
    pub(crate) fn evaluate(&self, range: DateRange) -> MonthSummary {
        // A day whose punches may still be on their way is no deficit yet: read like one that was
        // never fetched, and no problem either.
        let waiting: Vec<Date> = range.days().filter(|&d| self.waiting(d)).collect();
        let known: Vec<Date> = self
            .known
            .iter()
            .copied()
            .filter(|d| !waiting.contains(d))
            .collect();
        let mut summary = rules::evaluate_month(
            self.policy,
            range,
            &self.counted(),
            self.leaves,
            self.today,
            self.holidays,
            &known,
        );
        summary
            .issues
            .retain(|i| i.kind != rules::IssueKind::NoPunches || !waiting.contains(&i.date));
        for d in &mut summary.days {
            if d.kind == rules::DayKind::Work && self.remote_dates.contains(&d.date) {
                d.kind = rules::DayKind::Telework;
            }
        }
        summary.skip(self.skipped);
        summary
    }

    /// The system's punches, plus the noted times that fill a missing side (a system punch of the
    /// same kind wins). Noted times count as given (approved): they are the user's own record.
    pub(crate) fn counted(&self) -> Vec<Punch> {
        let mut all = self.punches.to_vec();
        all.extend(
            self.noted
                .iter()
                .filter(|p| self.note_counts(p))
                .map(|p| Punch {
                    status: ApprovalStatus::Approved,
                    source: PunchSource::Manual,
                    ..*p
                }),
        );
        all
    }

    /// The device's punches for `date` may still be on their way («در راه»): they reach the system
    /// a day late, so an office day with nothing at all in it (no punch, leave or noted time) waits
    /// until `ARRIVES_WITHIN` more work days have gone by. A remote day has no device to wait for.
    pub fn waiting(&self, date: Date) -> bool {
        date < self.today
            && self.is_work(date)
            && !self.is_remote(date)
            && !self.in_system(date)
            && !self.noted.iter().any(|p| p.date == date)
            && !self
                .leaves
                .iter()
                .any(|l| l.date == date && l.status != ApprovalStatus::Rejected)
            && !self.arrived_by_now(date)
    }

    /// Two work days have gone by since `date`: what the device had of it would be here.
    pub(crate) fn arrived_by_now(&self, date: Date) -> bool {
        // Ten days hold two work days whatever the holidays; a longer gap isn't a late device.
        (1..=10)
            .map(|n| date.add_days(n))
            .take_while(|&d| d < self.today)
            .filter(|&d| self.is_work(d))
            .count()
            >= ARRIVES_WITHIN
    }

    fn is_work(&self, date: Date) -> bool {
        matches!(
            rules::classify(self.policy, date, self.holidays),
            rules::DayKind::Work | rules::DayKind::Telework
        )
    }

    /// A remote day: a telework weekday, or a one-off remote date on a work day.
    pub fn is_remote(&self, date: Date) -> bool {
        match rules::classify(self.policy, date, self.holidays) {
            rules::DayKind::Telework => true,
            rules::DayKind::Work => self.remote_dates.contains(&date),
            _ => false,
        }
    }

    /// Times can be noted for any day up to today: the device's punches reach the system a day
    /// late, a remote day is away from it, and a past day's missing punch can be written down
    /// here. A system punch of the same kind wins; a note fills only the missing side.
    pub fn can_note(&self, date: Date) -> bool {
        date <= self.today
    }

    /// The system has a (non-rejected) punch of `kind` for `date`.
    pub(crate) fn has_system(&self, date: Date, kind: PunchKind) -> bool {
        self.punches
            .iter()
            .any(|p| p.date == date && p.kind == kind && p.status != ApprovalStatus::Rejected)
    }

    /// The system's first (non-rejected) arrival on `date`.
    pub(crate) fn system_arrival(&self, date: Date) -> Option<Minutes> {
        self.punches
            .iter()
            .filter(|p| {
                p.date == date && p.kind == PunchKind::In && p.status != ApprovalStatus::Rejected
            })
            .map(|p| p.at)
            .min()
    }

    /// The system has any (non-rejected) punch for `date`.
    pub(crate) fn in_system(&self, date: Date) -> bool {
        self.has_system(date, PunchKind::In) || self.has_system(date, PunchKind::Out)
    }

    /// The system already has both entry and exit, so a note can't fill anything.
    pub(crate) fn system_complete(&self, date: Date) -> bool {
        self.has_system(date, PunchKind::In) && self.has_system(date, PunchKind::Out)
    }

    /// This noted punch fills a missing side (the system has no punch of this kind). On
    /// today, notes don't mix with system punches (the device may still send them).
    fn note_counts(&self, p: &Punch) -> bool {
        self.can_note(p.date)
            && !self.has_system(p.date, p.kind)
            && (p.date < self.today || !self.in_system(p.date))
    }

    /// `date` is computed from at least one noted time that fills a missing side.
    pub fn uses_noted(&self, date: Date) -> bool {
        self.noted
            .iter()
            .any(|p| p.date == date && self.note_counts(p))
    }

    fn noted_on(&self, date: Date, kind: PunchKind) -> Option<Minutes> {
        self.noted
            .iter()
            .find(|p| p.date == date && p.kind == kind)
            .map(|p| p.at)
    }

    /// A remote day noted here that the system doesn't have yet: a past one, or today once the
    /// departure is noted.
    pub fn remote_not_entered(&self, date: Date) -> bool {
        self.is_remote(date)
            && !self.in_system(date)
            && self.uses_noted(date)
            && (date < self.today || self.noted_on(date, PunchKind::Out).is_some())
    }

    /// The times noted on `date` that the system has no (non-rejected) punch of the same kind for.
    fn noted_only_here(&self, date: Date) -> Vec<Punch> {
        let mut all: Vec<Punch> = self
            .noted
            .iter()
            .filter(|p| p.date == date && self.can_note(date) && !self.has_system(date, p.kind))
            .copied()
            .collect();
        all.sort_by_key(|p| p.at);
        all
    }

    /// A work day with a time noted here that was neither sent nor punched by the device yet: a past
    /// one, or today once the departure is noted. A remote day with nothing in the system has its own
    /// problem (`remote_not_entered`).
    pub fn noted_not_entered(&self, date: Date) -> bool {
        let noted = self.noted_only_here(date);
        !noted.is_empty()
            && self.is_work(date)
            && !self.remote_not_entered(date)
            && (date < self.today || noted.iter().any(|p| p.kind == PunchKind::Out))
    }

    fn punches_on(&self, date: Date) -> Vec<Punch> {
        let mut v: Vec<Punch> = self
            .punches
            .iter()
            .filter(|p| p.date == date)
            .copied()
            .collect();
        v.sort_by_key(|p| p.at);
        v
    }

    fn leaves_on(&self, date: Date) -> Vec<&Leave> {
        self.leaves.iter().filter(|l| l.date == date).collect()
    }

    /// A non-rejected input on `date` is still pending.
    fn provisional(&self, date: Date) -> bool {
        self.punches
            .iter()
            .filter(|p| p.date == date)
            .map(|p| p.status)
            .chain(
                self.leaves
                    .iter()
                    .filter(|l| l.date == date)
                    .map(|l| l.status),
            )
            .any(|s| s == ApprovalStatus::Pending)
    }
}

pub fn totals(summary: &MonthSummary) -> Totals {
    let mut t = Totals {
        balance: summary.balance,
        leave_used: summary.leave_used,
        counted_days: 0,
        incomplete_days: 0,
        deficit_days: 0,
        overtime_days: 0,
        gross_deficit: Minutes::ZERO,
        gross_overtime: Minutes::ZERO,
        core_penalty: Minutes::ZERO,
    };
    for d in &summary.days {
        if matches!(d.status, DayStatus::Done(DayOutcome::Incomplete(_))) {
            t.incomplete_days += 1;
        }
        // Complete days and past problem days: what the balance summed.
        if let Some(b) = d.figure() {
            t.counted_days += 1;
            t.core_penalty += b.late + b.early;
            if b.result > Minutes::ZERO {
                t.deficit_days += 1;
                t.gross_deficit += b.result;
            } else if b.result < Minutes::ZERO {
                t.overtime_days += 1;
                t.gross_overtime += -b.result;
            }
        }
    }
    t
}

/// The punches of `date` in `punches` (rejected ones already out) that don't pair, for the screens.
fn unpaired_on(punches: &[Punch], date: Date) -> Vec<dto::PunchDto> {
    let day: Vec<Punch> = punches.iter().filter(|p| p.date == date).copied().collect();
    rules::unpaired(&day).iter().map(convert::punch).collect()
}

/// The breaks of `date` that need a leave (`rules::long_gaps`), for the screens.
fn gaps_on(policy: &Policy, punches: &[Punch], leaves: &[Leave], date: Date) -> Vec<dto::SpanDto> {
    let day: Vec<Punch> = punches.iter().filter(|p| p.date == date).copied().collect();
    let hourly: Vec<HourlyLeave> = leaves
        .iter()
        .filter(|l| l.date == date)
        .filter_map(Leave::as_hourly)
        .collect();
    rules::long_gaps(policy, &day, &hourly)
        .into_iter()
        .map(|(start, end)| dto::SpanDto { start, end })
        .collect()
}

fn summaries(i: &Inputs, summary: &MonthSummary) -> Vec<DaySummary> {
    let counted: Vec<Punch> = i
        .counted()
        .into_iter()
        .filter(|p| p.status != ApprovalStatus::Rejected)
        .collect();
    let first = |date: Date, kind: PunchKind| {
        let times = counted
            .iter()
            .filter(|p| p.date == date && p.kind == kind)
            .map(|p| p.at);
        match kind {
            PunchKind::In => times.min(),
            PunchKind::Out => times.max(),
        }
    };
    summary
        .days
        .iter()
        .map(|e| DaySummary {
            date: e.date,
            jalali: e.date.jalali(),
            weekday: e.date.weekday(),
            kind: convert::day_kind(e.kind),
            state: convert::day_eval_state(e),
            is_today: e.date == i.today,
            provisional: i.provisional(e.date),
            issues: summary
                .issues
                .iter()
                .filter(|x| x.date == e.date)
                .map(|x| convert::issue_kind(x.kind))
                .chain(
                    i.remote_not_entered(e.date)
                        .then_some(dto::IssueKind::RemoteNotEntered),
                )
                .chain(
                    i.noted_not_entered(e.date)
                        .then_some(dto::IssueKind::NotedNotEntered),
                )
                .collect(),
            noted: i.uses_noted(e.date),
            first_in: first(e.date, PunchKind::In),
            last_out: first(e.date, PunchKind::Out),
            unpaired: unpaired_on(&counted, e.date),
            holiday: matches!(e.kind, rules::DayKind::Holiday | rules::DayKind::Weekend)
                .then(|| domain::holidays::name(e.date))
                .flatten(),
            leave: matches!(e.status, DayStatus::DailyLeave)
                .then(|| whole_day_kind(i.leaves, e.date))
                .flatten(),
            late_absent: e.late_absent,
            skipped: e.skipped,
            has_note: i.note_dates.contains(&e.date),
            waiting: i.waiting(e.date),
            running: None,
        })
        .collect()
}

/// The kind of the whole-day leave that makes `date` a leave day (not a refused one; an
/// approved one before a pending one), to name it on screens.
fn whole_day_kind(leaves: &[Leave], date: Date) -> Option<dto::LeaveKind> {
    leaves
        .iter()
        .filter(|l| l.date == date && l.kind.is_whole_day() && l.status != ApprovalStatus::Rejected)
        .min_by_key(|l| l.status != ApprovalStatus::Approved)
        .map(|l| convert::leave(l).kind)
}

/// The official holidays in `range`, on policy work weekdays (weekends are off anyway).
/// `calendar` is the cached server work calendar, `(date, workday)`, as wide as is cached.
///
/// The server's calendar is the truth up to the last holiday entered in it: HR enters them as
/// the year goes (1405's calendar, read in Mehr, marked none after Shahrivar), and also closes
/// the office on days no list has (1405/04/13–16). After that day, and where no calendar was
/// read, the built-in list (`domain::holidays`) fills in.
pub fn holidays(policy: &Policy, calendar: &[(Date, bool)], range: DateRange) -> Vec<Date> {
    let work = |d: Date| policy.work_days.contains(&d.weekday());
    let server: std::collections::HashMap<Date, bool> = calendar.iter().copied().collect();
    let entered = calendar
        .iter()
        .filter(|&&(d, workday)| !workday && work(d))
        .map(|&(d, _)| d)
        .max();
    range
        .days()
        .filter(|&d| work(d))
        .filter(|&d| match server.get(&d) {
            Some(&workday) if entered.is_some_and(|e| d <= e) => !workday,
            Some(false) => true,
            _ => domain::holidays::name(d).is_some(),
        })
        .collect()
}

/// The calendar and totals of period `month` of `year` (the Jalali month when
/// `period_start_day` is 1). `None` for an invalid month.
pub fn month(i: &Inputs, year: i32, month: u8) -> Option<MonthDto> {
    let range = DateRange::period(year, month, i.period_start_day)?;
    let summary = i.evaluate(range);
    let totals = totals(&summary);
    let ahead = days_ahead(i, &summary);
    let mut days = summaries(i, &summary);
    run(&summary, &mut days);
    Some(MonthDto {
        catch_up: catch_up(i, ahead.len() as u32, totals.balance),
        days_left: ahead.len() as u32,
        last_work_day: ahead.last().copied(),
        version: dto::DTO_VERSION,
        range,
        month: domain::JalaliDate {
            year,
            month,
            day: 1,
        },
        today: i.today,
        days,
        totals,
    })
}

/// Each day's `running`: the balance day by day, up to the last day with a figure.
fn run(summary: &MonthSummary, days: &mut [DaySummary]) {
    let Some(last) = summary.days.iter().rposition(|d| d.figure().is_some()) else {
        return;
    };
    let mut sum = Minutes::ZERO;
    for (e, d) in summary.days.iter().zip(days).take(last + 1) {
        if let Some(b) = e.figure() {
            sum += b.result;
        }
        d.running = Some(sum);
    }
}

/// The work days still ahead (today too, while not done) that have no leave booked and aren't left
/// out of the balance.
fn days_ahead(i: &Inputs, summary: &MonthSummary) -> Vec<Date> {
    let booked = |d: Date| {
        i.leaves
            .iter()
            .any(|l| l.date == d && l.status != ApprovalStatus::Rejected && l.kind.is_whole_day())
    };
    summary
        .days
        .iter()
        .filter(|d| {
            matches!(d.kind, rules::DayKind::Work | rules::DayKind::Telework)
                && matches!(d.status, DayStatus::Future | DayStatus::InProgress)
                && !d.skipped
                && !booked(d.date)
        })
        .map(|d| d.date)
        .collect()
}

/// The extra a day that clears a deficit `balance` by the period's end, over the `days_left`
/// (`days_ahead`).
fn catch_up(i: &Inputs, days_left: u32, balance: Minutes) -> Option<dto::CatchUp> {
    (balance > Minutes::ZERO && days_left > 0).then(|| {
        let per_day = Minutes((balance.0 + days_left as i32 - 1) / days_left as i32);
        dto::CatchUp {
            days_left,
            per_day,
            reachable: reachable(i.policy, per_day),
        }
    })
}

/// Whether a work day can count the required day and `per_day` more: presence counts only inside
/// `count_from`..`count_until` (the whole day when the policy has no window).
fn reachable(policy: &Policy, per_day: Minutes) -> bool {
    policy.required.0 + per_day.0 <= policy.count_until.0 - policy.count_from.0
}

/// One day with every formula term and the inputs behind it.
pub fn day_detail(i: &Inputs, date: Date, system: Option<SystemDay>) -> DayDetailDto {
    let summary = i.evaluate(DateRange {
        start: date,
        end: date,
    });
    let day = summaries(i, &summary).remove(0);
    let note_late = day.noted && !i.is_remote(date) && !i.in_system(date) && i.arrived_by_now(date);
    DayDetailDto {
        version: dto::DTO_VERSION,
        day,
        punches: i.punches_on(date).iter().map(convert::punch).collect(),
        leaves: i.leaves_on(date).into_iter().map(convert::leave).collect(),
        policy: convert::policy(i.policy),
        system,
        noted: i
            .noted
            .iter()
            .filter(|p| p.date == date)
            .map(convert::punch)
            .collect(),
        can_note: i.can_note(date),
        note_readonly: i.system_complete(date),
        // The caller puts the text and the period's balance in (`AppCore::day`).
        note: None,
        note_late,
        left_out: None,
    }
}

/// When to leave today, and how the day stands right now. Until the system has a punch for
/// today (device punches show up a day late), the arrival and departure the user typed stand in
/// for them: they drive the estimate, but never show as punches.
pub fn today(i: &Inputs) -> TodayDto {
    let date = i.today;
    let detail = day_detail(i, date, None);
    let counted_all = i.counted();
    let punches: Vec<Punch> = {
        let mut v: Vec<Punch> = counted_all
            .iter()
            .filter(|p| p.date == date)
            .copied()
            .collect();
        v.sort_by_key(|p| p.at);
        v
    };
    let leaves = i.leaves_on(date);
    let hourly: Vec<HourlyLeave> = leaves
        .iter()
        .filter(|l| l.status != ApprovalStatus::Rejected)
        .filter_map(|l| l.as_hourly())
        .collect();
    let counted: Vec<Punch> = punches
        .iter()
        .filter(|p| p.status != ApprovalStatus::Rejected)
        .copied()
        .collect();

    let mut if_out_now = None;
    let mut balance_exit = None;
    let exit = match detail.day.state {
        dto::DayState::Off => ExitState::DayOff,
        dto::DayState::DailyLeave => ExitState::DailyLeave,
        dto::DayState::Future => ExitState::NoPunchYet,
        dto::DayState::Complete { breakdown, .. } => ExitState::Done { breakdown },
        dto::DayState::Incomplete { reason, .. } => ExitState::Incomplete { reason },
        dto::DayState::InProgress => {
            let last = rules::open_entry(&counted).expect("in progress means an open entry");
            let mut trial = counted.clone();
            trial.push(Punch {
                at: i.now.max(last.at),
                kind: PunchKind::Out,
                status: ApprovalStatus::Pending,
                ..last
            });
            let now_outcome = rules::compute_day(i.policy, &trial, &hourly);
            if let DayOutcome::Complete(b) = now_outcome {
                if_out_now = Some(convert::breakdown(&b));
            }
            let evening_booked = hourly.iter().any(|l| l.end == i.policy.float_end);
            match rules::earliest_exit(i.policy, &counted, &hourly) {
                _ if evening_booked => ExitState::EveningLeaveBooked,
                Some(at) => ExitState::LeaveAt {
                    at,
                    in_minutes: at - i.now,
                },
                None => match now_outcome {
                    DayOutcome::Incomplete(r) => ExitState::Incomplete {
                        reason: convert::reason(r),
                    },
                    // Zero is past the window's end: say what leaving at its end leaves.
                    DayOutcome::Complete(_) => {
                        let until = i.policy.count_until;
                        let mut day = counted.clone();
                        day.push(Punch {
                            at: until.max(last.at),
                            kind: PunchKind::Out,
                            status: ApprovalStatus::Pending,
                            ..last
                        });
                        match rules::compute_day(i.policy, &day, &hourly) {
                            DayOutcome::Complete(b) => ExitState::OutOfReach {
                                until,
                                left: b.result,
                            },
                            DayOutcome::Incomplete(_) => ExitState::Unknown,
                        }
                    }
                },
            }
        }
        dto::DayState::Unknown => ExitState::Unknown,
    };

    let (py, pm) = date.period(i.period_start_day);
    let month_start = DateRange::period(py, pm, i.period_start_day).map_or(date, |r| r.start);
    let month_balance = if month_start < date {
        i.evaluate(DateRange {
            start: month_start,
            end: date.add_days(-1),
        })
        .balance
    } else {
        Minutes::ZERO
    };

    if matches!(exit, ExitState::LeaveAt { .. }) {
        // Today left out of the balance clears nothing in it.
        balance_exit = (!i.skipped.contains(&date))
            .then(|| clear_balance(i, &counted, &hourly, month_balance));
    }

    let noted = i.uses_noted(date);
    let first_in = counted
        .iter()
        .find(|p| p.kind == PunchKind::In)
        .map(|p| p.at);
    let last_out = counted
        .iter()
        .rev()
        .find(|p| p.kind == PunchKind::Out)
        .map(|p| p.at)
        .filter(|_| matches!(exit, ExitState::Done { .. }));
    let mut notes = time_notes(i.policy, (first_in, last_out), &exit, if_out_now);
    // Entered after the core start with no leave reaching it: today needs a leave (1405/09/25).
    if let Some(at) = first_in
        && detail.day.issues.contains(&dto::IssueKind::LateEntry)
    {
        notes.insert(
            0,
            TimeNote::NeedsLeave {
                at,
                core_start: i.policy.core_start,
            },
        );
    }
    // A break today longer than the free gap with no leave over it needs one (1405/09/25).
    if detail.day.issues.contains(&dto::IssueKind::LongGap)
        && let Some(g) = gaps_on(i.policy, &counted, i.leaves, date).first()
    {
        notes.push(TimeNote::LongGap {
            start: g.start,
            end: g.end,
        });
    }
    let unpaired = match exit {
        ExitState::Incomplete {
            reason: dto::IncompleteReason::UnpairedPunch,
        } => rules::unpaired(&counted)
            .iter()
            .map(convert::punch)
            .collect(),
        _ => Vec::new(),
    };
    TodayDto {
        version: dto::DTO_VERSION,
        date,
        jalali: detail.day.jalali,
        weekday: detail.day.weekday,
        kind: detail.day.kind,
        now: i.now,
        first_in,
        punches: detail.punches,
        leaves: detail.leaves,
        exit,
        if_out_now,
        balance_exit,
        month_balance,
        provisional: detail.day.provisional,
        assumed_in: noted.then(|| i.noted_on(date, PunchKind::In)).flatten(),
        assumed_out: noted.then(|| i.noted_on(date, PunchKind::Out)).flatten(),
        notes,
        unpaired,
    }
}

/// When to leave today so `balance` (the period so far, positive = deficit) plus today is zero,
/// while clocked in. Past the end of the day, how much deficit would still be left then.
fn clear_balance(
    i: &Inputs,
    counted: &[Punch],
    hourly: &[HourlyLeave],
    balance: Minutes,
) -> dto::BalanceExit {
    let end_of_day = Minutes::hm(23, 59);
    match rules::exit_for(i.policy, counted, hourly, -balance) {
        Some(at) if at <= end_of_day => dto::BalanceExit::LeaveAt {
            at,
            in_minutes: at - i.now,
        },
        _ => {
            let last = rules::open_entry(counted).expect("clocked in means an open entry");
            let mut day = counted.to_vec();
            day.push(Punch {
                at: end_of_day.max(last.at),
                kind: PunchKind::Out,
                status: ApprovalStatus::Pending,
                ..last
            });
            match rules::compute_day(i.policy, &day, hourly) {
                DayOutcome::Complete(b) => dto::BalanceExit::NotToday {
                    left: balance + b.result,
                },
                DayOutcome::Incomplete(_) => dto::BalanceExit::Unknown,
            }
        }
    }
}

/// What today's arrival and departure mean under the rules: before the floating window, late
/// or early in core hours (counted twice), overtime. From the day's breakdown, so a morning
/// or evening leave that covers the time leaves no note.
pub fn time_notes(
    policy: &Policy,
    (first_in, last_out): (Option<Minutes>, Option<Minutes>),
    exit: &ExitState,
    if_out_now: Option<dto::Breakdown>,
) -> Vec<TimeNote> {
    let mut notes = Vec::new();
    match first_in {
        Some(at) if at < policy.count_from => notes.push(TimeNote::BeforeWindow {
            at,
            count_from: policy.count_from,
        }),
        Some(at) if at < policy.float_start => notes.push(TimeNote::BeforeFloat {
            at,
            float_start: policy.float_start,
        }),
        _ => {}
    }
    if let Some(at) = last_out.filter(|at| *at > policy.count_until) {
        notes.push(TimeNote::AfterWindow {
            at,
            count_until: policy.count_until,
        });
    }
    let (b, done) = match *exit {
        ExitState::Done { breakdown } => (Some(breakdown), true),
        _ => (if_out_now, false),
    };
    let Some(b) = b else {
        return notes;
    };
    // With `fixed_shortage_double` the whole fixed day doubles and `L`/`E` stay 0, so the
    // lateness isn't in the breakdown; the note still names it (asked 1405/09/11).
    let doubled = b.doubled > Minutes::ZERO;
    let late = if b.late > Minutes::ZERO {
        b.late
    } else if doubled {
        first_in.map_or(Minutes::ZERO, |at| {
            (at - policy.core_start).max(Minutes::ZERO)
        })
    } else {
        Minutes::ZERO
    };
    if late > Minutes::ZERO {
        notes.push(TimeNote::LateInCore {
            late,
            core_start: policy.core_start,
        });
    }
    // While still in, leaving early is only a possibility; Today shows it as "if you leave now".
    let early = if b.early > Minutes::ZERO {
        b.early
    } else if done && doubled {
        last_out.map_or(Minutes::ZERO, |at| {
            (policy.core_end - at).max(Minutes::ZERO)
        })
    } else {
        Minutes::ZERO
    };
    if done && early > Minutes::ZERO {
        notes.push(TimeNote::EarlyInCore {
            early,
            core_end: policy.core_end,
        });
    }
    if b.result < Minutes::ZERO {
        notes.push(TimeNote::Overtime {
            overtime: -b.result,
        });
    }
    notes
}

/// Today, imagined with `arrival` and `departure` instead of whatever happened: its result
/// under the rules, and what it does to the period's balance. One stay of `simulate_day`.
pub fn simulate(i: &Inputs, arrival: Minutes, departure: Minutes) -> dto::SimulationDto {
    simulate_day(
        i,
        &dto::SimDayDto {
            stays: vec![dto::SimStayDto {
                start: arrival,
                end: Some(departure),
            }],
            ..dto::SimDayDto::default()
        },
    )
}

/// A whole imagined day (asked 1405/09/25: "make it fully, add day-off, and other things too"):
/// its stays, hourly leaves or whole-day leave, through the same rules as a real day
/// (`rules::evaluate_month`), as a work day that is over, so it raises what Problems would
/// (an entry after the core start, a long break, a punch without a pair, a leave that doesn't
/// fit) and `counted` is what the balance would take. Then what it does to the period's balance.
pub fn simulate_day(i: &Inputs, day: &dto::SimDayDto) -> dto::SimulationDto {
    let date = i.today;
    let punch = |at, kind| Punch {
        date,
        at,
        kind,
        status: ApprovalStatus::Approved,
        source: PunchSource::Device,
    };
    let whole = day.whole_day.and_then(|k| match k {
        dto::LeaveKind::Daily => Some(LeaveKind::Daily),
        dto::LeaveKind::Sick => Some(LeaveKind::Sick),
        dto::LeaveKind::Women => Some(LeaveKind::Women),
        dto::LeaveKind::Unpaid => Some(LeaveKind::Unpaid),
        dto::LeaveKind::Hourly { .. } | dto::LeaveKind::Unknown => None,
    });
    let punches: Vec<Punch> = if whole.is_some() {
        Vec::new()
    } else {
        day.stays
            .iter()
            .flat_map(|s| {
                std::iter::once(punch(s.start, PunchKind::In))
                    .chain(s.end.map(|e| punch(e, PunchKind::Out)))
            })
            .collect()
    };
    let hourly: Vec<HourlyLeave> = if whole.is_some() {
        Vec::new()
    } else {
        day.leaves
            .iter()
            .map(|l| HourlyLeave {
                start: l.start,
                end: l.end,
                status: ApprovalStatus::Approved,
            })
            .collect()
    };
    let mut leaves: Vec<Leave> = hourly
        .iter()
        .enumerate()
        .map(|(n, l)| Leave {
            id: format!("sim-{n}"),
            date,
            kind: LeaveKind::Hourly {
                start: l.start,
                end: l.end,
            },
            status: ApprovalStatus::Approved,
        })
        .collect();
    if let Some(kind) = whole {
        leaves.push(Leave {
            id: "sim-day".into(),
            date,
            kind,
            status: ApprovalStatus::Approved,
        });
    }
    // A work day whatever today is, judged as if it were over: the rules in effect otherwise.
    let policy = Policy {
        work_days: vec![
            Weekday::Saturday,
            Weekday::Sunday,
            Weekday::Monday,
            Weekday::Tuesday,
            Weekday::Wednesday,
            Weekday::Thursday,
            Weekday::Friday,
        ],
        telework_days: Vec::new(),
        ..i.policy.clone()
    };
    let one = DateRange {
        start: date,
        end: date,
    };
    let s = rules::evaluate_month(
        &policy,
        one,
        &punches,
        &leaves,
        date.add_days(1),
        &[],
        &[date],
    );
    let e = s.days.first().expect("one day");
    let mut issues: Vec<dto::IssueKind> = Vec::new();
    for x in &s.issues {
        let k = convert::issue_kind(x.kind);
        if !issues.contains(&k) {
            issues.push(k);
        }
    }
    let gaps = if issues.contains(&dto::IssueKind::LongGap) {
        rules::long_gaps(&policy, &punches, &hourly)
            .into_iter()
            .map(|(start, end)| dto::SpanDto { start, end })
            .collect()
    } else {
        Vec::new()
    };
    let cap = policy.hourly_leave_max;
    let leave_over_cap = cap > Minutes::ZERO && hourly.iter().any(|l| l.end - l.start > cap);
    // The exit with no deficit, from the last stay's entry (the earlier stays as they are).
    let earliest = match day.stays.last() {
        Some(last) if whole.is_none() => {
            let mut open: Vec<Punch> = punches.clone();
            if last.end.is_some() {
                open.pop();
            }
            rules::earliest_exit(&policy, &open, &hourly)
        }
        _ => None,
    };
    let result = match e.status {
        DayStatus::DailyLeave => Some(Minutes::ZERO),
        _ => e.figure().map(|b| b.result),
    };
    let (py, pm) = i.today.period(i.period_start_day);
    let period = DateRange::period(py, pm, i.period_start_day).unwrap_or(DateRange {
        start: i.today,
        end: i.today,
    });
    let before = if period.start < i.today {
        i.evaluate(DateRange {
            start: period.start,
            end: i.today.add_days(-1),
        })
        .balance
    } else {
        Minutes::ZERO
    };
    // A stay that ends before it starts isn't a day: nothing to add to the balance.
    let backwards = day
        .stays
        .iter()
        .any(|s| s.end.is_some_and(|e| e <= s.start));
    let after = result.filter(|_| !backwards).map(|r| before + r);
    // The days after today that are left to make up a deficit.
    let catch_up_after = after.filter(|a| *a > Minutes::ZERO).and_then(|a| {
        let ahead = DateRange {
            start: i.today.add_days(1),
            end: period.end,
        };
        if ahead.start > ahead.end {
            return None;
        }
        let summary = i.evaluate(ahead);
        let booked = |d: Date| {
            i.leaves.iter().any(|l| {
                l.date == d && l.status != ApprovalStatus::Rejected && l.kind.is_whole_day()
            })
        };
        let days_left = summary
            .days
            .iter()
            .filter(|d| {
                matches!(d.kind, rules::DayKind::Work | rules::DayKind::Telework)
                    && !d.skipped
                    && !booked(d.date)
            })
            .count() as u32;
        (days_left > 0).then(|| {
            let per_day = Minutes((a.0 + days_left as i32 - 1) / days_left as i32);
            dto::CatchUp {
                days_left,
                per_day,
                reachable: reachable(i.policy, per_day),
            }
        })
    });
    let first = day.stays.first();
    dto::SimulationDto {
        version: dto::DTO_VERSION,
        arrival: first.map_or(Minutes::ZERO, |s| s.start),
        departure: day
            .stays
            .last()
            .and_then(|s| s.end)
            .or(first.map(|s| s.start))
            .unwrap_or(Minutes::ZERO),
        state: convert::day_eval_state(e),
        earliest_exit: earliest,
        balance_before: before,
        balance_after: after,
        catch_up_after,
        policy: convert::policy(i.policy),
        issues,
        gaps,
        leave_used: s.leave_used,
        leave_over_cap,
    }
}

/// The request the system refused on `date`, as the form takes it: a leave, else the punches.
fn again(i: &Inputs, date: Date) -> Option<dto::AgainDto> {
    let refused = |s: ApprovalStatus| s == ApprovalStatus::Rejected;
    let leave = i
        .leaves
        .iter()
        .find(|l| l.date == date && refused(l.status));
    if let Some(l) = leave {
        let (kind, hours) = match l.kind {
            LeaveKind::Hourly { start, end } => ("hourly", Some((start, end))),
            LeaveKind::Daily => ("daily", None),
            LeaveKind::Sick => ("sick", None),
            LeaveKind::Women => ("women", None),
            LeaveKind::Unpaid => ("unpaid", None),
        };
        return Some(dto::AgainDto {
            kind: kind.into(),
            start: hours.map(|h| h.0),
            end: hours.map(|h| h.1),
        });
    }
    let at = |kind| {
        i.punches
            .iter()
            .find(|p| p.date == date && p.kind == kind && refused(p.status))
            .map(|p| p.at)
    };
    let (start, end) = (at(PunchKind::In), at(PunchKind::Out));
    (start.is_some() || end.is_some()).then(|| dto::AgainDto {
        kind: "punch".into(),
        start,
        end,
    })
}

/// Every issue in `range`, oldest first.
pub fn issues(i: &Inputs, range: DateRange) -> IssuesDto {
    let summary = i.evaluate(range);
    let counted: Vec<Punch> = i
        .counted()
        .into_iter()
        .filter(|p| p.status != ApprovalStatus::Rejected)
        .collect();
    let first = |date: Date, kind: PunchKind| {
        let times = counted
            .iter()
            .filter(|p| p.date == date && p.kind == kind)
            .map(|p| p.at);
        match kind {
            PunchKind::In => times.min(),
            PunchKind::Out => times.max(),
        }
    };
    let leave = |date: Date| {
        i.leaves
            .iter()
            .filter(|l| l.date == date && l.status != ApprovalStatus::Rejected)
            .find_map(Leave::as_hourly)
    };
    let mut out = IssuesDto {
        version: dto::DTO_VERSION,
        range,
        policy: Some(convert::policy(i.policy)),
        issues: summary
            .issues
            .iter()
            .map(|x| (x.date, convert::issue_kind(x.kind)))
            .chain(
                range
                    .days()
                    .filter(|d| i.remote_not_entered(*d))
                    .map(|d| (d, dto::IssueKind::RemoteNotEntered)),
            )
            .chain(
                range
                    .days()
                    .filter(|d| i.noted_not_entered(*d))
                    .map(|d| (d, dto::IssueKind::NotedNotEntered)),
            )
            .map(|(date, kind)| IssueDto {
                date,
                jalali: date.jalali(),
                kind,
                first_in: first(date, PunchKind::In),
                last_out: first(date, PunchKind::Out),
                leave_start: leave(date).map(|l| l.start),
                leave_end: leave(date).map(|l| l.end),
                unpaired: if kind == dto::IssueKind::UnpairedPunch {
                    unpaired_on(&counted, date)
                } else {
                    Vec::new()
                },
                gaps: if kind == dto::IssueKind::LongGap {
                    gaps_on(i.policy, &counted, i.leaves, date)
                } else {
                    Vec::new()
                },
                noted: if kind == dto::IssueKind::NotedNotEntered {
                    i.noted_only_here(date).iter().map(convert::punch).collect()
                } else {
                    Vec::new()
                },
                again: (kind == dto::IssueKind::RejectedRequest)
                    .then(|| again(i, date))
                    .flatten(),
                critical: kind.critical(),
            })
            .collect(),
    };
    out.issues.sort_by_key(|x| x.date);
    out
}

/// Remote days in `range` with times noted here but nothing in the system, with those times
/// (oldest first): what still has to be sent to the system.
pub fn remote_not_entered(i: &Inputs, range: DateRange) -> Vec<(Date, Vec<Punch>)> {
    range
        .days()
        .filter(|d| i.remote_not_entered(*d))
        .map(|d| {
            let mut times: Vec<Punch> = i.noted.iter().filter(|p| p.date == d).copied().collect();
            times.sort_by_key(|p| p.at);
            (d, times)
        })
        .collect()
}

/// How far «ثبت سریع» moves its proposals to clear a deficit: exits up to this late, then
/// entries down to this early, five minutes at a time; never past the policy's window
/// (`quick_limits`), where time stops counting.
pub const QUICK_LATEST_EXIT: Minutes = Minutes(20 * 60);
pub const QUICK_EARLIEST_ENTRY: Minutes = Minutes(7 * 60);
const QUICK_STEP: i32 = 5;

/// The earliest entry and latest exit «ثبت سریع» proposes under `p`: the fixed limits, cut to
/// `count_from..count_until` (an entry before 07:30 would only count from 07:30).
pub fn quick_limits(p: &Policy) -> (Minutes, Minutes) {
    (
        QUICK_EARLIEST_ENTRY.max(p.count_from).min(p.core_start),
        QUICK_LATEST_EXIT.min(p.count_until).max(p.core_end),
    )
}

/// One day's proposal while «ثبت سریع» works it out.
#[derive(Debug, Clone, Copy)]
struct Proposal {
    date: Date,
    why: dto::QuickWhy,
    arrival: Option<Minutes>,
    departure: Option<Minutes>,
    kept_in: Option<Minutes>,
    kept_out: Option<Minutes>,
    /// Its entry, or its exit, may move: a time Shenavar chose (not one the user noted).
    move_in: bool,
    move_out: bool,
}

/// The last work day before `today` (two weeks back at most), when it is an office day: its
/// device punches may not have reached the system yet.
fn last_office_day(i: &Inputs) -> Option<Date> {
    (1..=14)
        .map(|n| i.today.add_days(-n))
        .find(|&d| {
            matches!(
                rules::classify(i.policy, d, i.holidays),
                rules::DayKind::Work | rules::DayKind::Telework
            )
        })
        .filter(|&d| !i.is_remote(d))
}

/// «ثبت سریع» for `range` (`dto::QuickFillDto`). The days it fills are the period's work days
/// up to today with an issue that a punch settles: no punches (entry `entry` and exit `exit`),
/// a lone entry (the exit) or a lone exit (the entry), and remote days noted here but not in the
/// system (their noted times). Every time is one the system lacks that day (`send_time`), an
/// entry no later than the core start and an exit no earlier than the core end, so no proposal
/// costs the core-hour penalty. Then, while the period's balance is a deficit, the exits Shenavar
/// chose move later (the earliest first, up to `QUICK_LATEST_EXIT`), then its entries earlier
/// (down to `QUICK_EARLIEST_ENTRY`). Today is left alone (it isn't over), except a remote day
/// already noted; so are the last office day and an empty one before it, whose device punches may
/// still be on their way ([`Inputs::waiting`]).
/// The rules never guess a punch: these are proposals, sent only from the confirm dialog.
pub fn quick_fill(
    i: &Inputs,
    range: DateRange,
    entry: Minutes,
    exit: Minutes,
) -> dto::QuickFillDto {
    let p = i.policy;
    let (earliest, latest) = quick_limits(p);
    let entry = entry.min(p.core_start).max(earliest);
    let exit = exit.max(p.core_end).min(latest);
    let summary = i.evaluate(range);
    let may_arrive = last_office_day(i);
    // A day entered after the core start needs a leave and, while `late_entry_absent`, counts the
    // whole day whatever its times (1405/09/25): its missing punch is still proposed, but its times
    // aren't stretched, and other days don't make up for it.
    let absent_late = |date: Date| {
        p.late_entry_absent
            && date < i.today
            && summary
                .issues
                .iter()
                .any(|x| x.date == date && x.kind == rules::IssueKind::LateEntry)
    };
    let mut props: Vec<Proposal> = Vec::new();
    let mut skipped: Vec<dto::QuickSkipDto> = Vec::new();
    let skip = |date: Date, why| dto::QuickSkipDto {
        date,
        jalali: date.jalali(),
        why,
    };
    for date in range.days().filter(|&d| d <= i.today) {
        if i.waiting(date) {
            skipped.push(skip(date, dto::QuickSkip::MayArrive));
            continue;
        }
        let kinds: Vec<rules::IssueKind> = summary
            .issues
            .iter()
            .filter(|x| x.date == date)
            .map(|x| x.kind)
            .collect();
        let remote = i.remote_not_entered(date);
        let missing = kinds.iter().any(|k| {
            matches!(
                k,
                rules::IssueKind::NoPunches | rules::IssueKind::UnpairedPunch
            )
        });
        if !remote && (!missing || date == i.today) {
            continue;
        }
        if kinds.contains(&rules::IssueKind::InvalidLeave) {
            skipped.push(skip(date, dto::QuickSkip::InvalidLeave));
            continue;
        }
        if date != i.today && !i.known.contains(&date) {
            skipped.push(skip(date, dto::QuickSkip::NotSynced));
            continue;
        }
        if remote {
            // The times the user noted; a past day noted with its entry alone gets an exit.
            let noted_out = i.noted_on(date, PunchKind::Out);
            let arrival = i.noted_on(date, PunchKind::In);
            props.push(Proposal {
                date,
                why: dto::QuickWhy::Remote,
                arrival,
                departure: noted_out.or_else(|| {
                    (date < i.today)
                        .then(|| exit.max(arrival.unwrap_or(exit) + Minutes(QUICK_STEP)))
                }),
                kept_in: None,
                kept_out: None,
                move_in: false,
                move_out: noted_out.is_none(),
            });
            continue;
        }
        if Some(date) == may_arrive {
            skipped.push(skip(date, dto::QuickSkip::MayArrive));
            continue;
        }
        let here: Vec<&Punch> = i
            .punches
            .iter()
            .filter(|x| x.date == date && x.status != ApprovalStatus::Rejected)
            .collect();
        let ins: Vec<Minutes> = here
            .iter()
            .filter(|x| x.kind == PunchKind::In)
            .map(|x| x.at)
            .collect();
        let outs: Vec<Minutes> = here
            .iter()
            .filter(|x| x.kind == PunchKind::Out)
            .map(|x| x.at)
            .collect();
        let step = Minutes(QUICK_STEP);
        let prop = match (ins.as_slice(), outs.as_slice()) {
            ([], []) => Proposal {
                date,
                why: dto::QuickWhy::NoPunches,
                arrival: Some(entry),
                departure: Some(exit),
                kept_in: None,
                kept_out: None,
                move_in: true,
                move_out: true,
            },
            ([t], []) => Proposal {
                date,
                why: dto::QuickWhy::NoExit,
                arrival: None,
                departure: Some(exit.max(*t + step)),
                kept_in: Some(*t),
                kept_out: None,
                move_in: false,
                move_out: true,
            },
            ([], [t]) => Proposal {
                date,
                why: dto::QuickWhy::NoEntry,
                arrival: Some(entry.min(*t - step)),
                departure: None,
                kept_in: None,
                kept_out: Some(*t),
                move_in: true,
                move_out: false,
            },
            _ => {
                skipped.push(skip(date, dto::QuickSkip::Mixed));
                continue;
            }
        };
        // Only times the system lacks (always so here; the check keeps it that way).
        let lacks = |at: Option<Minutes>, kind| {
            at.is_none_or(|at| send_time(i, date, at, kind).why == dto::ImportCheck::Ok)
        };
        if lacks(prop.arrival, PunchKind::In) && lacks(prop.departure, PunchKind::Out) {
            let fixed = absent_late(date);
            props.push(Proposal {
                move_in: prop.move_in && !fixed,
                move_out: prop.move_out && !fixed,
                ..prop
            });
        } else {
            skipped.push(skip(date, dto::QuickSkip::Mixed));
        }
    }

    // Held out of the target: the last office day's result (its device punches are likely still
    // on their way, and an empty day there costs the whole day for now), and every problem day
    // this doesn't fill (a punch without a pair, a leave that doesn't fit): the balance counts
    // what those have, but other days' exits shouldn't stretch to make up for a missing punch.
    // A late day counted as absent is held whether filled or not: its figure is the same either
    // way, and a leave, not longer days, settles it.
    let filled = |date: Date| props.iter().any(|p| p.date == date);
    let held = summary
        .days
        .iter()
        .filter(|d| {
            absent_late(d.date)
                || (!filled(d.date)
                    && (d.counted.is_some()
                        || skipped
                            .iter()
                            .any(|s| s.date == d.date && s.why == dto::QuickSkip::MayArrive)))
        })
        .filter_map(|d| d.figure().map(|b| b.result))
        .fold(Minutes::ZERO, |a, b| a + b);
    let balance = |props: &[Proposal]| {
        let extra = proposal_punches(props);
        let mut punches = i.punches.to_vec();
        punches.extend(extra);
        Inputs {
            punches: &punches,
            ..*i
        }
        .evaluate(range)
        .balance
    };
    let target = |props: &[Proposal]| balance(props) - held;
    // Each minute an exit past the core end moves (or an entry before the core start) is a
    // minute worked, so the deficit is spread in five-minute steps and checked with the rules;
    // a few rounds settle any day where that doesn't hold exactly.
    for _ in 0..8 {
        let mut need = target(&props).0;
        if need <= 0 {
            break;
        }
        let mut moved = false;
        while need > 0 {
            let later = props
                .iter()
                .enumerate()
                .filter(|(_, x)| x.move_out && x.departure.is_some_and(|d| d < latest))
                .min_by_key(|(_, x)| (x.departure, x.date))
                .map(|(k, _)| k);
            let earlier = || {
                props
                    .iter()
                    .enumerate()
                    .filter(|(_, x)| x.move_in && x.arrival.is_some_and(|a| a > earliest))
                    .max_by_key(|(_, x)| (x.arrival, std::cmp::Reverse(x.date)))
                    .map(|(k, _)| k)
            };
            if let Some(k) = later {
                let d = props[k].departure.expect("filtered");
                let to = (d + Minutes(QUICK_STEP)).min(latest);
                need -= (to - d).0;
                props[k].departure = Some(to);
            } else if let Some(k) = earlier() {
                let a = props[k].arrival.expect("filtered");
                let to = (a - Minutes(QUICK_STEP)).max(earliest);
                need -= (a - to).0;
                props[k].arrival = Some(to);
            } else {
                break;
            }
            moved = true;
        }
        if !moved {
            break;
        }
    }
    let after = balance(&props);
    let shortfall = (after - held).max(Minutes::ZERO);
    let requests = props
        .iter()
        .flat_map(|x| {
            let note = if i.is_remote(x.date) {
                text::quick::request::TELEWORK_NOTE.to_string()
            } else {
                String::new()
            };
            let punch = move |at, kind| dto::RequestDto::ManualPunch {
                date: x.date,
                at,
                kind,
                note: note.clone(),
            };
            x.arrival
                .map(|a| punch(a, dto::PunchKind::In))
                .into_iter()
                .chain(x.departure.map(|d| punch(d, dto::PunchKind::Out)))
        })
        .collect();
    dto::QuickFillDto {
        version: dto::DTO_VERSION,
        range,
        balance_before: summary.balance,
        balance_after: after,
        shortfall,
        earliest_entry: earliest,
        latest_exit: latest,
        requests,
        days: props
            .iter()
            .map(|x| dto::QuickDayDto {
                date: x.date,
                jalali: x.date.jalali(),
                why: x.why,
                arrival: x.arrival,
                departure: x.departure,
                kept_in: x.kept_in,
                kept_out: x.kept_out,
            })
            .collect(),
        skipped,
    }
}

/// The punches a set of proposals adds, as the pending manual requests they would be.
fn proposal_punches(props: &[Proposal]) -> Vec<Punch> {
    let punch = |date, at, kind| Punch {
        date,
        at,
        kind,
        status: ApprovalStatus::Pending,
        source: PunchSource::Manual,
    };
    props
        .iter()
        .flat_map(|x| {
            x.arrival
                .map(|a| punch(x.date, a, PunchKind::In))
                .into_iter()
                .chain(x.departure.map(|d| punch(x.date, d, PunchKind::Out)))
        })
        .collect()
}

/// The work days a whole-day leave from `date` to `until` covers (weekends and holidays
/// aren't counted against a limit).
fn leave_work_days(i: &Inputs, date: Date, until: Option<Date>) -> Vec<Date> {
    let range = DateRange {
        start: date,
        end: until.unwrap_or(date).max(date),
    };
    range
        .days()
        .filter(|d| i.policy.work_days.contains(&d.weekday()) && !i.holidays.contains(d))
        .collect()
}

/// The days of `kind` in `range` that count against its limit: not rejected, one a day.
fn whole_days_of(i: &Inputs, kind: LeaveKind, range: DateRange) -> Vec<Date> {
    let mut days: Vec<Date> = i
        .leaves
        .iter()
        .filter(|l| {
            l.kind == kind && l.status != ApprovalStatus::Rejected && range.contains(l.date)
        })
        .filter(|l| i.policy.work_days.contains(&l.date.weekday()) && !i.holidays.contains(&l.date))
        .map(|l| l.date)
        .collect();
    days.sort();
    days.dedup();
    days
}

/// The Jalali year `date` is in.
pub fn jalali_year(date: Date) -> DateRange {
    let y = date.jalali().year;
    DateRange {
        start: Date::from_jalali(y, 1, 1).expect("valid date"),
        end: Date::from_jalali(y + 1, 1, 1)
            .expect("valid date")
            .add_days(-1),
    }
}

/// How many women's days the period of `on` has used (`Policy::women_days_per_period`), and
/// sick days its Jalali year (`Policy::sick_days_per_year`), from the leaves `i` holds.
pub fn leave_limits(i: &Inputs, on: Date) -> dto::LeaveLimitsDto {
    let (y, m) = on.period(i.period_start_day);
    let period =
        DateRange::period(y, m, i.period_start_day).unwrap_or(DateRange { start: on, end: on });
    dto::LeaveLimitsDto {
        period,
        women_used: whole_days_of(i, LeaveKind::Women, period).len() as u32,
        women_allowed: i.policy.women_days_per_period,
        year: jalali_year(on),
        sick_used: whole_days_of(i, LeaveKind::Sick, jalali_year(on)).len() as u32,
        sick_allowed: i.policy.sick_days_per_year,
        // The caller knows whether the year's archive was read.
        year_known: false,
    }
}

/// Women's-day and sick-leave requests past their limits get a warning (`WomenDayTaken`,
/// `SickDaysUsed`), counting what the system has and the requests before them in the list.
/// Never refused: the system's approval decides (and a day the user sends anyway still counts).
fn leave_limit_checks(i: &Inputs, requests: &[dto::RequestDto], checks: &mut [dto::ImportCheck]) {
    use dto::{ImportCheck as C, RequestDto as R};
    let mut listed: Vec<(LeaveKind, Date)> = Vec::new();
    for (r, check) in requests.iter().zip(checks.iter_mut()) {
        let (kind, date, until) = match r {
            R::WomenLeave { date, until, .. } => (LeaveKind::Women, *date, *until),
            R::SickLeave { date, until, .. } => (LeaveKind::Sick, *date, *until),
            _ => continue,
        };
        if *check != C::Ok {
            continue;
        }
        let (range, allowed, over) = if kind == LeaveKind::Women {
            let (y, m) = date.period(i.period_start_day);
            let range = DateRange::period(y, m, i.period_start_day).unwrap_or(DateRange {
                start: date,
                end: date,
            });
            (range, i.policy.women_days_per_period, C::WomenDayTaken)
        } else {
            (
                jalali_year(date),
                i.policy.sick_days_per_year,
                C::SickDaysUsed,
            )
        };
        let mut days = whole_days_of(i, kind, range);
        days.extend(
            listed
                .iter()
                .filter(|(k, d)| *k == kind && range.contains(*d))
                .map(|(_, d)| *d),
        );
        let new: Vec<Date> = leave_work_days(i, date, until)
            .into_iter()
            .filter(|d| !days.contains(d))
            .collect();
        if days.len() + new.len() > allowed as usize {
            *check = over;
        }
        listed.extend(new.into_iter().map(|d| (kind, d)));
    }
}

/// An hourly leave longer than `Policy::hourly_leave_max` gets a warning (`HourlyLeaveTooLong`,
/// asked 1405/09/25), never a refusal: the system's approval decides. `0:00` = no cap.
fn hourly_leave_checks(
    policy: &Policy,
    requests: &[dto::RequestDto],
    checks: &mut [dto::ImportCheck],
) {
    use dto::{ImportCheck as C, RequestDto as R};
    let cap = policy.hourly_leave_max;
    for (r, check) in requests.iter().zip(checks.iter_mut()) {
        if let R::HourlyLeave { start, end, .. } = r
            && *check == C::Ok
            && cap > Minutes::ZERO
            && *end - *start > cap
        {
            *check = C::HourlyLeaveTooLong;
        }
    }
}

/// The (first) day a request is for.
pub fn request_date(r: &dto::RequestDto) -> Option<Date> {
    use dto::RequestDto as R;
    match r {
        R::ManualPunch { date, .. }
        | R::HourlyLeave { date, .. }
        | R::DailyLeave { date, .. }
        | R::SickLeave { date, .. }
        | R::WomenLeave { date, .. }
        | R::UnpaidLeave { date, .. }
        | R::OvertimePermit { date, .. }
        | R::Mission { date, .. }
        | R::WithdrawPunch { date, .. }
        | R::WithdrawLeave { date, .. }
        | R::WithdrawMission { date, .. } => Some(*date),
        R::Edit { new, .. } => request_date(new),
        R::Unknown => None,
    }
}

/// What `requests` would do once in the system, as pending requests (`dto::RequestPreviewDto`):
/// each period of `periods` before and after, each requested day as it would be, and per
/// request whether it can go. A manual punch can't be on a day still to come or a day off (today's
/// times that haven't come yet may go: the user files the day's exit before leaving, asked
/// 1405/09/18), and the
/// exit of a day with entries alone must come after them (an entry for a day with exits alone,
/// before them), counting the day's punches in the system and the ones listed. `strict` (the Excel import, «ثبت سریع»: only what the day lacks) also judges each time
/// as the import does (`send_time`: never over an approved, device or identical pending punch,
/// within what was synced) and refuses a second entry or exit for a day in the list; without it
/// (a request from the Requests page, which may well be a day's second pair) those aren't
/// judged. Only the requests that can go are counted.
pub fn preview_requests(
    i: &Inputs,
    periods: &[((i32, u8), DateRange)],
    requests: &[dto::RequestDto],
    strict: bool,
) -> dto::RequestPreviewDto {
    use dto::{ImportCheck as C, RequestDto as R};
    let workday = |d: Date| {
        matches!(
            rules::classify(i.policy, d, i.holidays),
            rules::DayKind::Work | rules::DayKind::Telework
        )
    };
    let withdrawn_punch = |date: Date, at: Minutes, kind: PunchKind| {
        requests.iter().any(|r| match r {
            R::WithdrawPunch {
                date: d,
                at: a,
                kind: k,
            } => *d == date && *a == at && convert::domain_punch_kind(*k) == kind,
            // An edit replaces the old request, so its punch is gone too.
            R::Edit {
                old:
                    dto::WithdrawalDto::Punch {
                        date: d,
                        at: a,
                        kind: k,
                    },
                ..
            } => *d == date && *a == at && convert::domain_punch_kind(*k) == kind,
            _ => false,
        })
    };
    let mut checks = Vec::with_capacity(requests.len());
    // Punches in the list so far that can go: (date, kind, at).
    let mut listed: Vec<(Date, PunchKind, Minutes)> = Vec::new();
    // The day's own times of `kind` (in the system, not rejected, not withdrawn here) and the
    // ones listed so far.
    let times = |listed: &[(Date, PunchKind, Minutes)], date: Date, kind: PunchKind| {
        i.punches
            .iter()
            .filter(|p| {
                p.date == date
                    && p.kind == kind
                    && p.status != ApprovalStatus::Rejected
                    && !withdrawn_punch(p.date, p.at, p.kind)
            })
            .map(|p| p.at)
            .chain(
                listed
                    .iter()
                    .filter(|&&(d, k, _)| d == date && k == kind)
                    .map(|&(_, _, a)| a),
            )
            .collect::<Vec<Minutes>>()
    };
    // One request judged; `listed` grows with the punches that can go.
    let judge = |r: &R, listed: &mut Vec<(Date, PunchKind, Minutes)>| -> C {
        match r {
            R::ManualPunch { date, at, kind, .. } => {
                let (date, at, kind) = (*date, *at, convert::domain_punch_kind(*kind));
                let today = date == i.today;
                let ins = times(listed, date, PunchKind::In);
                let outs = times(listed, date, PunchKind::Out);
                let check = if date > i.today {
                    C::Future
                } else if strict && !today && !i.known.contains(&date) {
                    C::NotSynced
                } else if !workday(date) {
                    C::DayOff
                } else if strict && listed.iter().any(|&(d, k, _)| d == date && k == kind) {
                    C::Duplicate
                } else if (kind == PunchKind::Out
                    && outs.is_empty()
                    && !ins.is_empty()
                    && ins.iter().all(|&a| a >= at))
                    || (kind == PunchKind::In
                        && ins.is_empty()
                        && !outs.is_empty()
                        && outs.iter().all(|&b| b <= at))
                {
                    // The day's only exit before its entries, or its only entry after its exits.
                    C::DepartureBeforeArrival
                } else if strict {
                    let s = send_time(i, date, at, kind);
                    match (s.why, s.pending) {
                        (C::PendingOther, Some(p)) if withdrawn_punch(date, p, kind) => C::Ok,
                        (why, _) => why,
                    }
                } else {
                    C::Ok
                };
                if check == C::Ok {
                    listed.push((date, kind, at));
                }
                check
            }
            R::Mission {
                date, start, end, ..
            } => {
                let (date, start, end) = (*date, *start, *end);
                let today = date == i.today;
                // The day's own punches and missions (not rejected, not withdrawn here).
                let mut theirs = i.punches.iter().filter(|p| {
                    p.date == date
                        && p.status != ApprovalStatus::Rejected
                        && !withdrawn_punch(p.date, p.at, p.kind)
                });
                let check = if date > i.today {
                    C::Future
                } else if strict && !today && !i.known.contains(&date) {
                    C::NotSynced
                } else if !workday(date) {
                    C::DayOff
                } else if listed.iter().any(|&(d, _, _)| d == date) {
                    C::Duplicate
                } else if i.punches.iter().any(|p| {
                    p.date == date
                        && p.source == PunchSource::Mission
                        && p.status == ApprovalStatus::Pending
                        && p.kind == PunchKind::In
                        && p.at == start
                }) && i.punches.iter().any(|p| {
                    p.date == date
                        && p.source == PunchSource::Mission
                        && p.status == ApprovalStatus::Pending
                        && p.kind == PunchKind::Out
                        && p.at == end
                }) {
                    C::PendingSame
                } else if theirs.next().is_some() {
                    // A mission stands for the whole day's presence: not over the day's punches.
                    C::InSystem
                } else {
                    C::Ok
                };
                if check == C::Ok {
                    listed.push((date, PunchKind::In, start));
                    listed.push((date, PunchKind::Out, end));
                }
                check
            }
            R::DailyLeave { date, until, .. }
            | R::SickLeave { date, until, .. }
            | R::WomenLeave { date, until, .. }
            | R::UnpaidLeave { date, until, .. } => {
                if until.is_none_or(|u| u == *date) && !workday(*date) {
                    C::DayOff
                } else {
                    C::Ok
                }
            }
            R::HourlyLeave { .. }
            | R::OvertimePermit { .. }
            | R::WithdrawPunch { .. }
            | R::WithdrawLeave { .. }
            | R::WithdrawMission { .. } => C::Ok,
            // The loop unwraps an edit and judges its new request (once the old one is gone).
            R::Edit { .. } => C::Unknown,
            R::Unknown => C::Unknown,
        }
    };
    for r in requests {
        // An edit is judged as the new request would be once the old one is withdrawn: the
        // withdrawal is part of it.
        let check = match r {
            R::Edit { new, .. } => judge(new, &mut listed),
            other => judge(other, &mut listed),
        };
        checks.push(check);
    }
    leave_limit_checks(i, requests, &mut checks);
    hourly_leave_checks(i.policy, requests, &mut checks);

    // The inputs as they would be.
    let mut punches: Vec<Punch> = i
        .punches
        .iter()
        .filter(|p| {
            !(p.status == ApprovalStatus::Pending
                && p.source == PunchSource::Manual
                && withdrawn_punch(p.date, p.at, p.kind))
        })
        .copied()
        .collect();
    let mut leaves: Vec<Leave> = i
        .leaves
        .iter()
        .filter(|l| {
            !requests.iter().any(|r| {
                let old = match r {
                    R::WithdrawLeave { id, .. } => Some(id),
                    R::Edit {
                        old: dto::WithdrawalDto::Leave { id, .. },
                        ..
                    } => Some(id),
                    _ => None,
                };
                old.is_some_and(|id| {
                    l.status == ApprovalStatus::Pending
                        && l.id.split('@').next() == id.split('@').next()
                })
            })
        })
        .cloned()
        .collect();
    let pending = |date: Date, kind: LeaveKind| Leave {
        id: format!("preview@{date}"),
        date,
        kind,
        status: ApprovalStatus::Pending,
    };
    for (r, check) in requests.iter().zip(&checks) {
        if *check != C::Ok {
            continue;
        }
        // An edit puts the new request in the old one's place.
        let r = match r {
            R::Edit { new, .. } => new.as_ref(),
            other => other,
        };
        match r {
            R::ManualPunch { date, at, kind, .. } => punches.push(Punch {
                date: *date,
                at: *at,
                kind: convert::domain_punch_kind(*kind),
                status: ApprovalStatus::Pending,
                source: PunchSource::Manual,
            }),
            R::Mission {
                date, start, end, ..
            } => {
                for (at, kind) in [(*start, PunchKind::In), (*end, PunchKind::Out)] {
                    punches.push(Punch {
                        date: *date,
                        at,
                        kind,
                        status: ApprovalStatus::Pending,
                        source: PunchSource::Mission,
                    });
                }
            }
            R::DailyLeave { date, until, .. }
            | R::SickLeave { date, until, .. }
            | R::WomenLeave { date, until, .. }
            | R::UnpaidLeave { date, until, .. } => {
                let kind = match r {
                    R::SickLeave { .. } => LeaveKind::Sick,
                    R::WomenLeave { .. } => LeaveKind::Women,
                    R::UnpaidLeave { .. } => LeaveKind::Unpaid,
                    _ => LeaveKind::Daily,
                };
                let end = until.unwrap_or(*date).max(*date);
                let days = DateRange { start: *date, end };
                leaves.extend(days.days().map(|d| pending(d, kind)));
            }
            R::HourlyLeave {
                date, start, end, ..
            } => leaves.push(pending(
                *date,
                LeaveKind::Hourly {
                    start: *start,
                    end: *end,
                },
            )),
            _ => {}
        }
    }
    let after = Inputs {
        punches: &punches,
        leaves: &leaves,
        ..*i
    };
    let mut dates: Vec<Date> = requests.iter().filter_map(request_date).collect();
    dates.sort_unstable();
    dates.dedup();
    dto::RequestPreviewDto {
        version: dto::DTO_VERSION,
        periods: periods
            .iter()
            .map(|&((year, month), range)| dto::PreviewPeriodDto {
                month: domain::JalaliDate {
                    year,
                    month,
                    day: 1,
                },
                range,
                before: i.evaluate(range).balance,
                after: after.evaluate(range).balance,
            })
            .collect(),
        days: dates
            .into_iter()
            .map(|date| {
                let s = after.evaluate(DateRange {
                    start: date,
                    end: date,
                });
                dto::PreviewDayDto {
                    date,
                    state: s
                        .days
                        .first()
                        .map_or(dto::DayState::Unknown, convert::day_eval_state),
                }
            })
            .collect(),
        checks,
    }
}

/// A worked example: punches as (hour, minute, kind), and an hourly leave.
type Case = (&'static [(i32, i32, PunchKind)], Option<(Minutes, Minutes)>);

/// The judged rows a preview shows: every row that is noted or sent, the first
/// `IMPORT_SHOWN_SKIPPED` that only say something about the system's punches (approved, waiting,
/// from the device), and the first `IMPORT_SHOWN_SKIPPED` of the rest; the others are only
/// counted, by why they are skipped. Rows that act are bounded by the synced days (a date is
/// noted once and sent once), but rows that only say something are not: a sheet repeating each
/// synced date (a whole team's times) says «already in the system» once per row, and 60,000 of
/// those froze the window (1405/08/23). Also how many entries and exits are approved in the
/// system, over every row, each once.
pub fn shown_import_rows(
    rows: Vec<dto::ImportRowDto>,
) -> (Vec<dto::ImportRowDto>, Vec<dto::ImportHiddenDto>, u32) {
    use dto::ImportCheck as C;
    let says = |c: C| {
        matches!(
            c,
            C::Approved | C::PendingSame | C::PendingOther | C::InSystem
        )
    };
    let mut shown = Vec::new();
    let mut hidden: Vec<dto::ImportHiddenDto> = Vec::new();
    let (mut saying, mut skipped) = (0, 0);
    // Each approved entry or exit once: a date's later rows say the same of it again.
    let mut approved: std::collections::BTreeSet<(Option<Date>, bool)> = Default::default();
    for r in rows {
        if r.send_in_why == C::Approved {
            approved.insert((r.date, true));
        }
        if r.send_out_why == C::Approved {
            approved.insert((r.date, false));
        }
        let acts = matches!(r.check, C::Ok | C::Replaces) || r.send == C::Ok;
        let tells = !acts && (says(r.send_in_why) || says(r.send_out_why));
        let room = if tells { &mut saying } else { &mut skipped };
        if acts || *room < dto::IMPORT_SHOWN_SKIPPED {
            *room += usize::from(!acts);
            shown.push(r);
        } else if let Some(h) = hidden
            .iter_mut()
            .find(|h| h.check == r.check && h.send == r.send)
        {
            h.count += 1;
        } else {
            hidden.push(dto::ImportHiddenDto {
                check: r.check,
                send: r.send,
                count: 1,
            });
        }
    }
    hidden.sort_by_key(|h| std::cmp::Reverse(h.count));
    (
        shown,
        hidden,
        u32::try_from(approved.len()).unwrap_or(u32::MAX),
    )
}

/// What importing each row would do (`dto::ImportCheck`). A row becomes noted times only where
/// the user could note them by hand: today, or a remote day up to today (one the row itself
/// marks دورکاری on an office weekday counts), within what was synced, while the system has no
/// punch for it. The first row of a date wins.
pub fn import_rows(i: &Inputs, rows: &[xlsx::table::Row]) -> Vec<dto::ImportRowDto> {
    let mut taken: Vec<Date> = Vec::new();
    let mut sent: Vec<Date> = Vec::new();
    rows.iter()
        .map(|r| {
            let (send, entry, exit) = send_check(i, r, &sent);
            if let (Some(d), dto::ImportCheck::Ok) = (r.date.value(), send) {
                sent.push(d);
            }
            let date = r.date.value();
            let kind = date.map(|d| rules::classify(i.policy, d, i.holidays));
            let adds_remote = date.is_some_and(|d| !i.is_remote(d))
                && kind == Some(rules::DayKind::Work)
                && r.remote == Some(true);
            let remote = date.is_some_and(|d| i.is_remote(d)) || adds_remote;
            let check = import_check(i, r, remote, &taken);
            if let (Some(d), dto::ImportCheck::Ok | dto::ImportCheck::Replaces) = (date, check) {
                taken.push(d);
            }
            dto::ImportRowDto {
                row: u32::try_from(r.row).unwrap_or(u32::MAX),
                date,
                jalali: date.map(Date::jalali),
                arrival: r.arrival.value(),
                departure: r.departure.value(),
                unread: r.unread().map(|s| s.chars().take(40).collect()),
                remote,
                adds_remote,
                check,
                send,
                send_in: entry.sends(),
                send_out: exit.sends(),
                send_in_why: entry.why,
                send_out_why: exit.why,
                pending_in: entry.pending,
                pending_out: exit.pending,
            }
        })
        .collect()
}

/// One of a row's times, for sending: whether it goes, why not, and the time of a pending
/// request it would replace.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SendTime {
    pub why: dto::ImportCheck,
    pub pending: Option<Minutes>,
}

impl SendTime {
    const NONE: SendTime = SendTime {
        why: dto::ImportCheck::Unknown,
        pending: None,
    };

    /// It goes: a new request, or one in place of a pending request at another time (sent as an
    /// edit: the new one, then the pending one withdrawn).
    pub fn sends(self) -> bool {
        matches!(
            self.why,
            dto::ImportCheck::Ok | dto::ImportCheck::PendingOther
        )
    }
}

/// What sending a row to the system would do: its entry and exit as manual punch requests
/// (sent only from the confirm dialog), each judged against what the system has of that kind
/// that day (`send_time`). On work days up to today (today's times may be later than now, as on
/// the Requests page), within what was synced (elsewhere the system's punches aren't known). The
/// first row of a date wins.
fn send_check(
    i: &Inputs,
    r: &xlsx::table::Row,
    sent: &[Date],
) -> (dto::ImportCheck, SendTime, SendTime) {
    use dto::ImportCheck as C;
    use xlsx::table::Cell;
    let no = |c| (c, SendTime::NONE, SendTime::NONE);
    let date = match r.date {
        Cell::Empty => return no(C::NoDate),
        Cell::Bad(_) => return no(C::BadDate),
        Cell::Value(d) => d,
    };
    if matches!(r.arrival, Cell::Bad(_)) || matches!(r.departure, Cell::Bad(_)) {
        return no(C::BadTime);
    }
    let (arrival, departure) = (r.arrival.value(), r.departure.value());
    match (arrival, departure) {
        (None, None) => return no(C::NoArrival),
        (Some(a), Some(d)) if d <= a => return no(C::DepartureBeforeArrival),
        _ => {}
    }
    let today = date == i.today;
    if date > i.today {
        return no(C::Future);
    }
    if sent.contains(&date) {
        return no(C::Duplicate);
    }
    if !today && !i.known.contains(&date) {
        return no(C::NotSynced);
    }
    if !matches!(
        rules::classify(i.policy, date, i.holidays),
        rules::DayKind::Work | rules::DayKind::Telework
    ) {
        return no(C::DayOff);
    }
    let entry = arrival.map_or(SendTime::NONE, |a| send_time(i, date, a, PunchKind::In));
    let exit = departure.map_or(SendTime::NONE, |d| send_time(i, date, d, PunchKind::Out));
    let row = if entry.sends() || exit.sends() {
        C::Ok
    } else {
        // The entry's reason, or the exit's when the row has no entry.
        [entry.why, exit.why]
            .into_iter()
            .find(|w| *w != C::Unknown)
            .unwrap_or(C::InSystem)
    };
    (row, entry, exit)
}

/// Whether a time `at` of `kind` on `date` can go to the system as a new request: never over an
/// approved punch of that kind (a request can't change it), nor over a device punch not yet
/// transferred, nor again when the same request is waiting; a request waiting at another time
/// is replaced (`PendingOther`: the new request, then that one withdrawn). Only manual pending
/// punches are requests: pending device punches are the system's own.
fn send_time(i: &Inputs, date: Date, at: Minutes, kind: PunchKind) -> SendTime {
    use dto::ImportCheck as C;
    let same: Vec<&Punch> = i
        .punches
        .iter()
        .filter(|p| p.date == date && p.kind == kind && p.status != ApprovalStatus::Rejected)
        .collect();
    let why = |why| SendTime { why, pending: None };
    if same.iter().any(|p| p.status == ApprovalStatus::Approved) {
        return why(C::Approved);
    }
    // A device punch, or a mission's start or end: the system's own, not a request to replace.
    if same
        .iter()
        .any(|p| matches!(p.source, PunchSource::Device | PunchSource::Mission))
    {
        return why(C::InSystem);
    }
    if same.iter().any(|p| p.at == at) {
        return why(C::PendingSame);
    }
    match same.first() {
        Some(p) => SendTime {
            why: C::PendingOther,
            pending: Some(p.at),
        },
        None => why(C::Ok),
    }
}

fn import_check(
    i: &Inputs,
    r: &xlsx::table::Row,
    remote: bool,
    taken: &[Date],
) -> dto::ImportCheck {
    use dto::ImportCheck as C;
    use xlsx::table::Cell;
    let date = match r.date {
        Cell::Empty => return C::NoDate,
        Cell::Bad(_) => return C::BadDate,
        Cell::Value(d) => d,
    };
    if matches!(r.arrival, Cell::Bad(_)) || matches!(r.departure, Cell::Bad(_)) {
        return C::BadTime;
    }
    let Some(arrival) = r.arrival.value() else {
        return C::NoArrival;
    };
    let departure = r.departure.value();
    let today = date == i.today;
    match departure {
        None if !today => return C::NoDeparture,
        Some(d) if d <= arrival => return C::DepartureBeforeArrival,
        _ => {}
    }
    if date > i.today || (today && arrival > i.now) {
        return C::Future;
    }
    if today && departure.is_some_and(|d| d > i.now) {
        return C::LaterThanNow;
    }
    if taken.contains(&date) {
        return C::Duplicate;
    }
    if !today && !i.known.contains(&date) {
        return C::NotSynced;
    }
    if !matches!(
        rules::classify(i.policy, date, i.holidays),
        rules::DayKind::Work | rules::DayKind::Telework
    ) {
        return C::DayOff;
    }
    if !remote && !today {
        return C::OfficeDay;
    }
    if i.in_system(date) {
        return C::InSystem;
    }
    let mut noted: Vec<(Minutes, PunchKind)> = i
        .noted
        .iter()
        .filter(|p| p.date == date)
        .map(|p| (p.at, p.kind))
        .collect();
    noted.sort_by_key(|n| n.0);
    let new: Vec<(Minutes, PunchKind)> = std::iter::once((arrival, PunchKind::In))
        .chain(departure.map(|d| (d, PunchKind::Out)))
        .collect();
    if noted.is_empty() || noted == new {
        C::Ok
    } else {
        C::Replaces
    }
}

/// The help screen: the rules in effect, and the required cases (CLAUDE.md) worked through them.
pub fn help(policy: &Policy) -> HelpDto {
    let hm = Minutes::hm;
    let day = Date::from_jalali(1405, 7, 19).expect("valid date");
    let mut examples = Vec::new();
    let cases: [Case; 13] = [
        (&[(8, 0, PunchKind::In), (17, 0, PunchKind::Out)], None),
        (&[(9, 30, PunchKind::In), (17, 0, PunchKind::Out)], None),
        (&[(10, 20, PunchKind::In), (17, 0, PunchKind::Out)], None),
        (&[(8, 30, PunchKind::In), (15, 30, PunchKind::Out)], None),
        (&[(10, 20, PunchKind::In), (19, 40, PunchKind::Out)], None),
        (&[(8, 0, PunchKind::In), (18, 0, PunchKind::Out)], None),
        (
            &[(11, 0, PunchKind::In), (17, 0, PunchKind::Out)],
            Some((hm(8, 0), hm(11, 0))),
        ),
        (
            &[(8, 0, PunchKind::In), (15, 0, PunchKind::Out)],
            Some((hm(15, 0), hm(17, 0))),
        ),
        (
            &[
                (8, 0, PunchKind::In),
                (12, 0, PunchKind::Out),
                (13, 0, PunchKind::In),
                (17, 30, PunchKind::Out),
            ],
            None,
        ),
        (&[(8, 0, PunchKind::In)], None),
        (&[(6, 0, PunchKind::In), (15, 30, PunchKind::Out)], None),
        // The window: an entry before 07:30 counts from 07:30, an exit after 20:00 until 20:00.
        (&[(7, 0, PunchKind::In), (17, 0, PunchKind::Out)], None),
        (&[(8, 0, PunchKind::In), (21, 0, PunchKind::Out)], None),
    ];
    for (times, leave) in cases {
        let punches: Vec<Punch> = times
            .iter()
            .map(|&(h, m, kind)| Punch {
                date: day,
                at: hm(h, m),
                kind,
                status: ApprovalStatus::Approved,
                source: PunchSource::Device,
            })
            .collect();
        let hourly: Vec<Leave> = leave
            .map(|(start, end)| Leave {
                id: "example".into(),
                date: day,
                kind: LeaveKind::Hourly { start, end },
                status: ApprovalStatus::Approved,
            })
            .into_iter()
            .collect();
        // As a day that is over, so `counted` says what the balance takes for it (a late entry's whole day).
        let one = DateRange {
            start: day,
            end: day,
        };
        let judged =
            rules::evaluate_month(policy, one, &punches, &hourly, day.add_days(1), &[], &[day]);
        examples.push(ExampleDto {
            punches: punches.iter().map(convert::punch).collect(),
            leave: leave.map(|(start, end)| dto::LeaveKind::Hourly { start, end }),
            state: convert::day_eval_state(judged.days.first().expect("one day")),
        });
    }
    HelpDto {
        version: dto::DTO_VERSION,
        policy: convert::policy(policy),
        remote_weekdays: remote_weekdays(policy),
        examples,
    }
}

/// The policy's telework weekdays, in week order.
pub fn remote_weekdays(policy: &Policy) -> Vec<Weekday> {
    use Weekday::*;
    [
        Saturday, Sunday, Monday, Tuesday, Wednesday, Thursday, Friday,
    ]
    .into_iter()
    .filter(|d| policy.telework_days.contains(d))
    .collect()
}

/// Leaves and leave requests in `range`, newest first.
pub fn leaves(
    i: &Inputs,
    range: DateRange,
    balance: Option<LeaveBalance>,
    overtime: &[store::OvertimePermit],
) -> LeavesDto {
    let mut list: Vec<&Leave> = i.leaves.iter().filter(|l| range.contains(l.date)).collect();
    list.sort_by(|a, b| b.date.cmp(&a.date).then_with(|| start(b).cmp(&start(a))));
    let mut overtime: Vec<dto::OvertimeDto> = overtime
        .iter()
        .filter(|o| range.contains(o.date))
        .map(|o| dto::OvertimeDto {
            id: o.id.clone(),
            date: o.date,
            jalali: o.date.jalali(),
            start: o.start,
            end: o.end,
            status: convert::approval(o.status),
        })
        .collect();
    overtime.sort_by_key(|o| std::cmp::Reverse((o.date, o.start)));
    let mut punch_requests: Vec<dto::PunchRequestDto> = i
        .punches
        .iter()
        .filter(|p| {
            matches!(p.source, PunchSource::Manual | PunchSource::Unlisted)
                && range.contains(p.date)
        })
        .map(|p| {
            let d = convert::punch(p);
            dto::PunchRequestDto {
                date: p.date,
                jalali: p.date.jalali(),
                at: d.at,
                kind: d.kind,
                status: d.status,
                unlisted: p.source == PunchSource::Unlisted,
            }
        })
        .collect();
    punch_requests.sort_by_key(|p| std::cmp::Reverse((p.date, p.at)));
    let mut missions = missions_of(i.punches, range);
    missions.sort_by_key(|m| std::cmp::Reverse((m.date, m.start)));
    let used = i.evaluate(range).leave_used;
    // What the waiting ones ask of the quota; an hourly leave may count for less than it asks.
    let used_pending = list
        .iter()
        .filter(|l| l.status == ApprovalStatus::Pending)
        .map(|l| match l.kind {
            LeaveKind::Hourly { start, end } => end - start,
            LeaveKind::Daily => i.policy.daily_leave,
            _ => Minutes::ZERO,
        })
        .fold(Minutes::ZERO, |a, b| a + b)
        .min(used);
    LeavesDto {
        version: dto::DTO_VERSION,
        range,
        leaves: list.into_iter().map(convert::leave).collect(),
        used,
        used_pending,
        balance,
        overtime,
        punch_requests,
        missions,
        daily_leave: i.policy.daily_leave,
        limits: None,
    }
}

/// The missions in `range`, whole again: each mission's In (its start) with the next Out of the
/// same day and status (its end). The adapter reads them in pairs and refuses overlapping ones.
fn missions_of(punches: &[Punch], range: DateRange) -> Vec<dto::MissionDto> {
    let mut mine: Vec<&Punch> = punches
        .iter()
        .filter(|p| p.source == PunchSource::Mission && range.contains(p.date))
        .collect();
    mine.sort_by_key(|p| (p.date, p.at, p.kind != PunchKind::In));
    let mut used = vec![false; mine.len()];
    let mut out = Vec::new();
    for (k, p) in mine.iter().enumerate() {
        if p.kind != PunchKind::In {
            continue;
        }
        let Some(e) = (k + 1..mine.len()).find(|&e| {
            !used[e]
                && mine[e].kind == PunchKind::Out
                && mine[e].date == p.date
                && mine[e].status == p.status
        }) else {
            continue;
        };
        used[e] = true;
        out.push(dto::MissionDto {
            date: p.date,
            jalali: p.date.jalali(),
            start: p.at,
            end: mine[e].at,
            status: convert::approval(p.status),
        });
    }
    out
}

fn start(l: &Leave) -> Minutes {
    match l.kind {
        LeaveKind::Hourly { start, .. } => start,
        LeaveKind::Daily | LeaveKind::Sick | LeaveKind::Women | LeaveKind::Unpaid => Minutes::ZERO,
    }
}

/// The profile screen from the cached page. Today's birthdays only count on the day the page
/// was read; the ones ahead come from those it greeted before (`seen`), within `days_ahead`
/// days (none when 0).
pub fn profile(
    p: Option<&store::Profile>,
    seen: &[store::SeenBirthday],
    today: Date,
    days_ahead: u32,
) -> dto::ProfileDto {
    let Some(p) = p else {
        return dto::ProfileDto {
            version: dto::DTO_VERSION,
            ..dto::ProfileDto::default()
        };
    };
    let next = p.birth_date.map(|b| next_birthday(b, today));
    let mut upcoming: Vec<dto::UpcomingBirthdayDto> = seen
        .iter()
        .filter(|s| Some(&s.name) != p.full_name.as_ref())
        .filter_map(|s| {
            let (date, days) = next_on(s.month, s.day, today)?;
            (1..=days_ahead)
                .contains(&days)
                .then(|| dto::UpcomingBirthdayDto {
                    name: s.name.clone(),
                    date,
                    jalali: date.jalali(),
                    days,
                })
        })
        .collect();
    upcoming.sort_by(|a, b| (a.days, &a.name).cmp(&(b.days, &b.name)));
    dto::ProfileDto {
        upcoming_birthdays: upcoming,
        version: dto::DTO_VERSION,
        loaded: true,
        full_name: p.full_name.clone(),
        personnel_no: p.personnel_no.clone(),
        birth_date: p.birth_date.map(Date::jalali),
        part: p.part.clone(),
        work_group: p.work_group.clone(),
        job_title: p.job_title.clone(),
        org_chart: p.org_chart.clone(),
        phone: p.phone.clone(),
        email: p.email.clone(),
        days_to_birthday: next.map(|(days, _)| days),
        turns: next.map(|(_, age)| age),
        // Both are the day's: shown only on the day the page was read.
        birthdays_today: if p.birthdays_on == Some(today) {
            p.birthdays.clone()
        } else {
            Vec::new()
        },
        occasions_today: if p.birthdays_on == Some(today) {
            p.occasions.clone()
        } else {
            Vec::new()
        },
    }
}

/// Days from `today` to the next birthday of someone born on `birth` (0 = today), and the age
/// they turn. Born on 30 Esfand: 29 Esfand in a common year.
fn next_birthday(birth: Date, today: Date) -> (u32, u32) {
    let b = birth.jalali();
    let (target, days) = next_on(b.month, b.day, today).expect("a valid Jalali month");
    (
        days,
        u32::try_from(target.jalali().year - b.year).unwrap_or(0),
    )
}

/// The next `month`/`day` on or after `today`, and the days to it (0 = today). The 30th of
/// Esfand falls on the 29th in a common year. `None` for a month that doesn't exist.
fn next_on(month: u8, day: u8, today: Date) -> Option<(Date, u32)> {
    if !(1..=12).contains(&month) {
        return None;
    }
    let t = today.jalali();
    let on = |year: i32| {
        Date::from_jalali(year, month, day)
            .or_else(|| Date::from_jalali(year, month, domain::jalali_month_len(year, month)))
    };
    let this = on(t.year)?;
    let target = if this >= today { this } else { on(t.year + 1)? };
    let (mut d, mut days) = (today, 0);
    while d < target {
        d = d.add_days(1);
        days += 1;
    }
    Some((target, days))
}
