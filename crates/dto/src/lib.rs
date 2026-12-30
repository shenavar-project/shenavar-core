//! IPC types between the app and the UI. Built for both native and wasm32.
//!
//! Versioning: add fields (with `#[serde(default)]`), never rename or remove them outside a
//! major version. Enums an older UI may meet with a new variant end in an `Unknown` fallback.
//! The golden files in `tests/golden/` fail CI on any rename.
//!
//! Numbers are raw: every span and clock time is integer minutes (`Minutes`), and results use
//! the `rules` sign (positive = deficit, negative = overtime). The UI flips the sign and
//! renders Persian digits.

use domain::{Date, DateRange, JalaliDate, Minutes, Weekday};
use serde::{Deserialize, Serialize};

/// Bumped only on a breaking change (a major version).
pub const DTO_VERSION: u32 = 1;

/// The revision of the disclaimer both apps show before anything else (asked 1405/09/25: Shenavar
/// is a tool to help; always check your punches on the system's own site; accept it or don't use
/// Shenavar). Raise it when the text changes in substance: everyone accepts the new one.
/// 2: merged with a co-worker's draft (voluntary, unofficial, only an aid; report with the flag), and
/// «می‌پذیرم» after 10 seconds (1405/09/25, before any release shipped 1).
/// 3: the user's own text, word for word, in five points (1405/09/28, before any release shipped 2).
pub const DISCLAIMER_REVISION: u32 = 3;

