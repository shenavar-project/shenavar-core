use domain::{ApprovalStatus, Date, HourlyLeave, Minutes, Punch, PunchKind, PunchSource};
use rules::{DayOutcome, IncompleteReason, Policy, compute_day};

fn t(hhmm: &str) -> Minutes {
    let (h, m) = hhmm.split_once(':').expect("HH:MM");
    Minutes::hm(h.parse().unwrap(), m.parse().unwrap())
}

fn punch(kind: PunchKind, at: &str) -> Punch {
    Punch {
        date: Date::new(2026, 10, 11).unwrap(),
        at: t(at),
        kind,
        status: ApprovalStatus::Approved,
        source: PunchSource::Device,
    }
}

/// `"08:00-12:00 13:00-17:30"` → In/Out punches. A lone `"08:00-"` is an In with no Out.
fn punches(spec: &str) -> Vec<Punch> {
    spec.split_whitespace()
        .flat_map(|pair| {
            let (i, o) = pair.split_once('-').expect("in-out");
            let mut v = vec![punch(PunchKind::In, i)];
            if !o.is_empty() {
                v.push(punch(PunchKind::Out, o));
            }
            v
        })
        .collect()
}

fn leaves(spec: &str) -> Vec<HourlyLeave> {
    spec.split_whitespace()
        .map(|pair| {
            let (s, e) = pair.split_once('-').expect("start-end");
            HourlyLeave {
                start: t(s),
                end: t(e),
                status: ApprovalStatus::Approved,
            }
        })
        .collect()
}

/// Expected `result` (positive = deficit) and leave used, or the incomplete reason.
enum Want {
    Result { result: i32, leave: i32 },
    Incomplete(IncompleteReason),
}

/// The system's own scoring, the required table: `fixed_shortage_double` off, since it is on by
/// default (asked 1405/09/11) and `passing_the_fixed_hours_doubles_the_shortage` covers it.
fn plain() -> Policy {
    Policy {
        fixed_shortage_double: false,
        ..Policy::default()
    }
}

fn check(punch_spec: &str, leave_spec: &str, want: Want) {
    check_with(&plain(), punch_spec, leave_spec, want);
}

/// The policy with no `count_from`/`count_until` limit: for cases the system scored before it.
fn no_window() -> Policy {
    let (count_from, count_until) = rules::NO_WINDOW;
    Policy {
        count_from,
        count_until,
        ..plain()
    }
}

fn check_with(policy: &Policy, punch_spec: &str, leave_spec: &str, want: Want) {
    let got = compute_day(policy, &punches(punch_spec), &leaves(leave_spec));
    let case = format!("punches {punch_spec:?}, leaves {leave_spec:?}");
    match (want, got) {
        (Want::Result { result, leave }, DayOutcome::Complete(b)) => {
            assert_eq!(b.result, Minutes(result), "result for {case}: {b:?}");
            assert_eq!(b.leave, Minutes(leave), "leave for {case}: {b:?}");
            assert_eq!(
                b.worked,
                b.presence + b.leave - b.late - b.early,
                "worked formula for {case}"
            );
            assert_eq!(
                b.result,
                policy.required - b.worked,
                "result formula for {case}"
            );
        }
        (Want::Incomplete(reason), got) => {
            assert_eq!(got, DayOutcome::Incomplete(reason), "{case}")
        }
        (Want::Result { .. }, got) => panic!("expected a complete day for {case}, got {got:?}"),
    }
}

fn result(result: i32) -> Want {
    Want::Result { result, leave: 0 }
}

/// The required cases from CLAUDE.md. Results in minutes, positive = deficit.
#[test]
fn required_cases() {
    check("08:00-17:00", "", result(0));
    check("09:30-17:00", "", result(90));
    check("10:20-17:00", "", result(160));
    check("08:30-15:30", "", result(150));
    check("10:20-19:40", "", result(0));
    check("08:00-18:00", "", result(-60));
    check(
        "11:00-17:00",
        "08:00-11:00",
        Want::Result {
            result: 0,
            leave: 180,
        },
    );
    check(
        "08:00-15:00",
        "15:00-17:00",
        Want::Result {
            result: 0,
            leave: 120,
        },
    );
    check("08:00-12:00 13:00-17:30", "", result(30));
    check(
        "08:00-",
        "",
        Want::Incomplete(IncompleteReason::UnpairedPunch),
    );
}

