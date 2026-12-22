//! Excel export and import. Every workbook carries a hidden `_meta` sheet with `format_version`;
//! import accepts this version and older ones, and refuses newer ones. `table` reads any
//! workbook's rows (a user's own sheet of times) for the import screen.

use std::path::Path;
use text::excel as words;

use calamine::{Data, Reader, open_workbook_auto};
use domain::{ApprovalStatus, Leave, LeaveKind, Minutes, Punch, PunchKind, PunchSource, Weekday};
use rules::{DayKind, DayOutcome, DayStatus, IncompleteReason, MonthSummary};
use rust_xlsxwriter::{
    Chart, ChartType, ExcelDateTime, Format, FormatAlign, FormatBorder, Formula, Workbook,
    Worksheet,
};

pub mod table;

pub const FORMAT_VERSION: u32 = 1;

const META: &str = "_meta";
const SUMMARY: &str = words::sheet::SUMMARY;
const PUNCHES: &str = "punches";
const REQUESTS: &str = words::sheet::REQUESTS;
const CHART: &str = words::sheet::CHART;
const PUNCH_HEADERS: [&str; 6] = ["jalali", "date", "time", "kind", "status", "source"];

#[derive(Debug, thiserror::Error)]
pub enum IoError {
    #[error("excel: {0}")]
    Excel(String),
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
        DayKind::Telework => text::balance::legend::TELEWORK,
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
    /// Periods start on this day of the Jalali month (1 = the Jalali month): one days sheet each.
    pub period_start_day: u8,
    /// What a full-day leave costs of the quota (`Policy::daily_leave`).
    pub daily_leave: Minutes,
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

pub fn stats(summary: &MonthSummary, counted: &[Punch]) -> Stats {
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
        match d.status {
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
    let bold = Format::new().set_bold();
    if e.sheets.days {
        for (name, days) in period_sheets(e.summary, e.period_start_day) {
            write_days(wb.add_worksheet(), &name, &days, e)?;
        }
    }
    write_summary(wb.add_worksheet(), e, &bold)?;
    if e.sheets.punches {
        write_punches(wb.add_worksheet(), e.punches, &bold)?;
    }
    if e.sheets.requests {
        write_requests(wb.add_worksheet(), e, &bold)?;
    }
    if e.sheets.chart {
        write_chart(wb.add_worksheet(), e.summary, &bold)?;
    }
    let meta = wb.add_worksheet().set_name(META).map_err(xl)?;
    meta.write_string(0, 0, "format_version").map_err(xl)?;
    meta.write_number(0, 1, f64::from(FORMAT_VERSION))
        .map_err(xl)?;
    meta.write_string(1, 0, "generator").map_err(xl)?;
    meta.write_string(1, 1, "shenavar").map_err(xl)?;
    meta.set_hidden(true);
    wb.save(path).map_err(xl)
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
            sheets: Sheets::default(),
            period_start_day: 1,
            daily_leave: rules::Policy::default().daily_leave,
        },
    )
}