fn version() -> u32 {
    DTO_VERSION
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Approval {
    Pending,
    Approved,
    Rejected,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DayKind {
    Work,
    Telework,
    Weekend,
    Holiday,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PunchKind {
    In,
    Out,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PunchSource {
    Device,
    Manual,
    /// Approved in the archive but not in the system's punch report (see `domain::PunchSource`).
    Unlisted,
    /// A mission's start or end (the new system's «دورکاری», 1405/09/07).
    Mission,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PunchDto {
    /// Clock time, minutes since midnight.
    pub at: Minutes,
    pub kind: PunchKind,
    pub status: Approval,
    pub source: PunchSource,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum LeaveKind {
    Hourly {
        start: Minutes,
        end: Minutes,
    },
    Daily,
    /// Sick leave («استعلاجی»): a whole day that uses no leave quota.
    Sick,
    /// The women's day off («استعلاجی خانم ها»): a whole day that uses no leave quota.
    Women,
    /// Unpaid leave (the new system's, paid sick or not): a whole day that uses no leave quota.
    Unpaid,
    #[serde(other)]
    Unknown,
}

/// A kind of leave the connected system files (`StatusDto::leave_types`), in its order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeaveTypeDto {
    /// Which request files it: `hourly`, `daily`, `sick`, `women`, `unpaid_sick` or `unpaid`
    /// (the Requests page's `kind=` values). Others, from a newer core, are skipped.
    pub kind: String,
    /// The system's own name for it.
    #[serde(default)]
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeaveDto {
    pub id: String,
    pub date: Date,
    pub jalali: JalaliDate,
    pub kind: LeaveKind,
    pub status: Approval,
}

/// Every term of the day formula: `worked = presence + leave - late - early`,
/// `result = required - worked`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Breakdown {
    pub presence: Minutes,
    pub leave: Minutes,
    /// `L`: lateness after core start (counts double).
    pub late: Minutes,
    /// `E`: early exit before core end (counts double).
    pub early: Minutes,
    pub worked: Minutes,
    /// Positive = deficit, negative = overtime.
    pub result: Minutes,
    /// Punched before `PolicyBounds::count_from` or after `count_until`: not in `presence`.
    #[serde(default)]
    pub outside: Minutes,
    /// Short gaps (`PolicyBounds::gap_free` or less) counted as presence; already in `presence`.
    #[serde(default)]
    pub bridged: Minutes,
    /// The shortage counted a second time because the day passed the fixed hours
    /// (`RuleSetDto::fixed_shortage_double`): `result = required - worked + doubled`.
    #[serde(default)]
    pub doubled: Minutes,
    /// The day's own shortage against the fixed day (`required` minus presence inside
    /// `float_start..float_end`); overtime doesn't cover it. `result` is the net.
    #[serde(default)]
    pub deficit: Minutes,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IncompleteReason {
    NoPunches,
    UnpairedPunch,
    InvalidLeave,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum DayState {
    /// After today, or today with nothing punched yet.
    Future,
    /// Today, clocked in.
    InProgress,
    /// Weekend or holiday.
    Off,
    /// Full-day leave: result 0.
    DailyLeave,
    Complete {
        breakdown: Breakdown,
        /// What the balance counts for it instead of `breakdown` (asked 1405/09/25): on a past day
        /// entered after the core start with no leave reaching the entry, the whole `required`,
        /// while `PolicyBounds::late_entry_absent`. `None` otherwise and from an older core.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        counted: Option<Breakdown>,
    },
    /// A punch without a pair, a leave that doesn't fit, or no punches; the missing punch is
    /// never guessed.
    Incomplete {
        reason: IncompleteReason,
        /// What the balance counts for it on a past day (asked 1405/09/25): a punch without a
        /// pair counts only the pairs that close, with no core-hour penalty; a leave that doesn't
        /// fit, the day without it; an entry after the core start with no leave reaching it, the
        /// whole `required` (as `Complete::counted`). `None` today, on a day with no punches, and
        /// from an older core.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        counted: Option<Breakdown>,
    },
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IssueKind {
    UnpairedPunch,
    NoPunches,
    InvalidLeave,
    WorkOnDayOff,
    PendingRequest,
    RejectedRequest,
    /// A remote day with times noted in Shenavar but nothing in the system yet. The Day screen
    /// sends them as manual punches, when the user confirms.
    RemoteNotEntered,
    /// The same leave twice on one day (a submission the new system filed twice when it
    /// hiccuped). Counted once; one request can be withdrawn.
    DuplicateLeave,
    /// The day's first entry is after the core start (10:00) with no hourly leave reaching it: it
    /// needs a leave (asked 1405/09/25). `IssueDto::first_in` is the entry. While
    /// `PolicyBounds::late_entry_absent`, a past such day counts the whole `required` until then
    /// (`DayState::Complete::counted`).
    LateEntry,
    /// A break longer than `PolicyBounds::gap_free` within the floating hours with no hourly leave
    /// over it: it needs a leave (asked 1405/09/25, while `PolicyBounds::gap_needs_leave`). Only a
    /// warning; the gap is deducted either way. `IssueDto::gaps` are the breaks.
    LongGap,
    /// A time noted in Shenavar that the system has no punch or request for: it was never sent, or the
    /// device's punch hasn't arrived (asked 1405/10/08). Only a warning; `IssueDto::noted` are the times.
    /// A remote day with nothing in the system is `RemoteNotEntered` instead.
    NotedNotEntered,
    #[serde(other)]
    Unknown,
}

impl IssueKind {
    /// The user has something to do about it. The rest are only told: a request waiting for approval,
    /// a leave the system has twice (counted once), work on a day off.
    pub fn needs_action(self) -> bool {
        !matches!(
            self,
            IssueKind::PendingRequest
                | IssueKind::DuplicateLeave
                | IssueKind::WorkOnDayOff
                | IssueKind::Unknown
        )
    }

    /// The figures stay wrong until the user acts: Shenavar's (the day counted only by its whole
    /// pairs, the whole day, a leave or request left out) or the system's (a remote day it has no
    /// punches for). The badges show a period with one of these in red; the rest (a long break,
    /// deducted anyway; a noted time not in the system yet; a leave filed twice, counted once; work on a day off; a request waiting)
    /// cost nothing as they are, and the badge is yellow (asked 1405/09/25: "if it is the critical
    /// issue, show it with red color notification, and if it doesn't show it with yellow").
    pub fn critical(self) -> bool {
        matches!(
            self,
            IssueKind::UnpairedPunch
                | IssueKind::NoPunches
                | IssueKind::LateEntry
                | IssueKind::InvalidLeave
                | IssueKind::RejectedRequest
                | IssueKind::RemoteNotEntered
        )
    }
}

/// One calendar cell.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DaySummary {
    pub date: Date,
    pub jalali: JalaliDate,
    pub weekday: Weekday,
    pub kind: DayKind,
    pub state: DayState,
    pub is_today: bool,
    /// Some input is still pending. The system itself ignores unapproved punches
    /// («فاقد اعتبار محاسباتی»), so its figure for the day may differ until approval.
    pub provisional: bool,
    pub issues: Vec<IssueKind>,
    /// The day is computed from times the user noted in Shenavar (today's typed arrival or
    /// departure, or a remote day), not from the system: it has no punch there yet.
    #[serde(default)]
    pub noted: bool,
    /// The day's first counted entry and last counted exit (rejected punches don't count;
    /// noted times do where the day uses them). `None` = not entered.
    #[serde(default)]
    pub first_in: Option<Minutes>,
    #[serde(default)]
    pub last_out: Option<Minutes>,
    /// The punches without a pair, oldest first (`rules::unpaired`): an entry here lacks its
    /// exit, an exit its entry. Empty (and left out) on a day that pairs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unpaired: Vec<PunchDto>,
    /// What an official holiday is for («عاشورا»), on a day off the built-in list names
    /// (`domain::holidays`), a weekend included; `None` on other days, and on closures only the
    /// server knows.
    #[serde(default)]
    pub holiday: Option<String>,
    /// The kind of the day's whole-day leave (`state` `DailyLeave`): daily, sick, the women's
    /// day or unpaid, so the screens name it rather than calling every one «روزانه». `None` on
    /// other days, and from an older core (read as daily).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub leave: Option<LeaveKind>,
    /// The balance counts the whole day (`state`'s `counted`) because the entry came after the
    /// core start with no leave reaching it, until a leave is filed (`IssueKind::LateEntry`,
    /// `PolicyBounds::late_entry_absent`, 1405/09/25). False from an older core.
    #[serde(default)]
    pub late_absent: bool,
    /// The user left the day out of the balance («در تراز محاسبه نشود»): `state` still says what
    /// the day is, and no total counts it.
    #[serde(default)]
    pub skipped: bool,
    /// The user has a note on the day (`DayDetailDto::note` is its text).
    #[serde(default)]
    pub has_note: bool,
    /// Nothing for this office day yet, and the device's punches may still be on their way («در
    /// راه»): `state` is `Incomplete(NoPunches)` with nothing counted, and it is no problem until
    /// two more work days go by.
    #[serde(default)]
    pub waiting: bool,
    /// The period's balance once this day is over (signed as `Totals::balance`), for every day up
    /// to the last one the balance knows: the line the balance screen draws. `None` on the days
    /// after it, outside a month (`DayDetailDto`), and from an older core.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub running: Option<Minutes>,
}

/// Totals over a range of days (a Jalali month, or a pay period).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Totals {
    /// Signed sum of the days counted (`counted_days`); positive = deficit.
    pub balance: Minutes,
    /// Hourly leave plus `daily_leave` per full-day leave.
    pub leave_used: Minutes,
    /// Work days counted in `balance`: complete ones and, since 1405/09/25, past problem days
    /// (`DayState::Incomplete` with `counted`).
    pub counted_days: u32,
    pub incomplete_days: u32,
    /// Counted days whose result is a deficit / overtime.
    pub deficit_days: u32,
    pub overtime_days: u32,
    /// Sum of deficits alone and overtime alone (both ≥ 0), as the system reports them.
    pub gross_deficit: Minutes,
    pub gross_overtime: Minutes,
    /// `L` + `E` over the counted days: core-hour lateness and early exit, the part of the
    /// deficit that counted twice.
    #[serde(default)]
    pub core_penalty: Minutes,
}

/// What it takes to end the period at zero.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatchUp {
    /// Work days left in the period, today included while it isn't done; days with a leave
    /// booked don't count.
    pub days_left: u32,
    /// Extra minutes a day over the required day that bring the balance to zero (rounded up).
    pub per_day: Minutes,
    /// Whether a work day can hold the required day with `per_day` on top inside the presence the
    /// policy counts (`count_from`..`count_until`). False: staying longer can't bring the period
    /// to zero (a leave can). An older core sends none: true.
    #[serde(default = "yes")]
    pub reachable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MonthDto {
    #[serde(default = "version")]
    pub version: u32,
    pub range: DateRange,
    /// The period shown, by the Jalali month it ends in (`year`, `month`; `day` is 1). With
    /// periods starting on the 1st it is that month; see `StatusDto::period_start_day`.
    pub month: JalaliDate,
    pub today: Date,
    pub days: Vec<DaySummary>,
    pub totals: Totals,
    /// Set while the balance is a deficit and work days are left.
    #[serde(default)]
    pub catch_up: Option<CatchUp>,
    /// Work days left in the period, today included while it isn't done, without those with a
    /// leave booked or left out (`CatchUp::days_left`, whatever the balance is), and the last of
    /// them. An older core sends none.
    #[serde(default)]
    pub days_left: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_work_day: Option<Date>,
}

/// Policy values the day formula used, so the breakdown view can show them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PolicyBounds {
    pub required: Minutes,
    pub float_start: Minutes,
    pub core_start: Minutes,
    pub core_end: Minutes,
    pub float_end: Minutes,
    pub evening_leave_enabled: bool,
    pub daily_leave: Minutes,
    /// A past work day with no punches and no leave costs `required` (not just an issue).
    #[serde(default)]
    pub no_punches_deficit: bool,
    /// Presence counts only from `count_from` to `count_until` (00:00–24:00 = no limit).
    #[serde(default)]
    pub count_from: Minutes,
    #[serde(default = "end_of_day")]
    pub count_until: Minutes,
    #[serde(default)]
    pub women_days_per_period: u32,
    #[serde(default)]
    pub sick_days_per_year: u32,
    /// Core-hour lateness and early exit count double (`L`, `E`); off, they are 0.
    #[serde(default = "yes")]
    pub core_double: bool,
    /// A gap between two pairs this long or shorter counts as presence (`Breakdown::bridged`).
    #[serde(default = "gap_free")]
    pub gap_free: Minutes,
    /// The longest hourly leave; `0` = no cap. A longer one is warned of when sent.
    #[serde(default = "hourly_leave_max")]
    pub hourly_leave_max: Minutes,
    /// A past day with a `LateEntry` counts the whole `required` until a leave is filed.
    #[serde(default = "yes")]
    pub late_entry_absent: bool,
    /// A break longer than `gap_free` with no hourly leave over it is a `LongGap` issue.
    #[serde(default = "yes")]
    pub gap_needs_leave: bool,
}

fn hourly_leave_max() -> Minutes {
    Minutes(4 * 60)
}

fn yes() -> bool {
    true
}

fn gap_free() -> Minutes {
    Minutes(5)
}

fn punch() -> String {
    "punch".into()
}

fn end_of_day() -> Minutes {
    Minutes(24 * 60)
}

/// Every rule Settings («قوانین») can change. Clock times and durations in minutes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleSetDto {
    pub required: Minutes,
    pub work_days: Vec<Weekday>,
    pub float_start: Minutes,
    pub core_start: Minutes,
    pub core_end: Minutes,
    pub float_end: Minutes,
    /// Presence counts only from `count_from` to `count_until`; 00:00–24:00 = no limit.
    pub count_from: Minutes,
    pub count_until: Minutes,
    pub evening_leave_enabled: bool,
    pub daily_leave: Minutes,
    pub no_punches_deficit: bool,
    pub women_days_per_period: u32,
    pub sick_days_per_year: u32,
    /// Core-hour lateness and early exit count double.
    #[serde(default = "yes")]
    pub core_double: bool,
    /// Passing the fixed hours doubles the whole day's shortage (instead of `L`/`E`).
    #[serde(default)]
    pub fixed_shortage_double: bool,
    /// A gap between two pairs this long or shorter counts as presence.
    #[serde(default = "gap_free")]
    pub gap_free: Minutes,
    /// The longest hourly leave; `0` = no cap.
    #[serde(default = "hourly_leave_max")]
    pub hourly_leave_max: Minutes,
    /// A past day with a `LateEntry` counts the whole `required` until a leave is filed.
    #[serde(default = "yes")]
    pub late_entry_absent: bool,
    /// A break longer than `gap_free` with no hourly leave over it is a `LongGap` issue.
    #[serde(default = "yes")]
    pub gap_needs_leave: bool,
}

/// The rules in effect and `policy.toml`'s, so each changed one can show its default and go
/// back to it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RulesDto {
    #[serde(default = "version")]
    pub version: u32,
    pub rules: RuleSetDto,
    pub defaults: RuleSetDto,
}

/// The system's own daily figures («کارکرد روزانه»), gross: never netted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemDay {
    pub presence: Minutes,
    pub leave: Minutes,
    pub mission: Minutes,
    pub overtime: Minutes,
    pub deficit: Minutes,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DayDetailDto {
    #[serde(default = "version")]
    pub version: u32,
    pub day: DaySummary,
    pub punches: Vec<PunchDto>,
    pub leaves: Vec<LeaveDto>,
    pub policy: PolicyBounds,
    /// What the system computed for this day, when known (cross-check).
    #[serde(default)]
    pub system: Option<SystemDay>,
    /// Times noted in Shenavar for this day (at most one in, one out). Counted only while the
    /// system has no punch for the day (`day.noted`); never sent.
    #[serde(default)]
    pub noted: Vec<PunchDto>,
    /// Times can be noted for this day: any day up to today.
    #[serde(default)]
    pub can_note: bool,
    /// The system has punches for this day, so the note is a record only, read-only: the
    /// system's times alone count.
    #[serde(default)]
    pub note_readonly: bool,
    /// The user's own note on the day, free text, future days too. Kept on this machine only:
    /// never in a request, a log or a problem report.
    #[serde(default)]
    pub note: Option<String>,
    /// The day counts only by its noted times, and two work days have gone by with nothing from the
    /// device: it isn't coming, so the times are worth sending.
    #[serde(default)]
    pub note_late: bool,
    /// The day is left out of the balance (`DaySummary::skipped`): the period's balance either way.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left_out: Option<LeftOutDto>,
}

/// A period's balance with a day the user left out of it, and without.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeftOutDto {
    /// The period, by the month it ends in.
    pub month: JalaliDate,
    pub with: Minutes,
    pub without: Minutes,
}

/// The longest note a day takes, in characters.
pub const DAY_NOTE_MAX: usize = 500;

/// What a notification in the bell's list is about: its mark, and where a press goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoticeKind {
    /// The system approved, or refused, a request.
    Approved,
    Rejected,
    /// A sync that started failing.
    SyncFailed,
    /// The women's day of the period is still unused.
    WomenDay,
    /// Remote days noted here and not in the system yet.
    Remote,
    /// The device's punches came for a day the user's noted times had counted, and differ from them.
    NoteDiffers,
    Birthday,
    NewVersion,
    #[serde(other)]
    Unknown,
}

/// One notification Shenavar gave (or would have, under «مزاحم نشو»).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoticeDto {
    pub id: i64,
    pub kind: NoticeKind,
    pub title: String,
    #[serde(default)]
    pub text: String,
    /// When it was given.
    pub date: Date,
    pub jalali: JalaliDate,
    pub at: Minutes,
    /// The day it is about.
    #[serde(default)]
    pub about: Option<Date>,
    pub read: bool,
}

