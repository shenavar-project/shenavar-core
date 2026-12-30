//! Problem days (asked 1405/09/25): a day with a punch that doesn't pair, or an hourly leave that
//! doesn't fit, counts in the balance with what it does have and stays a problem; an entry after
//! the core start is a problem of its own (`IssueKind::LateEntry`), cleared by an hourly leave that
//! reaches the entry, and counted as absent until a leave is filed (`Policy::late_entry_absent`, on
//! by default; asked the same day). The times here are made up.

use domain::{
    ApprovalStatus, Date, DateRange, Leave, LeaveKind, Minutes, Punch, PunchKind, PunchSource,
};
use rules::{
    DayEval, DayOutcome, DayStatus, IncompleteReason, IssueKind, Policy, evaluate_month, unpaired,
};

fn mehr(day: u8) -> Date {
    Date::from_jalali(1405, 7, day).unwrap()
}

fn month() -> DateRange {
    DateRange::jalali_month(1405, 7).unwrap()
}

fn all_known() -> Vec<Date> {
    month().days().collect()
}

fn t(hhmm: &str) -> Minutes {
    let (h, m) = hhmm.split_once(':').expect("HH:MM");
    Minutes::hm(h.parse().unwrap(), m.parse().unwrap())
}

fn at(date: Date, kind: PunchKind, hhmm: &str) -> Punch {
    Punch {
        date,
        at: t(hhmm),
        kind,
        status: ApprovalStatus::Approved,
        source: PunchSource::Device,
    }
}

fn i(date: Date, hhmm: &str) -> Punch {
    at(date, PunchKind::In, hhmm)
}

fn o(date: Date, hhmm: &str) -> Punch {
    at(date, PunchKind::Out, hhmm)
}

fn hourly(date: Date, from: &str, to: &str) -> Leave {
    Leave {
        id: format!("L{from}"),
        date,
        kind: LeaveKind::Hourly {
            start: t(from),
            end: t(to),
        },
        status: ApprovalStatus::Approved,
    }
}

fn eval(summary: &rules::MonthSummary, date: Date) -> DayEval {
    *summary.days.iter().find(|d| d.date == date).unwrap()
}

fn issues(summary: &rules::MonthSummary, date: Date) -> Vec<IssueKind> {
    summary
        .issues
        .iter()
        .filter(|x| x.date == date)
        .map(|x| x.kind)
        .collect()
}

fn times(punches: &[Punch]) -> Vec<(PunchKind, Minutes)> {
    punches.iter().map(|p| (p.kind, p.at)).collect()
}

// ---- Which punches don't pair

#[test]
fn a_day_that_pairs_has_nothing_unpaired() {
    let d = mehr(4);
    assert!(unpaired(&[i(d, "08:00"), o(d, "17:00")]).is_empty());
    // Overlapping pairs count once and still pair.
    assert!(unpaired(&[i(d, "08:10"), i(d, "09:40"), o(d, "17:10"), o(d, "17:40")]).is_empty());
    // Out and back in the same minute, listed in either order.
    assert!(unpaired(&[i(d, "08:00"), i(d, "12:00"), o(d, "12:00"), o(d, "17:00")]).is_empty());
}

#[test]
fn two_entries_and_no_exit_are_both_unpaired() {
    let d = mehr(4);
    let left = unpaired(&[i(d, "07:40"), i(d, "16:50")]);
    assert_eq!(
        times(&left),
        vec![(PunchKind::In, t("07:40")), (PunchKind::In, t("16:50"))]
    );
}

#[test]
fn the_entry_after_the_last_pair_is_the_one_without_an_exit() {
    let d = mehr(4);
    let left = unpaired(&[
        i(d, "07:50"),
        o(d, "09:30"),
        i(d, "10:05"),
        o(d, "10:40"),
        i(d, "13:15"),
    ]);
    assert_eq!(times(&left), vec![(PunchKind::In, t("13:15"))]);
}

#[test]
fn a_lone_exit_lacks_its_entry_and_both_sides_can_lack() {
    let d = mehr(4);
    assert_eq!(
        times(&unpaired(&[o(d, "16:20")])),
        vec![(PunchKind::Out, t("16:20"))]
    );
    let both = unpaired(&[o(d, "08:10"), i(d, "16:40")]);
    assert_eq!(
        times(&both),
        vec![(PunchKind::Out, t("08:10")), (PunchKind::In, t("16:40"))]
    );
}

