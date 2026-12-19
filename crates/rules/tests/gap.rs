//! A break longer than the free gap needs a leave (asked 1405/09/25: "even if we had more than 5
//! minute breaks (entry/exit and enter again), we should submit day-off. so maybe warn the user
//! in here too (configurable as always, and make it default)"): `rules::long_gaps`,
//! `IssueKind::LongGap`, `Policy::gap_needs_leave`. Only a warning: the gap is deducted either
//! way. The times here are made up.

use domain::{
    ApprovalStatus, Date, DateRange, HourlyLeave, Leave, LeaveKind, Minutes, Punch, PunchKind,
    PunchSource,
};
use rules::{IssueKind, Policy, evaluate_month, long_gaps};

fn mehr(day: u8) -> Date {
    Date::from_jalali(1405, 7, day).unwrap()
}

fn t(hhmm: &str) -> Minutes {
    let (h, m) = hhmm.split_once(':').expect("HH:MM");
    Minutes::hm(h.parse().unwrap(), m.parse().unwrap())
}

fn at(kind: PunchKind, hhmm: &str) -> Punch {
    Punch {
        date: mehr(4),
        at: t(hhmm),
        kind,
        status: ApprovalStatus::Approved,
        source: PunchSource::Device,
    }
}

fn i(hhmm: &str) -> Punch {
    at(PunchKind::In, hhmm)
}

fn o(hhmm: &str) -> Punch {
    at(PunchKind::Out, hhmm)
}

fn leave(from: &str, to: &str) -> HourlyLeave {
    HourlyLeave {
        start: t(from),
        end: t(to),
        status: ApprovalStatus::Approved,
    }
}

fn gaps(punches: &[Punch], leaves: &[HourlyLeave]) -> Vec<(Minutes, Minutes)> {
    long_gaps(&Policy::default(), punches, leaves)
}

#[test]
fn a_break_of_the_free_gap_or_less_needs_nothing() {
    assert_eq!(
        gaps(&[i("08:00"), o("12:00"), i("12:05"), o("17:00")], &[]),
        vec![]
    );
    assert_eq!(gaps(&[i("08:00"), o("17:00")], &[]), vec![]);
}

#[test]
fn a_longer_break_needs_a_leave() {
    assert_eq!(
        gaps(&[i("08:00"), o("12:00"), i("12:06"), o("17:00")], &[]),
        vec![(t("12:00"), t("12:06"))]
    );
    // Two breaks, oldest first.
    assert_eq!(
        gaps(
            &[
                i("08:00"),
                o("10:30"),
                i("10:50"),
                o("13:00"),
                i("14:00"),
                o("17:00")
            ],
            &[]
        ),
        vec![(t("10:30"), t("10:50")), (t("13:00"), t("14:00"))]
    );
}

#[test]
fn an_hourly_leave_over_the_break_clears_it() {
    let day = [i("08:00"), o("12:00"), i("13:00"), o("17:00")];
    assert_eq!(gaps(&day, &[leave("12:00", "13:00")]), vec![]);
    // Wider than the break, or two leaves end to end, cover it too.
    assert_eq!(gaps(&day, &[leave("11:30", "13:30")]), vec![]);
    assert_eq!(
        gaps(&day, &[leave("12:00", "12:30"), leave("12:30", "13:00")]),
        vec![]
    );
    // What is left uncovered is a break of its own: 5 minutes is free, 30 isn't.
    assert_eq!(gaps(&day, &[leave("12:00", "12:55")]), vec![]);
    assert_eq!(
        gaps(&day, &[leave("12:00", "12:30")]),
        vec![(t("12:00"), t("13:00"))]
    );
    // A rejected leave covers nothing.
    let rejected = HourlyLeave {
        status: ApprovalStatus::Rejected,
        ..leave("12:00", "13:00")
    };
    assert_eq!(gaps(&day, &[rejected]), vec![(t("12:00"), t("13:00"))]);
}

#[test]
fn only_within_the_floating_hours() {
    // Coming back in the evening for overtime is no break.
    assert_eq!(
        gaps(&[i("08:00"), o("17:00"), i("18:00"), o("19:30")], &[]),
        vec![]
    );
    // Out at 16:30 and back at 18:00: the half hour before 17:00 needs the leave.
    assert_eq!(
        gaps(&[i("08:00"), o("16:30"), i("18:00"), o("19:30")], &[]),
        vec![(t("16:30"), t("17:00"))]
    );
    // A stay wholly before the counting window doesn't make a break before the entry.
    assert_eq!(
        gaps(&[i("05:00"), o("06:00"), i("08:00"), o("17:00")], &[]),
        vec![]
    );
}

#[test]
fn back_from_a_break_and_still_in() {
    // Today, in again after lunch: the break is known.
    assert_eq!(
        gaps(&[i("08:00"), o("12:00"), i("13:00")], &[]),
        vec![(t("12:00"), t("13:00"))]
    );
    // Two entries and no exit: where the break was is never guessed.
    assert_eq!(gaps(&[i("08:00"), i("13:00")], &[]), vec![]);
    assert_eq!(gaps(&[o("12:00"), i("13:00"), o("17:00")], &[]), vec![]);
}

#[test]
fn a_long_break_is_an_issue_that_leaves_the_balance_alone() {
    let d = mehr(4);
    let day = [i("08:00"), o("12:00"), i("13:00"), o("17:30")];
    let month = DateRange::jalali_month(1405, 7).unwrap();
    let run =
        |p: &Policy, leaves: &[Leave]| evaluate_month(p, month, &day, leaves, mehr(5), &[], &[d]);
    let kinds = |s: &rules::MonthSummary| {
        s.issues
            .iter()
            .filter(|x| x.date == d)
            .map(|x| x.kind)
            .collect::<Vec<_>>()
    };
    let on = Policy::default();
    let s = run(&on, &[]);
    assert_eq!(kinds(&s), vec![IssueKind::LongGap]);
    // The hour is deducted in full, as before: 9:30 present, 0:30 short.
    assert_eq!(s.balance, Minutes::hm(0, 30));
    let off = Policy {
        gap_needs_leave: false,
        ..Policy::default()
    };
    let s = run(&off, &[]);
    assert_eq!(kinds(&s), vec![]);
    assert_eq!(s.balance, Minutes::hm(0, 30));
    // A leave over the break clears it, and counts for the gap.
    let lunch = Leave {
        id: "L1".into(),
        date: d,
        kind: LeaveKind::Hourly {
            start: t("12:00"),
            end: t("13:00"),
        },
        status: ApprovalStatus::Approved,
    };
    let s = run(&on, std::slice::from_ref(&lunch));
    assert_eq!(kinds(&s), vec![]);
    assert_eq!(s.balance, Minutes(-30));
    // A whole-day leave or a day off isn't a day to take a break on.
    let thursday = mehr(2);
    let s = evaluate_month(
        &on,
        month,
        &[
            Punch {
                date: thursday,
                ..i("08:00")
            },
            Punch {
                date: thursday,
                ..o("10:00")
            },
            Punch {
                date: thursday,
                ..i("11:00")
            },
            Punch {
                date: thursday,
                ..o("12:00")
            },
        ],
        &[],
        mehr(5),
        &[],
        &[],
    );
    assert!(!s.issues.iter().any(|x| x.kind == IssueKind::LongGap));
}