/// The bell's list, newest first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoticesDto {
    #[serde(default = "version")]
    pub version: u32,
    pub today: Date,
    pub items: Vec<NoticeDto>,
}

/// When to leave today so the period's balance so far, plus today, comes to zero.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum BalanceExit {
    /// Leaving at `at` brings the period to zero; `in_minutes` from now (≤ 0 = already).
    LeaveAt { at: Minutes, in_minutes: Minutes },
    /// Even staying until the end of the day leaves `left` of deficit in the period.
    NotToday { left: Minutes },
    #[serde(other)]
    Unknown,
}

/// When to leave today.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ExitState {
    /// Weekend or holiday.
    DayOff,
    DailyLeave,
    /// No punch for today yet (device punches show up a day late).
    NoPunchYet,
    /// Clocked in: leaving at `at` gives zero deficit; `in_minutes` from now (≤ 0 = already).
    LeaveAt {
        at: Minutes,
        in_minutes: Minutes,
    },
    /// Clocked in with an evening leave already booked; no single exit time applies.
    EveningLeaveBooked,
    /// Clocked in, but no exit today reaches zero: time after `until` (`count_until`) doesn't
    /// count, and leaving then still leaves `left` deficit.
    OutOfReach {
        until: Minutes,
        left: Minutes,
    },
    /// Clocked out: the day is done.
    Done {
        breakdown: Breakdown,
    },
    Incomplete {
        reason: IncompleteReason,
    },
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TodayDto {
    #[serde(default = "version")]
    pub version: u32,
    pub date: Date,
    pub jalali: JalaliDate,
    pub weekday: Weekday,
    pub kind: DayKind,
    /// Clock time used as "now".
    pub now: Minutes,
    pub first_in: Option<Minutes>,
    pub punches: Vec<PunchDto>,
    pub leaves: Vec<LeaveDto>,
    pub exit: ExitState,
    /// The day as if punching out now (only while clocked in).
    pub if_out_now: Option<Breakdown>,
    /// While clocked in: when to leave so `month_balance` plus today comes to zero.
    #[serde(default)]
    pub balance_exit: Option<BalanceExit>,
    /// Balance of the current period (`StatusDto::period`) so far, excluding today.
    pub month_balance: Minutes,
    pub provisional: bool,
    /// The arrival the user typed (device punches reach the server a day late), when the
    /// estimate rests on it: no punch for today has arrived yet. Never sent to the server.
    #[serde(default)]
    pub assumed_in: Option<Minutes>,
    /// The departure the user typed, likewise.
    #[serde(default)]
    pub assumed_out: Option<Minutes>,
    /// What today's arrival and departure mean under the rules (late in core hours, …).
    #[serde(default)]
    pub notes: Vec<TimeNote>,
    /// While `exit` is `Incomplete` for a punch without a pair: those punches, oldest first (as
    /// `DaySummary::unpaired`), so Today names the missing side. Empty (and left out) otherwise.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unpaired: Vec<PunchDto>,
}

/// A friendly remark on an arrival or departure time. Bounds come from the policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "note", rename_all = "snake_case")]
pub enum TimeNote {
    /// Arrived at `at`, before the floating window opens at `float_start`: it still counts.
    BeforeFloat { at: Minutes, float_start: Minutes },
    /// Arrived `late` after `core_start`: counted twice (`L`).
    LateInCore { late: Minutes, core_start: Minutes },
    /// Left `early` before `core_end`: counted twice (`E`).
    EarlyInCore { early: Minutes, core_end: Minutes },
    /// Past the zero-deficit time: this much overtime (so far, while still in).
    Overtime { overtime: Minutes },
    /// Arrived at `at`, before `count_from`: presence counts only from `count_from`.
    BeforeWindow { at: Minutes, count_from: Minutes },
    /// Left at `at`, after `count_until`: presence counts only until `count_until`.
    AfterWindow { at: Minutes, count_until: Minutes },
    /// Arrived at `at`, after `core_start`, with no hourly leave reaching it: the day needs a
    /// leave (`IssueKind::LateEntry`, asked 1405/09/25).
    NeedsLeave { at: Minutes, core_start: Minutes },
    /// Out from `start` to `end`, longer than `gap_free`, with no hourly leave over it: the break
    /// needs a leave (`IssueKind::LongGap`, asked 1405/09/25). The first such break of the day.
    LongGap { start: Minutes, end: Minutes },
    #[serde(other)]
    Unknown,
}

