use domain::{
    ApprovalStatus, Date, DateRange, Leave, LeaveKind, Minutes, Punch, PunchKind, PunchSource,
};
use rules::{
    DayBreakdown, DayKind, DayOutcome, DayStatus, IncompleteReason, IssueKind, Policy, classify,
    evaluate_month,
};

fn mehr(day: u8) -> Date {
    Date::from_jalali(1405, 7, day).unwrap()
}

fn punch(date: Date, kind: PunchKind, h: i32, m: i32) -> Punch {
    Punch {
        date,
        at: Minutes::hm(h, m),
        kind,
        status: ApprovalStatus::Approved,
        source: PunchSource::Device,
    }
}

fn day(date: Date, (ih, im): (i32, i32), (oh, om): (i32, i32)) -> [Punch; 2] {
    [
        punch(date, PunchKind::In, ih, im),
        punch(date, PunchKind::Out, oh, om),
    ]
}

fn status_of(summary: &rules::MonthSummary, date: Date) -> DayStatus {
    summary.days.iter().find(|d| d.date == date).unwrap().status
}

fn month() -> DateRange {
    DateRange::jalali_month(1405, 7).unwrap()
}

#[test]
fn classify_days() {
    let p = Policy::default();
    assert_eq!(classify(&p, mehr(1), &[]), DayKind::Work); // Wednesday
    assert_eq!(classify(&p, mehr(2), &[]), DayKind::Weekend); // Thursday
    assert_eq!(classify(&p, mehr(3), &[]), DayKind::Weekend); // Friday
    assert_eq!(classify(&p, mehr(7), &[]), DayKind::Telework); // Tuesday
    assert_eq!(classify(&p, mehr(7), &[mehr(7)]), DayKind::Holiday);
}

#[test]
fn balance_sums_past_days_and_skips_future() {
    let today = mehr(19);
    let mut punches = Vec::new();
    punches.extend(day(mehr(1), (9, 30), (17, 0))); // deficit 1:30
    punches.extend(day(mehr(4), (8, 0), (18, 0))); // overtime 1:00
    punches.extend(day(mehr(25), (8, 0), (12, 0))); // future: ignored
    let s = evaluate_month(&Policy::default(), month(), &punches, &[], today, &[], &[]);
    assert_eq!(s.balance, Minutes(30));
    assert_eq!(status_of(&s, mehr(25)), DayStatus::Future);
    assert_eq!(s.days.len(), 30);
}

/// Days the cache doesn't hold (`known` empty) aren't charged: they only show as issues.
#[test]
fn past_workday_without_punches_is_an_issue_but_weekends_are_not() {
    let s = evaluate_month(&Policy::default(), month(), &[], &[], mehr(5), &[], &[]);
    let no_punch_dates: Vec<Date> = s
        .issues
        .iter()
        .filter(|i| i.kind == IssueKind::NoPunches)
        .map(|i| i.date)
        .collect();
    // 1 Mehr (Wed) and 4 Mehr (Sat) are past workdays; 2–3 are Thu/Fri; 5 Mehr is today.
    assert_eq!(no_punch_dates, vec![mehr(1), mehr(4)]);
    assert_eq!(status_of(&s, mehr(2)), DayStatus::Off);
    assert_eq!(
        status_of(&s, mehr(1)),
        DayStatus::Done(DayOutcome::Incomplete(IncompleteReason::NoPunches))
    );
}

/// Every day of `range`, as `evaluate_month`'s `known` (the cache holds them all).
fn all_known() -> Vec<Date> {
    month().days().collect()
}

fn charged(policy: &Policy) -> DayStatus {
    DayStatus::Done(DayOutcome::Complete(DayBreakdown {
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
    }))
}

