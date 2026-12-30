//! Excel export and import. Every workbook carries a hidden `_meta` sheet with `format_version`;
//! import accepts this version and older ones, and refuses newer ones. `table` reads any
//! workbook's rows (a user's own sheet of times) for the import screen.

use std::path::Path;
use text::excel as words;

use calamine::{Data, Reader, open_workbook_auto};
use domain::{
    ApprovalStatus, Date, DateRange, Leave, LeaveKind, Minutes, Punch, PunchKind, PunchSource,
    Weekday,
};
use rules::{DayKind, DayOutcome, DayStatus, IncompleteReason, MonthSummary};
use rust_xlsxwriter::{
    Chart, ChartAxisLabelPosition, ChartLegendPosition, ChartType, ExcelDateTime, Format,
    FormatAlign, FormatBorder, FormatPattern, Formula, Workbook, Worksheet,
};

pub mod table;

/// 2 (1405/10/08): the punches' sheet is Persian, with real dates and times.
pub const FORMAT_VERSION: u32 = 2;

const META: &str = "_meta";
const SUMMARY: &str = words::sheet::SUMMARY;
const PUNCHES: &str = words::sheet::PUNCHES;
/// What format 1 called it, with [`PUNCH_HEADERS_1`].
const PUNCHES_1: &str = "punches";
const REQUESTS: &str = words::sheet::REQUESTS;
const CHART: &str = words::sheet::CHART;
const PUNCH_HEADERS: [&str; 7] = [
    words::column::DATE,
    words::column::JALALI,
    words::column::DAY,
    words::punch::TIME,
    words::punch::KIND,
    words::request::STATUS,
    words::punch::SOURCE,
];
/// Format 1's headers for the date, the time, the kind, the status and the source.
const PUNCH_HEADERS_1: [&str; 5] = ["date", "time", "kind", "status", "source"];
/// The system's own pay periods start on this day (21 to 20).
const PAY_PERIOD_START: u8 = 21;
/// The days a sheet of days holds at least: the longest period.
const PERIOD_DAYS: usize = 31;

#[derive(Debug, thiserror::Error)]
pub enum IoError {
    #[error("excel: {0}")]
    Excel(String),
    #[error("saving: {0}")]
    Save(String),
    #[error("this workbook has a password")]
    Locked,
    #[error("this workbook was not exported by Shenavar")]
    NotShenavar,
    #[error("this workbook comes from a newer Shenavar (format {0})")]
    TooNew(u32),
    #[error("row {row}: {msg}")]
    BadRow { row: usize, msg: String },
}

pub type Result<T> = std::result::Result<T, IoError>;

fn xl(e: impl std::fmt::Display) -> IoError {
    IoError::Excel(e.to_string())
}

fn weekday_fa(w: Weekday) -> &'static str {
    match w {
        Weekday::Saturday => "شنبه",
        Weekday::Sunday => "یکشنبه",
        Weekday::Monday => "دوشنبه",
        Weekday::Tuesday => "سه‌شنبه",
        Weekday::Wednesday => "چهارشنبه",
        Weekday::Thursday => "پنجشنبه",
        Weekday::Friday => "جمعه",
    }
}

fn kind_fa(k: DayKind) -> &'static str {
    match k {
        DayKind::Work => words::day_kind::WORK,
        DayKind::Telework => words::day_kind::TELEWORK,
        DayKind::Weekend => words::day_kind::WEEKEND,
        DayKind::Holiday => words::day_kind::HOLIDAY,
    }
}

fn status_fa(s: ApprovalStatus) -> &'static str {
    match s {
        ApprovalStatus::Approved => words::status::APPROVED,
        ApprovalStatus::Pending => words::status::PENDING,
        ApprovalStatus::Rejected => words::status::REJECTED,
    }
}

fn source_fa(s: PunchSource) -> &'static str {
    match s {
        PunchSource::Device => words::source::DEVICE,
        PunchSource::Manual => words::source::MANUAL,
        PunchSource::Mission => words::source::MISSION,
        PunchSource::Unlisted => words::source::UNLISTED,
    }
}

/// A time of day, `08:05`.
fn clock(m: Minutes) -> String {
    format!("{:02}:{:02}", m.0 / 60, m.0 % 60)
}

/// A length of time, unsigned: `9:05`, `41:50`.
fn span(m: Minutes) -> String {
    let m = m.0.abs();
    format!("{}:{:02}", m / 60, m % 60)
}

/// A result or balance in words (positive = deficit, as in `rules`): `3:45 کسری`.
fn signed(m: Minutes) -> String {
    match m.0.signum() {
        1 => words::result::deficit(span(m)),
        -1 => words::result::overtime(span(m)),
        _ => "0:00".into(),
    }
}

fn jalali(d: domain::Date) -> String {
    let j = d.jalali();
    format!("{:04}/{:02}/{:02}", j.year, j.month, j.day)
}

/// Which sheets a workbook has besides the summary and `_meta`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sheets {
    /// One sheet per period (`period_sheets`), a row per day: dates, entry and exit, worked
    /// time, overtime, deficit, leave, and the formula's terms.
    pub days: bool,
    /// The system's punches, which `import_punches` reads back.
    pub punches: bool,
    /// Leaves and manual punches with their status.
    pub requests: bool,
    /// The daily results and the running balance as a chart.
    pub chart: bool,
}

impl Default for Sheets {
    fn default() -> Self {
        Sheets {
            days: true,
            punches: true,
            requests: true,
            chart: false,
        }
    }
}

/// Everything a workbook is written from.
#[derive(Debug, Clone, Copy)]
pub struct Export<'a> {
    /// Shown at the top of the summary (sheet names can't hold it: at most 31 characters, no `/`).
    pub title: &'a str,
    pub summary: &'a MonthSummary,
    /// The punches the days were computed from: the system's, and noted times where they count.
    pub counted: &'a [Punch],
    /// The system's punches.
    pub punches: &'a [Punch],
    pub leaves: &'a [Leave],
    pub sheets: Sheets,
    /// Overtime permits, for the requests' sheet.
    pub overtime: &'a [Overtime],
    /// The days whose punches may still be on their way («در راه»): in no total yet.
    pub waiting: &'a [Date],
    /// Periods start on this day of the Jalali month (1 = the Jalali month; `period_sheets`).
    pub period_start_day: u8,
    /// What a full-day leave costs of the quota (`Policy::daily_leave`).
    pub daily_leave: Minutes,
}