impl TimeNote {
    /// About the arrival (else the departure).
    pub fn on_arrival(self) -> bool {
        matches!(
            self,
            TimeNote::BeforeFloat { .. }
                | TimeNote::LateInCore { .. }
                | TimeNote::BeforeWindow { .. }
                | TimeNote::NeedsLeave { .. }
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IssueDto {
    pub date: Date,
    pub jalali: JalaliDate,
    pub kind: IssueKind,
    /// The day's first entry and last exit that count (rejected ones are out; a remote day's
    /// noted times when it uses them), so the issue can say what is there and what is missing.
    #[serde(default)]
    pub first_in: Option<Minutes>,
    #[serde(default)]
    pub last_out: Option<Minutes>,
    /// The first (non-rejected) hourly leave of the day, for an `InvalidLeave`.
    #[serde(default)]
    pub leave_start: Option<Minutes>,
    #[serde(default)]
    pub leave_end: Option<Minutes>,
    /// For an `UnpairedPunch`: the punches without a pair, oldest first (as
    /// `DaySummary::unpaired`), so the issue says which side is missing.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unpaired: Vec<PunchDto>,
    /// For a `LongGap`: the breaks that need a leave, oldest first, each within the floating
    /// hours (`rules::long_gaps`). Empty (and left out) otherwise.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gaps: Vec<SpanDto>,
    /// For a `NotedNotEntered`: the noted times the system lacks, oldest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub noted: Vec<PunchDto>,
    /// For a `RejectedRequest`: what it asked for, to send it again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub again: Option<AgainDto>,
    /// `kind.critical()`, for clients that only read JSON (the phone): red, else yellow. False
    /// from an older core.
    #[serde(default)]
    pub critical: bool,
}

/// A refused request, as the form takes it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgainDto {
    /// `punch`, or a leave's own kind (`LeaveTypeDto::kind`).
    pub kind: String,
    /// The refused entry and exit, or an hourly leave's hours.
    #[serde(default)]
    pub start: Option<Minutes>,
    #[serde(default)]
    pub end: Option<Minutes>,
}

/// A stretch of a day, `start` to `end`: a break between two stays (out, back), or an hourly
/// leave the simulator imagines.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpanDto {
    pub start: Minutes,
    pub end: Minutes,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IssuesDto {
    #[serde(default = "version")]
    pub version: u32,
    pub range: DateRange,
    pub issues: Vec<IssueDto>,
    /// The times in effect, for the issues' wording.
    #[serde(default)]
    pub policy: Option<PolicyBounds>,
}

/// The system's leave balance («مانده مرخصی»).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeaveBalance {
    pub to_end_of_last_period: Minutes,
    pub to_end_of_year: Minutes,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeavesDto {
    #[serde(default = "version")]
    pub version: u32,
    pub range: DateRange,
    pub leaves: Vec<LeaveDto>,
    /// Hourly + daily leave used in `range`, by our count.
    pub used: Minutes,
    /// How much of `used` no one has approved yet.
    #[serde(default)]
    pub used_pending: Minutes,
    #[serde(default)]
    pub balance: Option<LeaveBalance>,
    /// Overtime permit requests in `range`, newest first.
    #[serde(default)]
    pub overtime: Vec<OvertimeDto>,
    /// Manual punch requests (in/out entered in the system) in `range`, newest first.
    #[serde(default)]
    pub punch_requests: Vec<PunchRequestDto>,
    /// The period's telework missions, newest first (empty on the old system).
    #[serde(default)]
    pub missions: Vec<MissionDto>,
    /// One day of leave in quota terms (`policy.daily_leave`), to show balances in days.
    #[serde(default = "nine_hours")]
    pub daily_leave: Minutes,
    /// Today's women's days in the period and sick days in the year, against their limits.
    #[serde(default)]
    pub limits: Option<LeaveLimitsDto>,
}

fn nine_hours() -> Minutes {
    Minutes::hm(9, 0)
}

/// An overtime permit request («مجوز اضافه کار»).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OvertimeDto {
    pub id: String,
    pub date: Date,
    pub jalali: JalaliDate,
    pub start: Minutes,
    pub end: Minutes,
    pub status: Approval,
}

/// A manual punch request: an in or out entered in the system by hand.
/// A telework mission the system has (the new system's «دورکاری», 1405/09/07): one day's hours,
/// read back from its archive. Listed on Requests, never edited or withdrawn from Shenavar.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MissionDto {
    pub date: Date,
    pub jalali: JalaliDate,
    pub start: Minutes,
    pub end: Minutes,
    pub status: Approval,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PunchRequestDto {
    pub date: Date,
    pub jalali: JalaliDate,
    pub at: Minutes,
    pub kind: PunchKind,
    pub status: Approval,
    /// The archive calls it approved but the system's punch report doesn't list it: it may have
    /// been changed or removed (shown with a warning; it counts as pending meanwhile).
    #[serde(default)]
    pub unlisted: bool,
}

/// A pending request named for withdrawal or edit: what it asks for, not its id (a punch
/// request has none in the cache; a leave keeps the archive's number). `WithdrawLeave` and
/// `Edit` carry it in their own variants; this is the `old` of an `Edit`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum WithdrawalDto {
    Punch {
        date: Date,
        at: Minutes,
        kind: PunchKind,
    },
    Leave {
        id: String,
        date: Date,
    },
    Mission {
        date: Date,
        start: Minutes,
        end: Minutes,
    },
    #[serde(other)]
    Unknown,
}

/// A request to send to the system, exactly as the user confirmed it. Sent only from the
/// confirm dialog, never on its own.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RequestDto {
    ManualPunch {
        date: Date,
        at: Minutes,
        kind: PunchKind,
        #[serde(default)]
        note: String,
    },
    HourlyLeave {
        date: Date,
        start: Minutes,
        end: Minutes,
        #[serde(default)]
        note: String,
    },
    /// `date` through `until` (one day when absent).
    DailyLeave {
        date: Date,
        #[serde(default)]
        until: Option<Date>,
        #[serde(default)]
        note: String,
    },
    SickLeave {
        date: Date,
        #[serde(default)]
        until: Option<Date>,
        #[serde(default)]
        note: String,
    },
    /// «استعلاجی خانم ها», the women's day off: `date` through `until` (one day when absent).
    WomenLeave {
        date: Date,
        #[serde(default)]
        until: Option<Date>,
        #[serde(default)]
        note: String,
    },
    OvertimePermit {
        date: Date,
        start: Minutes,
        end: Minutes,
        #[serde(default)]
        note: String,
    },
    /// Unpaid leave (the new system only), `date` through `until`; `sick`: the unpaid sick type.
    UnpaidLeave {
        date: Date,
        #[serde(default)]
        until: Option<Date>,
        #[serde(default)]
        note: String,
        #[serde(default)]
        sick: bool,
    },
    /// A remote day as a telework mission (the new system's «دورکاری»), `start..end` on `date`, in
    /// place of its entry and exit requests (1405/09/07).
    Mission {
        date: Date,
        start: Minutes,
        end: Minutes,
        #[serde(default)]
        note: String,
    },
    /// Withdraws («حذف برگه») a manual punch request still waiting for approval: the one for
    /// `date` at `at` of `kind`.
    WithdrawPunch {
        date: Date,
        at: Minutes,
        kind: PunchKind,
    },
    /// Withdraws a leave still waiting for approval, whole (every day of it): request `id`
    /// (`LeaveDto::id`), from `date` through `until` (its last day, one day when absent).
    WithdrawLeave {
        id: String,
        date: Date,
        #[serde(default)]
        until: Option<Date>,
    },
    /// Withdraws a telework mission still waiting for approval (the new system): its day and
    /// hours, as the archive shows it.
    WithdrawMission {
        date: Date,
        start: Minutes,
        end: Minutes,
    },
    /// Edits a pending request in place (the new system's own edit, leaves and missions): `old`
    /// names the request (a withdrawal, without withdrawing it), `new` is what it should ask for.
    Edit {
        old: WithdrawalDto,
        new: Box<RequestDto>,
    },
    #[serde(other)]
    Unknown,
}