fn write_summary(sheet: &mut Worksheet, e: &Export, bold: &Format) -> Result<()> {
    let sheet = sheet.set_name(SUMMARY).map_err(xl)?;
    sheet.set_right_to_left(true);
    let s = stats(e.summary, e.counted);
    sheet
        .write_string_with_format(0, 0, e.title, bold)
        .map_err(xl)?;
    if let (Some(first), Some(last)) = (e.summary.days.first(), e.summary.days.last()) {
        sheet
            .write_string(1, 0, words::summary::RANGE)
            .map_err(xl)?;
        sheet
            .write_string(
                1,
                1,
                text::common::date::Range {
                    from: jalali(first.date),
                    until: jalali(last.date),
                }
                .to_string(),
            )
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
        bold,
    )?;
    let days = |n: usize| words::summary::of_days(n);
    let avg = |m: Option<Minutes>| m.map_or_else(|| "–".to_string(), clock);
    let rows: [(&str, String, Option<Minutes>, String); 11] = [
        (
            words::summary::COUNTED_DAYS,
            s.counted_days.to_string(),
            None,
            String::new(),
        ),
        (
            words::summary::INCOMPLETE_DAYS,
            s.incomplete_days.to_string(),
            None,
            words::summary::INCOMPLETE_NOTE.into(),
        ),
        (
            words::summary::NO_DATA_DAYS,
            s.no_data_days.to_string(),
            None,
            words::summary::NO_DATA_NOTE.into(),
        ),
        (
            words::summary::AVERAGE_ENTRY,
            avg(s.avg_in),
            s.avg_in,
            days(s.in_days),
        ),
        (
            words::summary::AVERAGE_EXIT,
            avg(s.avg_out),
            s.avg_out,
            days(s.out_days),
        ),
        (
            words::summary::PRESENCE,
            span(s.presence),
            Some(s.presence),
            String::new(),
        ),
        (
            words::summary::WORKED,
            span(s.worked),
            Some(s.worked),
            words::summary::WORKED_NOTE.into(),
        ),
        (
            words::summary::DEFICIT,
            span(s.deficit),
            Some(s.deficit),
            String::new(),
        ),
        (
            words::summary::OVERTIME,
            span(s.overtime),
            Some(s.overtime),
            String::new(),
        ),
        (
            words::summary::LEAVE,
            span(s.leave_used),
            Some(s.leave_used),
            String::new(),
        ),
        (
            words::summary::BALANCE,
            signed(s.balance),
            Some(s.balance),
            words::summary::BALANCE_NOTE.into(),
        ),
    ];
    for (i, (label, value, minutes, note)) in rows.iter().enumerate() {
        let row = 4 + i as u32;
        let last = i == rows.len() - 1;
        let f = if last { bold.clone() } else { Format::new() };
        sheet
            .write_string_with_format(row, 0, *label, &f)
            .map_err(xl)?;
        sheet
            .write_string_with_format(row, 1, value, &f)
            .map_err(xl)?;
        if let Some(m) = minutes {
            sheet
                .write_number_with_format(row, 2, f64::from(m.0), &f)
                .map_err(xl)?;
        }
        sheet.write_string(row, 3, note).map_err(xl)?;
    }
    sheet.set_column_width(0, 24).map_err(xl)?;
    sheet.set_column_width(1, 26).map_err(xl)?;
    sheet.set_column_width(3, 40).map_err(xl)?;
    Ok(())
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

/// The days split by period, each with its sheet name: «مهر 1405», or «دوره مهر 1405» for a
/// pay period (named by the month it ends in, as `Date::period` does).
pub fn period_sheets(summary: &MonthSummary, start_day: u8) -> Vec<(String, Vec<rules::DayEval>)> {
    let mut out: Vec<((i32, u8), Vec<rules::DayEval>)> = Vec::new();
    for d in &summary.days {
        let p = d.date.period(start_day);
        match out.last_mut() {
            Some((q, days)) if *q == p => days.push(*d),
            _ => out.push((p, vec![*d])),
        }
    }
    out.into_iter()
        .map(|((y, m), days)| {
            let month = MONTHS[usize::from(m) - 1];
            let name = if start_day > 1 {
                words::period::TitleShort { month, year: y }.to_string()
            } else {
                format!("{month} {y}")
            };
            (name, days)
        })
        .collect()
}

/// The days sheet's columns. «تاریخ» (the Gregorian date) comes before «تاریخ شمسی», and
/// «نوع روز» is the only header with «نوع», so the import screen maps them (`table::suggest`).
const DAY_HEADERS: [&str; 15] = [
    words::column::DATE,
    words::column::JALALI,
    words::column::DAY,
    words::column::DAY_KIND,
    text::calendar::table::column::ENTRY,
    text::calendar::table::column::EXIT,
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
        (true, true) => text::common::missing::ENTRY_AND_EXIT,
        (true, false) => text::common::missing::ENTRY,
        (false, true) => text::common::missing::EXIT,
        (false, false) => reason_fa(IncompleteReason::UnpairedPunch),
    }
}