/// A permit for overtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Overtime {
    pub date: Date,
    pub start: Minutes,
    pub end: Minutes,
    pub status: ApprovalStatus,
}

/// The totals the summary sheet shows. Averages are over complete days with that punch, and
/// rounded to the minute.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Stats {
    /// Days in the balance: complete ones and past problem days (`DayEval::counted`).
    pub counted_days: usize,
    /// Days with an unpaired punch or an invalid leave. A past one counts what it has (only its
    /// whole pairs, or the day without the leave that doesn't fit) until fixed.
    pub incomplete_days: usize,
    /// Past work days with nothing in the cache (outside what was synced): left out too. A
    /// synced empty work day is complete, at the whole day's deficit.
    pub no_data_days: usize,
    /// Days whose punches are still on their way: in no total yet.
    pub waiting_days: usize,
    /// Days the user left out of the balance.
    pub skipped_days: usize,
    pub avg_in: Option<Minutes>,
    /// The days `avg_in` is taken over.
    pub in_days: usize,
    pub avg_out: Option<Minutes>,
    pub out_days: usize,
    pub presence: Minutes,
    pub worked: Minutes,
    /// Sum of the days' deficits and of their overtime, each on its own (never netted).
    pub deficit: Minutes,
    pub overtime: Minutes,
    /// Positive = deficit.
    pub balance: Minutes,
    pub leave_used: Minutes,
}

/// The first in and last out of `date` among `punches` (rejected ones don't count).
fn first_last(punches: &[Punch], date: domain::Date) -> (Option<Minutes>, Option<Minutes>) {
    let times = |kind| {
        punches
            .iter()
            .filter(move |p| {
                p.date == date && p.kind == kind && p.status != ApprovalStatus::Rejected
            })
            .map(|p| p.at)
    };
    (times(PunchKind::In).min(), times(PunchKind::Out).max())
}

fn average(times: &[Minutes]) -> Option<Minutes> {
    let n = i32::try_from(times.len()).ok().filter(|&n| n > 0)?;
    let sum: i32 = times.iter().map(|m| m.0).sum();
    Some(Minutes((sum + n / 2) / n))
}

pub fn stats(summary: &MonthSummary, counted: &[Punch], waiting: &[Date]) -> Stats {
    let mut s = Stats {
        balance: summary.balance,
        leave_used: summary.leave_used,
        ..Stats::default()
    };
    let (mut ins, mut outs) = (Vec::new(), Vec::new());
    for d in &summary.days {
        if let Some(b) = d.figure() {
            s.counted_days += 1;
            s.presence += b.presence;
            s.worked += b.worked;
            if b.result > Minutes::ZERO {
                s.deficit += b.result;
            } else {
                s.overtime += -b.result;
            }
        }
        s.skipped_days += usize::from(d.skipped);
        match d.status {
            _ if waiting.contains(&d.date) => s.waiting_days += 1,
            // The averages are over complete days: a problem day's times may be the wrong ones.
            DayStatus::Done(DayOutcome::Complete(_)) => {
                let (i, o) = first_last(counted, d.date);
                ins.extend(i);
                outs.extend(o);
            }
            DayStatus::Done(DayOutcome::Incomplete(IncompleteReason::NoPunches)) => {
                s.no_data_days += 1;
            }
            DayStatus::Done(DayOutcome::Incomplete(_)) => s.incomplete_days += 1,
            _ => {}
        }
    }
    (s.avg_in, s.in_days) = (average(&ins), ins.len());
    (s.avg_out, s.out_days) = (average(&outs), outs.len());
    s
}

/// Writes the days sheets first (one per period), then the summary (and only the summary with
/// `Sheets` all off), the other sheets asked for, and the hidden `_meta`.
pub fn export(path: &Path, e: &Export) -> Result<()> {
    let mut wb = Workbook::new();
    if e.sheets.days {
        for (name, days) in period_sheets(e.summary, e.period_start_day) {
            write_days(wb.add_worksheet(), &name, &days, e)?;
        }
    }
    write_summary(wb.add_worksheet(), e)?;
    if e.sheets.punches {
        write_punches(wb.add_worksheet(), e.punches)?;
    }
    if e.sheets.requests {
        write_requests(wb.add_worksheet(), e)?;
    }
    if e.sheets.chart {
        write_chart(wb.add_worksheet(), e.summary)?;
    }
    let meta = wb.add_worksheet().set_name(META).map_err(xl)?;
    meta.write_string(0, 0, "format_version").map_err(xl)?;
    meta.write_number(0, 1, f64::from(FORMAT_VERSION))
        .map_err(xl)?;
    meta.write_string(1, 0, "generator").map_err(xl)?;
    meta.write_string(1, 1, "shenavar").map_err(xl)?;
    meta.set_hidden(true);
    wb.save(path).map_err(|e| IoError::Save(e.to_string()))
}

/// A period with only the system's punches, every sheet but the chart.
pub fn export_month(
    path: &Path,
    title: &str,
    summary: &MonthSummary,
    punches: &[Punch],
) -> Result<()> {
    export(
        path,
        &Export {
            title,
            summary,
            counted: punches,
            punches,
            leaves: &[],
            overtime: &[],
            waiting: &[],
            sheets: Sheets::default(),
            period_start_day: 1,
            daily_leave: rules::Policy::default().daily_leave,
        },
    )
}

/// Words, read from right to left whatever they start with: «08:00 تا 11:00» begins with a digit, and a
/// program that goes by the first letter turned it around.
fn words_f() -> Format {
    Format::new()
        .set_reading_direction(2)
        .set_align(FormatAlign::VerticalCenter)
}