/// A request the system registered (it is in its archive, pending).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubmitDto {
    #[serde(default = "version")]
    pub version: u32,
    /// The system's request number («شماره برگه»).
    pub id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusDto {
    #[serde(default = "version")]
    pub version: u32,
    pub app_version: String,
    pub base_url: String,
    pub username: Option<String>,
    pub full_name: Option<String>,
    pub logged_in: bool,
    /// Unix seconds of the last successful sync.
    pub last_sync: Option<i64>,
    pub last_error: Option<String>,
    /// Date and clock time the app uses as "now" (the mock server's clock in dev).
    pub today: Date,
    pub now: Minutes,
    /// Notify when it's time to leave (config `notifications`).
    #[serde(default)]
    pub notifications: bool,
    /// A heads-up this many minutes before the leave time; 0 = none.
    #[serde(default)]
    pub notify_before_minutes: u32,
    /// Notify when syncing starts failing.
    #[serde(default)]
    pub notify_sync_failure: bool,
    /// Notify of colleagues' birthdays, on the day.
    #[serde(default)]
    pub notify_birthdays: bool,
    /// Notifications sound like an old punch clock.
    #[serde(default)]
    pub notify_sound: bool,
    /// Notify when the system approves or rejects a request.
    #[serde(default)]
    pub notify_decisions: bool,
    /// Its loudness, percent (1..=100).
    #[serde(default = "full")]
    pub sound_volume: u8,
    /// Which sound notifications play: a built-in one's name (punch, coin, alert, secret,
    /// powerup, lotus) or `custom`.
    #[serde(default = "punch")]
    pub sound: String,
    /// The name of the file the user's own sound came from, once one is picked.
    #[serde(default)]
    pub custom_sound_name: Option<String>,
    /// Minutes between background syncs.
    #[serde(default = "quarter")]
    pub poll_minutes: u32,
    /// Periods (month view, balance, Excel) run from this day of a Jalali month to the day
    /// before it in the next: 1 = the Jalali month, 21 = the system's pay period (21st → 20th).
    #[serde(default = "first_day")]
    pub period_start_day: u8,
    /// The period today is in, by the Jalali month it ends in (`day` is 1). Absent from an
    /// older app: then it is today's Jalali month.
    #[serde(default)]
    pub period: Option<JalaliDate>,
    /// Remote (telework) weekdays in effect: the user's choice, else the policy's.
    #[serde(default)]
    pub remote_weekdays: Vec<Weekday>,
    /// One-off remote days, besides the weekdays.
    #[serde(default)]
    pub remote_dates: Vec<Date>,
    /// Dates on a remote weekday worked at the office.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub office_dates: Vec<Date>,
    /// Remind, once the system is reachable, of remote days noted here but not entered there.
    #[serde(default)]
    pub notify_remote: bool,
    /// The server's TLS certificate is accepted unchecked (config `accept_invalid_certs`).
    #[serde(default)]
    pub accept_invalid_certs: bool,
    /// Which system the address is: `elmo` (the WebForms site) or `es` (the new one, 1405/08/26).
    /// Empty from an older core.
    #[serde(default)]
    pub system: String,
    /// The system takes requests from Shenavar (the new system takes manual punches only, 1405/08/27).
    #[serde(default = "yes")]
    pub can_submit: bool,
    /// The system lets Shenavar withdraw a pending request. Without it nothing may *replace* a
    /// request (an edit files the new one and then withdraws the old one: it would leave both).
    /// False when absent, from an older core: the safe answer.
    #[serde(default)]
    pub can_withdraw: bool,
    /// The system edits a pending leave or mission in place (`RequestDto::Edit`): the new system
    /// only (1405/09/09). False when absent.
    #[serde(default)]
    pub can_modify: bool,
    /// The kinds of leave the system files, in its order (the old system's four, or what the new
    /// one lists). Empty from an older core: the UI keeps its own list.
    #[serde(default)]
    pub leave_types: Vec<LeaveTypeDto>,
    /// `leave_types` is the system's own answer (the new system lists what the account may file).
    /// On that system an empty list means "none offered", not "unknown" (1405/09/09).
    #[serde(default)]
    pub leave_types_listed: bool,
    /// The system takes overtime permits from Shenavar. The new system doesn't (its overtime type
    /// list is empty for this account, and filing it isn't built). True when absent.
    #[serde(default = "yes")]
    pub can_overtime: bool,
    /// The reason put on a manual punch request (config `request_reason`; the new system refuses
    /// an empty one). Empty from an older core.
    #[serde(default)]
    pub request_reason: String,
    /// Another open session of the user is ended when Shenavar signs in (config
    /// `close_other_session`), instead of asking. On when absent, from an older core.
    #[serde(default = "yes")]
    pub close_other_session: bool,
    /// «ثبت سریع»: the entry and exit it proposes for a day with no times, before it moves
    /// them to keep the period's balance from a deficit (config `quick_entry`, `quick_exit`).
    #[serde(default = "eight")]
    pub quick_entry: Minutes,
    #[serde(default = "seventeen")]
    pub quick_exit: Minutes,
    /// Remind of a colleague's birthday this many days before (0 = on the day only). Only
    /// for colleagues Shenavar has seen greeted once: the system names only the day's.
    #[serde(default = "week")]
    pub birthday_days_before: u32,
    /// Notify on the user's own birthday.
    #[serde(default)]
    pub notify_own_birthday: bool,
    /// The times in effect (the core hours bound «ثبت سریع»'s entry and exit).
    #[serde(default)]
    pub policy: Option<PolicyBounds>,
    /// The women's day off («استعلاجی خانم ها») applies to this user (Settings).
    #[serde(default)]
    pub women_day: bool,
    /// Remind near a period's end when it has no women's day yet…
    #[serde(default)]
    pub notify_women_day: bool,
    /// …this many days before its last day.
    #[serde(default)]
    pub women_day_remind_days: u32,
    /// The clock's UTC offset in minutes chosen in Settings; `None` = the computer's zone.
    #[serde(default)]
    pub utc_offset_minutes: Option<i32>,
    /// The app version whose slides (welcome or news) were last closed (config `tour_seen`);
    /// `None` before the first, and from an older core.
    #[serde(default)]
    pub tour_seen: Option<String>,
    /// The user accepted the current disclaimer (`DISCLAIMER_REVISION`, config
    /// `disclaimer_accepted`). Until then the apps show only the disclaimer. False from an older
    /// core.
    #[serde(default)]
    pub disclaimer_accepted: bool,
    /// On a colleague's birthday the greeting card opens by itself (config `birthday_popup`).
    /// On when absent, from an older core.
    #[serde(default = "yes")]
    pub birthday_popup: bool,
    /// The system files a remote day as a mission (`RequestDto::Mission`): the new one only.
    #[serde(default)]
    pub can_mission: bool,
    /// Send a remote day as a mission rather than its entry and exit (config `remote_as_mission`):
    /// the send dialog's switch starts there.
    #[serde(default)]
    pub remote_as_mission: bool,
    /// Whether the system answered the last call that went to it (sign-in, sync, sending, `ping`):
    /// false when it failed for the network (outside the office, no route, a certificate), `None`
    /// before the first try and after signing out. The profile's dot (green, or empty).
    #[serde(default)]
    pub reachable: Option<bool>,
    /// «مزاحم نشو» (config `do_not_disturb`): no notifications, and the profile's dot is red.
    #[serde(default)]
    pub do_not_disturb: bool,
}

fn eight() -> Minutes {
    Minutes::hm(8, 0)
}

fn seventeen() -> Minutes {
    Minutes::hm(17, 0)
}

fn week() -> u32 {
    7
}

fn first_day() -> u8 {
    1
}

fn full() -> u8 {
    100
}

fn quarter() -> u32 {
    15
}

/// One imagined day today (the simulator): its stays, hourly leaves or a whole-day leave
/// (`SimDayDto`), judged under the rules in effect as a work day that is over, so it carries what
/// Problems would raise (`issues`, `gaps`) and what the balance would take (`DayState`'s `counted`).
/// `arrival` and `departure` are the first stay's start and the last one's end.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SimulationDto {
    #[serde(default = "version")]
    pub version: u32,
    pub arrival: Minutes,
    pub departure: Minutes,
    /// `Complete` with every formula term, or `Incomplete` (e.g. leaving before arriving).
    pub state: DayState,
    /// Leaving at this time, after that arrival, gives zero deficit.
    pub earliest_exit: Option<Minutes>,
    /// The current period's balance up to yesterday, and with this day added.
    pub balance_before: Minutes,
    pub balance_after: Option<Minutes>,
    /// What clears the balance after this day over the work days after today.
    #[serde(default)]
    pub catch_up_after: Option<CatchUp>,
    pub policy: PolicyBounds,
    /// What the day raises once it is over (`IssueKind::LateEntry`, `LongGap`, `UnpairedPunch`,
    /// `InvalidLeave`), as Problems would list it; nothing for a whole-day leave. Since 1405/09/25:
    /// the day is judged as if it were over, so `state`'s `counted` is what the balance would
    /// take (a late day without a leave: the whole day, while `PolicyBounds::late_entry_absent`).
    #[serde(default)]
    pub issues: Vec<IssueKind>,
    /// For a `LongGap`: the breaks that need a leave (`IssueDto::gaps`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gaps: Vec<SpanDto>,
    /// The leave quota the day uses: its hourly leaves, or `daily_leave` for a daily leave.
    #[serde(default)]
    pub leave_used: Minutes,
    /// An hourly leave is longer than `PolicyBounds::hourly_leave_max` (only warned of).
    #[serde(default)]
    pub leave_over_cap: bool,
}

