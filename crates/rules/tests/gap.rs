//! The gap rule (1405/08/26): leaving the office and coming back is punched; a gap of
//! `gap_free` minutes or less counts as presence, a longer one is deducted in full.

use domain::{ApprovalStatus, Date, HourlyLeave, Minutes, Punch, PunchKind, PunchSource};
use proptest::prelude::*;
use rules::{DayBreakdown, DayOutcome, Policy, compute_day, earliest_exit};

fn t(hhmm: &str) -> Minutes {
    let (h, m) = hhmm.split_once(':').expect("HH:MM");
    Minutes::hm(h.parse().unwrap(), m.parse().unwrap())
}

fn punch(kind: PunchKind, at: Minutes) -> Punch {
    Punch {
        date: Date::new(2026, 10, 11).unwrap(),
        at,
        kind,
        status: ApprovalStatus::Approved,
        source: PunchSource::Device,
    }
}

/// `"08:00-12:00 12:05-17:00"` → In/Out punches. A lone `"08:00-"` is an In with no Out.
fn punches(spec: &str) -> Vec<Punch> {
    spec.split_whitespace()
        .flat_map(|pair| {
            let (i, o) = pair.split_once('-').expect("in-out");
            let mut v = vec![punch(PunchKind::In, t(i))];
            if !o.is_empty() {
                v.push(punch(PunchKind::Out, t(o)));
            }
            v
        })
        .collect()
}

fn day(policy: &Policy, spec: &str, leaves: &[HourlyLeave]) -> DayBreakdown {
    match compute_day(policy, &punches(spec), leaves) {
        DayOutcome::Complete(b) => b,
        other => panic!("{spec:?} should be complete, got {other:?}"),
    }
}

fn with_gap_free(minutes: i32) -> Policy {
    Policy {
        gap_free: Minutes(minutes),
        ..Policy::default()
    }
}

#[test]
fn the_default_is_five_minutes() {
    assert_eq!(Policy::default().gap_free, Minutes(5));
}

#[test]
fn a_gap_of_exactly_five_minutes_counts_as_presence() {
    let b = day(&Policy::default(), "08:00-12:00 12:05-17:00", &[]);
    assert_eq!(b.bridged, Minutes(5));
    assert_eq!(b.presence, Minutes(540), "{b:?}");
    assert_eq!(b.result, Minutes::ZERO, "{b:?}");
}

#[test]
fn a_gap_of_six_minutes_is_deducted_in_full() {
    let b = day(&Policy::default(), "08:00-12:00 12:06-17:00", &[]);
    assert_eq!(b.bridged, Minutes::ZERO);
    assert_eq!(b.presence, Minutes(534), "{b:?}");
    assert_eq!(b.result, Minutes(6), "{b:?}");
}

#[test]
fn a_gap_of_one_hour_is_still_deducted() {
    let b = day(&Policy::default(), "08:00-12:00 13:00-17:30", &[]);
    assert_eq!(b.bridged, Minutes::ZERO);
    assert_eq!(b.result, Minutes(30), "{b:?}");
}

#[test]
fn only_the_short_gaps_are_bridged() {
    // 3 min and 5 min are free, the 30 min between 14:00 and 14:30 is not.
    let b = day(
        &Policy::default(),
        "08:00-11:00 11:03-14:00 14:05-14:30 15:00-18:00",
        &[],
    );
    assert_eq!(b.bridged, Minutes(8), "{b:?}");
    // 08:00..18:00 is 600, minus the 30 min gap.
    assert_eq!(b.presence, Minutes(570), "{b:?}");
    assert_eq!(b.result, Minutes(-30), "{b:?}");
}

#[test]
fn zero_turns_the_rule_off() {
    let b = day(&with_gap_free(0), "08:00-12:00 12:05-17:00", &[]);
    assert_eq!(b.bridged, Minutes::ZERO);
    assert_eq!(b.result, Minutes(5), "{b:?}");
}

#[test]
fn a_wider_allowance_bridges_more() {
    let b = day(&with_gap_free(10), "08:00-12:00 12:10-17:00", &[]);
    assert_eq!(b.bridged, Minutes(10));
    assert_eq!(b.result, Minutes::ZERO, "{b:?}");
}

#[test]
fn a_bridged_gap_is_not_core_hour_lateness_or_early_leaving() {
    // In at 09:00, a 4 min break, out at 17:00: nothing late, nothing early.
    let b = day(&Policy::default(), "09:00-12:00 12:04-17:00", &[]);
    assert_eq!((b.late, b.early), (Minutes::ZERO, Minutes::ZERO));
    assert_eq!(b.bridged, Minutes(4));
}

#[test]
fn a_leave_over_a_bridged_gap_is_not_counted_twice() {
    let leave = HourlyLeave {
        start: t("12:00"),
        end: t("12:05"),
        status: ApprovalStatus::Approved,
    };
    let b = day(&Policy::default(), "08:00-12:00 12:05-17:00", &[leave]);
    assert_eq!(b.bridged, Minutes(5));
    assert_eq!(b.leave, Minutes::ZERO, "the gap is already presence: {b:?}");
    assert_eq!(b.result, Minutes::ZERO, "{b:?}");
}

#[test]
fn a_leave_over_a_longer_gap_still_counts() {
    let leave = HourlyLeave {
        start: t("12:00"),
        end: t("13:00"),
        status: ApprovalStatus::Approved,
    };
    let b = day(&Policy::default(), "08:00-12:00 13:00-17:00", &[leave]);
    assert_eq!(b.bridged, Minutes::ZERO);
    assert_eq!(b.leave, Minutes(60), "{b:?}");
    assert_eq!(b.result, Minutes::ZERO, "{b:?}");
}

#[test]
fn bridging_never_touches_the_window_cut() {
    // The exit after 20:00 is cut as before; the short gap is bridged.
    let b = day(&Policy::default(), "08:00-12:00 12:03-21:00", &[]);
    assert_eq!(b.bridged, Minutes(3));
    assert_eq!(b.outside, Minutes(60), "{b:?}");
}

#[test]
fn the_earliest_exit_ignores_a_short_gap() {
    // In 08:00, out 12:00, in 12:04, still in: zero deficit at 17:00 only if the 4 min count.
    let policy = Policy::default();
    let leaves: [HourlyLeave; 0] = [];
    let exit = earliest_exit(&policy, &punches("08:00-12:00 12:04-"), &leaves).unwrap();
    assert_eq!(exit, t("17:00"));
    let with_long_gap = earliest_exit(&policy, &punches("08:00-12:00 12:30-"), &leaves).unwrap();
    assert_eq!(with_long_gap, t("17:30"));
}

proptest! {
    /// The gap is bridged exactly when it is within the allowance; the breakdown's terms always
    /// add up, and bridging never makes a day worse.
    #[test]
    fn bridging_matches_the_allowance(gap in 0i32..40, allowance in 0i32..20) {
        let first_out = Minutes::hm(12, 0);
        let spec = format!(
            "08:00-12:00 {:02}:{:02}-17:00",
            (first_out.0 + gap) / 60,
            (first_out.0 + gap) % 60
        );
        let with = day(&with_gap_free(allowance), &spec, &[]);
        let without = day(&with_gap_free(0), &spec, &[]);
        let bridged = gap <= allowance && gap > 0;
        prop_assert_eq!(with.bridged, if bridged { Minutes(gap) } else { Minutes::ZERO });
        prop_assert_eq!(with.worked, with.presence + with.leave - with.late - with.early);
        prop_assert!(with.result <= without.result);
        prop_assert_eq!(without.bridged, Minutes::ZERO);
    }
}