/// With `core_double` off, lateness and early leaving in core hours cost only the time not
/// present: `L` and `E` are 0, so `worked = presence + leave`.
#[test]
fn core_hours_without_doubling() {
    let single = Policy {
        core_double: false,
        ..plain()
    };
    let check = |p: &str, l: &str, want| check_with(&single, p, l, want);
    check("08:00-17:00", "", result(0));
    check("09:30-17:00", "", result(90));
    check("10:20-17:00", "", result(140)); // 2:40 with doubling
    check("08:30-15:30", "", result(120)); // 2:30 with doubling
    check("10:20-19:20", "", result(0));
    check(
        "11:00-17:00",
        "08:00-11:00",
        Want::Result {
            result: 0,
            leave: 180,
        },
    );
    check("05:00-06:00 11:00-17:00", "", result(180)); // 4:00 with doubling
    match compute_day(&single, &punches("10:20-15:00"), &[]) {
        DayOutcome::Complete(b) => {
            assert_eq!((b.late, b.early), (Minutes::ZERO, Minutes::ZERO));
            assert_eq!(b.worked, b.presence + b.leave - b.late - b.early);
        }
        other => panic!("{other:?}"),
    }
}

/// Work before 08:00 counts from 07:30 (the window), and leaving before 16:00 still costs `E`.
#[test]
fn early_arrival_before_float_start() {
    check("07:30-16:30", "", result(0));
    check("06:00-15:30", "", result(90));
    check("06:00-15:00", "", result(150));
    // Without the window, all of it counts (the system through 1405/07/20).
    check_with(&no_window(), "06:00-15:30", "", result(0));
    check_with(&no_window(), "06:00-15:00", "", result(60));
}

/// Entries before 07:30 count from 07:30, exits after 20:00 until 20:00 (decided 1405/08/20).
#[test]
fn the_window_cuts_presence() {
    check("07:00-17:00", "", result(-30));
    check("08:00-21:00", "", result(-180));
    check("07:30-20:00", "", result(-210));
    // A pair wholly outside drops out: first_in is 11:00, so `L` is 1:00.
    check("05:00-06:00 11:00-17:00", "", result(240));
    // Only outside: as if no punch counted, the whole day is owed (still a complete day).
    check("05:00-07:00", "", result(540));
    check("20:30-22:00", "", result(540));
    let b = match compute_day(&Policy::default(), &punches("06:45-20:10"), &[]) {
        DayOutcome::Complete(b) => b,
        other => panic!("{other:?}"),
    };
    assert_eq!((b.presence, b.outside), (t("12:30"), t("0:55")));
    // A morning leave meets the clamped first entry.
    check(
        "05:00-06:00 11:00-17:00",
        "08:00-11:00",
        Want::Result {
            result: 0,
            leave: 180,
        },
    );
}

#[test]
fn no_punches_is_incomplete() {
    check("", "", Want::Incomplete(IncompleteReason::NoPunches));
}

#[test]
fn punches_out_of_order_are_unpaired() {
    let p = vec![punch(PunchKind::In, "08:00"), punch(PunchKind::In, "09:00")];
    let got = compute_day(&Policy::default(), &p, &[]);
    assert_eq!(got, DayOutcome::Incomplete(IncompleteReason::UnpairedPunch));
}

/// Overlapping pairs count once: the union of the intervals, as the system does
/// (in 08:11 and 09:41, out 17:11 and 17:44 → 0:33 overtime).
#[test]
fn overlapping_pairs_are_merged() {
    check("08:11-17:11 09:41-17:44", "", result(-33));
    check("08:00-17:00 10:00-11:00", "", result(0));
    check("08:00-12:00 12:00-17:00", "", result(0));
    check("08:00-12:00 11:00-13:00 14:00-17:00", "", result(60));
}

/// Merging never invents a punch: an Out with nothing open, or an In never closed, is unpaired.
#[test]
fn merging_does_not_guess_missing_punches() {
    let out_first = vec![
        punch(PunchKind::Out, "08:00"),
        punch(PunchKind::In, "09:00"),
        punch(PunchKind::Out, "17:00"),
    ];
    assert_eq!(
        compute_day(&Policy::default(), &out_first, &[]),
        DayOutcome::Incomplete(IncompleteReason::UnpairedPunch)
    );
    check(
        "08:00- 09:00-17:00",
        "",
        Want::Incomplete(IncompleteReason::UnpairedPunch),
    );
}