fn head_f() -> Format {
    words_f()
        .set_bold()
        .set_background_color(0xDCE6F1)
        .set_border_bottom(FormatBorder::Thin)
        .set_align(FormatAlign::Center)
        .set_text_wrap()
}

/// Right to left, the first row always in view, and on paper one page wide with that row on each page.
fn lay_out(sheet: &mut Worksheet, head_row: u32, widths: &[f64]) -> Result<()> {
    sheet.set_right_to_left(true);
    for (col, width) in widths.iter().enumerate() {
        sheet.set_column_width(col as u16, *width).map_err(xl)?;
    }
    sheet.set_row_height(head_row, 32).map_err(xl)?;
    sheet.set_freeze_panes(head_row + 1, 0).map_err(xl)?;
    sheet.set_repeat_rows(head_row, head_row).map_err(xl)?;
    sheet
        .set_paper_size(9)
        .set_landscape()
        .set_print_fit_to_pages(1, 0)
        .set_margins(0.4, 0.4, 0.5, 0.5, 0.3, 0.3);
    Ok(())
}

/// What a line of the summary says.
enum Amount {
    Days(usize),
    /// A time of day, or none.
    Clock(Option<Minutes>),
    /// A length of time, never negative.
    Span(Minutes),
    /// Positive = deficit, as in `rules`; said in words, since Excel shows no negative time.
    Balance(Minutes),
}

fn write_summary(sheet: &mut Worksheet, e: &Export) -> Result<()> {
    let sheet = sheet.set_name(SUMMARY).map_err(xl)?;
    let s = stats(e.summary, e.counted, e.waiting);
    let text_f = words_f();
    sheet
        .write_string_with_format(0, 0, e.title, &words_f().set_bold().set_font_size(14))
        .map_err(xl)?;
    if let (Some(first), Some(last)) = (e.summary.days.first(), e.summary.days.last()) {
        sheet
            .write_string_with_format(1, 0, words::summary::RANGE, &text_f)
            .map_err(xl)?;
        let range = words::period::Range {
            from: jalali(first.date),
            until: jalali(last.date),
        };
        sheet
            .write_string_with_format(1, 1, range.to_string(), &text_f)
            .map_err(xl)?;
    }
    write_row(
        sheet,
        3,
        &[
            words::summary::ITEM,
            words::summary::AMOUNT,
            words::summary::MINUTES,
            words::summary::NOTE,
        ],
        &head_f(),
    )?;
    let of = |n: usize| words::summary::of_days(n);
    let none = String::new;
    let rows: [(&str, Amount, String); 13] = [
        (
            words::summary::COUNTED_DAYS,
            Amount::Days(s.counted_days),
            none(),
        ),
        (
            words::summary::INCOMPLETE_DAYS,
            Amount::Days(s.incomplete_days),
            words::summary::INCOMPLETE_NOTE.into(),
        ),
        (
            words::summary::WAITING_DAYS,
            Amount::Days(s.waiting_days),
            words::summary::WAITING_NOTE.into(),
        ),
        (
            words::summary::SKIPPED_DAYS,
            Amount::Days(s.skipped_days),
            words::note::SKIPPED.into(),
        ),
        (
            words::summary::NO_DATA_DAYS,
            Amount::Days(s.no_data_days),
            words::summary::NO_DATA_NOTE.into(),
        ),
        (
            words::summary::AVERAGE_ENTRY,
            Amount::Clock(s.avg_in),
            of(s.in_days),
        ),
        (
            words::summary::AVERAGE_EXIT,
            Amount::Clock(s.avg_out),
            of(s.out_days),
        ),
        (words::summary::PRESENCE, Amount::Span(s.presence), none()),
        (
            words::summary::WORKED,
            Amount::Span(s.worked),
            words::summary::WORKED_NOTE.into(),
        ),
        (words::summary::DEFICIT, Amount::Span(s.deficit), none()),
        (words::summary::OVERTIME, Amount::Span(s.overtime), none()),
        (words::summary::LEAVE, Amount::Span(s.leave_used), none()),
        (
            words::summary::BALANCE,
            Amount::Balance(s.balance),
            words::summary::BALANCE_NOTE.into(),
        ),
    ];
    for (i, (label, amount, note)) in rows.iter().enumerate() {
        let row = 4 + i as u32;
        let base = if matches!(amount, Amount::Balance(_)) {
            words_f().set_bold().set_border_top(FormatBorder::Thin)
        } else {
            words_f()
        };
        let mid = base.clone().set_align(FormatAlign::Center);
        sheet
            .write_string_with_format(row, 0, *label, &base)
            .map_err(xl)?;
        let minutes = match amount {
            Amount::Days(n) => {
                sheet
                    .write_number_with_format(row, 1, *n as f64, &mid)
                    .map_err(xl)?;
                None
            }
            Amount::Clock(Some(m)) => {
                let f = mid.clone().set_num_format("hh:mm");
                sheet
                    .write_number_with_format(row, 1, excel_time(*m), &f)
                    .map_err(xl)?;
                None
            }
            Amount::Clock(None) => {
                sheet
                    .write_string_with_format(row, 1, "–", &mid)
                    .map_err(xl)?;
                None
            }
            Amount::Span(m) => {
                let f = mid.clone().set_num_format("[h]:mm");
                sheet
                    .write_number_with_format(row, 1, excel_time(*m), &f)
                    .map_err(xl)?;
                Some(m.0)
            }
            Amount::Balance(m) => {
                sheet
                    .write_string_with_format(row, 1, signed(*m), &mid)
                    .map_err(xl)?;
                // As the app and the chart sign it: a deficit is negative.
                Some(-m.0)
            }
        };
        match minutes {
            Some(m) => sheet.write_number_with_format(row, 2, f64::from(m), &mid),
            None => sheet.write_blank(row, 2, &mid),
        }
        .map_err(xl)?;
        sheet
            .write_string_with_format(row, 3, note, &base)
            .map_err(xl)?;
    }
    lay_out(sheet, 3, &[26.0, 28.0, 10.0, 52.0])
}