/// A day the simulator imagines (asked 1405/09/25: "update simulator base on this configuration
/// too … make it fully, add day-off, and other things too"): its stays (a break is the time between
/// two), its hourly leaves, or a whole-day leave instead. Never stored, never sent.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SimDayDto {
    /// In at `start`, out at `end` (`None`: still in, the last one only).
    #[serde(default)]
    pub stays: Vec<SimStayDto>,
    /// Hourly leaves: from the floating start to the entry (morning), between two stays (mid-day),
    /// or from the exit to the floating end (evening).
    #[serde(default)]
    pub leaves: Vec<SpanDto>,
    /// A whole-day leave instead of the stays (`Daily`, `Sick`, `Women` or `Unpaid`).
    #[serde(default)]
    pub whole_day: Option<LeaveKind>,
}

/// One stay of `SimDayDto`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SimStayDto {
    pub start: Minutes,
    #[serde(default)]
    pub end: Option<Minutes>,
}

/// The help screen: the rules in effect, and the required examples worked through them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HelpDto {
    #[serde(default = "version")]
    pub version: u32,
    pub policy: PolicyBounds,
    /// Remote (telework) weekdays in effect.
    pub remote_weekdays: Vec<Weekday>,
    pub examples: Vec<ExampleDto>,
}

/// One day worked through the rules in effect.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExampleDto {
    pub punches: Vec<PunchDto>,
    /// An hourly leave, if any.
    pub leave: Option<LeaveKind>,
    /// `Complete` or `Incomplete`.
    pub state: DayState,
}

/// Starting with the computer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartupDto {
    #[serde(default = "version")]
    pub version: u32,
    /// Shenavar starts when the user logs in to the computer.
    pub at_login: bool,
    /// …and then stays in the tray, without opening its window.
    pub hidden: bool,
    /// This session has a tray icon. Without one a quiet start would be unreachable, so the
    /// window always opens.
    #[serde(default)]
    pub tray: bool,
    /// Closing the window keeps Shenavar running in the tray (only while `tray`).
    #[serde(default)]
    pub close_to_tray: bool,
    /// The window wears Shenavar's own title bar; false, the system's.
    #[serde(default)]
    pub own_title_bar: bool,
    /// The window opens see-through from the next start on (the look «شفاف»).
    #[serde(default)]
    pub clear_window: bool,
    /// This session's window is see-through already.
    #[serde(default)]
    pub clear_now: bool,
}

/// What Setup's «تست اتصال» found. Read-only: it opens the login page and asks how the server
/// encodes passwords, as the login page itself does; no password is sent, so it never counts
/// as a failed login.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectionTestDto {
    #[serde(default = "version")]
    pub version: u32,
    /// The login page answered over a trusted connection.
    pub reachable: bool,
    /// Why not, when `reachable` is false.
    pub problem: Option<ConnectionProblem>,
    /// The technical message behind `problem`.
    pub detail: Option<String>,
    /// The server knows the personnel number; `None` if none was given or it wasn't reached.
    pub user_known: Option<bool>,
    /// The certificate wasn't checked (config `accept_invalid_certs`).
    #[serde(default)]
    pub tls_unchecked: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionProblem {
    /// Not an http(s) address.
    BadUrl,
    /// No answer: wrong address, or the real server away from the office network.
    Unreachable,
    /// The TLS certificate wasn't trusted (the server's chain changed?).
    Certificate,
    /// An HTTP error status.
    Server,
    /// It answered, but with no login form: not Elm-o-Sanat.
    NotElmo,
    #[serde(other)]
    Unknown,
}

/// What a failed command returns.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ErrorDto {
    #[serde(default = "version")]
    pub version: u32,
    pub code: ErrorCode,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    NotLoggedIn,
    BadCredentials,
    Network,
    Server,
    BadRequest,
    Internal,
    /// The system turned a request down.
    Refused,
    /// A request was sent but isn't in the system's archive: it may or may not exist. Look
    /// in the system before sending it again.
    Unconfirmed,
    /// This system can't do that (yet), e.g. filing a request in the new system.
    Unsupported,
    /// Signed in elsewhere: continuing ends that session; ask first, then log in with `force`.
    SessionTaken,
    /// Signing in from a QR code: no address of the desktop answered (another network, client
    /// isolation on the office Wi-Fi, a firewall). The phone falls back to the form, filled in.
    PairUnreachable,
    #[serde(other)]
    Unknown,
}

/// The result of preparing a diagnostics report for e-mail.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiagnosticsDto {
    #[serde(default = "version")]
    pub version: u32,
    /// The zip written (logs + attendance, credentials stripped).
    pub path: String,
    /// Where it is addressed.
    pub to: String,
    /// The mail client was opened with the zip attached. When `false` the folder was opened
    /// instead, and the zip must be attached by hand.
    pub mail_opened: bool,
    /// The zip holds a screenshot of the window.
    #[serde(default)]
    pub screenshot: bool,
    /// How it is being sent; `to` is then an address (maybe none) or the GitHub issue page.
    #[serde(default)]
    pub via: ReportVia,
    /// GitHub: the page was opened (the zip's folder too, to drag it in).
    #[serde(default)]
    pub chat_opened: bool,
    /// Save: the file manager was opened at the saved zip.
    #[serde(default)]
    pub shown: bool,
    /// Save: the save dialog was closed without saving; nothing was written.
    #[serde(default)]
    pub cancelled: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReportVia {
    #[default]
    Email,
    /// A new issue on the app's GitHub, with the zip's folder open (issues are public: the zip is
    /// attached only if the user wants).
    #[serde(rename = "github")]
    GitHub,
    /// Saved where the user chooses, for them to send it however they like (asked 1405/09/25:
    /// "instead of sending email, just say, where to save … so people send that"). The window's
    /// choice since then; `Email` stays for older windows.
    Save,
    #[serde(other)]
    Unknown,
}

/// A month written to Excel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportDto {
    #[serde(default = "version")]
    pub version: u32,
    /// The `.xlsx` written.
    pub path: String,
    /// Its folder was opened in the file manager. (Not any more since the save dialog: the user
    /// chose the folder. Kept for old readers; always `false`.)
    pub shown: bool,
    /// The save dialog was closed without saving: nothing was written, `path` is empty.
    #[serde(default)]
    pub cancelled: bool,
}

/// A format of the system's own period report (`save_period_report`): the viewer's Save menu
/// offers many; these are the ones worth having.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReportFormat {
    Pdf,
    /// A `.docx`.
    Word,
}

/// An Excel file the user picked in the native open dialog (`pick_excel`). The app keeps its
/// bytes (`token` names them for `import_preview`), so a big workbook doesn't cross to the UI
/// and back on every preview; `bytes` stays for older callers and is empty when `token` is set.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PickedFileDto {
    #[serde(default = "version")]
    pub version: u32,
    /// The file's name, without its folder.
    pub name: String,
    #[serde(default)]
    pub bytes: Vec<u8>,
    #[serde(default)]
    pub token: Option<u32>,
    /// The workbook's visible sheets, read without reading their rows: with more than one, the
    /// import asks which before it reads any.
    #[serde(default)]
    pub sheets: Vec<String>,
}

/// What an Excel export holds besides its summary sheet (range, averages, totals, balance).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportSheets {
    /// One sheet per period, a row per day: dates, entry and exit, worked time, overtime,
    /// deficit, leave, notes, and the formula's terms.
    #[serde(default)]
    pub days: bool,
    /// The system's punches.
    #[serde(default)]
    pub punches: bool,
    /// Leaves and manual punches, with their status.
    #[serde(default)]
    pub requests: bool,
    /// The daily results and the running balance as a chart.
    #[serde(default)]
    pub chart: bool,
}

/// The column (index into `ImportPreviewDto::columns`) each field is read from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ImportMapping {
    #[serde(default)]
    pub date: Option<u32>,
    #[serde(default)]
    pub arrival: Option<u32>,
    #[serde(default)]
    pub departure: Option<u32>,
    /// «نوع روز»: a row marked دورکاری makes its date a remote day.
    #[serde(default)]
    pub kind: Option<u32>,
}