fn reason_fa(r: IncompleteReason) -> &'static str {
    match r {
        IncompleteReason::NoPunches => words::missing::NO_PUNCHES,
        IncompleteReason::UnpairedPunch => text::common::reason::UNPAIRED_PUNCH,
        IncompleteReason::InvalidLeave => text::common::reason::INVALID_LEAVE,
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
    sheet.set_right_to_left(true);
    let head = Format::new()
        .set_bold()
        .set_background_color(0xDCE6F1)
        .set_border_bottom(FormatBorder::Thin)
        .set_align(FormatAlign::Center)
        .set_text_wrap();
    let base = |fill: Option<u32>| {
        let f = Format::new();
        match fill {
            Some(c) => f.set_background_color(c),
            None => f,
        }
    };
    write_row(sheet, 0, &DAY_HEADERS, &head)?;
    sheet.set_row_height(0, 30).map_err(xl)?;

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
        let fill = match (day.kind, day.status) {
            (DayKind::Holiday, _) => Some(0xEDE4F5),
            (DayKind::Weekend, _) => Some(0xEFEFEF),
            (_, DayStatus::DailyLeave) => Some(0xE3EEFA),
            (_, DayStatus::Done(DayOutcome::Incomplete(_))) => Some(0xFFF4D6),
            _ => None,
        };
        let text = base(fill);
        let date_f = base(fill).set_num_format("yyyy-mm-dd");
        let clock_f = base(fill).set_num_format("hh:mm");
        let span_f = base(fill).set_num_format("[h]:mm");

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
                    sheet.write_number_with_format(row, col, excel_time(m), &span_f)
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
                    LeaveKind::Sick => text::common::whole_day::SICK.into(),
                    LeaveKind::Women => text::common::whole_day::WOMEN.into(),
                    LeaveKind::Unpaid => text::common::whole_day::UNPAID.into(),
                };
                if l.status == ApprovalStatus::Pending {
                    words::leave::waiting(what)
                } else {
                    what
                }
            })
            .collect();
        sheet
            .write_string_with_format(row, 10, leave_text.join(text::common::LIST_COMMA), &text)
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
        match day.status {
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
        let day_punches: Vec<&Punch> = {
            let mut v: Vec<&Punch> = e
                .counted
                .iter()
                .filter(|p| p.date == day.date && p.status != ApprovalStatus::Rejected)
                .collect();
            v.sort_by_key(|p| p.at);
            v
        };
        if off && !day_punches.is_empty() {
            notes.push(words::note::DAY_OFF_WORK.into());
        }
        if day_punches.len() > 2 {
            let listed: Vec<String> = day_punches
                .iter()
                .map(|p| {
                    let kind = if p.kind == PunchKind::In {
                        text::calendar::table::column::ENTRY
                    } else {
                        text::calendar::table::column::EXIT
                    };
                    format!("{kind} {}", clock(p.at))
                })
                .collect();
            notes.push(words::note::punches(listed.join(text::common::LIST_COMMA)));
        }
        if day_punches
            .iter()
            .any(|p| p.status == ApprovalStatus::Pending)
        {
            notes.push(words::note::PUNCH_WAITING.into());
        }
        sheet
            .write_string_with_format(row, 11, notes.join(" · "), &text)
            .map_err(xl)?;
    }

    let last_row = days.len() as u32;
    let total_row = last_row + 1;
    let bold = Format::new().set_bold().set_border_top(FormatBorder::Thin);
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
    let bold = Format::new().set_bold();
    sheet
        .write_string_with_format(total_row + 1, 0, words::summary::BALANCE, &bold)
        .map_err(xl)?;
    sheet
        .write_string_with_format(total_row + 1, 1, signed(balance), &bold)
        .map_err(xl)?;
    sheet
        .write_string(total_row + 1, 2, words::total::BALANCE_NOTE)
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

    sheet.set_freeze_panes(1, 0).map_err(xl)?;
    sheet.autofilter(0, 0, last_row.max(1), 14).map_err(xl)?;
    for (col, width) in [
        (0, 12.0),
        (1, 12.0),
        (2, 10.0),
        (3, 12.0),
        (4, 8.0),
        (5, 8.0),
        (6, 9.0),
        (7, 9.0),
        (8, 9.0),
        (9, 9.0),
        (10, 26.0),
        (11, 44.0),
        (12, 9.0),
        (13, 11.0),
        (14, 11.0),
    ] {
        sheet.set_column_width(col, width).map_err(xl)?;
    }
    Ok(())
}

