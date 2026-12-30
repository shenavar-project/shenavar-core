use domain::{Date, Minutes, Weekday};
use serde::{Deserialize, Deserializer, de::Error};

/// Attendance rules. Defaults mirror `policy.toml` at the repo root.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Policy {
    pub version: u32,
    #[serde(deserialize_with = "hhmm")]
    pub required: Minutes,
    pub work_days: Vec<Weekday>,
    pub telework_days: Vec<Weekday>,
    /// Dates on a telework weekday worked at the office: the user's own, never in `policy.toml`.
    #[serde(skip)]
    pub office_dates: Vec<Date>,
    #[serde(deserialize_with = "hhmm")]
    pub float_start: Minutes,
    #[serde(deserialize_with = "hhmm")]
    pub core_start: Minutes,
    #[serde(deserialize_with = "hhmm")]
    pub core_end: Minutes,
    #[serde(deserialize_with = "hhmm")]
    pub float_end: Minutes,
    pub evening_leave_enabled: bool,
    /// Core-hour lateness and early exit count double: `L` and `E` come off the worked time
    /// besides the time not present (1405 rules). Off: only the time not present is missed.
    #[serde(default = "yes")]
    pub core_double: bool,
    /// Passing the fixed hours doubles the fixed day's shortage (asked 1405/09/11, on by
    /// default since 1405/09/11): an entry after `core_start` or an exit before `core_end` makes
    /// the shortage count twice (in 10:03, out 17:00 = 4:06 short, not 2:06). Off: the shortage
    /// counts once, as the system scores 1405. With it on, `L`/`E` aren't applied on top (the
    /// whole shortage doubles).
    #[serde(default = "yes")]
    pub fixed_shortage_double: bool,
    /// Quota cost of one full-day leave.
    #[serde(deserialize_with = "hhmm")]
    pub daily_leave: Minutes,
    /// A past work day with no punches and no leave costs `required`, as the system charges it.
    /// Off: it is `Incomplete(NoPunches)`, out of the balance.
    #[serde(default = "yes")]
    pub no_punches_deficit: bool,
    /// Presence counts only from here (1405/08/20, decided by the user): an earlier entry counts
    /// from this time. `00:00` with `count_until` `24:00` = no limit.
    #[serde(default = "count_from", deserialize_with = "hhmm")]
    pub count_from: Minutes,
    /// …and only up to here: a later exit counts until this time.
    #[serde(default = "count_until", deserialize_with = "hhmm")]
    pub count_until: Minutes,
    /// Women's days off («استعلاجی خانم ها») a period allows; more are only warned of.
    #[serde(default = "women_days_per_period")]
    pub women_days_per_period: u32,
    /// Sick-leave («استعلاجی») days a Jalali year allows; more are only warned of.
    #[serde(default = "sick_days_per_year")]
    pub sick_days_per_year: u32,
    /// Leaving the office and coming back is punched (1405/08/26, both systems). A gap between
    /// two presence intervals of this length or less counts as presence; a longer one is
    /// deducted in full. `0:00` = every gap is deducted.
    #[serde(default = "gap_free", deserialize_with = "hhmm")]
    pub gap_free: Minutes,
    /// The longest hourly leave (asked 1405/09/25: "it seems the hourly day-off can't be more than
    /// 4 hours"). A longer one is only warned of when sent; `0:00` = no cap.
    #[serde(default = "hourly_leave_max", deserialize_with = "hhmm")]
    pub hourly_leave_max: Minutes,
    /// A past day whose first entry is after `core_start` with no hourly leave reaching it
    /// (`IssueKind::LateEntry`) counts the whole `required` until a leave is filed (asked
    /// 1405/09/25; off by default since 1405/10/08). Off: its hours, as computed.
    #[serde(default)]
    pub late_entry_absent: bool,
    /// A break longer than `gap_free` within the floating hours, not covered by an hourly leave,
    /// needs one (`IssueKind::LongGap`, asked 1405/09/25: "even if we had more than 5 minute
    /// breaks, we should submit a day-off", on by default). Only a warning: the gap is deducted
    /// in full either way. Off: no warning.
    #[serde(default = "yes")]
    pub gap_needs_leave: bool,
}

fn yes() -> bool {
    true
}

fn count_from() -> Minutes {
    Minutes::hm(7, 30)
}

fn count_until() -> Minutes {
    Minutes::hm(20, 0)
}

fn women_days_per_period() -> u32 {
    1
}

fn sick_days_per_year() -> u32 {
    3
}

fn gap_free() -> Minutes {
    Minutes(5)
}

fn hourly_leave_max() -> Minutes {
    Minutes::hm(4, 0)
}

/// `count_from`/`count_until` that limit nothing.
pub const NO_WINDOW: (Minutes, Minutes) = (Minutes(0), Minutes(24 * 60));

impl Policy {
    /// Whether presence is limited to `count_from..count_until` at all.
    pub fn has_window(&self) -> bool {
        (self.count_from, self.count_until) != NO_WINDOW
    }
}

/// `"9:00"` / `"16:30"` → minutes. Used for both durations and clock times.
fn hhmm<'de, D: Deserializer<'de>>(d: D) -> Result<Minutes, D::Error> {
    let s = String::deserialize(d)?;
    let bad = || D::Error::custom(format!("expected \"H:MM\", got {s:?}"));
    let (h, m) = s.split_once(':').ok_or_else(bad)?;
    let digits = |x: &str| !x.is_empty() && x.bytes().all(|b| b.is_ascii_digit());
    if !digits(h) || h.len() > 2 || !digits(m) || m.len() != 2 {
        return Err(bad());
    }
    let (h, m): (i32, i32) = (h.parse().map_err(|_| bad())?, m.parse().map_err(|_| bad())?);
    if m >= 60 || (h, m) > (24, 0) {
        return Err(bad());
    }
    Ok(Minutes::hm(h, m))
}

impl Default for Policy {
    fn default() -> Self {
        use Weekday::*;
        Policy {
            version: 1,
            required: Minutes::hm(9, 0),
            work_days: vec![Saturday, Sunday, Monday, Tuesday, Wednesday],
            telework_days: vec![Tuesday],
            office_dates: Vec::new(),
            float_start: Minutes::hm(8, 0),
            core_start: Minutes::hm(10, 0),
            core_end: Minutes::hm(16, 0),
            float_end: Minutes::hm(17, 0),
            evening_leave_enabled: true,
            core_double: true,
            fixed_shortage_double: true,
            daily_leave: Minutes::hm(9, 0),
            no_punches_deficit: true,
            count_from: count_from(),
            count_until: count_until(),
            women_days_per_period: women_days_per_period(),
            sick_days_per_year: sick_days_per_year(),
            gap_free: gap_free(),
            hourly_leave_max: hourly_leave_max(),
            late_entry_absent: false,
            gap_needs_leave: true,
        }
    }
}
