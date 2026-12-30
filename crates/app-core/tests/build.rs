use std::path::PathBuf;

use app_core::{Inputs, build};
use domain::{ApprovalStatus, Date, Leave, LeaveKind, Minutes, Punch, PunchKind, PunchSource};
use dto::{DayKind, DayState, ExitState, IncompleteReason, IssueKind};
use provider::MockData;
use rules::Policy;

/// The mock's default "now": 19 Mehr 1405 (2026-10-11, a Sunday) 14:12.
fn mehr(day: u8) -> Date {
    Date::from_jalali(1405, 7, day).unwrap()
}

fn hm(h: i32, m: i32) -> Minutes {
    Minutes::hm(h, m)
}

fn punch(date: Date, at: Minutes, kind: PunchKind) -> Punch {
    Punch {
        date,
        at,
        kind,
        status: ApprovalStatus::Approved,
        source: PunchSource::Device,
    }
}

fn hourly(date: Date, start: Minutes, end: Minutes) -> Leave {
    Leave {
        id: format!("{date}-{}", start.0),
        date,
        kind: LeaveKind::Hourly { start, end },
        status: ApprovalStatus::Approved,
    }
}

fn today_with(punches: &[Punch], leaves: &[Leave], now: Minutes) -> dto::TodayDto {
    let policy = Policy::default();
    build::today(&Inputs {
        policy: &policy,
        punches,
        noted: &[],
        leaves,
        holidays: &[],
        known: &[],
        period_start_day: 1,
        remote_dates: &[],
        skipped: &[],
        note_dates: &[],
        today: mehr(19),
        now,
    })
}

#[test]
fn today_clocked_in_gives_zero_deficit_exit() {
    let t = today_with(
        &[punch(mehr(19), hm(8, 10), PunchKind::In)],
        &[],
        hm(14, 12),
    );
    assert_eq!(
        t.exit,
        ExitState::LeaveAt {
            at: hm(17, 10),
            in_minutes: hm(2, 58)
        }
    );
    assert_eq!(t.first_in, Some(hm(8, 10)));
    // Out now (14:12) would be 6:02 of presence, 2:58 short of the fixed day, counted twice.
    let now = t.if_out_now.expect("clocked in");
    assert_eq!(now.presence, hm(6, 2));
    assert_eq!(now.early, Minutes::ZERO);
    assert_eq!(now.doubled, hm(2, 58));
    assert_eq!(now.result, hm(5, 56));
}

#[test]
fn today_early_arrival_counts_from_the_window() {
    // In at 06:00: presence counts from 07:30, so 9:00 of it ends at 16:30.
    let t = today_with(&[punch(mehr(19), hm(6, 0), PunchKind::In)], &[], hm(12, 0));
    assert!(matches!(t.exit, ExitState::LeaveAt { at, .. } if at == hm(16, 30)));
}

/// Arriving so late that even 20:00 leaves a deficit: Today says how much, never a time.
#[test]
fn today_out_of_reach_says_what_20_leaves() {
    // In at 11:00: the fixed day is 6:00 short and doubles, so out at 20:00 (9:00 present)
    // still owes 3:00.
    let t = today_with(&[punch(mehr(19), hm(11, 0), PunchKind::In)], &[], hm(12, 0));
    assert_eq!(
        t.exit,
        ExitState::OutOfReach {
            until: hm(20, 0),
            left: hm(3, 0)
        }
    );
}

#[test]
fn today_late_arrival_pays_double() {
    // In at 10:20: the fixed day is 2:40 short and doubles, so no exit today clears it; even at
    // 20:00 (9:00 present) 1:40 is owed.
    let t = today_with(
        &[punch(mehr(19), hm(10, 20), PunchKind::In)],
        &[],
        hm(12, 0),
    );
    assert_eq!(
        t.exit,
        ExitState::OutOfReach {
            until: hm(20, 0),
            left: hm(1, 40)
        }
    );
}

/// The period's balance so far moves the exit: 1:30 deficit before today → 1:30 later; a
/// deficit no exit today can clear says how much would still be left at the end of the day.
#[test]
fn today_balance_exit_clears_the_period() {
    let mut p = vec![
        punch(mehr(15), hm(9, 30), PunchKind::In), // Wednesday: deficit 1:30
        punch(mehr(15), hm(17, 0), PunchKind::Out),
        punch(mehr(19), hm(8, 10), PunchKind::In),
    ];
    let t = today_with(&p, &[], hm(14, 12));
    assert_eq!(t.month_balance, hm(1, 30));
    assert_eq!(
        t.balance_exit,
        Some(dto::BalanceExit::LeaveAt {
            at: hm(18, 40),
            in_minutes: hm(4, 28)
        })
    );

    // 08:00–08:30 on the 18th: 8:30 short of the fixed day, doubled → 17:00, and 18:30 in all.
    // In at 08:10 today, nothing after 20:00 counts: 11:50 of presence, 2:50 overtime at most;
    // 15:40 would remain.
    p.push(punch(mehr(18), hm(8, 0), PunchKind::In));
    p.push(punch(mehr(18), hm(8, 30), PunchKind::Out));
    let t = today_with(&p, &[], hm(14, 12));
    assert_eq!(t.month_balance, hm(18, 30));
    assert_eq!(
        t.balance_exit,
        Some(dto::BalanceExit::NotToday { left: hm(15, 40) })
    );
}

/// Overtime so far lets today end short, down to leaving right away.
#[test]
fn today_balance_exit_with_overtime_so_far() {
    let p = [
        punch(mehr(15), hm(8, 0), PunchKind::In), // overtime 1:00
        punch(mehr(15), hm(18, 0), PunchKind::Out),
        punch(mehr(19), hm(8, 10), PunchKind::In),
    ];
    let t = today_with(&p, &[], hm(14, 12));
    assert_eq!(
        t.balance_exit,
        Some(dto::BalanceExit::LeaveAt {
            at: hm(16, 10),
            in_minutes: hm(1, 58)
        })
    );
    // Not clocked in: no exit to speak of.
    assert_eq!(today_with(&p[..2], &[], hm(14, 12)).balance_exit, None);
}

/// Each day's first counted entry and last exit, for the calendar: a missing one is `None`.
#[test]
fn month_days_carry_entry_and_exit() {
    let policy = Policy::default();
    let mut rejected = punch(mehr(5), hm(17, 0), PunchKind::Out);
    rejected.status = domain::ApprovalStatus::Rejected;
    let p = [
        punch(mehr(4), hm(8, 0), PunchKind::In),
        punch(mehr(4), hm(12, 0), PunchKind::Out),
        punch(mehr(4), hm(13, 0), PunchKind::In),
        punch(mehr(4), hm(17, 30), PunchKind::Out),
        punch(mehr(5), hm(8, 5), PunchKind::In),
        rejected,
        punch(mehr(6), hm(17, 0), PunchKind::Out),
    ];
    let m = build::month(
        &Inputs {
            policy: &policy,
            punches: &p,
            noted: &[],
            leaves: &[],
            holidays: &[],
            known: &[],
            period_start_day: 1,
            remote_dates: &[],
            skipped: &[],
            note_dates: &[],
            today: mehr(19),
            now: hm(12, 0),
        },
        1405,
        7,
    )
    .unwrap();
    let io = |d: u8| {
        let x = m.days.iter().find(|x| x.date == mehr(d)).unwrap();
        (x.first_in, x.last_out)
    };
    assert_eq!(io(4), (Some(hm(8, 0)), Some(hm(17, 30))));
    assert_eq!(io(5), (Some(hm(8, 5)), None));
    assert_eq!(io(6), (None, Some(hm(17, 0))));
    assert_eq!(io(7), (None, None));
}

#[test]
fn today_with_evening_leave_booked_says_so() {
    let t = today_with(
        &[punch(mehr(19), hm(8, 0), PunchKind::In)],
        &[hourly(mehr(19), hm(15, 0), hm(17, 0))],
        hm(12, 0),
    );
    assert_eq!(t.exit, ExitState::EveningLeaveBooked);
}

#[test]
fn today_without_punches_waits() {
    let t = today_with(&[], &[], hm(9, 0));
    assert_eq!(t.exit, ExitState::NoPunchYet);
    assert_eq!(t.first_in, None);
    assert_eq!(t.if_out_now, None);
}

/// A time noted in Shenavar (typed on Today, the tray, or a remote day).
fn noted(date: Date, at: Minutes, kind: PunchKind) -> Punch {
    Punch {
        status: ApprovalStatus::Pending,
        source: PunchSource::Manual,
        ..punch(date, at, kind)
    }
}

fn inputs<'a>(
    policy: &'a Policy,
    punches: &'a [Punch],
    noted: &'a [Punch],
    remote_dates: &'a [Date],
    now: Minutes,
) -> Inputs<'a> {
    Inputs {
        policy,
        punches,
        noted,
        leaves: &[],
        holidays: &[],
        known: &[],
        period_start_day: 1,
        remote_dates,
        skipped: &[],
        note_dates: &[],
        today: mehr(19),
        now,
    }
}

fn today_assuming(punches: &[Punch], now: Minutes, assumed: Minutes) -> dto::TodayDto {
    let policy = Policy::default();
    let typed = [noted(mehr(19), assumed, PunchKind::In)];
    build::today(&inputs(&policy, punches, &typed, &[], now))
}

/// Device punches reach the server a day late: a typed arrival gives Today its exit time.
#[test]
fn today_with_a_typed_arrival_gives_the_exit() {
    let t = today_assuming(&[], hm(14, 12), hm(8, 47));
    assert_eq!(
        t.exit,
        ExitState::LeaveAt {
            at: hm(17, 47),
            in_minutes: hm(3, 35)
        }
    );
    assert_eq!(t.assumed_in, Some(hm(8, 47)));
    assert_eq!(t.first_in, Some(hm(8, 47)));
    assert!(t.punches.is_empty(), "the typed time is not a punch");
    assert!(t.if_out_now.is_some());
}