/// A leave between first in and last out counts only for the gap it covers, as the system
/// clips it (out 11:59, in 12:42, leave 08:00–12:41 → 0:42 counted, 0:59 overtime).
#[test]
fn mid_day_leave_counts_for_the_gap_it_covers() {
    check_with(
        &no_window(),
        "07:11-11:59 12:42-17:11",
        "08:00-12:41",
        Want::Result {
            result: -59,
            leave: 42,
        },
    );
    // Today 07:11–07:30 doesn't count.
    check(
        "07:11-11:59 12:42-17:11",
        "08:00-12:41",
        Want::Result {
            result: -40,
            leave: 42,
        },
    );
    check(
        "08:00-12:00 13:00-17:00",
        "12:00-13:00",
        Want::Result {
            result: 0,
            leave: 60,
        },
    );
    // Two leaves sharing a gap count it once.
    check(
        "08:00-12:00 13:00-17:00",
        "12:00-12:40 12:20-13:00",
        Want::Result {
            result: 0,
            leave: 60,
        },
    );
    // Entirely over worked time: nothing to add.
    check(
        "08:00-17:00",
        "10:00-11:00",
        Want::Result {
            result: 0,
            leave: 0,
        },
    );
}

/// The DayDetail mockup's 09:50–10:20 leave does not start at 08:00, so it is not a valid morning leave.
#[test]
fn partial_morning_leave_is_invalid() {
    check(
        "10:20-17:00",
        "09:50-10:20",
        Want::Incomplete(IncompleteReason::InvalidLeave),
    );
}

/// A submission the new system filed twice: the same hourly leave twice counts once, as the
/// system's own day has it (asked 1405/09/11), and Problems warns about it.
#[test]
fn the_same_leave_twice_counts_once() {
    check(
        "11:00-17:00",
        "08:00-11:00 08:00-11:00",
        Want::Result {
            result: 0,
            leave: 180,
        },
    );
}

#[test]
fn evening_leave_rejected_when_disabled() {
    let policy = Policy {
        evening_leave_enabled: false,
        ..Policy::default()
    };
    let got = compute_day(&policy, &punches("08:00-15:00"), &leaves("15:00-17:00"));
    assert_eq!(got, DayOutcome::Incomplete(IncompleteReason::InvalidLeave));
}

#[test]
fn rejected_punch_is_ignored() {
    let mut p = punches("08:00-17:00");
    p.push(Punch {
        status: ApprovalStatus::Rejected,
        ..punch(PunchKind::Out, "12:00")
    });
    let DayOutcome::Complete(b) = compute_day(&Policy::default(), &p, &[]) else {
        panic!("incomplete")
    };
    assert_eq!(b.result, Minutes(0));
}

#[test]
fn rejected_leave_is_ignored() {
    let mut l = leaves("08:00-11:00");
    l[0].status = ApprovalStatus::Rejected;
    let DayOutcome::Complete(b) = compute_day(&plain(), &punches("11:00-17:00"), &l) else {
        panic!("incomplete")
    };
    // 6:00 present, L = 1:00 → worked 5:00 → deficit 4:00
    assert_eq!((b.result, b.leave), (Minutes(240), Minutes(0)));
}

/// Pending entries count provisionally, so "when can I leave" reflects a just-submitted manual punch.
#[test]
fn pending_punch_counts() {
    let mut p = punches("08:00-17:00");
    p[1].status = ApprovalStatus::Pending;
    let DayOutcome::Complete(b) = compute_day(&Policy::default(), &p, &[]) else {
        panic!("incomplete")
    };
    assert_eq!(b.result, Minutes(0));
}

/// Malformed provider data: a leave that ends before it starts must not count negative minutes.
#[test]
fn backwards_leave_is_invalid() {
    check(
        "07:30-17:00",
        "08:00-07:30",
        Want::Incomplete(IncompleteReason::InvalidLeave),
    );
    check(
        "08:00-17:30",
        "17:30-17:00",
        Want::Incomplete(IncompleteReason::InvalidLeave),
    );
}

/// `fixed_shortage_double`, on by default since 1405/09/11 (asked 1405/09/11): passing the fixed
/// hours doubles the fixed day's shortage, instead of `L`/`E`.
fn doubling() -> Policy {
    Policy::default()
}

fn complete(policy: &Policy, punch_spec: &str, leave_spec: &str) -> rules::DayBreakdown {
    match compute_day(policy, &punches(punch_spec), &leaves(leave_spec)) {
        DayOutcome::Complete(b) => b,
        DayOutcome::Incomplete(e) => panic!("incomplete: {e:?}"),
    }
}