const MONTHS: [&str; 12] = [
    "فروردین",
    "اردیبهشت",
    "خرداد",
    "تیر",
    "مرداد",
    "شهریور",
    "مهر",
    "آبان",
    "آذر",
    "دی",
    "بهمن",
    "اسفند",
];

/// The day the periods of `range` start on: its own first day when it is whole Jalali months, whole pay
/// periods of the system or whole periods of the user's, whichever of them the user has set; else theirs.
fn starts_on(range: DateRange, start_day: u8) -> u8 {
    let first = range.start.jalali().day;
    let whole = range.end.add_days(1).jalali().day == first;
    if whole && [1, PAY_PERIOD_START, start_day].contains(&first) {
        first
    } else {
        start_day
    }
}

fn period_name((year, month): (i32, u8), start_day: u8) -> String {
    let month = MONTHS[usize::from(month) - 1];
    if start_day > 1 {
        words::period::TitleShort { month, year }.to_string()
    } else {
        format!("{month} {year}")
    }
}

/// What `range` is called: «مهر 1405», «دوره مهر 1405» for a pay period (named by the month it ends in, as
/// `Date::period` does) or a part of one, and otherwise its days, «25 شهریور تا 5 مهر 1405».
pub fn range_name(range: DateRange, start_day: u8) -> String {
    let start_day = starts_on(range, start_day);
    let period = range.start.period(start_day);
    if range.end.period(start_day) == period {
        return period_name(period, start_day);
    }
    let (a, b) = (range.start.jalali(), range.end.jalali());
    words::period::Days {
        from: a.day,
        from_month: MONTHS[usize::from(a.month) - 1],
        until: b.day,
        until_month: MONTHS[usize::from(b.month) - 1],
        year: b.year,
    }
    .to_string()
}

/// The sheets of days, each with its name (`range_name`). A range no longer than a period is one sheet,
/// whatever months it touches: a pay period used to come out as two when the app's own periods were
/// Jalali months, and a month as two when they weren't (1405/10/08). A longer one has a sheet a period.
pub fn period_sheets(summary: &MonthSummary, start_day: u8) -> Vec<(String, Vec<rules::DayEval>)> {
    let (Some(first), Some(last)) = (summary.days.first(), summary.days.last()) else {
        return Vec::new();
    };
    let range = DateRange {
        start: first.date,
        end: last.date,
    };
    if summary.days.len() <= PERIOD_DAYS {
        return vec![(range_name(range, start_day), summary.days.clone())];
    }
    let start_day = starts_on(range, start_day);
    let mut out: Vec<((i32, u8), Vec<rules::DayEval>)> = Vec::new();
    for d in &summary.days {
        let p = d.date.period(start_day);
        match out.last_mut() {
            Some((q, days)) if *q == p => days.push(*d),
            _ => out.push((p, vec![*d])),
        }
    }
    out.into_iter()
        .map(|(p, days)| (period_name(p, start_day), days))
        .collect()
}

/// The days sheet's columns. «تاریخ» (the Gregorian date) comes before «تاریخ شمسی», and
/// «نوع روز» is the only header with «نوع», so the import screen maps them (`table::suggest`).
const DAY_HEADERS: [&str; 15] = [
    words::column::DATE,
    words::column::JALALI,
    words::column::DAY,
    words::column::DAY_KIND,
    words::column::ENTRY,
    words::column::EXIT,
    words::column::WORKED,
    words::column::OVERTIME,
    words::column::DEFICIT,
    words::column::LEAVE,
    words::column::LEAVE_NOTE,
    words::summary::NOTE,
    words::column::PRESENCE,
    words::column::LATE,
    words::column::EARLY,
];
/// A length of time, a dash for none: a column of «0:00» hides the days that have one.
const SPAN_OR_DASH: &str = "[h]:mm;-[h]:mm;\"–\"";
/// The duration columns, summed in the totals row: worked … leave, and presence, L, E.
const SUMMED: [u16; 7] = [6, 7, 8, 9, 12, 13, 14];

/// A day of Excel's 1900 date system, as a fraction: `minutes / 1440`.
fn excel_time(m: Minutes) -> f64 {
    f64::from(m.0) / 1440.0
}

/// Which side of `date`'s punches is missing: «ورود ثبت نشده», «خروج ثبت نشده», or both.
fn missing_fa(punches: &[Punch], date: domain::Date) -> &'static str {
    let day: Vec<Punch> = punches
        .iter()
        .filter(|p| p.date == date && p.status != ApprovalStatus::Rejected)
        .copied()
        .collect();
    let left = rules::unpaired(&day);
    // An entry left without a pair lacks its exit; an exit, its entry.
    let no_exit = left.iter().any(|p| p.kind == PunchKind::In);
    let no_entry = left.iter().any(|p| p.kind == PunchKind::Out);
    match (no_entry, no_exit) {
        (true, true) => words::missing::ENTRY_AND_EXIT,
        (true, false) => words::missing::ENTRY,
        (false, true) => words::missing::EXIT,
        (false, false) => reason_fa(IncompleteReason::UnpairedPunch),
    }
}

fn reason_fa(r: IncompleteReason) -> &'static str {
    match r {
        IncompleteReason::NoPunches => words::missing::NO_PUNCHES,
        IncompleteReason::UnpairedPunch => words::missing::UNPAIRED_PUNCH,
        IncompleteReason::InvalidLeave => words::missing::INVALID_LEAVE,
    }
}