/// Once the server has a punch for today, the typed arrival is ignored.
#[test]
fn todays_real_punch_wins_over_the_typed_one() {
    let p = [punch(mehr(19), hm(8, 10), PunchKind::In)];
    let t = today_assuming(&p, hm(14, 12), hm(8, 47));
    assert_eq!(t.assumed_in, None);
    assert_eq!(t.first_in, Some(hm(8, 10)));
    assert!(matches!(t.exit, ExitState::LeaveAt { at, .. } if at == hm(17, 10)));
}

/// The system's arrival came, the departure didn't yet: the typed departure doesn't mix with
/// it. Typed times stand in for a whole day or not at all.
#[test]
fn a_typed_departure_does_not_mix_with_a_real_arrival() {
    let policy = Policy::default();
    let p = [punch(mehr(19), hm(8, 47), PunchKind::In)];
    let typed = [
        noted(mehr(19), hm(8, 30), PunchKind::In),
        noted(mehr(19), hm(14, 0), PunchKind::Out),
    ];
    let t = build::today(&inputs(&policy, &p, &typed, &[], hm(14, 12)));
    assert_eq!((t.assumed_in, t.assumed_out), (None, None));
    assert!(matches!(t.exit, ExitState::LeaveAt { at, .. } if at == hm(17, 47)));
}

#[test]
fn typed_arrival_and_departure_finish_the_day() {
    let policy = Policy::default();
    let typed = [
        noted(mehr(19), hm(8, 0), PunchKind::In),
        noted(mehr(19), hm(18, 5), PunchKind::Out),
    ];
    let t = build::today(&inputs(&policy, &[], &typed, &[], hm(18, 10)));
    assert_eq!(t.assumed_in, Some(hm(8, 0)));
    assert_eq!(t.assumed_out, Some(hm(18, 5)));
    assert!(t.punches.is_empty(), "noted times are not punches");
    assert!(!t.provisional, "nothing awaits approval");
    assert!(matches!(t.exit, ExitState::Done { breakdown } if breakdown.result == hm(-1, -5)));
    assert_eq!(
        t.notes,
        vec![dto::TimeNote::Overtime { overtime: hm(1, 5) }]
    );
}

#[test]
fn notes_explain_the_times() {
    use dto::TimeNote::*;
    let policy = Policy::default();
    let day = |arrive: Minutes, leave: Option<Minutes>, now: Minutes| {
        let mut typed = vec![noted(mehr(19), arrive, PunchKind::In)];
        typed.extend(leave.map(|l| noted(mehr(19), l, PunchKind::Out)));
        build::today(&inputs(&policy, &[], &typed, &[], now)).notes
    };
    assert_eq!(
        day(hm(7, 30), None, hm(9, 0)),
        vec![BeforeFloat {
            at: hm(7, 30),
            float_start: hm(8, 0)
        }]
    );
    // After the core start with no leave reaching it: the day needs a leave (1405/09/25).
    assert_eq!(
        day(hm(10, 20), None, hm(12, 0)),
        vec![
            NeedsLeave {
                at: hm(10, 20),
                core_start: hm(10, 0)
            },
            LateInCore {
                late: hm(0, 20),
                core_start: hm(10, 0)
            }
        ]
    );
    assert_eq!(
        day(hm(8, 0), Some(hm(15, 30)), hm(16, 0)),
        vec![EarlyInCore {
            early: hm(0, 30),
            core_end: hm(16, 0)
        }]
    );
    assert_eq!(
        day(hm(8, 0), None, hm(17, 20)),
        vec![Overtime {
            overtime: hm(0, 20)
        }],
        "overtime so far, while still in"
    );
    assert_eq!(day(hm(9, 0), None, hm(12, 0)), vec![], "nothing to say");
    // Before 16:00 while still in: only a possibility, shown elsewhere.
    assert_eq!(day(hm(9, 0), None, hm(15, 0)), vec![]);
}

/// 14 Mehr 1405 is a Tuesday (telework), 15 a Wednesday, 21 next Tuesday.
#[test]
fn noted_times_count_until_the_system_has_them() {
    let policy = Policy::default();
    let remote = [mehr(15)];
    let typed = [
        noted(mehr(14), hm(8, 30), PunchKind::In),
        noted(mehr(14), hm(17, 30), PunchKind::Out),
        noted(mehr(15), hm(9, 0), PunchKind::In),
        noted(mehr(15), hm(18, 0), PunchKind::Out),
        // A past office day with nothing in the system: the note stands in for it too.
        noted(mehr(13), hm(8, 0), PunchKind::In),
        noted(mehr(13), hm(17, 0), PunchKind::Out),
    ];
    let range = domain::DateRange {
        start: mehr(13),
        end: mehr(15),
    };
    let i = inputs(&policy, &[], &typed, &remote, hm(14, 12));
    let m = build::month(&i, 1405, 7).unwrap();
    let cell = |d: u8| m.days.iter().find(|x| x.date == mehr(d)).unwrap().clone();
    assert_eq!(cell(15).kind, DayKind::Telework, "a one-off remote date");
    assert!(cell(14).noted && cell(15).noted && cell(13).noted);
    assert!(
        matches!(cell(14).state, DayState::Complete { breakdown, .. } if breakdown.result == hm(0, 0))
    );
    assert!(
        matches!(cell(13).state, DayState::Complete { breakdown, .. } if breakdown.result == hm(0, 0)),
        "a past office day with no punches in the system"
    );
    assert!(cell(14).issues.contains(&IssueKind::RemoteNotEntered));
    assert!(!cell(14).issues.contains(&IssueKind::PendingRequest));
    let issues = build::issues(&i, range);
    let remote_issues: Vec<Date> = issues
        .issues
        .iter()
        .filter(|x| x.kind == IssueKind::RemoteNotEntered)
        .map(|x| x.date)
        .collect();
    assert_eq!(remote_issues, vec![mehr(14), mehr(15)]);
    let todo = build::remote_not_entered(&i, range);
    assert_eq!(todo.len(), 2);
    assert_eq!(
        todo[0].1.iter().map(|p| p.at).collect::<Vec<_>>(),
        vec![hm(8, 30), hm(17, 30)]
    );

    // The system has the arrival but missed the exit: the note fills the missing side.
    let entered = [Punch {
        status: ApprovalStatus::Pending,
        source: PunchSource::Manual,
        ..punch(mehr(14), hm(8, 30), PunchKind::In)
    }];
    let i = inputs(&policy, &entered, &typed, &remote, hm(14, 12));
    let d = build::day_detail(&i, mehr(14), None);
    assert!(d.day.noted && d.can_note && !d.note_readonly);
    assert_eq!(d.noted.len(), 2, "still listed");
    assert!(!d.day.issues.contains(&IssueKind::RemoteNotEntered));
    assert!(
        matches!(d.day.state, DayState::Complete { breakdown, .. } if breakdown.result == hm(0, 0)),
        "the system's arrival plus the noted exit"
    );
    // The same for a past office day.
    let office = [punch(mehr(13), hm(8, 0), PunchKind::In)];
    let i = inputs(&policy, &office, &typed, &remote, hm(14, 12));
    let d = build::day_detail(&i, mehr(13), None);
    assert!(d.can_note && !d.note_readonly && d.day.noted);
    assert_eq!(d.noted.len(), 2, "still listed");
    assert!(
        matches!(d.day.state, DayState::Complete { breakdown, .. } if breakdown.result == hm(0, 0))
    );

    let future = build::day_detail(&i, mehr(21), None);
    assert!(!future.can_note, "not ahead of time");
    assert!(
        build::day_detail(&i, mehr(10), None).can_note,
        "a past Friday can be noted too"
    );
    assert!(
        !build::day_detail(&i, mehr(10), None).note_readonly,
        "nothing in the system"
    );
}

/// Asked 1405/10/08: a noted departure the system doesn't have, neither sent nor punched, is a warning.
#[test]
fn a_noted_time_the_system_lacks_is_a_warning() {
    let policy = Policy::default();
    let noted_at = |punches: &[Punch], typed: &[Punch], day: u8| -> Vec<Minutes> {
        let i = inputs(&policy, punches, typed, &[], hm(18, 0));
        let range = domain::DateRange {
            start: mehr(day),
            end: mehr(day),
        };
        let found: Vec<_> = build::issues(&i, range)
            .issues
            .into_iter()
            .filter(|x| x.kind == IssueKind::NotedNotEntered)
            .collect();
        let cell = build::day_detail(&i, mehr(day), None).day.issues;
        assert_eq!(
            cell.contains(&IssueKind::NotedNotEntered),
            !found.is_empty()
        );
        assert!(found.iter().all(|x| !x.critical));
        found
            .iter()
            .flat_map(|x| x.noted.iter().map(|p| p.at))
            .collect()
    };
    let (came, left) = (
        noted(mehr(13), hm(8, 0), PunchKind::In),
        noted(mehr(13), hm(17, 0), PunchKind::Out),
    );
    let device_in = punch(mehr(13), hm(8, 2), PunchKind::In);
    assert_eq!(noted_at(&[], &[came, left], 13), [hm(8, 0), hm(17, 0)]);
    assert_eq!(noted_at(&[device_in], &[came, left], 13), [hm(17, 0)]);
    // The device's punch, or a request still waiting, settles it; a refused one doesn't.
    let sent = |status| Punch {
        status,
        source: PunchSource::Manual,
        ..punch(mehr(13), hm(17, 0), PunchKind::Out)
    };
    let with = |status| noted_at(&[device_in, sent(status)], &[came, left], 13);
    assert!(with(ApprovalStatus::Approved).is_empty());
    assert!(with(ApprovalStatus::Pending).is_empty());
    assert_eq!(with(ApprovalStatus::Rejected), [hm(17, 0)]);
    // Today: once the departure is noted, also beside the device's entry.
    let today_in = noted(mehr(19), hm(8, 0), PunchKind::In);
    let today_out = noted(mehr(19), hm(17, 0), PunchKind::Out);
    assert!(noted_at(&[], &[today_in], 19).is_empty());
    let device_today = punch(mehr(19), hm(8, 0), PunchKind::In);
    assert_eq!(noted_at(&[device_today], &[today_out], 19), [hm(17, 0)]);
    // A remote day (Tuesday) with nothing in the system has its own problem, not both.
    let remote_out = noted(mehr(14), hm(17, 0), PunchKind::Out);
    assert!(noted_at(&[], &[remote_out], 14).is_empty());
}