#[test]
fn an_exit_closes_the_latest_open_entry() {
    let d = mehr(4);
    let left = unpaired(&[i(d, "08:00"), i(d, "09:00"), o(d, "17:00")]);
    assert_eq!(times(&left), vec![(PunchKind::In, t("08:00"))]);
}

#[test]
fn rejected_punches_and_those_under_a_mission_are_not_unpaired() {
    let d = mehr(4);
    let rejected = Punch {
        status: ApprovalStatus::Rejected,
        ..i(d, "12:00")
    };
    assert!(unpaired(&[i(d, "08:00"), o(d, "17:00"), rejected]).is_empty());
    let mission = |kind, hhmm| Punch {
        source: PunchSource::Mission,
        ..at(d, kind, hhmm)
    };
    let day = [
        i(d, "08:00"),
        mission(PunchKind::In, "08:00"),
        mission(PunchKind::Out, "17:00"),
    ];
    assert!(unpaired(&day).is_empty());
}

// ---- What a problem day counts

#[test]
fn a_past_day_without_its_exit_counts_only_its_pairs() {
    let p = Policy::default();
    let d = mehr(4);
    let punches = [i(d, "08:00"), o(d, "12:00"), i(d, "13:00")];
    let s = evaluate_month(&p, month(), &punches, &[], mehr(8), &[], &[d]);
    let e = eval(&s, d);
    assert_eq!(
        e.status,
        DayStatus::Done(DayOutcome::Incomplete(IncompleteReason::UnpairedPunch))
    );
    let b = e.counted.expect("a past problem day is counted");
    // 08:00–12:00 only; the lone entry adds nothing, and no core-hour penalty is guessed.
    assert_eq!(b.presence, Minutes::hm(4, 0));
    assert_eq!(
        (b.late, b.early, b.doubled),
        (Minutes::ZERO, Minutes::ZERO, Minutes::ZERO)
    );
    assert_eq!(b.result, Minutes::hm(5, 0));
    assert_eq!(e.figure(), Some(b));
    // Still a problem.
    assert!(issues(&s, d).contains(&IssueKind::UnpairedPunch));
    assert_eq!(s.balance, Minutes::hm(5, 0));
}

#[test]
fn two_entries_and_no_exit_owe_the_whole_day() {
    let p = Policy::default();
    let d = mehr(4);
    let s = evaluate_month(
        &p,
        month(),
        &[i(d, "07:40"), i(d, "16:50")],
        &[],
        mehr(5),
        &[],
        &[d],
    );
    let b = eval(&s, d).counted.expect("counted");
    assert_eq!(b.presence, Minutes::ZERO);
    assert_eq!(b.result, p.required);
    assert_eq!(s.balance, p.required);
}

#[test]
fn today_and_days_ahead_are_not_counted_while_incomplete() {
    let p = Policy::default();
    let today = mehr(19);
    let s = evaluate_month(&p, month(), &[o(today, "16:20")], &[], today, &[], &[]);
    let e = eval(&s, today);
    assert!(matches!(
        e.status,
        DayStatus::Done(DayOutcome::Incomplete(_))
    ));
    assert_eq!(e.counted, None);
    assert_eq!(e.figure(), None);
    assert_eq!(s.balance, Minutes::ZERO);
}

#[test]
fn a_day_whose_leave_does_not_fit_counts_without_that_leave() {
    let p = Policy::default();
    let d = mehr(4);
    // A leave that starts before the entry but not at 08:00 can't be placed.
    let s = evaluate_month(
        &p,
        month(),
        &[i(d, "10:20"), o(d, "17:00")],
        &[hourly(d, "09:50", "10:20")],
        mehr(5),
        &[],
        &[d],
    );
    let e = eval(&s, d);
    assert_eq!(
        e.status,
        DayStatus::Done(DayOutcome::Incomplete(IncompleteReason::InvalidLeave))
    );
    // The day's own formula, penalties included (its pairs are whole): 10:20–17:00 is 4:40.
    let b = e.counted.expect("counted");
    assert_eq!(b.leave, Minutes::ZERO);
    assert_eq!(b.result, Minutes::hm(4, 40));
    assert_eq!(s.balance, Minutes::hm(4, 40));
    assert_eq!(s.leave_used, Minutes::ZERO);
    assert!(issues(&s, d).contains(&IssueKind::InvalidLeave));
}