/// One period: a row per day with real dates and times (Excel can sum and filter them), deficit
/// and overtime in columns of their own (a negative time shows as `####` in Excel), days off
/// shaded, and the totals, the balance and the average entry and exit under them.
fn write_days(
    sheet: &mut Worksheet,
    name: &str,
    days: &[rules::DayEval],
    e: &Export,
) -> Result<()> {
    let sheet = sheet.set_name(name).map_err(xl)?;
    write_row(sheet, 0, &DAY_HEADERS, &head_f())?;

    let mut totals = [0i32; 15];
    let (mut ins, mut outs) = (Vec::new(), Vec::new());
    let mut balance = Minutes::ZERO;
    for (i, day) in days.iter().enumerate() {
        let row = i as u32 + 1;
        let off = matches!(day.status, DayStatus::Off);
        let leaves: Vec<&Leave> = e
            .leaves
            .iter()
            .filter(|l| l.date == day.date && l.status != ApprovalStatus::Rejected)
            .collect();
        let whole_leave = leaves
            .iter()
            .find(|l| !matches!(l.kind, LeaveKind::Hourly { .. }));
        let waiting = e.waiting.contains(&day.date);
        // The calendar's own fills: gray off, yellow leave, sky blue remote, hatched not finished.
        let base = match (day.kind, day.status) {
            (DayKind::Holiday | DayKind::Weekend, _) => words_f().set_background_color(0xECECEE),
            (_, DayStatus::DailyLeave) => words_f().set_background_color(0xFFF1B8),
            (_, DayStatus::Done(DayOutcome::Incomplete(_))) => words_f()
                .set_pattern(FormatPattern::LightUp)
                .set_foreground_color(0xC9CDD3)
                .set_background_color(0xFFFFFF),
            (_, DayStatus::Future) => words_f().set_font_color(0x8A8F98),
            (DayKind::Telework, _) => words_f().set_background_color(0xDDF1FD),
            _ => words_f(),
        };
        let note_f = base.clone().set_text_wrap();
        let text = base.clone().set_align(FormatAlign::Center);
        let date_f = text.clone().set_num_format("yyyy-mm-dd");
        let clock_f = text.clone().set_num_format("hh:mm");
        let span_f = text.clone().set_num_format("[h]:mm");

        let date = ExcelDateTime::from_ymd(day.date.year as u16, day.date.month, day.date.day)
            .map_err(xl)?;
        sheet
            .write_datetime_with_format(row, 0, &date, &date_f)
            .map_err(xl)?;
        sheet
            .write_string_with_format(row, 1, jalali(day.date), &text)
            .map_err(xl)?;
        sheet
            .write_string_with_format(row, 2, weekday_fa(day.date.weekday()), &text)
            .map_err(xl)?;
        sheet
            .write_string_with_format(row, 3, kind_fa(day.kind), &text)
            .map_err(xl)?;
        let (first, last) = first_last(e.counted, day.date);
        for (col, t) in [(4, first), (5, last)] {
            match t {
                Some(t) => sheet.write_number_with_format(row, col, excel_time(t), &clock_f),
                None => sheet.write_blank(row, col, &clock_f),
            }
            .map_err(xl)?;
        }
        let mut cells: [Option<Minutes>; 15] = [None; 15];
        // A past problem day's figure is what the balance counted for it.
        if let Some(b) = day.figure() {
            cells[6] = Some(b.worked);
            cells[7] = Some(Minutes(-b.result.0.min(0)));
            cells[8] = Some(Minutes(b.result.0.max(0)));
            cells[9] = (b.leave > Minutes::ZERO).then_some(b.leave);
            cells[12] = Some(b.presence);
            cells[13] = Some(b.late);
            cells[14] = Some(b.early);
            balance += b.result;
        }
        if let DayStatus::Done(DayOutcome::Complete(_)) = day.status {
            ins.extend(first);
            outs.extend(last);
        }
        if day.status == DayStatus::DailyLeave
            && whole_leave.is_some_and(|l| l.kind == LeaveKind::Daily)
        {
            cells[9] = Some(e.daily_leave);
        }
        for col in 6..15u16 {
            if matches!(col, 10 | 11) {
                continue;
            }
            match cells[usize::from(col)] {
                Some(m) => {
                    totals[usize::from(col)] += m.0;
                    let dash = || span_f.clone().set_num_format(SPAN_OR_DASH);
                    let f = match col {
                        7 if m.0 > 0 => dash().set_font_color(0x1B7F3B),
                        8 if m.0 > 0 => dash().set_font_color(0xC62828).set_bold(),
                        7 | 8 | 13 | 14 => dash(),
                        _ => span_f.clone(),
                    };
                    sheet.write_number_with_format(row, col, excel_time(m), &f)
                }
                None => sheet.write_blank(row, col, &span_f),
            }
            .map_err(xl)?;
        }

        let leave_text: Vec<String> = leaves
            .iter()
            .map(|l| {
                let what = match l.kind {
                    LeaveKind::Hourly { start, end } => words::leave::Hourly {
                        from: clock(start),
                        until: clock(end),
                    }
                    .to_string(),
                    LeaveKind::Daily => words::leave::DAILY.into(),
                    LeaveKind::Sick => words::leave::SICK.into(),
                    LeaveKind::Women => words::leave::WOMEN.into(),
                    LeaveKind::Unpaid => words::leave::UNPAID.into(),
                };
                if l.status == ApprovalStatus::Pending {
                    words::leave::waiting(what)
                } else {
                    what
                }
            })
            .collect();
        sheet
            .write_string_with_format(row, 10, leave_text.join(text::common::LIST_COMMA), &note_f)
            .map_err(xl)?;

        let mut notes: Vec<String> = Vec::new();
        if off && let Some(h) = domain::holidays::name(day.date) {
            notes.push(h);
        }
        let late = e
            .summary
            .issues
            .iter()
            .any(|x| x.date == day.date && x.kind == rules::IssueKind::LateEntry);
        if late {
            notes.push(if day.late_absent {
                words::note::LATE_WHOLE_DAY.into()
            } else {
                words::note::LATE.into()
            });
        }
        // A break longer than the free gap with no leave over it (1405/09/25): a warning only.
        if e.summary
            .issues
            .iter()
            .any(|x| x.date == day.date && x.kind == rules::IssueKind::LongGap)
        {
            notes.push(words::note::LONG_GAP.into());
        }
        if day.skipped {
            notes.push(words::note::SKIPPED.into());
        }
        let day_punches: Vec<&Punch> = {
            let mut v: Vec<&Punch> = e
                .counted
                .iter()
                .filter(|p| p.date == day.date && p.status != ApprovalStatus::Rejected)
                .collect();
            v.sort_by_key(|p| p.at);
            v
        };
        match day.status {
            _ if waiting => notes.push(words::note::WAITING.into()),
            // A whole day owed says why.
            DayStatus::Done(DayOutcome::Complete(_)) if day_punches.is_empty() => {
                notes.push(words::missing::NO_PUNCHES.into());
            }
            DayStatus::Future => notes.push(words::note::FUTURE.into()),
            DayStatus::InProgress => notes.push(words::note::IN_PROGRESS.into()),
            // Counted whole for its late entry: said above.
            DayStatus::Done(DayOutcome::Incomplete(r)) if day.late_absent => {
                let what = match r {
                    IncompleteReason::UnpairedPunch => missing_fa(e.counted, day.date),
                    _ => reason_fa(r),
                };
                notes.push(words::note::incomplete(what));
            }
            DayStatus::Done(DayOutcome::Incomplete(r)) => {
                let what = match r {
                    IncompleteReason::UnpairedPunch => missing_fa(e.counted, day.date),
                    _ => reason_fa(r),
                };
                notes.push(match (day.counted, r) {
                    (Some(_), IncompleteReason::UnpairedPunch) => {
                        words::note::incomplete_pairs(what)
                    }
                    (Some(_), _) => words::note::incomplete_no_leave(what),
                    (None, _) => words::note::incomplete_out(what),
                });
            }
            _ => {}
        }
        if off && !day_punches.is_empty() {
            notes.push(words::note::DAY_OFF_WORK.into());
        }
        let list = |v: &[&Punch]| {
            v.iter()
                .map(|p| format!("{} {}", kind_word(p.kind), clock(p.at)))
                .collect::<Vec<_>>()
                .join(text::common::LIST_COMMA)
        };
        if day_punches.len() > 2 {
            notes.push(words::note::punches(list(&day_punches)));
        }
        // Counted from the user's own note: the system hasn't these yet.
        let noted: Vec<&Punch> = day_punches
            .iter()
            .copied()
            .filter(|p| {
                !e.punches
                    .iter()
                    .any(|q| (q.date, q.at, q.kind) == (p.date, p.at, p.kind))
            })
            .collect();
        if !noted.is_empty() {
            notes.push(words::note::noted(list(&noted)));
        }
        if day_punches
            .iter()
            .any(|p| p.status == ApprovalStatus::Pending)
        {
            notes.push(words::note::PUNCH_WAITING.into());
        }
        sheet
            .write_string_with_format(row, 11, notes.join(" · "), &note_f)
            .map_err(xl)?;
    }

    let last_row = days.len() as u32;
    let total_row = last_row + 1;
    let bold = words_f()
        .set_bold()
        .set_border_top(FormatBorder::Thin)
        .set_align(FormatAlign::Center);
    let bold_span = bold.clone().set_num_format("[h]:mm");
    sheet
        .write_string_with_format(total_row, 0, words::total::SUM, &bold)
        .map_err(xl)?;
    for col in 1..15u16 {
        if SUMMED.contains(&col) {
            let range = rust_xlsxwriter::utility::cell_range(1, col, last_row.max(1), col);
            let f = Formula::new(format!("=SUM({range})"))
                .set_result(excel_time(Minutes(totals[usize::from(col)])).to_string());
            sheet
                .write_formula_with_format(total_row, col, f, &bold_span)
                .map_err(xl)?;
        } else {
            sheet.write_blank(total_row, col, &bold).map_err(xl)?;
        }
    }
    let bold = words_f().set_bold().set_align(FormatAlign::Center);
    sheet
        .write_string_with_format(total_row + 1, 0, words::summary::BALANCE, &bold)
        .map_err(xl)?;
    sheet
        .write_string_with_format(total_row + 1, 1, signed(balance), &bold)
        .map_err(xl)?;
    sheet
        .write_string_with_format(total_row + 1, 2, words::total::BALANCE_NOTE, &words_f())
        .map_err(xl)?;
    sheet
        .write_string_with_format(total_row + 2, 0, words::total::AVERAGE, &bold)
        .map_err(xl)?;
    let clock_b = bold.clone().set_num_format("hh:mm");
    for (col, m) in [(4, average(&ins)), (5, average(&outs))] {
        if let Some(m) = m {
            sheet
                .write_number_with_format(total_row + 2, col, excel_time(m), &clock_b)
                .map_err(xl)?;
        }
    }

    sheet.autofilter(0, 0, last_row.max(1), 14).map_err(xl)?;
    lay_out(
        sheet,
        0,
        &[
            12.0, 12.0, 11.0, 13.0, 9.0, 9.0, 10.0, 11.0, 9.0, 9.0, 30.0, 52.0, 9.0, 12.0, 12.0,
        ],
    )
}