/// The help screen's examples are the required cases (CLAUDE.md), worked by the rules.
#[test]
fn help_examples_are_the_required_cases() {
    let h = build::help(&Policy::default());
    let results: Vec<Option<Minutes>> = h
        .examples
        .iter()
        .map(|e| match e.state {
            DayState::Complete { breakdown, .. } => Some(breakdown.result),
            _ => None,
        })
        .collect();
    assert_eq!(
        results,
        vec![
            Some(hm(0, 0)),
            Some(hm(1, 30)),
            Some(hm(4, 40)),
            Some(hm(4, 0)),
            Some(hm(2, 0)),
            Some(hm(-1, 0)),
            Some(hm(0, 0)),
            Some(hm(0, 0)),
            Some(hm(0, 30)),
            None,
            // 06:00–15:30 counts 07:30–15:30; the fixed day is 1:30 short and doubles.
            Some(hm(2, 30)),
            Some(Minutes(-30)),
            Some(hm(-3, 0)),
        ]
    );
    assert_eq!(h.remote_weekdays, vec![domain::Weekday::Tuesday]);
    // With the late rule on, entered after the core start with no leave: the balance takes the whole day. One with
    // its leave doesn't. By default none does (1405/10/08).
    let whole_days = |h: &dto::HelpDto| -> Vec<usize> {
        (0..h.examples.len())
            .filter(|&i| {
                matches!(h.examples[i].state, DayState::Complete { counted: Some(c), .. } if c.result == hm(9, 0))
            })
            .collect()
    };
    assert!(whole_days(&h).is_empty());
    let on = Policy {
        late_entry_absent: true,
        ..Policy::default()
    };
    assert_eq!(whole_days(&build::help(&on)), vec![2, 4]);
}

#[test]
fn today_done_shows_the_breakdown() {
    let p = [
        punch(mehr(19), hm(8, 0), PunchKind::In),
        punch(mehr(19), hm(18, 0), PunchKind::Out),
    ];
    let t = today_with(&p, &[], hm(18, 5));
    assert!(matches!(t.exit, ExitState::Done { breakdown } if breakdown.result == hm(-1, 0)));
}

#[test]
fn today_unpaired_is_incomplete() {
    let p = [
        punch(mehr(19), hm(8, 0), PunchKind::In),
        punch(mehr(19), hm(9, 0), PunchKind::In),
    ];
    let t = today_with(&p, &[], hm(12, 0));
    assert_eq!(
        t.exit,
        ExitState::Incomplete {
            reason: IncompleteReason::UnpairedPunch
        }
    );
    // Both entries are left without an exit: Today says the exit is missing (1405/09/25).
    let left: Vec<_> = t.unpaired.iter().map(|p| (p.at, p.kind)).collect();
    assert_eq!(
        left,
        vec![
            (hm(8, 0), dto::PunchKind::In),
            (hm(9, 0), dto::PunchKind::In)
        ]
    );
    // Clocked in, nothing is missing yet.
    let t = today_with(&p[..1], &[], hm(12, 0));
    assert!(t.unpaired.is_empty());
}

#[test]
fn today_on_a_weekend_is_a_day_off() {
    let policy = Policy::default();
    let t = build::today(&Inputs {
        policy: &policy,
        punches: &[],
        noted: &[],
        leaves: &[],
        holidays: &[],
        known: &[],
        period_start_day: 1,
        remote_dates: &[],
        skipped: &[],
        note_dates: &[],
        today: mehr(17), // Friday
        now: hm(10, 0),
    });
    assert_eq!(t.kind, DayKind::Weekend);
    assert_eq!(t.exit, ExitState::DayOff);
}

#[test]
fn today_month_balance_excludes_today() {
    let p = [
        punch(mehr(16), hm(8, 0), PunchKind::In), // Thursday: not in the balance
        punch(mehr(16), hm(9, 0), PunchKind::Out),
        punch(mehr(15), hm(9, 30), PunchKind::In), // Wednesday: deficit 1:30
        punch(mehr(15), hm(17, 0), PunchKind::Out),
        punch(mehr(19), hm(8, 0), PunchKind::In),
    ];
    let t = today_with(&p, &[], hm(12, 0));
    // The other days have no punches: each workday is Incomplete(NoPunches) and excluded.
    assert_eq!(t.month_balance, hm(1, 30));
}

