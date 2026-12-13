use domain::Minutes;
use rules::{DayBreakdown, DayOutcome, IncompleteReason, month_balance};

fn day(result: i32) -> DayOutcome {
    let z = Minutes::ZERO;
    DayOutcome::Complete(DayBreakdown {
        presence: z,
        leave: z,
        late: z,
        early: z,
        worked: Minutes(540 - result),
        outside: z,
        bridged: z,
        doubled: z,
        deficit: Minutes(result.max(0)),
        result: Minutes(result),
    })
}

#[test]
fn overtime_offsets_deficit_and_incomplete_days_are_excluded() {
    let days = [
        day(90),
        day(-60),
        DayOutcome::Incomplete(IncompleteReason::UnpairedPunch),
        day(0),
    ];
    assert_eq!(month_balance(&days), Minutes(30));
}

#[test]
fn empty_month_is_zero() {
    assert_eq!(month_balance(&[]), Minutes::ZERO);
}