#[test]
fn the_leaves_that_fit_still_count_beside_one_that_does_not() {
    let p = Policy::default();
    let d = mehr(4);
    let s = evaluate_month(
        &p,
        month(),
        &[i(d, "11:00"), o(d, "17:00")],
        &[hourly(d, "08:00", "11:00"), hourly(d, "17:30", "18:00")],
        mehr(5),
        &[],
        &[d],
    );
    let b = eval(&s, d).counted.expect("counted");
    assert_eq!(b.leave, Minutes::hm(3, 0));
    assert_eq!(b.result, Minutes::ZERO);
    assert_eq!(s.leave_used, Minutes::hm(3, 0));
}

#[test]
fn complete_days_have_their_own_figure_and_nothing_counted_apart() {
    let p = Policy::default();
    let d = mehr(4);
    let s = evaluate_month(
        &p,
        month(),
        &[i(d, "08:00"), o(d, "18:00")],
        &[],
        mehr(5),
        &[],
        &[d],
    );
    let e = eval(&s, d);
    assert_eq!(e.counted, None);
    assert_eq!(e.figure().map(|b| b.result), Some(Minutes(-60)));
}

// ---- Entry after the core start

#[test]
fn an_entry_after_the_core_start_counts_the_whole_day_until_a_leave() {
    let p = Policy {
        late_entry_absent: true,
        ..Policy::default()
    };
    let d = mehr(4);
    let day = [i(d, "10:20"), o(d, "17:00")];
    let s = evaluate_month(&p, month(), &day, &[], mehr(5), &[], &[d]);
    assert_eq!(issues(&s, d), vec![IssueKind::LateEntry]);
    // The day keeps its own figure; the balance takes the whole day.
    let e = eval(&s, d);
    let DayStatus::Done(DayOutcome::Complete(own)) = e.status else {
        panic!("{:?}", e.status)
    };
    assert_eq!(own.result, Minutes::hm(4, 40));
    let counted = e.counted.expect("counted as absent");
    assert_eq!(
        (counted.worked, counted.result),
        (Minutes::ZERO, p.required)
    );
    assert_eq!(e.figure(), Some(counted));
    assert!(e.late_absent);
    assert_eq!(s.balance, p.required);
    assert_eq!(s.leave_used, Minutes::ZERO);
}

#[test]
fn by_default_a_late_day_counts_its_hours() {
    let p = Policy::default();
    assert!(!p.late_entry_absent);
    let d = mehr(4);
    let s = evaluate_month(
        &p,
        month(),
        &[i(d, "10:20"), o(d, "17:00")],
        &[],
        mehr(5),
        &[],
        &[d],
    );
    assert_eq!(issues(&s, d), vec![IssueKind::LateEntry]);
    assert_eq!(eval(&s, d).counted, None);
    assert!(!eval(&s, d).late_absent);
    assert_eq!(s.balance, Minutes::hm(4, 40));
    // A late day without its exit still counts its pairs (none here: the whole day).
    let s = evaluate_month(&p, month(), &[i(d, "10:40")], &[], mehr(5), &[], &[d]);
    assert_eq!(s.balance, p.required);
}

#[test]
fn an_entry_at_the_core_start_or_before_is_not() {
    let p = Policy::default();
    let d = mehr(4);
    let s = evaluate_month(
        &p,
        month(),
        &[i(d, "10:00"), o(d, "17:00")],
        &[],
        mehr(5),
        &[],
        &[d],
    );
    assert!(issues(&s, d).is_empty());
    // The first entry decides: a later one after a pair doesn't.
    let day = [i(d, "08:30"), o(d, "11:00"), i(d, "11:30"), o(d, "17:30")];
    let s = evaluate_month(&p, month(), &day, &[], mehr(5), &[], &[d]);
    assert!(!issues(&s, d).contains(&IssueKind::LateEntry));
}

