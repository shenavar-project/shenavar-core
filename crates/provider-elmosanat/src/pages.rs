//! Typed readers for each page. Pure functions over HTML; no I/O.

use domain::{Date, Minutes, PunchKind};

// The data these readers fill is neutral, shared with the other adapter (`provider::system`).
pub use provider::{CalendarDay, DayWork, Home, LeaveBalance, OvertimeRequest, Profile};

use crate::html::{
    grid_headers, grid_rows, has_control, labeled_cells, leaf_cells, selected_row, text_by_id,
};
use crate::wire::{self, class, col, grid, id, label, same_label};

fn opt<T>(s: &str, parse: impl Fn(&str) -> Result<T, String>) -> Result<Option<T>, String> {
    if s.is_empty() {
        Ok(None)
    } else {
        parse(s).map(Some)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReportKind {
    In,
    Out,
    HourlyLeave,
    DailyLeave,
    /// Anything else the report may list (missions, …), kept as the server wrote it.
    Other(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProcessState {
    /// «انتقال داده شده»: processed.
    Transferred,
    /// «تخليه قبل از انتقال»: read from the device, not processed (shown as unapproved).
    NotTransferred,
    Other,
}

/// One row of `PUNCH_REPORT`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReportRow {
    pub date: Date,
    pub kind: ReportKind,
    /// In time, or the start of a leave.
    pub start: Option<Minutes>,
    /// Out time, or the end of a leave.
    pub end: Option<Minutes>,
    /// Last day of a multi-day leave; the out date of a punch.
    pub end_date: Option<Date>,
    pub state: ProcessState,
}

impl ReportRow {
    /// The punch this row records, if it is one: `(kind, clock time)`.
    pub fn punch(&self) -> Option<(PunchKind, Minutes)> {
        match self.kind {
            ReportKind::In => Some((PunchKind::In, self.start?)),
            ReportKind::Out => Some((PunchKind::Out, self.end?)),
            _ => None,
        }
    }
}

pub fn punch_report(page: &str) -> Result<Vec<ReportRow>, String> {
    use col::report as c;
    grid_rows(page, grid::PUNCH_REPORT, c::LEN)?
        .into_iter()
        .map(|r| {
            let k = &r[c::KIND];
            let kind = if same_label(k, label::IN) {
                ReportKind::In
            } else if same_label(k, label::OUT) {
                ReportKind::Out
            } else if same_label(k, label::HOURLY_LEAVE) {
                ReportKind::HourlyLeave
            } else if same_label(k, label::DAILY_LEAVE) {
                ReportKind::DailyLeave
            } else {
                ReportKind::Other(k.clone())
            };
            let s = &r[c::STATUS];
            let state = if same_label(s, label::TRANSFERRED) {
                ProcessState::Transferred
            } else if same_label(s, label::NOT_TRANSFERRED) {
                ProcessState::NotTransferred
            } else {
                ProcessState::Other
            };
            let row = ReportRow {
                date: wire::parse_jalali(&r[c::DATE])?,
                kind,
                start: opt(&r[c::START_TIME], wire::parse_clock)?,
                end: opt(&r[c::END_TIME], wire::parse_clock)?,
                end_date: opt(&r[c::END_DATE], wire::parse_jalali)?,
                state,
            };
            if matches!(row.kind, ReportKind::In | ReportKind::Out) && row.punch().is_none() {
                return Err(format!("punch row without a time on {}", r[c::DATE]));
            }
            Ok(row)
        })
        .collect()
}

/// One row of `PUNCH_REQUESTS`: a manual punch someone asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PunchRequest {
    pub id: String,
    pub date: Date,
    pub at: Minutes,
    pub kind: PunchKind,
}

pub fn punch_requests(page: &str) -> Result<Vec<PunchRequest>, String> {
    use col::punch_requests as c;
    grid_rows(page, grid::PUNCH_REQUESTS, c::LEN)?
        .into_iter()
        .map(|r| {
            let d = &r[c::DIRECTION];
            let kind = if same_label(d, label::IN) {
                PunchKind::In
            } else if same_label(d, label::OUT) {
                PunchKind::Out
            } else {
                return Err(format!("unknown direction {d:?}"));
            };
            Ok(PunchRequest {
                id: r[c::ID].clone(),
                date: wire::parse_jalali(&r[c::DATE])?,
                at: wire::parse_clock(&r[c::TIME])?,
                kind,
            })
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LeaveType {
    /// «استحقاقي ساعتي».
    Hourly,
    /// «استحقاقي روزانه».
    Daily,
    /// «استعلاجي» (sick leave, whole days).
    Sick,
    /// «استعلاجي خانم ها» (the women's day off, whole days).
    Women,
    Other(String),
}

/// One row of `LEAVES`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeaveRequest {
    /// «شماره برگه».
    pub id: String,
    pub kind: LeaveType,
    pub start_date: Date,
    pub start_time: Option<Minutes>,
    pub end_date: Date,
    pub end_time: Option<Minutes>,
}

pub fn leave_requests(page: &str) -> Result<Vec<LeaveRequest>, String> {
    use col::leaves as c;
    grid_rows(page, grid::LEAVES, c::LEN)?
        .into_iter()
        .map(|r| {
            let k = &r[c::KIND];
            let kind = if same_label(k, label::LEAVE_HOURLY) {
                LeaveType::Hourly
            } else if same_label(k, label::LEAVE_DAILY) {
                LeaveType::Daily
            } else if same_label(k, label::LEAVE_WOMEN) {
                LeaveType::Women
            } else if same_label(k, label::LEAVE_SICK) {
                LeaveType::Sick
            } else {
                LeaveType::Other(k.clone())
            };
            Ok(LeaveRequest {
                id: r[c::ID].clone(),
                kind,
                start_date: wire::parse_jalali(&r[c::START_DATE])?,
                start_time: opt(&r[c::START_TIME], wire::parse_clock)?,
                end_date: wire::parse_jalali(&r[c::END_DATE])?,
                end_time: opt(&r[c::END_TIME], wire::parse_clock)?,
            })
        })
        .collect()
}

/// The `OVERTIME` grid. No data row was ever captured, so each cell is found by its column's
/// header; a row that doesn't fit the headers is an error, never a guess.
pub fn overtime_requests(page: &str) -> Result<Vec<OvertimeRequest>, String> {
    let headers = grid_headers(page, grid::OVERTIME)?;
    let at = |name: &str| {
        headers
            .iter()
            .position(|h| same_label(h, name))
            .ok_or_else(|| format!("overtime grid: no column {name:?}"))
    };
    let (id, date, start, end) = (
        at(label::COL_ID)?,
        at(label::COL_START_DATE)?,
        at(label::COL_START_TIME)?,
        at(label::COL_END_TIME)?,
    );
    grid_rows(page, grid::OVERTIME, headers.len())?
        .into_iter()
        .map(|r| {
            Ok(OvertimeRequest {
                id: r[id].clone(),
                date: wire::parse_jalali(&r[date])?,
                start: wire::parse_clock(&r[start])?,
                end: wire::parse_clock(&r[end])?,
            })
        })
        .collect()
}

pub fn day_work(page: &str) -> Result<Vec<DayWork>, String> {
    use col::day_work as c;
    grid_rows(page, grid::DAY_WORK, c::LEN)?
        .into_iter()
        .map(|r| {
            Ok(DayWork {
                date: wire::parse_jalali(&r[c::DATE])?,
                presence: wire::parse_span(&r[c::PRESENCE])?,
                mission: wire::parse_span(&r[c::MISSION])?,
                leave: wire::parse_span(&r[c::LEAVE])?,
                overtime: wire::parse_span(&r[c::OVERTIME])?,
                deficit: wire::parse_span(&r[c::DEFICIT])?,
            })
        })
        .collect()
}

pub fn work_calendar(page: &str) -> Result<Vec<CalendarDay>, String> {
    use col::calendar as c;
    grid_rows(page, grid::WORK_CALENDAR, c::LEN)?
        .into_iter()
        .map(|r| {
            let s = &r[c::STATUS];
            let workday = if same_label(s, label::WORKDAY) {
                true
            } else if same_label(s, label::HOLIDAY) {
                false
            } else {
                return Err(format!("unknown calendar status {s:?}"));
            };
            Ok(CalendarDay {
                date: wire::parse_jalali(&r[c::DATE])?,
                workday,
            })
        })
        .collect()
}

pub fn leave_balance(page: &str) -> Result<LeaveBalance, String> {
    let get = |which| {
        let t = text_by_id(page, which).ok_or_else(|| format!("{which} not found"))?;
        wire::parse_span(&t)
    };
    Ok(LeaveBalance {
        to_end_of_last_period: get(id::BALANCE_TO_PERIOD)?,
        to_end_of_year: get(id::BALANCE_TO_YEAR)?,
    })
}

/// The signed-in user's name from the page header.
/// An archive after a row click: the selected row's request id, what its details panel shows,
/// and whether «حذف برگه» is offered.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Selected {
    pub id: Option<String>,
    /// A punch request's panel: its date, time and direction.
    pub date: Option<Date>,
    pub at: Option<Minutes>,
    pub kind: Option<PunchKind>,
    /// A leave's panel: its request number.
    pub page_no: Option<String>,
    pub can_delete: bool,
}

/// `PUNCH_REQUESTS` after a row click.
pub fn selected_punch_request(page: &str) -> Selected {
    let row = selected_row(page, grid::PUNCH_REQUESTS);
    let text = |id| text_by_id(page, id).map(|t| wire::normalize(&t));
    let direction = text(id::PANEL_DIRECTION);
    Selected {
        id: row.and_then(|r| r.get(col::punch_requests::ID).cloned()),
        date: text(id::PANEL_DATE).and_then(|d| wire::parse_jalali(&d).ok()),
        at: text(id::PANEL_TIME).and_then(|t| wire::parse_clock(&t).ok()),
        kind: direction.and_then(|d| {
            if same_label(&d, label::IN) {
                Some(PunchKind::In)
            } else if same_label(&d, label::OUT) {
                Some(PunchKind::Out)
            } else {
                None
            }
        }),
        page_no: None,
        can_delete: has_control(page, wire::button::DELETE),
    }
}

/// `LEAVE_LIST` after a row click.
pub fn selected_leave(page: &str) -> Selected {
    let row = selected_row(page, grid::LEAVES);
    Selected {
        id: row.and_then(|r| r.get(col::leaves::ID).cloned()),
        page_no: text_by_id(page, id::PANEL_PAGE_NO).map(|t| wire::normalize(&t)),
        can_delete: has_control(page, wire::button::DELETE),
        ..Selected::default()
    }
}

/// Where «چاپ» on the period detail page leads (`id::PRINT_LINK`'s `href`, entities decoded), as
/// written: relative to the detail page.
pub fn print_link(page: &str) -> Option<String> {
    let doc = scraper::Html::parse_document(page);
    let sel = scraper::Selector::parse(&format!("a#{}", id::PRINT_LINK)).ok()?;
    let href = doc.select(&sel).next()?.value().attr("href")?.trim();
    (!href.is_empty()).then(|| href.to_owned())
}

/// The viewer's id for the report on the period report page (`"clientGuid":"<hex>"` in its script),
/// which the export names.
pub fn report_guid(page: &str) -> Result<String, String> {
    let at = page
        .find(wire::report::GUID_KEY)
        .ok_or("the report page names no clientGuid")?;
    let rest = &page[at + wire::report::GUID_KEY.len()..];
    let guid: String = rest
        .chars()
        .take_while(char::is_ascii_alphanumeric)
        .collect();
    if guid.len() < 8 || !rest[guid.len()..].starts_with('"') {
        return Err(format!(
            "the report page's clientGuid looks wrong: {guid:?}"
        ));
    }
    Ok(guid)
}

pub fn full_name(page: &str) -> Option<String> {
    text_by_id(page, id::FULL_NAME).filter(|n| !n.is_empty())
}

pub fn home(page: &str) -> Result<Home, String> {
    let cells = labeled_cells(page, class::LABEL);
    if !cells
        .iter()
        .any(|(l, _)| same_label(l, label::PROFILE_PERSONNEL_NO))
    {
        return Err("profile table not found".into());
    }
    let get = |which: &str| {
        cells
            .iter()
            .find(|(l, _)| same_label(l, which))
            .map(|(_, v)| v.clone())
            .filter(|v| !v.is_empty())
    };
    let profile = Profile {
        full_name: get(label::PROFILE_NAME),
        personnel_no: get(label::PROFILE_PERSONNEL_NO),
        birth_date: opt(
            &get(label::PROFILE_BIRTH_DATE).unwrap_or_default(),
            wire::parse_jalali,
        )?,
        part: get(label::PROFILE_PART),
        work_group: get(label::PROFILE_WORK_GROUP),
        // The old page has no job position, phone or e-mail.
        ..Profile::default()
    };
    let before = wire::normalize(label::BIRTHDAY_BEFORE);
    let after = wire::normalize(label::BIRTHDAY_AFTER);
    let mut birthdays = Vec::new();
    for cell in leaf_cells(page, class::VALUE) {
        for part in cell.split(before.as_str()).skip(1) {
            let name = part.split(after.as_str()).next().unwrap_or_default().trim();
            if !name.is_empty() && !birthdays.iter().any(|b| b == name) {
                birthdays.push(name.to_owned());
            }
        }
    }
    Ok(Home {
        profile,
        birthdays,
        occasions: Vec::new(),
    })
}