/// As the system does (Mehr 1405: 07/22, 07/25–29 with no punches, deficit 9:00 each).
#[test]
fn known_past_workday_without_punches_costs_the_whole_day() {
    let p = Policy::default();
    let mut punches = Vec::new();
    punches.extend(day(mehr(1), (8, 0), (18, 0))); // overtime 1:00
    // 4 Mehr (Sat) has only a rejected punch: nothing counts, so it's charged too.
    punches.push(Punch {
        status: ApprovalStatus::Rejected,
        ..punch(mehr(4), PunchKind::In, 8, 0)
    });
    let s = evaluate_month(&p, month(), &punches, &[], mehr(8), &[], &all_known());
    // 5, 6 (Sat–Mon) and 7 (Tue, telework) are charged as well; 8 Mehr is today.
    for d in [4, 5, 6, 7] {
        assert_eq!(status_of(&s, mehr(d)), charged(&p), "{d} Mehr");
    }
    assert_eq!(status_of(&s, mehr(8)), DayStatus::Future);
    assert_eq!(s.balance, Minutes::hm(4 * 9 - 1, 0));
    // Still listed, so the user can request the missing punches or a leave.
    let no_punch: Vec<Date> = s
        .issues
        .iter()
        .filter(|i| i.kind == IssueKind::NoPunches)
        .map(|i| i.date)
        .collect();
    assert_eq!(no_punch, vec![mehr(4), mehr(5), mehr(6), mehr(7)]);
}

#[test]
fn unknown_days_and_the_flag_off_keep_no_punches_out_of_the_balance() {
    let p = Policy::default();
    // Only 4 Mehr is known: the cache never held the rest.
    let s = evaluate_month(&p, month(), &[], &[], mehr(8), &[], &[mehr(4)]);
    assert_eq!(status_of(&s, mehr(4)), charged(&p));
    assert_eq!(
        status_of(&s, mehr(5)),
        DayStatus::Done(DayOutcome::Incomplete(IncompleteReason::NoPunches))
    );
    assert_eq!(s.balance, p.required);

    let off = Policy {
        no_punches_deficit: false,
        ..Policy::default()
    };
    let s = evaluate_month(&off, month(), &[], &[], mehr(8), &[], &all_known());
    assert_eq!(
        status_of(&s, mehr(4)),
        DayStatus::Done(DayOutcome::Incomplete(IncompleteReason::NoPunches))
    );
    assert_eq!(s.balance, Minutes::ZERO);
}

/// A leave alone (no punches) isn't a whole day off, and the punches it needs are never guessed.
#[test]
fn hourly_leave_without_punches_stays_incomplete() {
    let leave = Leave {
        id: "L1".into(),
        date: mehr(4),
        kind: LeaveKind::Hourly {
            start: Minutes::hm(8, 0),
            end: Minutes::hm(10, 0),
        },
        status: ApprovalStatus::Approved,
    };
    let s = evaluate_month(
        &Policy::default(),
        month(),
        &[],
        &[leave],
        mehr(5),
        &[],
        &[mehr(4)],
    );
    assert!(matches!(
        status_of(&s, mehr(4)),
        DayStatus::Done(DayOutcome::Incomplete(_))
    ));
    assert_eq!(s.balance, Minutes::ZERO);
}

#[test]
fn today_with_open_entry_is_in_progress_and_not_an_issue() {
    let today = mehr(19);
    let punches = [punch(today, PunchKind::In, 8, 20)];
    let s = evaluate_month(&Policy::default(), month(), &punches, &[], today, &[], &[]);
    assert_eq!(status_of(&s, today), DayStatus::InProgress);
    assert!(s.issues.iter().all(|i| i.date != today));
}

#[test]
fn today_already_finished_counts() {
    let today = mehr(19);
    let s = evaluate_month(
        &Policy::default(),
        month(),
        &day(today, (8, 0), (18, 0)),
        &[],
        today,
        &[],
        &[],
    );
    assert!(matches!(
        status_of(&s, today),
        DayStatus::Done(DayOutcome::Complete(_))
    ));
    assert_eq!(s.balance, Minutes(-60));
}