/// What importing a row does: `Ok` and `Replaces` note its times; every other check skips it.
/// Also what sending it does (`ImportRowDto::send`): `Ok` sends, the rest say why not.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ImportCheck {
    Ok,
    /// Noted, in place of the times noted for that day before.
    Replaces,
    NoDate,
    BadDate,
    BadTime,
    NoArrival,
    /// A past day needs its exit (only today may have an arrival alone).
    NoDeparture,
    DepartureBeforeArrival,
    Future,
    /// Today's exit is later than now. Only noting a time says it now: since 1405/09/18 a
    /// request may name a time today that hasn't come yet.
    LaterThanNow,
    /// An earlier row has the same date.
    Duplicate,
    /// Outside what was synced: the day's calendar and punches aren't known.
    NotSynced,
    /// A weekend or holiday.
    DayOff,
    /// A past office day: its punches come from the system.
    OfficeDay,
    /// The system has punches for the day; they alone count. For sending: it has that punch
    /// from the device, not yet transferred.
    InSystem,
    /// For sending: the system has that punch approved; a new request can't change it.
    Approved,
    /// For sending: the same request (that time) is already waiting for approval.
    PendingSame,
    /// For sending: a request at another time is waiting for approval (`ImportRowDto::pending_in`
    /// / `pending_out`). It is sent as an edit: the new request, then the pending one withdrawn
    /// once the new one is in (`send::Batch::after` in the UI).
    PendingOther,
    /// For a women's-day request: the period already has as many as the rules allow
    /// (`PolicyBounds::women_days_per_period`). Only a warning; the system decides.
    WomenDayTaken,
    /// For a sick-leave request: the year's sick days would go past the rules' limit.
    SickDaysUsed,
    /// For an hourly leave: longer than `PolicyBounds::hourly_leave_max` (asked 1405/09/25).
    /// Only a warning; the system decides.
    HourlyLeaveTooLong,
    #[serde(other)]
    #[default]
    Unknown,
}

/// The leave limits: women's days in the period of a day, sick days in its Jalali year.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeaveLimitsDto {
    pub period: DateRange,
    pub women_used: u32,
    pub women_allowed: u32,
    pub year: DateRange,
    pub sick_used: u32,
    pub sick_allowed: u32,
    /// The leaves of the whole year are known (its archive was read, or the synced months
    /// cover it); otherwise `sick_used` counts only what Shenavar has seen so far.
    #[serde(default)]
    pub year_known: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportRowDto {
    /// 1-based, as Excel numbers it.
    pub row: u32,
    pub date: Option<Date>,
    pub jalali: Option<JalaliDate>,
    pub arrival: Option<Minutes>,
    pub departure: Option<Minutes>,
    /// What the cell that couldn't be read says (its date, else a time), for the user to find it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unread: Option<String>,
    /// The day is remote (already, or by this row).
    pub remote: bool,
    /// The row makes its date a remote day (it says دورکاری on an office weekday).
    pub adds_remote: bool,
    pub check: ImportCheck,
    /// Sending the row to the system instead, as manual punch requests (the import screen's
    /// other choice): `Ok` when it has a time to send, else why not.
    #[serde(default)]
    pub send: ImportCheck,
    /// Which of its times would be sent: only the ones the system lacks for the day (no
    /// approved or pending entry, or exit), so a sent time never doubles a punch; or one that
    /// replaces a pending request at another time (`PendingOther`, withdrawn after it).
    #[serde(default)]
    pub send_in: bool,
    #[serde(default)]
    pub send_out: bool,
    /// Why the entry is or isn't sent: `Ok` (sent), `Approved`, `PendingSame`, `PendingOther`,
    /// `InSystem`; `Unknown` when the row has no entry or the whole row is out (`send`).
    #[serde(default)]
    pub send_in_why: ImportCheck,
    #[serde(default)]
    pub send_out_why: ImportCheck,
    /// The time of the pending request a `PendingOther` entry or exit would replace.
    #[serde(default)]
    pub pending_in: Option<Minutes>,
    #[serde(default)]
    pub pending_out: Option<Minutes>,
}

/// A workbook read for import, row by row, before anything is stored.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportPreviewDto {
    #[serde(default = "version")]
    pub version: u32,
    pub sheets: Vec<String>,
    pub sheet: String,
    /// The header row.
    pub columns: Vec<String>,
    pub mapping: ImportMapping,
    /// Every row that is noted or sent, up to `IMPORT_SHOWN_SKIPPED` that only say something
    /// about the system's punches, and as many of the others: a big sheet's answer stays small.
    pub rows: Vec<ImportRowDto>,
    /// All the rows under the header (`rows` and the ones counted in `hidden`).
    #[serde(default)]
    pub total_rows: u32,
    /// The rows left out of `rows`, counted by why they are skipped.
    #[serde(default)]
    pub hidden: Vec<ImportHiddenDto>,
    /// The entries and exits, over every row (shown or not), that the system has approved:
    /// sending holds them back, since a request can't change them.
    #[serde(default)]
    pub approved_times: u32,
}

/// How many skipped rows `ImportPreviewDto::rows` shows before it only counts them (and as
/// many rows that only say something about the system's punches).
pub const IMPORT_SHOWN_SKIPPED: usize = 300;

/// Rows of an imported sheet left out of the preview, all skipped for the same reasons: `check`
/// when noting, `send` when sending.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportHiddenDto {
    pub check: ImportCheck,
    #[serde(default)]
    pub send: ImportCheck,
    pub count: u32,
}

/// The women's day is still to take this period and its end is near: the lotus popup.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WomenDayDto {
    #[serde(default = "version")]
    pub version: u32,
    /// The period's last day.
    pub end: Date,
    pub jalali: JalaliDate,
    /// Days from today to `end` (0 = today is the last day).
    pub left: u32,
    /// The period, `YYYY/MM` by the month it ends in: what closing the popup remembers.
    pub key: String,
}

/// What an import stored: noted times (local only, never sent) and new remote days.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportResultDto {
    #[serde(default = "version")]
    pub version: u32,
    pub noted: u32,
    pub remote_added: u32,
}

/// The user's details from the server's profile page (`default.aspx`), as of the last sync
/// that read it, and the colleagues it greets on their birthday today.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ProfileDto {
    #[serde(default = "version")]
    pub version: u32,
    /// False until a sync has read the page: then everything else is empty.
    pub loaded: bool,
    pub full_name: Option<String>,
    pub personnel_no: Option<String>,
    pub birth_date: Option<JalaliDate>,
    /// «قسمت».
    pub part: Option<String>,
    /// «گروه کاری».
    pub work_group: Option<String>,
    /// Days from today to the next birthday; 0 = today.
    pub days_to_birthday: Option<u32>,
    /// The age the user turns on that birthday.
    pub turns: Option<u32>,
    /// Colleagues whose birthday is today. Empty when the page was last read on another day
    /// (it lists only that day's).
    pub birthdays_today: Vec<String>,
    /// Colleagues whose birthday comes within `StatusDto::birthday_days_before` days (today
    /// not included), soonest first. Known only for colleagues the page greeted once before:
    /// Shenavar remembers each birthday it sees.
    #[serde(default)]
    pub upcoming_birthdays: Vec<UpcomingBirthdayDto>,
    /// «پست سازمانی» (the new system's profile; none on the old one).
    #[serde(default)]
    pub job_title: Option<String>,
    /// «چارت سازمانی» (the new system's «اطلاعات پرسنل»; none on the old one).
    #[serde(default)]
    pub org_chart: Option<String>,
    /// «شماره تماس» (the new system's profile).
    #[serde(default)]
    pub phone: Option<String>,
    /// «پست الکترونیکی» (the new system's profile).
    #[serde(default)]
    pub email: Option<String>,
    /// Today's occasions as the system's home page names them (the new system's navbar). Empty
    /// when it was last read on another day.
    #[serde(default)]
    pub occasions_today: Vec<String>,
}

/// A colleague's birthday ahead.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpcomingBirthdayDto {
    pub name: String,
    pub date: Date,
    pub jalali: JalaliDate,
    /// Days from today (1 = tomorrow).
    pub days: u32,
}

