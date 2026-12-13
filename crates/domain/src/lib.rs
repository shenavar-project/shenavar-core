//! Plain attendance types. No I/O, no policy, no calculation.

use std::ops::{Add, AddAssign, Neg, Sub};

use serde::{Deserialize, Serialize};

mod date;
pub mod holidays;

pub use date::{Date, DateRange, JalaliDate, MAX_PERIOD_START, jalali_month_len};

/// A signed span of minutes, also used for a clock time as minutes since midnight.
/// All time math is integer minutes; formatting for display happens at the UI edge.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct Minutes(pub i32);

impl Minutes {
    pub const ZERO: Minutes = Minutes(0);

    /// `Minutes::hm(9, 30)` is 9:30 as a span, or 09:30 as a clock time.
    pub const fn hm(hours: i32, minutes: i32) -> Self {
        Minutes(hours * 60 + minutes)
    }
}

impl Add for Minutes {
    type Output = Minutes;
    fn add(self, rhs: Minutes) -> Minutes {
        Minutes(self.0 + rhs.0)
    }
}

impl AddAssign for Minutes {
    fn add_assign(&mut self, rhs: Minutes) {
        self.0 += rhs.0;
    }
}

impl Sub for Minutes {
    type Output = Minutes;
    fn sub(self, rhs: Minutes) -> Minutes {
        Minutes(self.0 - rhs.0)
    }
}

impl Neg for Minutes {
    type Output = Minutes;
    fn neg(self) -> Minutes {
        Minutes(-self.0)
    }
}

impl std::iter::Sum for Minutes {
    fn sum<I: Iterator<Item = Minutes>>(iter: I) -> Minutes {
        iter.fold(Minutes::ZERO, Add::add)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Weekday {
    Saturday,
    Sunday,
    Monday,
    Tuesday,
    Wednesday,
    Thursday,
    Friday,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ApprovalStatus {
    Pending,
    Approved,
    Rejected,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PunchKind {
    In,
    Out,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PunchSource {
    /// Registered by the attendance device.
    Device,
    /// Entered by hand (telework, corrections); starts `Pending`.
    Manual,
    /// A request the archive calls approved that the system's own punch report doesn't list: an
    /// admin may have changed or removed it, or it isn't transferred yet. Kept as `Pending` (so
    /// it still counts, marked), never `Approved`, and shown with a warning (1405/08/26).
    Unlisted,
    /// A mission («ماموریت», the new system's telework kind «دورکاری»): its start as an In and its
    /// end as an Out, with the request's status. Presence like a punch pair; `rules` pairs it on its
    /// own, and a punch inside it that doesn't pair is covered by it (1405/09/07).
    Mission,
}

/// One clock-in or clock-out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Punch {
    pub date: Date,
    /// Clock time, minutes since midnight.
    pub at: Minutes,
    pub kind: PunchKind,
    pub status: ApprovalStatus,
    pub source: PunchSource,
}

/// An hourly leave on a single day, `start..end` in clock minutes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct HourlyLeave {
    pub start: Minutes,
    pub end: Minutes,
    pub status: ApprovalStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LeaveKind {
    Hourly {
        start: Minutes,
        end: Minutes,
    },
    Daily,
    /// Sick leave («استعلاجی»): a whole day, like `Daily`, but it doesn't use the leave quota.
    Sick,
    /// The women's day off («استعلاجی خانم ها», the leave form's type 4): a whole day like
    /// `Daily`, using no quota, one a period (`Policy::women_days_per_period`).
    Women,
    /// Unpaid leave (the new system's «مرخصی بدون حقوق روزانه» and «مرخصی استعلاجی روزانه بدون
    /// حقوق»): a whole day like `Daily`, using no quota and under no cap. Proposed 1405/09/07 (the
    /// day isn't owed; its pay is payroll's), not yet confirmed.
    Unpaid,
}

impl LeaveKind {
    /// A whole-day leave: the day's result is 0, whatever its punches.
    pub fn is_whole_day(self) -> bool {
        matches!(
            self,
            LeaveKind::Daily | LeaveKind::Sick | LeaveKind::Women | LeaveKind::Unpaid
        )
    }
}

/// A leave as the attendance system records it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Leave {
    pub id: String,
    pub date: Date,
    pub kind: LeaveKind,
    pub status: ApprovalStatus,
}

impl Leave {
    pub fn as_hourly(&self) -> Option<HourlyLeave> {
        match self.kind {
            LeaveKind::Hourly { start, end } => Some(HourlyLeave {
                start,
                end,
                status: self.status,
            }),
            LeaveKind::Daily | LeaveKind::Sick | LeaveKind::Women | LeaveKind::Unpaid => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hm_builds_minutes() {
        assert_eq!(Minutes::hm(9, 30), Minutes(570));
        assert_eq!(Minutes::hm(0, 0), Minutes::ZERO);
    }

    #[test]
    fn arithmetic_is_signed() {
        assert_eq!(Minutes(30) - Minutes(90), Minutes(-60));
        assert_eq!(-Minutes(15), Minutes(-15));
        assert_eq!(
            [Minutes(10), Minutes(-4)].into_iter().sum::<Minutes>(),
            Minutes(6)
        );
    }
}