#[test]
fn daily_leave_counts_as_zero_and_uses_quota() {
    let leave = Leave {
        id: "L1".into(),
        date: mehr(12),
        kind: LeaveKind::Daily,
        status: ApprovalStatus::Approved,
    };
    let s = evaluate_month(
        &Policy::default(),
        month(),
        &[],
        &[leave],
        mehr(19),
        &[],
        &[],
    );
    assert_eq!(status_of(&s, mehr(12)), DayStatus::DailyLeave);
    assert_eq!(s.leave_used, Policy::default().daily_leave);
    assert!(s.issues.iter().all(|i| i.date != mehr(12)));
}

/// Sick leave («استعلاجی») is a whole day like a daily leave, but it uses no quota.
#[test]
fn sick_leave_counts_as_zero_without_quota() {
    let sick = |day, status| Leave {
        id: format!("S{day}"),
        date: mehr(day),
        kind: LeaveKind::Sick,
        status,
    };
    let s = evaluate_month(
        &Policy::default(),
        month(),
        &[],
        &[
            sick(12, ApprovalStatus::Approved),
            sick(13, ApprovalStatus::Rejected),
        ],
        mehr(19),
        &[],
        &[],
    );
    assert_eq!(status_of(&s, mehr(12)), DayStatus::DailyLeave);
    assert_eq!(s.leave_used, Minutes::ZERO);
    assert!(s.issues.iter().all(|i| i.date != mehr(12)));
    assert!(
        !matches!(status_of(&s, mehr(13)), DayStatus::DailyLeave),
        "a rejected one doesn't count"
    );
}

#[test]
fn hourly_leave_minutes_add_to_leave_used() {
    let leave = Leave {
        id: "L2".into(),
        date: mehr(4),
        kind: LeaveKind::Hourly {
            start: Minutes::hm(8, 0),
            end: Minutes::hm(11, 0),
        },
        status: ApprovalStatus::Approved,
    };
    let s = evaluate_month(
        &Policy::default(),
        month(),
        &day(mehr(4), (11, 0), (17, 0)),
        &[leave],
        mehr(5),
        &[],
        &[],
    );
    assert_eq!(s.leave_used, Minutes::hm(3, 0));
    assert_eq!(s.balance, Minutes::ZERO);
}

#[test]
fn work_on_a_day_off_is_flagged_and_excluded() {
    let s = evaluate_month(
        &Policy::default(),
        month(),
        &day(mehr(3), (8, 0), (12, 0)),
        &[],
        mehr(5),
        &[],
        &[],
    );
    assert_eq!(status_of(&s, mehr(3)), DayStatus::Off);
    assert!(
        s.issues
            .iter()
            .any(|i| i.date == mehr(3) && i.kind == IssueKind::WorkOnDayOff)
    );
    assert_eq!(s.balance, Minutes(0));
}

#[test]
fn pending_and_rejected_requests_are_listed() {
    let mut punches = day(mehr(7), (8, 0), (17, 0)).to_vec();
    punches[1].status = ApprovalStatus::Pending;
    punches[1].source = PunchSource::Manual;
    let rejected = Leave {
        id: "L3".into(),
        date: mehr(8),
        kind: LeaveKind::Daily,
        status: ApprovalStatus::Rejected,
    };
    let s = evaluate_month(
        &Policy::default(),
        month(),
        &punches,
        &[rejected],
        mehr(19),
        &[],
        &[],
    );
    let kinds: Vec<(Date, IssueKind)> = s.issues.iter().map(|i| (i.date, i.kind)).collect();
    assert!(kinds.contains(&(mehr(7), IssueKind::PendingRequest)));
    assert!(kinds.contains(&(mehr(8), IssueKind::RejectedRequest)));
}

