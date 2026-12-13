//! A mission (the new system's «دورکاری», 1405/09/07) is presence: an In at its start and an Out
//! at its end, `PunchSource::Mission`, paired on its own and joined with the day's punches. A
//! punch inside a mission that doesn't pair is covered by it.

use domain::{ApprovalStatus, Date, Minutes, Punch, PunchKind, PunchSource};
use rules::{DayBreakdown, DayOutcome, IncompleteReason, Policy, compute_day};

fn t(hhmm: &str) -> Minutes {
    let (h, m) = hhmm.split_once(':').expect("HH:MM");
    Minutes::hm(h.parse().unwrap(), m.parse().unwrap())
}

fn punch(kind: PunchKind, at: &str, source: PunchSource, status: ApprovalStatus) -> Punch {
    Punch {
        date: Date::new(2026, 11, 17).unwrap(),
        at: t(at),
        kind,
        status,
        source,
    }
}

fn device(kind: PunchKind, at: &str) -> Punch {
    punch(kind, at, PunchSource::Device, ApprovalStatus::Approved)
}

fn mission(from: &str, to: &str, status: ApprovalStatus) -> [Punch; 2] {
    [
        punch(PunchKind::In, from, PunchSource::Mission, status),
        punch(PunchKind::Out, to, PunchSource::Mission, status),
    ]
}

fn complete(punches: &[Punch]) -> DayBreakdown {
    match compute_day(&Policy::default(), punches, &[]) {
        DayOutcome::Complete(b) => b,
        other => panic!("{punches:?} should be complete, got {other:?}"),
    }
}

#[test]
fn a_mission_alone_is_the_whole_day() {
    let b = complete(&mission("08:00", "17:00", ApprovalStatus::Pending));
    assert_eq!(b.presence, Minutes(540));
    assert_eq!(b.result, Minutes::ZERO);
}

#[test]
fn a_short_mission_owes_the_rest_like_punches_would() {
    // 09:30–17:00: 1:30 short, no core-hour lateness (it starts before 10:00).
    let b = complete(&mission("09:30", "17:00", ApprovalStatus::Approved));
    assert_eq!(b.result, Minutes::hm(1, 30));
}

#[test]
fn a_lone_entry_under_a_mission_is_covered() {
    // The real 1405/08/26: a pending entry request at 08:00, then a mission 08:00–17:00.
    let mut day = vec![punch(
        PunchKind::In,
        "08:00",
        PunchSource::Manual,
        ApprovalStatus::Pending,
    )];
    day.extend(mission("08:00", "17:00", ApprovalStatus::Pending));
    let b = complete(&day);
    assert_eq!(b.presence, Minutes(540));
    assert_eq!(b.result, Minutes::ZERO);
}

#[test]
fn office_morning_then_a_mission_without_coming_back() {
    let mut day = vec![
        device(PunchKind::In, "08:00"),
        device(PunchKind::Out, "10:00"),
    ];
    day.extend(mission("10:00", "17:00", ApprovalStatus::Approved));
    assert_eq!(complete(&day).presence, Minutes(540));
}

#[test]
fn a_mission_between_two_office_pairs_joins_them() {
    let mut day = vec![
        device(PunchKind::In, "08:00"),
        device(PunchKind::Out, "10:00"),
        device(PunchKind::In, "14:00"),
        device(PunchKind::Out, "17:00"),
    ];
    day.extend(mission("10:00", "14:00", ApprovalStatus::Pending));
    let b = complete(&day);
    assert_eq!(b.presence, Minutes(540));
    assert_eq!(b.bridged, Minutes::ZERO);
}

#[test]
fn a_punch_outside_every_mission_still_has_to_pair() {
    let mut day = vec![device(PunchKind::In, "18:00")];
    day.extend(mission("08:00", "17:00", ApprovalStatus::Pending));
    assert_eq!(
        compute_day(&Policy::default(), &day, &[]),
        DayOutcome::Incomplete(IncompleteReason::UnpairedPunch)
    );
}

#[test]
fn a_rejected_mission_counts_for_nothing() {
    assert_eq!(
        compute_day(
            &Policy::default(),
            &mission("08:00", "17:00", ApprovalStatus::Rejected),
            &[]
        ),
        DayOutcome::Incomplete(IncompleteReason::NoPunches)
    );
}

#[test]
fn without_missions_nothing_changes() {
    let day = [device(PunchKind::In, "08:00")];
    assert_eq!(
        compute_day(&Policy::default(), &day, &[]),
        DayOutcome::Incomplete(IncompleteReason::UnpairedPunch)
    );
}