fn write_punches(sheet: &mut Worksheet, punches: &[Punch], bold: &Format) -> Result<()> {
    let ps = sheet.set_name(PUNCHES).map_err(xl)?;
    write_row(ps, 0, &PUNCH_HEADERS, bold)?;
    for (i, p) in punches.iter().enumerate() {
        let row = i as u32 + 1;
        let cells = [
            jalali(p.date),
            p.date.to_string(),
            clock(p.at),
            format!("{:?}", p.kind),
            format!("{:?}", p.status),
            format!("{:?}", p.source),
        ];
        for (c, v) in cells.iter().enumerate() {
            ps.write_string(row, c as u16, v).map_err(xl)?;
        }
    }
    Ok(())
}

fn write_requests(sheet: &mut Worksheet, e: &Export, bold: &Format) -> Result<()> {
    let sheet = sheet.set_name(REQUESTS).map_err(xl)?;
    sheet.set_right_to_left(true);
    write_row(
        sheet,
        0,
        &[
            words::column::DATE,
            words::request::KIND,
            words::request::DETAILS,
            words::request::STATUS,
        ],
        bold,
    )?;
    let in_range = |d: domain::Date| e.summary.days.iter().any(|x| x.date == d);
    let mut rows: Vec<(domain::Date, Minutes, &str, String, ApprovalStatus)> = e
        .leaves
        .iter()
        .filter(|l| in_range(l.date))
        .map(|l| match l.kind {
            LeaveKind::Hourly { start, end } => (
                l.date,
                start,
                text::day::timeline::legend::HOURLY_LEAVE,
                text::common::date::Range {
                    from: clock(start),
                    until: clock(end),
                }
                .to_string(),
                l.status,
            ),
            LeaveKind::Daily => (
                l.date,
                Minutes::ZERO,
                text::requests::kind::DAILY_LEAVE,
                String::new(),
                l.status,
            ),
            LeaveKind::Sick => (
                l.date,
                Minutes::ZERO,
                text::common::whole_day::SICK,
                String::new(),
                l.status,
            ),
            LeaveKind::Women => (
                l.date,
                Minutes::ZERO,
                text::common::whole_day::WOMEN,
                String::new(),
                l.status,
            ),
            LeaveKind::Unpaid => (
                l.date,
                Minutes::ZERO,
                text::common::leave_name::UNPAID,
                String::new(),
                l.status,
            ),
        })
        .collect();
    rows.extend(
        e.punches
            .iter()
            .filter(|p| p.source == PunchSource::Manual && in_range(p.date))
            .map(|p| {
                let kind = if p.kind == PunchKind::In {
                    text::day::inputs::MANUAL_ENTRY
                } else {
                    text::day::inputs::MANUAL_EXIT
                };
                (p.date, p.at, kind, clock(p.at), p.status)
            }),
    );
    rows.sort_by_key(|r| (r.0, r.1));
    for (i, (date, _, kind, detail, status)) in rows.iter().enumerate() {
        let row = i as u32 + 1;
        sheet.write_string(row, 0, jalali(*date)).map_err(xl)?;
        sheet.write_string(row, 1, *kind).map_err(xl)?;
        sheet.write_string(row, 2, detail).map_err(xl)?;
        sheet.write_string(row, 3, status_fa(*status)).map_err(xl)?;
    }
    sheet.set_column_width(1, 16).map_err(xl)?;
    sheet.set_column_width(2, 16).map_err(xl)?;
    Ok(())
}