fn kind_word(k: PunchKind) -> &'static str {
    match k {
        PunchKind::In => words::column::ENTRY,
        PunchKind::Out => words::column::EXIT,
    }
}

/// `date` as Excel's own, then the Jalali one and the weekday, in the first three columns.
fn write_date(sheet: &mut Worksheet, row: u32, date: Date, f: &Format) -> Result<()> {
    let day = ExcelDateTime::from_ymd(date.year as u16, date.month, date.day).map_err(xl)?;
    sheet
        .write_datetime_with_format(row, 0, &day, &f.clone().set_num_format("yyyy-mm-dd"))
        .map_err(xl)?;
    sheet
        .write_string_with_format(row, 1, jalali(date), f)
        .map_err(xl)?;
    sheet
        .write_string_with_format(row, 2, weekday_fa(date.weekday()), f)
        .map_err(xl)?;
    Ok(())
}

fn write_punches(sheet: &mut Worksheet, punches: &[Punch]) -> Result<()> {
    let sheet = sheet.set_name(PUNCHES).map_err(xl)?;
    write_row(sheet, 0, &PUNCH_HEADERS, &head_f())?;
    let mid = words_f().set_align(FormatAlign::Center);
    let clock_f = mid.clone().set_num_format("hh:mm");
    for (i, p) in punches.iter().enumerate() {
        let row = i as u32 + 1;
        write_date(sheet, row, p.date, &mid)?;
        sheet
            .write_number_with_format(row, 3, excel_time(p.at), &clock_f)
            .map_err(xl)?;
        for (c, v) in [
            (4, kind_word(p.kind)),
            (5, status_fa(p.status)),
            (6, source_fa(p.source)),
        ] {
            sheet
                .write_string_with_format(row, c, v, &mid)
                .map_err(xl)?;
        }
    }
    if !punches.is_empty() {
        sheet
            .autofilter(0, 0, punches.len() as u32, 6)
            .map_err(xl)?;
    }
    lay_out(sheet, 0, &[12.0, 12.0, 11.0, 9.0, 10.0, 18.0, 26.0])
}

