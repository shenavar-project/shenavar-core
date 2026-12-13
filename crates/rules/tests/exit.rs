use domain::{ApprovalStatus, Date, HourlyLeave, Minutes, Punch, PunchKind, PunchSource};
use proptest::prelude::*;
use rules::{DayOutcome, Policy, compute_day, earliest_exit, exit_for};

fn p(kind: PunchKind, at: Minutes) -> Punch {
    Punch {
        date: Date::new(2026, 10, 11).unwrap(),
        at,
        kind,
        status: ApprovalStatus::Approved,
        source: PunchSource::Device,
    }
}

/// The system's own scoring: `fixed_shortage_double` off (on by default since 1405/09/11; the
/// doubling makes a late arrival's zero out of reach, see `the_default_doubling_...` below).
fn plain() -> Policy {
    Policy {
        fixed_shortage_double: false,
        ..Policy::default()
    }
}

fn exit(punches: &[Punch], leaves: &[HourlyLeave]) -> Option<Minutes> {
    earliest_exit(&plain(), punches, leaves)
}

fn no_window() -> Policy {
    let (count_from, count_until) = rules::NO_WINDOW;
    Policy {
        count_from,
        count_until,
        ..plain()
    }
}

#[test]
fn single_entry() {
    use PunchKind::In;
    assert_eq!(
        exit(&[p(In, Minutes::hm(8, 20))], &[]),
        Some(Minutes::hm(17, 20))
    );
    assert_eq!(
        exit(&[p(In, Minutes::hm(10, 20))], &[]),
        Some(Minutes::hm(19, 40)),
        "late adds L, not 0"
    );
    assert_eq!(
        exit(&[p(In, Minutes::hm(6, 0))], &[]),
        Some(Minutes::hm(16, 30)),
        "counts from 07:30"
    );
    assert_eq!(
        earliest_exit(&no_window(), &[p(In, Minutes::hm(6, 0))], &[]),
        Some(Minutes::hm(15, 30)),
        "without the window, E applies before 16:00"
    );
}

/// Time after 20:00 never counts: arriving late enough, zero can't be reached today.
/// Without doubling, a late entry needs only its own nine hours: in at 10:20, out at 19:20.
#[test]
fn single_entry_without_doubling() {
    use PunchKind::In;
    let single = Policy {
        core_double: false,
        ..plain()
    };
    let exit = |at| earliest_exit(&single, &[p(In, at)], &[]);
    assert_eq!(exit(Minutes::hm(10, 20)), Some(Minutes::hm(19, 20)));
    assert_eq!(exit(Minutes::hm(8, 20)), Some(Minutes::hm(17, 20)));
    assert_eq!(exit(Minutes::hm(11, 0)), Some(Minutes::hm(20, 0)));
}

#[test]
fn none_when_zero_is_past_the_window() {
    use PunchKind::In;
    // Lateness counts twice: worked = (20:00 − in) − (in − 10:00) ≥ 9:00 needs in ≤ 10:30.
    assert_eq!(
        exit(&[p(In, Minutes::hm(10, 30))], &[]),
        Some(Minutes::hm(20, 0))
    );
    assert_eq!(exit(&[p(In, Minutes::hm(10, 31))], &[]), None);
    assert_eq!(exit(&[p(In, Minutes::hm(20, 30))], &[]), None);
    assert_eq!(
        earliest_exit(&no_window(), &[p(In, Minutes::hm(11, 30))], &[]),
        Some(Minutes::hm(22, 0))
    );
}

/// On by default: a late arrival's fixed-day shortage doubles, so the evening can't clear it
/// (in 10:20, the day at 20:00 still owes 2:40), while an on-time entry is unaffected.
#[test]
fn the_default_doubling_takes_a_late_zero_out_of_reach() {
    use PunchKind::In;
    let policy = Policy::default();
    assert!(policy.fixed_shortage_double);
    assert_eq!(
        earliest_exit(&policy, &[p(In, Minutes::hm(10, 20))], &[]),
        None
    );
    assert_eq!(
        earliest_exit(&policy, &[p(In, Minutes::hm(8, 20))], &[]),
        Some(Minutes::hm(17, 20))
    );
}

#[test]
fn with_morning_leave() {
    let leave = HourlyLeave {
        start: Minutes::hm(8, 0),
        end: Minutes::hm(11, 0),
        status: ApprovalStatus::Approved,
    };
    assert_eq!(
        exit(&[p(PunchKind::In, Minutes::hm(11, 0))], &[leave]),
        Some(Minutes::hm(17, 0))
    );
}

#[test]
fn after_a_mid_day_gap() {
    use PunchKind::*;
    let punches = [
        p(In, Minutes::hm(8, 0)),
        p(Out, Minutes::hm(12, 0)),
        p(In, Minutes::hm(13, 0)),
    ];
    assert_eq!(exit(&punches, &[]), Some(Minutes::hm(18, 0)));
}