fn persona(name: &str) -> MockData {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/mehr-1405")
        .join(format!("{name}.json"));
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

const PERSONAS: [&str; 7] = [
    "punctual", "late", "early", "missing", "telework", "multi", "leaves",
];

fn month_of(data: &MockData) -> dto::MonthDto {
    // With the late rule on, so the late-comer's month has days counted whole.
    let policy = Policy {
        late_entry_absent: true,
        ..Policy::default()
    };
    build::month(
        &Inputs {
            policy: &policy,
            punches: &data.punches,
            noted: &[],
            leaves: &data.leaves,
            holidays: &[],
            known: &[],
            period_start_day: 1,
            remote_dates: &[],
            skipped: &[],
            note_dates: &[],
            today: mehr(19),
            now: hm(14, 12),
        },
        1405,
        7,
    )
    .unwrap()
}

#[test]
fn month_totals_are_the_sum_of_the_cells() {
    for name in PERSONAS {
        let m = month_of(&persona(name));
        assert_eq!(m.days.len(), 30, "{name}");
        // Past problem days count what they have (asked 1405/09/25).
        let sum: Minutes = m
            .days
            .iter()
            .filter_map(|d| match d.state {
                // A late day counted as absent (1405/09/25): what the balance took.
                DayState::Complete {
                    counted: Some(b), ..
                } => Some(b.result),
                DayState::Complete { breakdown, .. } => Some(breakdown.result),
                DayState::Incomplete {
                    counted: Some(b), ..
                } => Some(b.result),
                _ => None,
            })
            .sum();
        assert_eq!(m.totals.balance, sum, "{name}");
        if name == "late" {
            assert!(
                m.days.iter().any(|d| d.late_absent),
                "the late-comer has such days"
            );
        }
        assert_eq!(
            m.totals.gross_deficit - m.totals.gross_overtime,
            m.totals.balance,
            "{name}"
        );
        for d in &m.days {
            // A complete day counted apart is a late one counted whole, and says so (1405/09/25).
            if let DayState::Complete {
                counted: Some(_), ..
            } = d.state
            {
                assert!(d.late_absent, "{name} {}", d.jalali.day);
            }
            if d.late_absent {
                assert!(d.issues.contains(&dto::IssueKind::LateEntry), "{name}");
            }
            if let DayState::Complete { breakdown: b, .. } = d.state {
                assert_eq!(
                    b.worked,
                    b.presence + b.leave - b.late - b.early,
                    "{name} {}",
                    d.date
                );
                assert_eq!(
                    b.result,
                    Minutes::hm(9, 0) - b.worked + b.doubled,
                    "{name} {}",
                    d.date
                );
            }
        }
        let future: Vec<_> = m.days.iter().filter(|d| d.date > mehr(19)).collect();
        assert!(
            future
                .iter()
                .all(|d| matches!(d.state, DayState::Future | DayState::Off)),
            "{name}"
        );
        assert_eq!(m.days.iter().filter(|d| d.is_today).count(), 1, "{name}");
    }
}

#[test]
fn punctual_has_no_deficit() {
    // Stays nine hours plus 0–20 minutes.
    let m = month_of(&persona("punctual"));
    assert_eq!(m.totals.deficit_days, 0);
    assert!(m.totals.balance <= Minutes::ZERO);
    assert_eq!(m.totals.incomplete_days, 0);
}

#[test]
fn missing_punch_is_an_issue_not_a_guess() {
    let m = month_of(&persona("missing"));
    assert!(m.totals.incomplete_days > 0);
    let day = m
        .days
        .iter()
        .find(|d| {
            !d.is_today
                && matches!(
                    d.state,
                    DayState::Incomplete {
                        reason: IncompleteReason::UnpairedPunch,
                        ..
                    }
                )
        })
        .expect("a past day with a punch missing");
    assert!(day.issues.contains(&IssueKind::UnpairedPunch));
    // It names the punch without a pair, and counts only what pairs (asked 1405/09/25).
    assert!(!day.unpaired.is_empty());
    assert!(matches!(
        day.state,
        DayState::Incomplete {
            counted: Some(_),
            ..
        }
    ));
}

#[test]
fn telework_tuesdays_are_marked() {
    let m = month_of(&persona("telework"));
    assert!(
        m.days
            .iter()
            .filter(|d| d.weekday == domain::Weekday::Tuesday)
            .all(|d| d.kind == DayKind::Telework)
    );
}

#[test]
fn leaves_persona_uses_quota_and_lists_newest_first() {
    let data = persona("leaves");
    let policy = Policy::default();
    let i = Inputs {
        policy: &policy,
        punches: &data.punches,
        noted: &[],
        leaves: &data.leaves,
        holidays: &[],
        known: &[],
        period_start_day: 1,
        remote_dates: &[],
        skipped: &[],
        note_dates: &[],
        today: mehr(19),
        now: hm(14, 12),
    };
    let range = domain::DateRange::jalali_month(1405, 7).unwrap();
    let l = build::leaves(&i, range, None, &[]);
    assert!(l.used > Minutes::ZERO);
    assert!(l.leaves.windows(2).all(|w| w[0].date >= w[1].date));
    assert!(l.leaves.iter().any(|x| x.status == dto::Approval::Pending));
    // What the waiting ones take is part of what is used.
    assert!(l.used_pending > Minutes::ZERO && l.used_pending < l.used);
    let m = month_of(&data);
    assert!(m.days.iter().any(|d| d.provisional));
    assert!(m.days.iter().any(|d| d.state == DayState::DailyLeave));
}

#[test]
fn day_detail_carries_inputs_and_policy() {
    let p = [
        punch(mehr(12), hm(8, 0), PunchKind::In),
        punch(mehr(12), hm(15, 0), PunchKind::Out),
    ];
    let l = [hourly(mehr(12), hm(15, 0), hm(17, 0))];
    let policy = Policy::default();
    let d = build::day_detail(
        &Inputs {
            policy: &policy,
            punches: &p,
            noted: &[],
            leaves: &l,
            holidays: &[],
            known: &[],
            period_start_day: 1,
            remote_dates: &[],
            skipped: &[],
            note_dates: &[],
            today: mehr(19),
            now: hm(14, 12),
        },
        mehr(12),
        None,
    );
    let DayState::Complete { breakdown, .. } = d.day.state else {
        panic!("{:?}", d.day.state)
    };
    assert_eq!(breakdown.result, Minutes::ZERO);
    assert_eq!(breakdown.leave, hm(2, 0));
    assert_eq!(d.punches.len(), 2);
    assert_eq!(d.leaves.len(), 1);
    assert_eq!(d.policy.core_end, hm(16, 0));
}

#[test]
fn holidays_are_off() {
    let policy = Policy::default();
    let m = build::month(
        &Inputs {
            policy: &policy,
            punches: &[],
            noted: &[],
            leaves: &[],
            holidays: &[mehr(13)],
            known: &[],
            period_start_day: 1,
            remote_dates: &[],
            skipped: &[],
            note_dates: &[],
            today: mehr(19),
            now: hm(14, 12),
        },
        1405,
        7,
    )
    .unwrap();
    let d = m.days.iter().find(|d| d.date == mehr(13)).unwrap();
    assert_eq!(d.kind, DayKind::Holiday);
    assert_eq!(d.state, DayState::Off);
}

fn jd(y: i32, m: u8, d: u8) -> Date {
    Date::from_jalali(y, m, d).unwrap()
}

/// The server's calendar wins up to the last holiday entered in it; after that, and where it
/// wasn't read, the built-in list fills in.
#[test]
fn holidays_come_from_the_calendar_then_the_list() {
    let policy = Policy::default();
    let mordad = domain::DateRange {
        start: jd(1405, 5, 1),
        end: jd(1405, 5, 31),
    };
    // 22 Mordad (Imam Reza) is a Thursday: a weekend anyway. Entered up to 13 Mordad
    // (Arbaeen), with a closure on the 4th; 21 Mordad still marked as a workday.
    let calendar: Vec<(Date, bool)> = mordad
        .days()
        .map(|d| (d, d != jd(1405, 5, 13) && d != jd(1405, 5, 4)))
        .collect();
    assert_eq!(
        build::holidays(&policy, &calendar, mordad),
        [jd(1405, 5, 4), jd(1405, 5, 13), jd(1405, 5, 21)]
    );
    // Before the last one entered, a day the list has but the calendar works is a workday.
    let calendar: Vec<(Date, bool)> = mordad.days().map(|d| (d, d != jd(1405, 5, 21))).collect();
    assert_eq!(
        build::holidays(&policy, &calendar, mordad),
        [jd(1405, 5, 21)]
    );
    // No calendar: the list. A holiday on a Thursday or Friday is a weekend anyway.
    let dey = domain::DateRange {
        start: jd(1405, 10, 1),
        end: jd(1405, 10, 30),
    };
    assert_eq!(
        build::holidays(&policy, &[], dey),
        [jd(1405, 10, 2), jd(1405, 10, 16)]
    );
}

#[test]
fn a_holiday_has_its_name() {
    let policy = Policy::default();
    let m = build::month(
        &Inputs {
            policy: &policy,
            punches: &[],
            noted: &[],
            leaves: &[],
            holidays: &[jd(1405, 8, 22), jd(1405, 8, 5)],
            known: &[],
            period_start_day: 1,
            remote_dates: &[],
            skipped: &[],
            note_dates: &[],
            today: mehr(19),
            now: hm(14, 12),
        },
        1405,
        8,
    )
    .unwrap();
    let name = |d| m.days.iter().find(|x| x.date == d).unwrap().holiday.clone();
    assert_eq!(name(jd(1405, 8, 22)).as_deref(), Some("شهادت حضرت فاطمه"));
    // A closure the list doesn't know.
    assert_eq!(name(jd(1405, 8, 5)), None);
    assert_eq!(name(jd(1405, 8, 6)), None);
}

/// A deficit spreads over the work days left: today (in progress) and the rest of Mehr,
/// less days off and booked leave.
#[test]
fn catch_up_spreads_the_deficit_over_the_days_left() {
    let policy = Policy::default();
    // 18 Mehr: in 9:30, out 17:00 → 1:30 deficit. Today (19) in at 08:00.
    let p = [
        punch(mehr(18), hm(9, 30), PunchKind::In),
        punch(mehr(18), hm(17, 0), PunchKind::Out),
        punch(mehr(19), hm(8, 0), PunchKind::In),
    ];
    let leave = Leave {
        id: "L".into(),
        date: mehr(20),
        kind: LeaveKind::Daily,
        status: ApprovalStatus::Pending,
    };
    let i = Inputs {
        leaves: std::slice::from_ref(&leave),
        ..inputs(&policy, &p, &[], &[], hm(12, 0))
    };
    let m = build::month(&i, 1405, 7).unwrap();
    // Days 1–17 have no punches: incomplete, not in the balance; the balance is 18's 1:30.
    assert_eq!(m.totals.balance, hm(1, 30));
    // Left: 19 (today), 21, 22, 25, 26, 27, 28, 29 (20 is booked; 23, 24, 30 are off).
    let c = m.catch_up.unwrap();
    assert_eq!(c.days_left, 8);
    assert_eq!(c.per_day, Minutes(12), "90 / 8 rounded up");
    assert_eq!(m.totals.core_penalty, Minutes::ZERO);
    assert_eq!((m.days_left, m.last_work_day), (8, Some(mehr(29))));
    // The line: flat until the 18th, whose 1:30 it ends on; nothing for today and after.
    let line: Vec<_> = m.days.iter().map(|d| d.running).collect();
    assert!(line[..17].iter().all(|r| *r == Some(Minutes::ZERO)));
    assert_eq!(line[17], Some(hm(1, 30)));
    assert!(line[18..].iter().all(Option::is_none));

    let none = build::month(&inputs(&policy, &[], &[], &[], hm(12, 0)), 1405, 7).unwrap();
    assert_eq!(none.catch_up, None, "no deficit");
    // What is left is said without a deficit too; the line has nothing to draw.
    assert_eq!((none.days_left, none.last_work_day), (9, Some(mehr(29))));
    assert!(none.days.iter().all(|d| d.running.is_none()));

    // A day left out moves nothing, and the line ends on it no more.
    let out = build::month(
        &Inputs {
            skipped: &[mehr(18)],
            ..inputs(&policy, &p, &[], &[], hm(12, 0))
        },
        1405,
        7,
    )
    .unwrap();
    assert_eq!(out.totals.balance, Minutes::ZERO);
    assert!(out.days.iter().all(|d| d.running.is_none()));
}

/// The simulator: the required cases' results, and what the day does to the period.
#[test]
fn simulating_a_day_shows_its_result_and_the_period_after() {
    let policy = Policy {
        late_entry_absent: true,
        ..Policy::default()
    };
    // 18 Mehr: 1:30 deficit.
    let p = [
        punch(mehr(18), hm(9, 30), PunchKind::In),
        punch(mehr(18), hm(17, 0), PunchKind::Out),
    ];
    let i = inputs(&policy, &p, &[], &[], hm(12, 0));
    let late = build::simulate(&i, hm(10, 20), hm(17, 0));
    // Its own figure, and (1405/09/25) the whole day in the balance until a leave is filed.
    assert!(matches!(
        late.state,
        DayState::Complete { breakdown, counted: Some(c) }
            if breakdown.result == hm(4, 40) && c.result == hm(9, 0)
    ));
    assert_eq!(late.issues, vec![IssueKind::LateEntry]);
    assert_eq!(
        late.earliest_exit, None,
        "a late entry's fixed day can't be filled today"
    );
    assert_eq!(late.balance_before, hm(1, 30));
    assert_eq!(late.balance_after, Some(hm(10, 30)));
    // After today: 20, 21, 22, 25–29 → 8 work days; 630 / 8 rounded up.
    let c = late.catch_up_after.unwrap();
    assert_eq!((c.days_left, c.per_day), (8, Minutes(79)));
    // With `late_entry_absent` off, as it is by default, its hours.
    let hours = Policy::default();
    let late = build::simulate(
        &inputs(&hours, &p, &[], &[], hm(12, 0)),
        hm(10, 20),
        hm(17, 0),
    );
    assert_eq!(late.issues, vec![IssueKind::LateEntry]);
    assert_eq!(late.balance_after, Some(hm(6, 10)));

    let long = build::simulate(&i, hm(8, 0), hm(18, 30));
    assert_eq!(long.balance_after, Some(hm(0, 0)));
    assert_eq!(long.catch_up_after, None);

    let backwards = build::simulate(&i, hm(17, 0), hm(8, 0));
    assert!(matches!(backwards.state, DayState::Incomplete { .. }));
    assert_eq!(backwards.balance_after, None);
}

/// Both doubling switches reach the simulator, whole day and slider alike: in 10:03, out 17:00 is
/// 2:03 short; the fixed day doubled 4:06, only the lateness doubled 2:06.
#[test]
fn simulating_follows_the_doubling_switches() {
    use dto::{SimDayDto, SimStayDto};
    for (fixed, core, want) in [
        (true, true, hm(4, 6)),
        (true, false, hm(4, 6)),
        (false, true, hm(2, 6)),
        (false, false, hm(2, 3)),
    ] {
        let policy = Policy {
            fixed_shortage_double: fixed,
            core_double: core,
            ..Policy::default()
        };
        let i = inputs(&policy, &[], &[], &[], hm(12, 0));
        let day = SimDayDto {
            stays: vec![SimStayDto {
                start: hm(10, 3),
                end: Some(hm(17, 0)),
            }],
            ..SimDayDto::default()
        };
        for s in [
            build::simulate(&i, hm(10, 3), hm(17, 0)),
            build::simulate_day(&i, &day),
        ] {
            let DayState::Complete { breakdown, .. } = s.state else {
                panic!("{:?}", s.state);
            };
            assert_eq!(breakdown.result, want, "fixed={fixed} core={core}");
        }
    }
}

/// The whole simulator (asked 1405/09/25): breaks, hourly leaves, a whole-day leave, and what
/// Problems would say, under the rules in effect.
#[test]
fn simulating_a_whole_day() {
    use dto::{LeaveKind as K, SimDayDto, SimStayDto, SpanDto};
    let policy = Policy::default();
    let i = inputs(&policy, &[], &[], &[], hm(12, 0));
    let stay = |a, b| SimStayDto {
        start: a,
        end: Some(b),
    };
    let leave = |a, b| SpanDto { start: a, end: b };
    // An hour out at noon: deducted in full, and it needs a leave.
    let lunch = build::simulate_day(
        &i,
        &SimDayDto {
            stays: vec![stay(hm(8, 0), hm(12, 0)), stay(hm(13, 0), hm(18, 0))],
            ..SimDayDto::default()
        },
    );
    assert_eq!(lunch.issues, vec![IssueKind::LongGap]);
    assert_eq!(lunch.gaps, vec![leave(hm(12, 0), hm(13, 0))]);
    assert!(
        matches!(lunch.state, DayState::Complete { breakdown, counted: None } if breakdown.result == Minutes::ZERO)
    );
    assert_eq!((lunch.arrival, lunch.departure), (hm(8, 0), hm(18, 0)));
    // A leave over it clears the warning and counts for the gap; it uses quota.
    let covered = build::simulate_day(
        &i,
        &SimDayDto {
            stays: vec![stay(hm(8, 0), hm(12, 0)), stay(hm(13, 0), hm(17, 0))],
            leaves: vec![leave(hm(12, 0), hm(13, 0))],
            ..SimDayDto::default()
        },
    );
    assert_eq!(covered.issues, vec![]);
    assert!(
        matches!(covered.state, DayState::Complete { breakdown, .. } if breakdown.result == Minutes::ZERO && breakdown.leave == hm(1, 0))
    );
    assert_eq!(covered.leave_used, hm(1, 0));
    // A morning leave up to a late entry clears it; one longer than the cap is warned of.
    let morning = build::simulate_day(
        &i,
        &SimDayDto {
            stays: vec![stay(hm(10, 30), hm(17, 0))],
            leaves: vec![leave(hm(8, 0), hm(10, 30))],
            ..SimDayDto::default()
        },
    );
    assert_eq!(morning.issues, vec![]);
    assert!(!morning.leave_over_cap);
    let long = build::simulate_day(
        &i,
        &SimDayDto {
            stays: vec![stay(hm(12, 30), hm(17, 0))],
            leaves: vec![leave(hm(8, 0), hm(12, 30))],
            ..SimDayDto::default()
        },
    );
    assert!(long.leave_over_cap, "4:30 is past the 4:00 cap");
    // A leave that doesn't fit: the day without it, and the issue.
    let stray = build::simulate_day(
        &i,
        &SimDayDto {
            stays: vec![stay(hm(10, 30), hm(17, 0))],
            leaves: vec![leave(hm(9, 0), hm(10, 0))],
            ..SimDayDto::default()
        },
    );
    assert!(stray.issues.contains(&IssueKind::InvalidLeave));
    // A whole-day leave: 0, and a daily one uses `daily_leave` of quota; sick leave none.
    let off = build::simulate_day(
        &i,
        &SimDayDto {
            stays: vec![stay(hm(8, 0), hm(17, 0))],
            whole_day: Some(K::Daily),
            ..SimDayDto::default()
        },
    );
    assert_eq!(off.state, DayState::DailyLeave);
    assert_eq!(off.issues, vec![]);
    assert_eq!(off.leave_used, policy.daily_leave);
    assert_eq!(off.balance_after, Some(off.balance_before));
    let sick = build::simulate_day(
        &i,
        &SimDayDto {
            whole_day: Some(K::Sick),
            ..SimDayDto::default()
        },
    );
    assert_eq!(sick.leave_used, Minutes::ZERO);
    // The break warning follows the rules: off, nothing is raised.
    let quiet = Policy {
        gap_needs_leave: false,
        ..Policy::default()
    };
    let lunch = build::simulate_day(
        &inputs(&quiet, &[], &[], &[], hm(12, 0)),
        &SimDayDto {
            stays: vec![stay(hm(8, 0), hm(12, 0)), stay(hm(13, 0), hm(18, 0))],
            ..SimDayDto::default()
        },
    );
    assert_eq!(lunch.issues, vec![]);
}

/// A break longer than the free gap is a problem with its times, and Today says so too.
#[test]
fn a_long_break_is_listed_with_its_times() {
    let policy = Policy::default();
    let d = mehr(18);
    let p = [
        punch(d, hm(8, 0), PunchKind::In),
        punch(d, hm(12, 0), PunchKind::Out),
        punch(d, hm(12, 40), PunchKind::In),
        punch(d, hm(17, 40), PunchKind::Out),
        punch(mehr(19), hm(8, 0), PunchKind::In),
        punch(mehr(19), hm(11, 0), PunchKind::Out),
        punch(mehr(19), hm(11, 30), PunchKind::In),
    ];
    let i = inputs(&policy, &p, &[], &[], hm(14, 0));
    let range = domain::DateRange::jalali_month(1405, 7).unwrap();
    let issues = build::issues(&i, range);
    let gap = issues
        .issues
        .iter()
        .find(|x| x.date == d && x.kind == IssueKind::LongGap)
        .expect("a long break");
    // Only a warning: its badge is yellow (1405/09/25).
    assert!(!gap.critical);
    assert_eq!(
        gap.gaps,
        vec![dto::SpanDto {
            start: hm(12, 0),
            end: hm(12, 40)
        }]
    );
    // Today, back in after half an hour out.
    let t = build::today(&i);
    assert!(t.notes.contains(&dto::TimeNote::LongGap {
        start: hm(11, 0),
        end: hm(11, 30)
    }));
}

#[test]
fn profile_counts_down_to_the_birthday() {
    let born = |y, m, d| store::Profile {
        birth_date: Date::from_jalali(y, m, d),
        birthdays: vec!["همکار".into()],
        birthdays_on: Some(mehr(19)),
        ..store::Profile::default()
    };
    let p = build::profile(Some(&born(1370, 7, 19)), &[], mehr(19), 7);
    assert!(p.loaded);
    assert_eq!((p.days_to_birthday, p.turns), (Some(0), Some(35)));
    assert_eq!(p.birthdays_today, ["همکار"]);
    // Birthdays are the day the page was read.
    let p = build::profile(Some(&born(1370, 7, 25)), &[], mehr(20), 7);
    assert_eq!((p.days_to_birthday, p.turns), (Some(5), Some(35)));
    assert!(p.birthdays_today.is_empty());
    // Passed this year: next year's.
    let p = build::profile(Some(&born(1370, 7, 18)), &[], mehr(19), 7);
    assert_eq!((p.days_to_birthday, p.turns), (Some(364), Some(36)));
    // 30 Esfand in a common year (1405 has 29 Esfand days): the 29th.
    let p = build::profile(
        Some(&born(1399, 12, 30)),
        &[],
        Date::from_jalali(1405, 12, 29).unwrap(),
        7,
    );
    assert_eq!(p.days_to_birthday, Some(0));
    assert!(!build::profile(None, &[], mehr(19), 7).loaded);
}

#[test]
fn the_days_occasions_and_the_new_systems_details_show_as_read() {
    let p = store::Profile {
        job_title: Some("کارشناس".into()),
        email: Some("user@example.com".into()),
        occasions: vec!["روز نمونه".into()],
        birthdays_on: Some(mehr(19)),
        ..store::Profile::default()
    };
    let dto = build::profile(Some(&p), &[], mehr(19), 7);
    assert_eq!(dto.job_title.as_deref(), Some("کارشناس"));
    assert_eq!(dto.email.as_deref(), Some("user@example.com"));
    assert_eq!(dto.phone, None);
    assert_eq!(dto.occasions_today, ["روز نمونه"]);
    // The occasions are the day's, like the birthdays: gone the next day.
    assert!(
        build::profile(Some(&p), &[], mehr(20), 7)
            .occasions_today
            .is_empty()
    );
}

#[test]
fn remembered_birthdays_come_ahead() {
    let seen = |name: &str, month, day| store::SeenBirthday {
        name: name.into(),
        month,
        day,
    };
    let me = store::Profile {
        full_name: Some("کاربر نمونه".into()),
        ..store::Profile::default()
    };
    let seen = [
        seen("همکار یک", 7, 26),    // in 7 days
        seen("همکار دو", 7, 20),    // tomorrow
        seen("همکار سه", 7, 19),    // today: the page's own greeting, not "ahead"
        seen("همکار چهار", 8, 10),  // too far
        seen("کاربر نمونه", 7, 21), // the user
        seen("همکار پنج", 7, 1),    // passed: next year
    ];
    let p = build::profile(Some(&me), &seen, mehr(19), 7);
    let ahead: Vec<(&str, u32)> = p
        .upcoming_birthdays
        .iter()
        .map(|b| (b.name.as_str(), b.days))
        .collect();
    assert_eq!(ahead, [("همکار دو", 1), ("همکار یک", 7)]);
    assert_eq!(p.upcoming_birthdays[1].date, mehr(26));
    // Off: none ahead.
    assert!(
        build::profile(Some(&me), &seen, mehr(19), 0)
            .upcoming_birthdays
            .is_empty()
    );
}

/// Mehr 11–19, today the 19th (Sunday) 14:12: every day synced.
fn quick_inputs<'a>(
    policy: &'a Policy,
    punches: &'a [Punch],
    noted: &'a [Punch],
    known: &'a [Date],
) -> Inputs<'a> {
    Inputs {
        known,
        ..inputs(policy, punches, noted, &[], hm(14, 12))
    }
}