/// A request on its sheet.
struct Asked {
    date: Date,
    /// Its place in the day.
    at: Minutes,
    kind: &'static str,
    details: String,
    status: ApprovalStatus,
}

/// Every request of the range: leaves, manual punches, telework missions and overtime permits.
fn requests(e: &Export) -> Vec<Asked> {
    let hours = |a, b| {
        words::period::Range {
            from: clock(a),
            until: clock(b),
        }
        .to_string()
    };
    let mut rows: Vec<Asked> = e
        .leaves
        .iter()
        .map(|l| {
            let (at, kind, details) = match l.kind {
                LeaveKind::Hourly { start, end } => {
                    (start, words::request::HOURLY_LEAVE, hours(start, end))
                }
                LeaveKind::Daily => (Minutes::ZERO, words::request::DAILY_LEAVE, String::new()),
                LeaveKind::Sick => (Minutes::ZERO, words::request::SICK_LEAVE, String::new()),
                LeaveKind::Women => (Minutes::ZERO, words::request::WOMEN_LEAVE, String::new()),
                LeaveKind::Unpaid => (Minutes::ZERO, words::request::UNPAID_LEAVE, String::new()),
            };
            Asked {
                date: l.date,
                at,
                kind,
                details,
                status: l.status,
            }
        })
        .collect();
    rows.extend(
        e.punches
            .iter()
            .filter(|p| matches!(p.source, PunchSource::Manual | PunchSource::Unlisted))
            .map(|p| Asked {
                date: p.date,
                at: p.at,
                kind: match p.kind {
                    PunchKind::In => words::request::MANUAL_ENTRY,
                    PunchKind::Out => words::request::MANUAL_EXIT,
                },
                details: clock(p.at),
                status: p.status,
            }),
    );
    // A mission is a pair of punches: its start, and the first end after it with the same answer.
    let mut missions: Vec<&Punch> = e
        .punches
        .iter()
        .filter(|p| p.source == PunchSource::Mission)
        .collect();
    missions.sort_by_key(|p| (p.date, p.at, p.kind == PunchKind::Out));
    while let Some(n) = missions.iter().position(|p| p.kind == PunchKind::In) {
        let start = missions.remove(n);
        let end = missions[n..].iter().position(|p| {
            p.kind == PunchKind::Out && (p.date, p.status) == (start.date, start.status)
        });
        let details = match end {
            Some(k) => hours(start.at, missions.remove(n + k).at),
            None => clock(start.at),
        };
        rows.push(Asked {
            date: start.date,
            at: start.at,
            kind: words::request::MISSION,
            details,
            status: start.status,
        });
    }
    rows.extend(e.overtime.iter().map(|o| Asked {
        date: o.date,
        at: o.start,
        kind: words::request::OVERTIME,
        details: hours(o.start, o.end),
        status: o.status,
    }));
    rows.retain(|r| e.summary.days.iter().any(|d| d.date == r.date));
    rows.sort_by_key(|r| (r.date, r.at));
    rows
}

fn write_requests(sheet: &mut Worksheet, e: &Export) -> Result<()> {
    let sheet = sheet.set_name(REQUESTS).map_err(xl)?;
    write_row(
        sheet,
        0,
        &[
            words::column::DATE,
            words::column::JALALI,
            words::column::DAY,
            words::request::KIND,
            words::request::DETAILS,
            words::request::STATUS,
        ],
        &head_f(),
    )?;
    let mid = words_f().set_align(FormatAlign::Center);
    let rows = requests(e);
    for (i, r) in rows.iter().enumerate() {
        let row = i as u32 + 1;
        write_date(sheet, row, r.date, &mid)?;
        for (c, v) in [
            (3, r.kind),
            (4, r.details.as_str()),
            (5, status_fa(r.status)),
        ] {
            sheet
                .write_string_with_format(row, c, v, &mid)
                .map_err(xl)?;
        }
    }
    if !rows.is_empty() {
        sheet.autofilter(0, 0, rows.len() as u32, 5).map_err(xl)?;
    }
    lay_out(sheet, 0, &[12.0, 12.0, 11.0, 20.0, 18.0, 18.0])
}