#[test]
fn holiday_is_off() {
    let s = evaluate_month(
        &Policy::default(),
        month(),
        &[],
        &[],
        mehr(19),
        &[mehr(6)],
        &[],
    );
    assert_eq!(status_of(&s, mehr(6)), DayStatus::Off);
    assert_eq!(
        s.days.iter().find(|d| d.date == mehr(6)).unwrap().kind,
        DayKind::Holiday
    );
}

/// The new system can file one leave twice when a submission hiccups: the day counts it once and
/// the problem is surfaced for the user to clean up (asked 1405/09/11).
#[test]
fn a_leave_filed_twice_counts_once_and_is_flagged() {
    let today = mehr(19);
    let date = mehr(1);
    let punches = day(date, (11, 0), (17, 0));
    let hourly = LeaveKind::Hourly {
        start: Minutes::hm(8, 0),
        end: Minutes::hm(11, 0),
    };
    let leaf = |id: &str| Leave {
        id: id.into(),
        date,
        kind: hourly,
        status: ApprovalStatus::Pending,
    };
    let leaves = vec![leaf("1"), leaf("2")];
    let s = evaluate_month(
        &Policy::default(),
        month(),
        &punches,
        &leaves,
        today,
        &[],
        &[],
    );
    assert!(matches!(
        status_of(&s, date),
        DayStatus::Done(DayOutcome::Complete(_))
    ));
    assert!(s.issues.iter().any(|i| i.kind == IssueKind::DuplicateLeave));
    assert!(!s.issues.iter().any(|i| i.kind == IssueKind::InvalidLeave));
    assert_eq!(s.leave_used, Minutes::hm(3, 0), "three hours, once");
    assert_eq!(s.balance, Minutes::ZERO);
}

/// Two different leaves on one day are not a duplicate.
#[test]
fn different_leaves_on_one_day_are_not_flagged() {
    let today = mehr(19);
    let date = mehr(1);
    let punches = day(date, (11, 0), (17, 0));
    let leaves = vec![
        Leave {
            id: "1".into(),
            date,
            kind: LeaveKind::Hourly {
                start: Minutes::hm(8, 0),
                end: Minutes::hm(11, 0),
            },
            status: ApprovalStatus::Approved,
        },
        Leave {
            id: "2".into(),
            date,
            kind: LeaveKind::Hourly {
                start: Minutes::hm(7, 0),
                end: Minutes::hm(8, 0),
            },
            status: ApprovalStatus::Approved,
        },
    ];
    let s = evaluate_month(
        &Policy::default(),
        month(),
        &punches,
        &leaves,
        today,
        &[],
        &[],
    );
    assert!(!s.issues.iter().any(|i| i.kind == IssueKind::DuplicateLeave));
}

/// Out and back in the same minute (asked 1405/09/18: in 10:00 and out 10:18 as manual requests, in
/// again at 10:18 by the device): still at work, whatever order the punches arrive in.
#[test]
fn today_out_and_back_in_the_same_minute_is_in_progress() {
    let today = mehr(19);
    let manual = |kind, h, m| Punch {
        status: ApprovalStatus::Pending,
        source: PunchSource::Manual,
        ..punch(today, kind, h, m)
    };
    let entry = manual(PunchKind::In, 10, 0);
    let out = manual(PunchKind::Out, 10, 18);
    let back = punch(today, PunchKind::In, 10, 18);
    for punches in [[entry, out, back], [entry, back, out], [back, out, entry]] {
        let s = evaluate_month(&Policy::default(), month(), &punches, &[], today, &[], &[]);
        assert_eq!(status_of(&s, today), DayStatus::InProgress, "{punches:?}");
        // Only the two pending requests are listed, as every pending request is; nothing is missing.
        let today_issues: Vec<IssueKind> = s
            .issues
            .iter()
            .filter(|i| i.date == today)
            .map(|i| i.kind)
            .collect();
        assert!(
            today_issues.iter().all(|k| *k == IssueKind::PendingRequest),
            "{today_issues:?}"
        );
    }
}