#[test]
fn a_leave_reaching_the_entry_clears_it_one_ending_before_does_not() {
    let p = Policy {
        late_entry_absent: true,
        ..Policy::default()
    };
    let d = mehr(4);
    let punches = [i(d, "10:30"), o(d, "17:00")];
    let with = |leave: Leave| evaluate_month(&p, month(), &punches, &[leave], mehr(5), &[], &[d]);
    // Up to the entry: the day is fine, and counts its hours (0 here, 2:30 of leave).
    let s = with(hourly(d, "08:00", "10:30"));
    assert!(issues(&s, d).is_empty(), "{:?}", issues(&s, d));
    assert_eq!(eval(&s, d).counted, None);
    assert_eq!(
        (s.balance, s.leave_used),
        (Minutes::ZERO, Minutes::hm(2, 30))
    );
    // Waiting for approval counts as well; rejected doesn't.
    let pending = Leave {
        status: ApprovalStatus::Pending,
        ..hourly(d, "08:00", "10:30")
    };
    assert!(!issues(&with(pending), d).contains(&IssueKind::LateEntry));
    let rejected = Leave {
        status: ApprovalStatus::Rejected,
        ..hourly(d, "08:00", "10:30")
    };
    assert!(issues(&with(rejected), d).contains(&IssueKind::LateEntry));
    // Ending before the entry: still late, still the whole day.
    let s = with(hourly(d, "08:00", "10:00"));
    assert!(issues(&s, d).contains(&IssueKind::LateEntry));
    assert_eq!(s.balance, p.required);
    // An evening leave filed on a late day still uses its quota while the day counts whole.
    let early = [i(d, "10:30"), o(d, "15:00")];
    let s = evaluate_month(
        &p,
        month(),
        &early,
        &[hourly(d, "15:00", "17:00")],
        mehr(5),
        &[],
        &[d],
    );
    assert_eq!((s.balance, s.leave_used), (p.required, Minutes::hm(2, 0)));
    let day_off = Leave {
        id: "D".into(),
        date: d,
        kind: LeaveKind::Daily,
        status: ApprovalStatus::Pending,
    };
    let s = evaluate_month(&p, month(), &punches, &[day_off], mehr(5), &[], &[d]);
    assert!(!issues(&s, d).contains(&IssueKind::LateEntry));
    // A day off: 0, and its quota.
    assert_eq!((s.balance, s.leave_used), (Minutes::ZERO, p.daily_leave));
}

#[test]
fn a_late_entry_shows_today_and_on_a_remote_day_and_on_an_incomplete_day() {
    let p = Policy {
        late_entry_absent: true,
        ..Policy::default()
    };
    // Today, still at work.
    let today = mehr(19);
    let s = evaluate_month(&p, month(), &[i(today, "10:15")], &[], today, &[], &[]);
    assert_eq!(eval(&s, today).status, DayStatus::InProgress);
    assert_eq!(issues(&s, today), vec![IssueKind::LateEntry]);
    // Today may still get its leave: not counted as absent.
    assert_eq!(eval(&s, today).counted, None);
    let done = [i(today, "10:15"), o(today, "13:00")];
    let s = evaluate_month(&p, month(), &done, &[], today, &[], &[]);
    assert!(issues(&s, today).contains(&IssueKind::LateEntry));
    assert_eq!(eval(&s, today).counted, None);
    // 7 Mehr is a Tuesday (remote); 6 Mehr has no exit.
    let day = [
        i(mehr(7), "11:00"),
        o(mehr(7), "18:00"),
        i(mehr(6), "10:40"),
    ];
    let s = evaluate_month(&p, month(), &day, &[], mehr(8), &[], &all_known());
    assert!(issues(&s, mehr(7)).contains(&IssueKind::LateEntry));
    assert!(issues(&s, mehr(6)).contains(&IssueKind::LateEntry));
    assert!(issues(&s, mehr(6)).contains(&IssueKind::UnpairedPunch));
    // Both count the whole day.
    assert_eq!(
        eval(&s, mehr(7)).figure().map(|b| b.result),
        Some(p.required)
    );
    assert_eq!(
        eval(&s, mehr(6)).figure().map(|b| b.result),
        Some(p.required)
    );
}

#[test]
fn a_rejected_or_off_day_entry_is_not_a_late_entry() {
    let p = Policy::default();
    let d = mehr(4);
    let rejected = Punch {
        status: ApprovalStatus::Rejected,
        ..i(d, "07:50")
    };
    // The rejected 07:50 doesn't count: the day's entry is 10:10.
    let s = evaluate_month(
        &p,
        month(),
        &[rejected, i(d, "10:10"), o(d, "17:00")],
        &[],
        mehr(5),
        &[],
        &[d],
    );
    assert!(issues(&s, d).contains(&IssueKind::LateEntry));
    // 2 Mehr is a Thursday.
    let s = evaluate_month(
        &p,
        month(),
        &[i(mehr(2), "11:00"), o(mehr(2), "13:00")],
        &[],
        mehr(5),
        &[],
        &[],
    );
    assert!(!issues(&s, mehr(2)).contains(&IssueKind::LateEntry));
}