fn mehr_range(a: u8, b: u8) -> domain::DateRange {
    domain::DateRange {
        start: mehr(a),
        end: mehr(b),
    }
}

fn quick_times(
    q: &dto::QuickFillDto,
) -> Vec<(u8, Option<Minutes>, Option<Minutes>, dto::QuickWhy)> {
    q.days
        .iter()
        .map(|d| (d.jalali.day, d.arrival, d.departure, d.why))
        .collect()
}

/// The device's punches reach the system a day late: an empty office day costs nothing, and is no
/// problem, until two more work days have gone by. A remote day has no device to wait for, and a
/// day with anything in it isn't waiting.
#[test]
fn an_empty_office_day_waits_two_work_days_for_its_punches() {
    let policy = Policy::default();
    let known: Vec<Date> = (11..=19).map(mehr).collect();
    let i = quick_inputs(&policy, &[], &[], &known);
    let m = build::month(&i, 1405, 7).unwrap();
    let day = |d: u8| m.days.iter().find(|x| x.date == mehr(d)).unwrap();
    // Saturday 18 and Wednesday 15: one work day or none since. Tuesday 14 is remote.
    let waiting: Vec<u8> = (1..=30).filter(|&d| day(d).waiting).collect();
    assert_eq!(waiting, [15, 18]);
    for d in [15, 18] {
        assert!(matches!(
            day(d).state,
            DayState::Incomplete { counted: None, .. }
        ));
        assert!(day(d).issues.is_empty(), "{:?}", day(d).issues);
    }
    for d in [11, 12, 13, 14] {
        assert!(day(d).issues.contains(&dto::IssueKind::NoPunches), "{d}");
    }
    assert_eq!(m.totals.balance, hm(9, 0) + hm(9, 0) + hm(9, 0) + hm(9, 0));
    // A noted time, or a leave, and it is read as it is.
    let one = [noted(mehr(18), hm(8, 0), PunchKind::In)];
    assert!(!quick_inputs(&policy, &[], &one, &known).waiting(mehr(18)));
    assert!(i.waiting(mehr(18)) && !i.waiting(mehr(19)) && !i.waiting(mehr(20)));
    // Noted, and the device still hasn't brought it: late only once two work days are gone.
    let late = |d: u8| {
        let both = [
            noted(mehr(d), hm(8, 0), PunchKind::In),
            noted(mehr(d), hm(17, 0), PunchKind::Out),
        ];
        build::day_detail(&quick_inputs(&policy, &[], &both, &known), mehr(d), None).note_late
    };
    assert!(
        !late(18) && !late(15) && late(13) && !late(14),
        "14 is remote"
    );
}