/// What the balance counted for each day (`DayEval::figure`, so its last line is the balance) and its
/// running total, in hours, signed as the app shows them (negative = deficit), with a chart of both.
fn write_chart(sheet: &mut Worksheet, summary: &MonthSummary) -> Result<()> {
    let sheet = sheet.set_name(CHART).map_err(xl)?;
    write_row(
        sheet,
        0,
        &[
            words::column::JALALI,
            words::chart::RESULT,
            words::chart::BALANCE,
        ],
        &head_f(),
    )?;
    let mid = words_f().set_align(FormatAlign::Center);
    let hours_f = mid.clone().set_num_format("0.00");
    let mut running = Minutes::ZERO;
    let mut n = 0u32;
    for d in &summary.days {
        let Some(b) = d.figure() else {
            continue;
        };
        n += 1;
        running += b.result;
        sheet
            .write_string_with_format(n, 0, jalali(d.date), &mid)
            .map_err(xl)?;
        for (col, m) in [(1, b.result), (2, running)] {
            // Not `-0`: LibreOffice writes it so.
            let hours = if m == Minutes::ZERO {
                0.0
            } else {
                -f64::from(m.0) / 60.0
            };
            sheet
                .write_number_with_format(n, col, hours, &hours_f)
                .map_err(xl)?;
        }
    }
    lay_out(sheet, 0, &[12.0, 18.0, 18.0])?;
    if n == 0 {
        return Ok(());
    }
    let mut chart = Chart::new(ChartType::Column);
    chart
        .add_series()
        .set_name((CHART, 0, 1))
        .set_categories((CHART, 1, 0, n, 0))
        .set_values((CHART, 1, 1, n, 1));
    let mut line = Chart::new(ChartType::Line);
    line.add_series()
        .set_name((CHART, 0, 2))
        .set_categories((CHART, 1, 0, n, 0))
        .set_values((CHART, 1, 2, n, 2));
    chart.combine(&line);
    chart.title().set_name(words::chart::TITLE);
    // The days run from right to left, their dates clear of the bars under zero.
    chart
        .x_axis()
        .set_reverse()
        .set_label_position(ChartAxisLabelPosition::Low);
    chart.y_axis().set_num_format("0.0");
    chart.legend().set_position(ChartLegendPosition::Bottom);
    chart.set_width(900).set_height(420);
    sheet.insert_chart(1, 4, &chart).map_err(xl)?;
    Ok(())
}

fn write_row(sheet: &mut Worksheet, row: u32, cells: &[&str], format: &Format) -> Result<()> {
    for (c, v) in cells.iter().enumerate() {
        sheet
            .write_string_with_format(row, c as u16, *v, format)
            .map_err(xl)?;
    }
    Ok(())
}

fn text(d: &Data) -> String {
    match d {
        Data::String(s) => s.trim().to_owned(),
        Data::Float(f) => f.to_string(),
        Data::Int(i) => i.to_string(),
        Data::Empty => String::new(),
        other => other.to_string(),
    }
}

/// The `format_version` in a workbook's `_meta` sheet.
pub fn read_format_version(path: &Path) -> Result<u32> {
    let mut wb = open_workbook_auto(path).map_err(xl)?;
    let meta = wb.worksheet_range(META).map_err(|_| IoError::NotShenavar)?;
    if meta.get_value((0, 0)).map(text).as_deref() != Some("format_version") {
        return Err(IoError::NotShenavar);
    }
    let v = match meta.get_value((0, 1)) {
        Some(Data::Float(f)) => *f as u32,
        Some(Data::Int(i)) => *i as u32,
        Some(Data::String(s)) => s.trim().parse().map_err(|_| IoError::NotShenavar)?,
        _ => return Err(IoError::NotShenavar),
    };
    Ok(v)
}

/// Reads the punches' sheet of a Shenavar workbook, of this format or the first one.
pub fn import_punches(path: &Path) -> Result<Vec<Punch>> {
    let version = read_format_version(path)?;
    if version > FORMAT_VERSION {
        return Err(IoError::TooNew(version));
    }
    let mut wb = open_workbook_auto(path).map_err(xl)?;
    let range = wb
        .worksheet_range(PUNCHES)
        .or_else(|_| wb.worksheet_range(PUNCHES_1))
        .map_err(|_| IoError::NotShenavar)?;
    let mut rows = range.rows();
    let header: Vec<String> = rows
        .next()
        .map(|r| r.iter().map(text).collect())
        .unwrap_or_default();
    let col = |now: &str, then: &str| {
        header
            .iter()
            .position(|h| h == now || h == then)
            .ok_or(IoError::NotShenavar)
    };
    let [date_1, time_1, kind_1, status_1, source_1] = PUNCH_HEADERS_1;
    let (date_c, time_c, kind_c, status_c, source_c) = (
        col(words::column::DATE, date_1)?,
        col(words::punch::TIME, time_1)?,
        col(words::punch::KIND, kind_1)?,
        col(words::request::STATUS, status_1)?,
        col(words::punch::SOURCE, source_1)?,
    );
    let mut out = Vec::new();
    for (i, r) in rows.enumerate() {
        let row = i + 2; // 1-based, after the header
        let cell = |c: usize| r.get(c).unwrap_or(&Data::Empty);
        if r.iter().all(|c| text(c).is_empty()) {
            continue;
        }
        let bad = |what: &str, c: usize| IoError::BadRow {
            row,
            msg: format!("bad {what} {:?}", text(cell(c))),
        };
        out.push(Punch {
            date: table::date_cell(cell(date_c))
                .value()
                .ok_or_else(|| bad("date", date_c))?,
            at: table::clock_cell(cell(time_c))
                .value()
                .ok_or_else(|| bad("time", time_c))?,
            kind: match text(cell(kind_c)).as_str() {
                "In" | words::column::ENTRY => PunchKind::In,
                "Out" | words::column::EXIT => PunchKind::Out,
                _ => return Err(bad("kind", kind_c)),
            },
            status: match text(cell(status_c)).as_str() {
                "Approved" | words::status::APPROVED => ApprovalStatus::Approved,
                "Pending" | words::status::PENDING => ApprovalStatus::Pending,
                "Rejected" | words::status::REJECTED => ApprovalStatus::Rejected,
                _ => return Err(bad("status", status_c)),
            },
            source: match text(cell(source_c)).as_str() {
                "Device" | words::source::DEVICE => PunchSource::Device,
                "Manual" | words::source::MANUAL => PunchSource::Manual,
                "Mission" | words::source::MISSION => PunchSource::Mission,
                "Unlisted" | words::source::UNLISTED => PunchSource::Unlisted,
                _ => return Err(bad("source", source_c)),
            },
        });
    }
    Ok(out)
}