#[test]
fn none_when_not_clocked_in() {
    use PunchKind::*;
    assert_eq!(exit(&[], &[]), None);
    assert_eq!(
        exit(&[p(In, Minutes::hm(8, 0)), p(Out, Minutes::hm(17, 0))], &[]),
        None
    );
}

/// With the period's balance in it: a deficit so far means staying longer, overtime so far
/// means leaving earlier (where the early exit counts twice before 16:00).
#[test]
fn exit_for_a_target_result() {
    let policy = plain();
    let entry = [p(PunchKind::In, Minutes::hm(8, 0))];
    let at = |target| exit_for(&policy, &entry, &[], target);
    assert_eq!(at(Minutes::ZERO), Some(Minutes::hm(17, 0)));
    // 1:30 deficit so far: today needs 1:30 overtime.
    assert_eq!(at(Minutes::hm(-1, -30)), Some(Minutes::hm(18, 30)));
    // 0:40 overtime so far: today may end 0:40 short.
    assert_eq!(at(Minutes::hm(0, 40)), Some(Minutes::hm(16, 20)));
    // 2:00 overtime: 17:00 → 16:00 uses 1:00; before 16:00 each minute costs two (E), so 15:30.
    assert_eq!(at(Minutes::hm(2, 0)), Some(Minutes::hm(15, 30)));
    // More than a whole day of overtime: right away.
    assert_eq!(at(Minutes::hm(20, 0)), Some(Minutes::hm(8, 0)));
    assert_eq!(at(Minutes::ZERO), earliest_exit(&policy, &entry, &[]));
}

proptest! {
    /// Leaving at the earliest exit gives no deficit; one minute earlier gives a deficit.
    #[test]
    fn earliest_exit_is_tight(first_in in 300i32..=780) {
        let policy = Policy::default();
        let entry = p(PunchKind::In, Minutes(first_in));
        let result_at = |t: Minutes| match compute_day(&policy, &[entry, p(PunchKind::Out, t)], &[]) {
            DayOutcome::Complete(b) => b.result,
            other => panic!("{other:?}"),
        };
        match earliest_exit(&policy, &[entry], &[]) {
            Some(at) => {
                prop_assert!(at <= policy.count_until);
                prop_assert!(result_at(at) <= Minutes::ZERO);
                prop_assert!(result_at(at - Minutes(1)) > Minutes::ZERO);
            }
            // Out of reach: even leaving at the window's end leaves a deficit.
            None => prop_assert!(result_at(policy.count_until) > Minutes::ZERO),
        }
    }

    /// The window only ever takes time away, and nothing after its end counts.
    #[test]
    fn the_window_only_cuts(first_in in 240i32..=900, out in 600i32..=1380, extra in 1i32..=60) {
        prop_assume!(out > first_in);
        let day = |policy: &Policy, o: i32| match compute_day(policy, &[p(PunchKind::In, Minutes(first_in)), p(PunchKind::Out, Minutes(o))], &[]) {
            DayOutcome::Complete(b) => b,
            other => panic!("{other:?}"),
        };
        let policy = plain();
        let (cut, all) = (day(&policy, out), day(&no_window(), out));
        prop_assert!(cut.worked <= all.worked);
        prop_assert_eq!(cut.presence + cut.outside, all.presence);
        let until = policy.count_until.0;
        if out >= until {
            prop_assert_eq!(day(&policy, out + extra).result, cut.result);
        }
    }

    /// Leaving later never increases the deficit.
    #[test]
    fn later_exit_never_hurts(first_in in 300i32..=780, out in 600i32..=1320, extra in 1i32..=120) {
        prop_assume!(out > first_in);
        let policy = Policy::default();
        let day = |o: i32| match compute_day(&policy, &[p(PunchKind::In, Minutes(first_in)), p(PunchKind::Out, Minutes(o))], &[]) {
            DayOutcome::Complete(b) => b.result,
            other => panic!("{other:?}"),
        };
        prop_assert!(day(out + extra) <= day(out));
    }
}

/// Out and back in the same minute is still clocked in: the 18 minutes count, nothing is missing.
#[test]
fn out_and_back_in_the_same_minute_still_gives_an_exit() {
    use PunchKind::{In, Out};
    let (entry, out, back) = (
        p(In, Minutes::hm(10, 0)),
        p(Out, Minutes::hm(10, 18)),
        p(In, Minutes::hm(10, 18)),
    );
    let one_stay = exit(&[p(In, Minutes::hm(10, 0))], &[]);
    assert!(one_stay.is_some());
    for punches in [[entry, out, back], [entry, back, out]] {
        assert_eq!(exit(&punches, &[]), one_stay, "{punches:?}");
    }
}