#[test]
fn passing_the_fixed_hours_doubles_the_shortage() {
    let p = doubling();
    // The user's example: in 10:03, out 17:00 = 4:06 short, not 2:06.
    let b = complete(&p, "10:03-17:00", "");
    assert_eq!(b.worked, Minutes::hm(6, 57));
    assert_eq!(b.late, Minutes::ZERO, "the shortage itself doubles, not L");
    assert_eq!(b.doubled, Minutes::hm(2, 3));
    assert_eq!(b.result, Minutes::hm(4, 6));
    assert_eq!(
        b.result,
        p.required - b.worked + b.doubled,
        "the terms add up"
    );

    // Leaving before core end doubles it the same way.
    let b = complete(&p, "08:00-15:00", "");
    assert_eq!(
        (b.doubled, b.result),
        (Minutes::hm(2, 0), Minutes::hm(4, 0))
    );

    // Both at once: in 10:03 and out 15:00 owes 9:00 − 4:57 = 4:03, doubled = 8:06.
    let b = complete(&p, "10:03-15:00", "");
    assert_eq!(b.worked, Minutes::hm(4, 57));
    assert_eq!(
        (b.doubled, b.result),
        (Minutes::hm(4, 3), Minutes::hm(8, 6))
    );

    // Inside core hours nothing doubles; overtime never does.
    let b = complete(&p, "08:00-17:00", "");
    assert_eq!((b.doubled, b.result), (Minutes::ZERO, Minutes::ZERO));
    let b = complete(&p, "08:00-18:00", "");
    assert_eq!((b.doubled, b.result), (Minutes::ZERO, Minutes::hm(-1, 0)));

    // A leave covering the lateness leaves the day inside core hours: no doubling of a zero.
    let b = complete(&p, "11:00-17:00", "08:00-11:00");
    assert_eq!((b.doubled, b.result), (Minutes::ZERO, Minutes::ZERO));

    // The rule doesn't ride on `core_double`: with it off, the shortage still doubles.
    let p = Policy {
        core_double: false,
        ..doubling()
    };
    let b = complete(&p, "10:03-17:00", "");
    assert_eq!(b.result, Minutes::hm(4, 6));
}

#[test]
fn without_the_rule_the_shortage_counts_once() {
    let b = complete(&plain(), "10:03-17:00", "");
    assert_eq!(b.doubled, Minutes::ZERO);
    assert_eq!(b.result, Minutes::hm(2, 6), "L still comes off, as before");
}

/// «کسری» (`deficit`) is the shortage against the fixed day, as the system shows it, not the net:
/// evening overtime never covers a late arrival (asked 1405/09/11).
#[test]
fn the_shortage_is_the_fixed_day_not_the_net() {
    // In 10:05 and out 19:05: 9:00 worked, still 2:05 short of 08:00–17:00, and the doubling
    // keeps that 2:05: each minute of evening overtime buys back one minute of it (asked
    // 1405/09/11 — with the rule on, leaving later must not make the late arrival free).
    let b = complete(&doubling(), "10:05-19:05", "");
    assert_eq!(b.worked, Minutes::hm(9, 0), "کارکرد is the whole presence");
    assert_eq!(b.deficit, Minutes::hm(2, 5));
    assert_eq!(
        b.result,
        Minutes::hm(2, 5),
        "not zero: the fixed day stays short"
    );

    // The same day out at 17:05: 7:00 worked, the fixed day 2:05 short, doubled → 4:05.
    let b = complete(&doubling(), "10:05-17:05", "");
    assert_eq!(b.worked, Minutes::hm(7, 0));
    assert_eq!(
        (b.deficit, b.doubled),
        (Minutes::hm(2, 5), Minutes::hm(2, 5))
    );
    assert_eq!(b.result, Minutes::hm(4, 5));
    assert_eq!(b.result, doubling().required - b.worked + b.doubled);

    // `core_double` moves the net, never the shortage.
    let b = complete(&plain(), "10:05-19:05", "");
    assert_eq!(b.deficit, Minutes::hm(2, 5));
    assert_eq!(b.doubled, Minutes::ZERO, "the rule is off here");

    // Leaving before the fixed end, and both ends at once.
    let b = complete(&plain(), "08:00-15:00", "");
    assert_eq!(b.deficit, Minutes::hm(2, 0));

    // The fixed day filled: no shortage, only overtime.
    let b = complete(&plain(), "08:00-18:00", "");
    assert_eq!((b.deficit, b.result), (Minutes::ZERO, Minutes::hm(-1, 0)));

    // An hourly leave fills the fixed day instead of shortening it.
    let b = complete(&plain(), "11:00-17:00", "08:00-11:00");
    assert_eq!(b.deficit, Minutes::ZERO);
}