#[test]
fn quick_fill_completes_the_period_without_a_deficit() {
    let policy = Policy {
        late_entry_absent: true,
        ..Policy::default()
    };
    let known: Vec<Date> = (11..=19).map(mehr).collect();
    let punches = [
        punch(mehr(11), hm(8, 0), PunchKind::In),
        punch(mehr(11), hm(17, 0), PunchKind::Out),
        // 12: nothing at all.
        punch(mehr(13), hm(10, 20), PunchKind::In),
        // 14 (Tuesday, remote): noted below, not in the system.
        punch(mehr(15), hm(17, 0), PunchKind::Out),
        // 18 (Saturday, the last office day): nothing yet; the device's may still come.
    ];
    let noted = [
        noted(mehr(14), hm(8, 30), PunchKind::In),
        noted(mehr(14), hm(18, 15), PunchKind::Out),
    ];
    use dto::QuickWhy as W;
    // With the late rule on: 13 was entered after 10:00, so it needs a leave and counts 9:00 whatever its
    // exit (1405/09/25). Its exit is proposed at the default and no day stretches for it.
    let i = quick_inputs(&policy, &punches, &noted, &known);
    let q = build::quick_fill(&i, mehr_range(11, 19), hm(8, 0), hm(17, 0));
    assert_eq!(
        quick_times(&q),
        [
            (12, Some(hm(8, 0)), Some(hm(17, 0)), W::NoPunches),
            (13, None, Some(hm(17, 0)), W::NoExit),
            (14, Some(hm(8, 30)), Some(hm(18, 15)), W::Remote),
            (15, Some(hm(8, 0)), None, W::NoEntry),
        ]
    );
    // After: 13's 9:00 is left, held out of the target; 14 is 0:45 over; 18 isn't counted yet.
    assert_eq!(q.balance_before, hm(26, 15));
    assert_eq!(q.balance_after, hm(8, 15));
    assert_eq!(q.shortfall, Minutes::ZERO);

    // The default, late days counted by their hours: 12 and 13 take what the period lacks (13's late entry
    // doubles its fixed day's shortage), five minutes at a time, the earliest exit first.
    let policy = Policy::default();
    let i = quick_inputs(&policy, &punches, &noted, &known);
    let q = build::quick_fill(&i, mehr_range(11, 19), hm(8, 0), hm(17, 0));
    assert_eq!(
        quick_times(&q),
        [
            (12, Some(hm(8, 0)), Some(hm(19, 0)), W::NoPunches),
            (13, None, Some(hm(18, 55)), W::NoExit),
            (14, Some(hm(8, 30)), Some(hm(18, 15)), W::Remote),
            (15, Some(hm(8, 0)), None, W::NoEntry),
        ]
    );
    assert_eq!(
        q.skipped
            .iter()
            .map(|s| (s.jalali.day, s.why))
            .collect::<Vec<_>>(),
        [(18, dto::QuickSkip::MayArrive)]
    );
    // Before: 12 and the problem days 13 and 15 (no whole pair: what they have is nothing) cost
    // 9:00 each, 14 gives 0:45; 18's punches may still come, so it costs nothing yet.
    assert_eq!(q.balance_before, hm(26, 15));
    assert_eq!(q.balance_after, Minutes::ZERO);
    assert_eq!(q.shortfall, Minutes::ZERO);
    // Each day's entry before its exit; the remote day says so.
    assert_eq!(q.requests.len(), 6);
    assert!(matches!(
        &q.requests[4],
        dto::RequestDto::ManualPunch { note, .. } if note == "دورکاری"
    ));
    assert!(matches!(
        &q.requests[0],
        dto::RequestDto::ManualPunch { note, kind: dto::PunchKind::In, .. } if note.is_empty()
    ));
}

#[test]
fn quick_fill_stays_out_of_core_hours_and_reports_what_is_left() {
    let policy = Policy::default();
    let known: Vec<Date> = (11..=19).map(mehr).collect();
    // 11: in and gone by 12:00, a 9:00 deficit (E counts twice).
    let punches = [
        punch(mehr(11), hm(8, 0), PunchKind::In),
        punch(mehr(11), hm(12, 0), PunchKind::Out),
    ];
    let i = quick_inputs(&policy, &punches, &[], &known);
    // Asked for 10:30 to 15:00: kept to 10:00 and 16:00, then moved to the limits.
    let q = build::quick_fill(&i, mehr_range(11, 12), hm(10, 30), hm(15, 0));
    let (earliest, latest) = build::quick_limits(&policy);
    assert_eq!(
        (earliest, latest),
        (hm(7, 30), hm(20, 0)),
        "cut to the window"
    );
    assert_eq!(
        quick_times(&q),
        [(12, Some(earliest), Some(latest), dto::QuickWhy::NoPunches)]
    );
    // Day 11 leaves before core end, so its 8:30 shortage doubles to 17:00; 07:30 to 20:00 on
    // day 12 is 3:30 over: 6:30 stays.
    assert_eq!(q.shortfall, hm(6, 30));
    assert_eq!(q.balance_after, hm(6, 30));
}