/// «ثبت سریع» for a period: entry and exit times proposed for its unfinished work days, as
/// manual punch requests for the confirm dialog. Each proposed time fills only what the day
/// lacks (never a second entry or exit), keeps out of core-hour penalties (entry by core start,
/// exit from core end), and the exits move later (then entries earlier) until the period's
/// balance is no deficit, within limits. Nothing is sent from here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuickFillDto {
    #[serde(default = "version")]
    pub version: u32,
    pub range: DateRange,
    /// The period's balance as counted now, and with every proposal (rules sign).
    pub balance_before: Minutes,
    pub balance_after: Minutes,
    /// What is still a deficit with every proposal at its limit (zero when none is left), not
    /// counting a `MayArrive` day, whose device punches are likely on their way.
    pub shortfall: Minutes,
    /// The limits: how early an entry and how late an exit it proposes.
    pub earliest_entry: Minutes,
    pub latest_exit: Minutes,
    /// Manual punch requests, by date, each day's entry before its exit.
    pub requests: Vec<RequestDto>,
    pub days: Vec<QuickDayDto>,
    /// Work days that need attention but get no proposal, with the reason.
    pub skipped: Vec<QuickSkipDto>,
}

/// One day of a `QuickFillDto`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuickDayDto {
    pub date: Date,
    pub jalali: JalaliDate,
    pub why: QuickWhy,
    /// The proposed times (`None`: the day has it already).
    pub arrival: Option<Minutes>,
    pub departure: Option<Minutes>,
    /// The day's own entry or exit that the proposal pairs with.
    pub kept_in: Option<Minutes>,
    pub kept_out: Option<Minutes>,
}

/// Why a day gets a proposal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuickWhy {
    /// No punches and no leave: entry and exit.
    NoPunches,
    /// An entry without an exit.
    NoExit,
    /// An exit without an entry.
    NoEntry,
    /// A remote day noted here and not in the system: its noted times.
    Remote,
    #[serde(other)]
    Unknown,
}

/// A day «ثبت سریع» leaves alone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuickSkipDto {
    pub date: Date,
    pub jalali: JalaliDate,
    pub why: QuickSkip,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuickSkip {
    /// The last office day: its device punches may still be on their way.
    MayArrive,
    /// Entries and exits both, unpaired: which one is missing is the user's call.
    Mixed,
    /// An hourly leave that doesn't fit the punches.
    InvalidLeave,
    /// Outside what was synced.
    NotSynced,
    #[serde(other)]
    Unknown,
}

/// What a list of requests would do once in the system, before it is sent: the balance of
/// every period it touches, each day's result, and whether each request can go.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequestPreviewDto {
    #[serde(default = "version")]
    pub version: u32,
    pub periods: Vec<PreviewPeriodDto>,
    /// The days the requests are for, with their results after them.
    pub days: Vec<PreviewDayDto>,
    /// Per request, in order: `Ok`, or why it can't go (`Approved`, `InSystem`, `PendingSame`,
    /// `DayOff`, `Future`, `LaterThanNow`, `NotSynced`, `DepartureBeforeArrival`). A
    /// `PendingOther` punch goes, in place of the pending one, when its withdrawal follows.
    pub checks: Vec<ImportCheck>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreviewPeriodDto {
    /// The Jalali month the period ends in (`day` is 1).
    pub month: JalaliDate,
    pub range: DateRange,
    /// Up to today (rules sign), as now and with the requests.
    pub before: Minutes,
    pub after: Minutes,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreviewDayDto {
    pub date: Date,
    /// The day as it would be: `Complete` with every term, or why not.
    pub state: DayState,
}

/// The «درباره» screen: the build, how to reach the developer, where the files are.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AboutDto {
    #[serde(default = "version")]
    pub version: u32,
    pub app_version: String,
    /// `windows`, `macos`, `linux`.
    pub os: String,
    /// A report's address, when the build or the config has one (none by default).
    pub contact_email: String,
    /// The developer's GitHub page, where «درباره» points.
    #[serde(default)]
    pub contact_github: String,
    pub config_file: String,
    pub data_file: String,
    pub log_dir: String,
}

/// One of the app's own files, for «درباره» to show in the file manager (the window names which, never
/// a path of its own).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OwnFile {
    Settings,
    Data,
    Logs,
}

/// Today's arrival or departure noted as "now" from the window's right-click menu (the tray
/// does the same and says it in a notification). Local only, never sent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotedNowDto {
    #[serde(default = "version")]
    pub version: u32,
    /// The time was noted; when false, `text` says why not (not a work day, the system has
    /// today's punches, no arrival noted before a departure).
    pub noted: bool,
    /// One line for the toast: what was noted and what it means, or why it wasn't.
    pub text: String,
}

/// What a day would say with a time noted, before it is noted (the window that asks for one).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotePreviewDto {
    #[serde(default = "version")]
    pub version: u32,
    /// Today, still in: the time that leaves no deficit.
    #[serde(default)]
    pub leave_at: Option<Minutes>,
    /// Both times there: the day's result (`Breakdown::result`: positive is a deficit).
    #[serde(default)]
    pub result: Option<Minutes>,
}

/// A picture of the app window, taken for a problem report before the report dialog opens.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScreenshotDto {
    #[serde(default = "version")]
    pub version: u32,
    /// `data:image/png;base64,…`, for the dialog's preview.
    pub data_url: String,
}

/// A QR code that signs the user's phone in (Settings → حساب, «ورود در گوشی»): the code to show,
/// and what it holds that isn't secret. The code itself carries a one-time key: show it, never log
/// it. The desktop listens until `expires_in` seconds pass or one phone has taken it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairOfferDto {
    #[serde(default = "version")]
    pub version: u32,
    /// The code, an SVG in Shenavar's look.
    pub svg: String,
    /// The code's text (`shenavar://pair?…`), for a phone that opens it as a link.
    pub url: String,
    /// The desktop's addresses in the code, for the "can't connect" hint.
    pub addrs: Vec<String>,
    pub port: u16,
    pub expires_in: u32,
    pub host_name: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PairState {
    /// No code shown.
    Idle,
    /// Waiting for the phone.
    Waiting,
    /// A phone took it; the code is spent.
    Joined,
    Expired,
    /// Ended by wrong attempts or an error (`message`).
    Failed,
    #[serde(other)]
    Unknown,
}

/// Where the shown code stands (polled by the dialog).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairStatusDto {
    #[serde(default = "version")]
    pub version: u32,
    pub state: PairState,
    /// The phone that took it, as it named itself.
    pub device: Option<String>,
    pub seconds_left: u32,
    pub message: Option<String>,
}

/// What became of the last exchange with a linked device.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LinkProblem {
    /// Not on this network, or closed.
    Unreachable,
    /// It ended the link: a new code is needed.
    Unlinked,
    /// Someone else is signed in there.
    OtherAccount,
    #[serde(other)]
    Unknown,
}

/// A device that keeps the same notes: a phone of the desktop's, or the phone's desktop.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkDto {
    pub id: String,
    /// As it named itself.
    pub name: Option<String>,
    /// The last exchange, Unix seconds.
    pub last: Option<i64>,
    #[serde(default)]
    pub problem: Option<LinkProblem>,
}

/// The linked devices.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinksDto {
    #[serde(default = "version")]
    pub version: u32,
    pub links: Vec<LinkDto>,
    /// The days this exchange changed here.
    #[serde(default)]
    pub changed: Vec<Date>,
}

/// What the desktop's updater is doing (`app/src/update.rs`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdatePhase {
    #[default]
    Idle,
    Checking,
    Downloading,
    Installing,
    #[serde(other)]
    Unknown,
}

/// A newer version found in the releases repo.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateInfoDto {
    pub version: String,
    /// That version's CHANGELOG section, as Markdown (`### group`, `- item`).
    pub notes: String,
    /// Its publishing date, `YYYY-MM-DD` (UTC).
    pub date: Option<String>,
}

/// What the desktop knows about updates (`update_status`, `update_check`). Desktop-only, like
/// the window commands: the phone has its own updater.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateDto {
    #[serde(default = "version")]
    pub version: u32,
    /// This build checks for updates (it carries the releases repo's read token).
    pub enabled: bool,
    /// The running version.
    pub current: String,
    pub phase: UpdatePhase,
    pub available: Option<UpdateInfoDto>,
    /// The last check found nothing newer.
    pub up_to_date: bool,
    /// This copy can install it (not the portable one, a bundle kind the updater knows).
    pub can_install: bool,
    /// Installing asks for the system password (a .deb or .rpm install).
    pub asks_password: bool,
    /// The last check or install failed, in the user's words.
    pub error: Option<String>,
    /// The download so far, bytes, and its size when the server said.
    pub downloaded: u64,
    pub total: Option<u64>,
}