/// The complete days' results and the running balance, signed as the app shows them
/// (negative = deficit), with a chart of both.
fn write_chart(sheet: &mut Worksheet, summary: &MonthSummary, bold: &Format) -> Result<()> {
    let sheet = sheet.set_name(CHART).map_err(xl)?;
    sheet.set_right_to_left(true);
    write_row(
        sheet,
        0,
        &[
            words::column::DATE,
            words::chart::RESULT,
            words::chart::BALANCE,
        ],
        bold,
    )?;
    let mut running = 0;
    let mut n = 0u32;
    for d in &summary.days {
        if let DayStatus::Done(DayOutcome::Complete(b)) = d.status {
            n += 1;
            running -= b.result.0;
            sheet.write_string(n, 0, jalali(d.date)).map_err(xl)?;
            sheet
                .write_number(n, 1, f64::from(-b.result.0))
                .map_err(xl)?;
            sheet.write_number(n, 2, f64::from(running)).map_err(xl)?;
        }
    }
    sheet.set_column_width(1, 28).map_err(xl)?;
    sheet.set_column_width(2, 24).map_err(xl)?;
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
    chart.set_width(760).set_height(380);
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

/// Reads the `punches` sheet of a Shenavar workbook.
pub fn import_punches(path: &Path) -> Result<Vec<Punch>> {
    let version = read_format_version(path)?;
    if version > FORMAT_VERSION {
        return Err(IoError::TooNew(version));
    }
    let mut wb = open_workbook_auto(path).map_err(xl)?;
    let range = wb
        .worksheet_range(PUNCHES)
        .map_err(|_| IoError::NotShenavar)?;
    let mut rows = range.rows();
    let header: Vec<String> = rows
        .next()
        .map(|r| r.iter().map(text).collect())
        .unwrap_or_default();
    let col = |name: &str| {
        header
            .iter()
            .position(|h| h == name)
            .ok_or(IoError::NotShenavar)
    };
    let (date_c, time_c, kind_c, status_c, source_c) = (
        col("date")?,
        col("time")?,
        col("kind")?,
        col("status")?,
        col("source")?,
    );

    let mut out = Vec::new();
    for (i, r) in rows.enumerate() {
        let row = i + 2; // 1-based, after the header
        let get = |c: usize| r.get(c).map(text).unwrap_or_default();
        if r.iter().all(|c| text(c).is_empty()) {
            continue;
        }
        let bad = |msg: String| IoError::BadRow { row, msg };
        let date = get(date_c).parse().map_err(bad)?;
        let at =
            parse_clock(&get(time_c)).ok_or_else(|| bad(format!("bad time {:?}", get(time_c))))?;
        let kind = match get(kind_c).as_str() {
            "In" => PunchKind::In,
            "Out" => PunchKind::Out,
            k => return Err(bad(format!("bad kind {k:?}"))),
        };
        let status = match get(status_c).as_str() {
            "Approved" => ApprovalStatus::Approved,
            "Pending" => ApprovalStatus::Pending,
            "Rejected" => ApprovalStatus::Rejected,
            s => return Err(bad(format!("bad status {s:?}"))),
        };
        let source = match get(source_c).as_str() {
            "Device" => PunchSource::Device,
            "Manual" => PunchSource::Manual,
            s => return Err(bad(format!("bad source {s:?}"))),
        };
        out.push(Punch {
            date,
            at,
            kind,
            status,
            source,
        });
    }
    Ok(out)
}

fn parse_clock(s: &str) -> Option<Minutes> {
    let (h, m) = s.split_once(':')?;
    let (h, m): (i32, i32) = (h.parse().ok()?, m.parse().ok()?);
    ((0..24).contains(&h) && (0..60).contains(&m)).then(|| Minutes::hm(h, m))
}