#[test]
fn quick_fill_leaves_mixed_days_and_today_alone() {
    let policy = Policy::default();
    let known: Vec<Date> = (11..=19).map(mehr).collect();
    let punches = [
        // 12: two entries, one exit: which is missing is the user's call.
        punch(mehr(12), hm(8, 0), PunchKind::In),
        punch(mehr(12), hm(12, 0), PunchKind::Out),
        punch(mehr(12), hm(13, 0), PunchKind::In),
        // Today: in, not out yet.
        punch(mehr(19), hm(8, 0), PunchKind::In),
    ];
    let i = quick_inputs(&policy, &punches, &[], &known);
    let q = build::quick_fill(&i, mehr_range(12, 19), hm(8, 0), hm(17, 0));
    let skipped: Vec<_> = q.skipped.iter().map(|s| (s.jalali.day, s.why)).collect();
    assert!(skipped.contains(&(12, dto::QuickSkip::Mixed)));
    assert!(
        q.days
            .iter()
            .all(|d| d.jalali.day != 19 && d.jalali.day != 12)
    );
}

#[test]
fn preview_counts_the_requests_and_refuses_doubles() {
    use dto::{ImportCheck as C, PunchKind as K, RequestDto as R};
    let policy = Policy::default();
    let known: Vec<Date> = (11..=19).map(mehr).collect();
    let punches = [punch(mehr(13), hm(8, 0), PunchKind::In)];
    let i = quick_inputs(&policy, &punches, &[], &known);
    let mp = |d: u8, at, kind| R::ManualPunch {
        date: mehr(d),
        at,
        kind,
        note: String::new(),
    };
    let reqs = [
        mp(12, hm(8, 0), K::In),
        mp(12, hm(17, 30), K::Out),
        mp(12, hm(9, 0), K::In), // a second entry
        mp(13, hm(9, 0), K::In), // over the approved one
        mp(13, hm(17, 0), K::Out),
        mp(16, hm(8, 0), K::In), // Thursday
        // Today's exit before it comes: it may go (filed before leaving, 1405/09/18).
        mp(19, hm(15, 0), K::Out),
        mp(20, hm(8, 0), K::In), // a day still to come
        R::DailyLeave {
            date: mehr(15),
            until: None,
            note: String::new(),
        },
    ];
    let range = mehr_range(11, 19);
    let p = build::preview_requests(&i, &[((1405, 7), range)], &reqs, true);
    assert_eq!(
        p.checks,
        [
            C::Ok,
            C::Ok,
            C::Duplicate,
            C::Approved,
            C::Ok,
            C::DayOff,
            C::Ok,
            C::Future,
            C::Ok
        ]
    );
    // Before: 11, 12 and 14 empty, and 13 a problem day with no whole pair (9:00 each); 15 and 18
    // wait for the device. After: 12 gives 0:30, 13 is complete at 0, 15 is a daily leave.
    assert_eq!(p.periods[0].before, hm(36, 0));
    assert_eq!(p.periods[0].after, hm(18, 0) - hm(0, 30));
    let day12 = p.days.iter().find(|d| d.date == mehr(12)).unwrap();
    assert!(
        matches!(day12.state, DayState::Complete { breakdown, .. } if breakdown.result == -hm(0, 30))
    );
}

proptest::proptest! {
    /// Whatever the day's punches and the asked times, «ثبت سریع» proposes only what is missing,
    /// never into core hours, never an exit before its entry, and never past now.
    #[test]
    fn quick_fill_proposals_keep_the_rules(
        entry in 300i32..700,
        exit in 900i32..1300,
        day_in in proptest::option::of(360i32..720),
        day_out in proptest::option::of(780i32..1200),
    ) {
        let policy = Policy::default();
        let known: Vec<Date> = (11..=19).map(mehr).collect();
        let mut punches = Vec::new();
        if let Some(a) = day_in { punches.push(punch(mehr(12), Minutes(a), PunchKind::In)); }
        if let Some(b) = day_out { punches.push(punch(mehr(12), Minutes(b), PunchKind::Out)); }
        let i = quick_inputs(&policy, &punches, &[], &known);
        let q = build::quick_fill(&i, mehr_range(11, 13), Minutes(entry), Minutes(exit));
        for d in &q.days {
            if let Some(a) = d.arrival {
                proptest::prop_assert!(a <= policy.core_start);
                proptest::prop_assert!(d.kept_in.is_none());
            }
            if let Some(b) = d.departure {
                proptest::prop_assert!(b >= policy.core_end);
                proptest::prop_assert!(d.kept_out.is_none());
            }
            let start = d.arrival.or(d.kept_in);
            let end = d.departure.or(d.kept_out);
            if let (Some(a), Some(b)) = (start, end) {
                proptest::prop_assert!(a < b);
            }
            proptest::prop_assert!(d.date < mehr(19));
        }
        // Either no deficit is left, or every proposed exit is at its limit (or past it, when
        // asked for a later one).
        if q.shortfall > Minutes::ZERO {
            for d in &q.days {
                if let Some(b) = d.departure {
                    proptest::prop_assert!(b >= build::quick_limits(&policy).1);
                }
            }
        }
    }
}

#[test]
fn preview_checks_order_against_the_days_own_punches_and_trusts_the_requests_page() {
    use dto::{ImportCheck as C, PunchKind as K, RequestDto as R};
    let policy = Policy::default();
    let known: Vec<Date> = (11..=19).map(mehr).collect();
    // 13: in at 9:00, out at 12:00, approved.
    let punches = [
        punch(mehr(13), hm(9, 0), PunchKind::In),
        punch(mehr(13), hm(12, 0), PunchKind::Out),
        punch(mehr(12), hm(10, 0), PunchKind::In),
    ];
    let i = quick_inputs(&policy, &punches, &[], &known);
    let mp = |d: u8, at, kind| R::ManualPunch {
        date: mehr(d),
        at,
        kind,
        note: String::new(),
    };
    let range = mehr_range(11, 19);
    // 12: an exit before the day's own entry is refused, strict or not.
    let p = build::preview_requests(
        &i,
        &[((1405, 7), range)],
        &[mp(12, hm(9, 30), K::Out)],
        false,
    );
    assert_eq!(p.checks, [C::DepartureBeforeArrival]);
    // 13: a second pair from the Requests page goes (and counts), though an entry is approved.
    let pair = [mp(13, hm(13, 0), K::In), mp(13, hm(18, 0), K::Out)];
    let loose = build::preview_requests(&i, &[((1405, 7), range)], &pair, false);
    assert_eq!(loose.checks, [C::Ok, C::Ok]);
    let day = loose.days.iter().find(|d| d.date == mehr(13)).unwrap();
    // 9:00–12:00 and 13:00–18:00: 8:00 of presence, no core penalty: 1:00 short.
    assert!(
        matches!(day.state, DayState::Complete { breakdown, .. } if breakdown.result == hm(1, 0))
    );
    // Strict (the import, «ثبت سریع»): the approved entry and exit aren't doubled.
    let strict = build::preview_requests(&i, &[((1405, 7), range)], &pair, true);
    assert_eq!(strict.checks, [C::Approved, C::Approved]);
}

/// A remote day sent as a mission (1405/09/07): it is the day's presence once in, and it never
/// goes over the day's own punches.
#[test]
fn preview_counts_a_mission_as_the_days_presence() {
    use dto::{ImportCheck as C, RequestDto as R};
    let policy = Policy::default();
    let known: Vec<Date> = (11..=19).map(mehr).collect();
    let punches = [punch(mehr(13), hm(9, 0), PunchKind::In)];
    let i = quick_inputs(&policy, &punches, &[], &known);
    let mission = |d: u8| R::Mission {
        date: mehr(d),
        start: hm(8, 0),
        end: hm(17, 0),
        note: String::new(),
    };
    let range = mehr_range(11, 19);
    // 14 (a Tuesday, nothing in the system): it goes, and the day is whole.
    let p = build::preview_requests(&i, &[((1405, 7), range)], &[mission(14)], true);
    assert_eq!(p.checks, [C::Ok]);
    let day = p.days.iter().find(|d| d.date == mehr(14)).unwrap();
    assert!(
        matches!(day.state, DayState::Complete { breakdown, .. } if breakdown.result == Minutes::ZERO)
    );
    // 13 has an entry in the system: a mission would stand over it.
    let p = build::preview_requests(&i, &[((1405, 7), range)], &[mission(13)], true);
    assert_eq!(p.checks, [C::InSystem]);
    // Today's may end later than now (1405/09/18); not on a day still to come, nor twice in one batch.
    let p = build::preview_requests(&i, &[((1405, 7), range)], &[mission(19)], true);
    assert_eq!(p.checks, [C::Ok]);
    let p = build::preview_requests(&i, &[((1405, 7), range)], &[mission(20)], true);
    assert_eq!(p.checks, [C::Future]);
    let p = build::preview_requests(&i, &[((1405, 7), range)], &[mission(14), mission(14)], true);
    assert_eq!(p.checks, [C::Ok, C::Duplicate]);
}

/// Requests lists each mission once, whole, with its status (1405/09/07).
#[test]
fn requests_list_missions_whole() {
    let policy = Policy::default();
    let mission = |d: u8, h: i32, kind: PunchKind| Punch {
        status: ApprovalStatus::Pending,
        source: PunchSource::Mission,
        ..punch(mehr(d), hm(h, 0), kind)
    };
    let punches = [
        mission(7, 8, PunchKind::In),
        mission(7, 17, PunchKind::Out),
        mission(14, 9, PunchKind::In),
        mission(14, 16, PunchKind::Out),
        punch(mehr(13), hm(8, 0), PunchKind::In),
    ];
    let i = quick_inputs(&policy, &punches, &[], &[]);
    let l = build::leaves(&i, mehr_range(1, 30), None, &[]);
    let got: Vec<_> = l
        .missions
        .iter()
        .map(|m| (m.jalali.day, m.start, m.end, m.status))
        .collect();
    assert_eq!(
        got,
        [
            (14, hm(9, 0), hm(16, 0), dto::Approval::Pending),
            (7, hm(8, 0), hm(17, 0), dto::Approval::Pending),
        ]
    );
    // Not among the manual entries and exits.
    assert!(l.punch_requests.is_empty());
}

#[test]
fn quick_fill_gives_a_remote_day_noted_with_its_entry_alone_an_exit() {
    let policy = Policy::default();
    let known: Vec<Date> = (11..=19).map(mehr).collect();
    // 14 is a Tuesday (remote): only its entry was noted.
    let noted = [noted(mehr(14), hm(8, 30), PunchKind::In)];
    let i = quick_inputs(&policy, &[], &noted, &known);
    let q = build::quick_fill(&i, mehr_range(14, 14), hm(8, 0), hm(17, 0));
    // 8:30 to 17:00 is 30 minutes short: the exit moves to 17:30; the noted entry stays.
    assert_eq!(
        quick_times(&q),
        [(14, Some(hm(8, 30)), Some(hm(17, 30)), dto::QuickWhy::Remote)]
    );
    assert_eq!(q.shortfall, Minutes::ZERO);
}

/// A big sheet's preview keeps every row that does something and a few hundred of the rest;
/// the others are only counted, by why they are skipped.
#[test]
fn a_big_sheets_preview_keeps_what_acts_and_counts_the_rest() {
    use dto::{IMPORT_SHOWN_SKIPPED, ImportCheck as C, ImportRowDto};
    let row = |n: u32, check: C, send: C, why: C| ImportRowDto {
        row: n,
        date: None,
        jalali: None,
        arrival: None,
        departure: None,
        unread: None,
        remote: false,
        adds_remote: false,
        check,
        send,
        send_in: send == C::Ok,
        send_out: false,
        send_in_why: why,
        send_out_why: C::Unknown,
        pending_in: None,
        pending_out: None,
    };
    let mut rows = Vec::new();
    for n in 0..60_000 {
        rows.push(row(n, C::NotSynced, C::NotSynced, C::Unknown));
    }
    for n in 0..500 {
        rows.push(row(70_000 + n, C::BadTime, C::BadTime, C::Unknown));
    }
    // Late in the sheet, still kept: noted, sent, or saying something about the system.
    rows.push(row(90_001, C::Ok, C::OfficeDay, C::Unknown));
    rows.push(row(90_002, C::OfficeDay, C::Ok, C::Ok));
    rows.push(row(90_003, C::OfficeDay, C::Approved, C::Approved));
    let (shown, hidden, approved) = build::shown_import_rows(rows);
    assert_eq!(shown.len(), IMPORT_SHOWN_SKIPPED + 3);
    assert_eq!(approved, 1);
    assert!(
        [90_001, 90_002, 90_003]
            .iter()
            .all(|n| shown.iter().any(|r| r.row == *n))
    );
    let count = |c| hidden.iter().find(|h| h.check == c).map_or(0, |h| h.count);
    assert_eq!(count(C::NotSynced), 60_000 - IMPORT_SHOWN_SKIPPED as u32);
    assert_eq!(count(C::BadTime), 500);
    assert_eq!(hidden[0].check, C::NotSynced, "most first");
}

/// An entry before 07:30 or an exit after 20:00 is told it counts only from or until there.
#[test]
fn notes_tell_of_the_window() {
    use dto::TimeNote::*;
    let policy = Policy::default();
    let day = |arrive: Minutes, leave: Option<Minutes>, now: Minutes| {
        let mut typed = vec![noted(mehr(19), arrive, PunchKind::In)];
        typed.extend(leave.map(|l| noted(mehr(19), l, PunchKind::Out)));
        build::today(&inputs(&policy, &[], &typed, &[], now)).notes
    };
    assert_eq!(
        day(hm(7, 0), None, hm(9, 0)),
        vec![BeforeWindow {
            at: hm(7, 0),
            count_from: hm(7, 30)
        }]
    );
    let notes = day(hm(8, 0), Some(hm(21, 0)), hm(21, 30));
    assert!(notes.contains(&AfterWindow {
        at: hm(21, 0),
        count_until: hm(20, 0)
    }));
    // 08:00–20:00 counted: 3:00 overtime, not 4:00.
    assert!(notes.contains(&Overtime { overtime: hm(3, 0) }));
}

fn whole(date: Date, kind: LeaveKind, status: ApprovalStatus) -> Leave {
    Leave {
        id: format!("w-{date}"),
        date,
        kind,
        status,
    }
}

/// A women's day is a whole day off (result 0, no quota), counted one a period; sick days are
/// counted a Jalali year. Past a limit a request is only warned of, and earlier requests in the
/// same list count too.
#[test]
fn leave_limits_warn_past_the_womens_day_and_the_sick_days() {
    use dto::{ImportCheck as C, RequestDto as R};
    let policy = Policy::default();
    let leaves = [
        whole(mehr(12), LeaveKind::Women, ApprovalStatus::Approved),
        whole(mehr(5), LeaveKind::Sick, ApprovalStatus::Approved),
        whole(mehr(6), LeaveKind::Sick, ApprovalStatus::Pending),
        whole(mehr(7), LeaveKind::Sick, ApprovalStatus::Rejected),
        // A Friday doesn't count against the limit.
        whole(mehr(10), LeaveKind::Sick, ApprovalStatus::Approved),
    ];
    let i = Inputs {
        leaves: &leaves,
        ..inputs(&policy, &[], &[], &[], hm(14, 12))
    };
    // The women's day is a whole-day leave: nothing owed, no quota used.
    let d = build::day_detail(&i, mehr(12), None);
    assert_eq!(d.day.state, DayState::DailyLeave);
    // The day carries its kind, so the screens don't call it «روزانه» (1405/09/18).
    assert_eq!(d.day.leave, Some(dto::LeaveKind::Women));
    assert_eq!(
        build::day_detail(&i, mehr(5), None).day.leave,
        Some(dto::LeaveKind::Sick)
    );
    assert_eq!(
        build::day_detail(&i, mehr(7), None).day.leave,
        None,
        "a refused leave makes no leave day"
    );
    let used = build::leaves(&i, mehr_range(12, 12), None, &[]).used;
    assert_eq!(used, Minutes::ZERO);

    let limits = build::leave_limits(&i, mehr(19));
    assert_eq!((limits.women_used, limits.women_allowed), (1, 1));
    assert_eq!(
        (limits.sick_used, limits.sick_allowed),
        (2, 3),
        "not the rejected one, nor Friday"
    );

    let women = |d: u8| R::WomenLeave {
        date: mehr(d),
        until: None,
        note: String::new(),
    };
    let sick = |d: u8| R::SickLeave {
        date: mehr(d),
        until: None,
        note: String::new(),
    };
    let reqs = [women(13), sick(13), sick(14)];
    let range = mehr_range(1, 30);
    let p = build::preview_requests(&i, &[((1405, 7), range)], &reqs, false);
    assert_eq!(p.checks, [C::WomenDayTaken, C::Ok, C::SickDaysUsed]);

    // Without the period's women's day, one goes; the same request twice is warned of.
    let leaves = &leaves[1..];
    let i = Inputs {
        leaves,
        ..inputs(&policy, &[], &[], &[], hm(14, 12))
    };
    let p = build::preview_requests(&i, &[((1405, 7), range)], &[women(13), women(14)], false);
    assert_eq!(p.checks, [C::Ok, C::WomenDayTaken]);
}

/// An hourly leave longer than the cap (4:00 by default, asked 1405/09/25) is only warned of;
/// `0:00` is no cap.
#[test]
fn an_hourly_leave_past_the_cap_is_warned_of() {
    use dto::{ImportCheck as C, RequestDto as R};
    let hourly = |d: u8, from: Minutes, to: Minutes| R::HourlyLeave {
        date: mehr(d),
        start: from,
        end: to,
        note: String::new(),
    };
    let reqs = [
        hourly(12, hm(8, 0), hm(12, 0)),
        hourly(13, hm(8, 0), hm(12, 1)),
    ];
    let range = mehr_range(1, 30);
    let policy = Policy::default();
    let i = inputs(&policy, &[], &[], &[], hm(14, 12));
    let p = build::preview_requests(&i, &[((1405, 7), range)], &reqs, false);
    assert_eq!(p.checks, [C::Ok, C::HourlyLeaveTooLong]);
    let policy = Policy {
        hourly_leave_max: Minutes::ZERO,
        ..Policy::default()
    };
    let i = inputs(&policy, &[], &[], &[], hm(14, 12));
    let p = build::preview_requests(&i, &[((1405, 7), range)], &reqs, false);
    assert_eq!(p.checks, [C::Ok, C::Ok]);
}

/// In 10:00 and out 10:18 as manual requests, back in at 10:18 by the device (asked 1405/09/18: Today
/// said «ترددهای امروز ناقص است»). Still at work: the leave time, whatever order the punches come in.
#[test]
fn today_out_and_back_in_the_same_minute_gives_the_exit() {
    let manual = |at, kind| Punch {
        status: ApprovalStatus::Pending,
        source: PunchSource::Manual,
        ..punch(mehr(19), at, kind)
    };
    let entry = manual(hm(10, 0), PunchKind::In);
    let out = manual(hm(10, 18), PunchKind::Out);
    let back = punch(mehr(19), hm(10, 18), PunchKind::In);
    let one_stay = today_with(&[entry], &[], hm(14, 12)).exit;
    assert!(
        matches!(one_stay, ExitState::LeaveAt { .. }),
        "{one_stay:?}"
    );
    for punches in [[entry, out, back], [entry, back, out]] {
        let t = today_with(&punches, &[], hm(14, 12));
        assert_eq!(t.exit, one_stay, "{punches:?}");
        assert!(t.if_out_now.is_some());
    }
}
