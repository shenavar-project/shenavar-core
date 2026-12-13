//! From the new system's answers to what Shenavar's rules read. Pure functions, no I/O.
//!
//! Approved requests are read from «کارکرد» (the daily results) rather than from the request
//! archives: an admin may change or remove an invalid request, and «کارکرد» is what the system
//! actually counts. Nothing here guesses: a punch without its time or direction is `Malformed`.

use domain::{
    ApprovalStatus, Date, DateRange, Leave, LeaveKind, Minutes, Punch, PunchKind, PunchSource,
};
use provider::{
    CalendarDay, DayWork, Home, LeaveBalance, LeaveSort, OvertimeRequest, Profile, ProviderError,
};

use crate::json::{
    ArchiveRow, DayRow, ExtraWorkRow, IoRange, LeaveRow, MissionRow, MissionType, RemainVacation,
    UserProfile, VacationType,
};
use crate::wire::{clock_text, jalali_text, parse_jalali, parse_span};

fn malformed(what: impl Into<String>) -> ProviderError {
    ProviderError::Malformed(what.into())
}

/// `"8:38"` as minutes; empty is zero.
fn span(text: &str) -> Result<Minutes, ProviderError> {
    parse_span(text)
        .map(|m| Minutes(m.unwrap_or(0)))
        .map_err(malformed)
}

fn date_of(text: &str) -> Result<Date, ProviderError> {
    parse_jalali(text).ok_or_else(|| malformed(format!("not a date: {text:?}")))
}

/// The request statuses' numbers (`Shared/GetRequestStatuses`, also on a punch's
/// `AcceptanceState`): 2 approved; 3 and 7 rejected; every other one (or none) is still open, so
/// it counts as pending. 8 (suspended) is an open question and stays pending.
pub fn approval(state: Option<i64>) -> ApprovalStatus {
    match state {
        Some(2) => ApprovalStatus::Approved,
        Some(3 | 7) => ApprovalStatus::Rejected,
        _ => ApprovalStatus::Pending,
    }
}

/// Every punch of the days in `rows` that falls in `range`. A punch is only ever read whole:
/// without its date, time or direction the answer is refused, so one never goes missing quietly.
pub fn punches_of(rows: &[DayRow], range: DateRange) -> Result<Vec<Punch>, ProviderError> {
    let mut out = Vec::new();
    for row in rows {
        for io in &row.io {
            let (Some(d), Some(t), Some(k)) = (&io.date, &io.time, io.kind) else {
                return Err(malformed(format!(
                    "a punch of {} lacks its date, time or direction",
                    row.day
                )));
            };
            let date = date_of(d)?;
            if !range.contains(date) {
                continue;
            }
            let at = parse_span(t)
                .map_err(malformed)?
                .map(Minutes)
                .ok_or_else(|| malformed(format!("a punch of {} has no time", row.day)))?;
            let kind = match k {
                1 => PunchKind::In,
                2 => PunchKind::Out,
                other => return Err(malformed(format!("punch direction {other}"))),
            };
            out.push(Punch {
                date,
                at,
                kind,
                status: approval(io.state),
                // 0 is the device («ساعت»); anything else was entered by hand.
                source: if io.source.unwrap_or(0) == 0 {
                    PunchSource::Device
                } else {
                    PunchSource::Manual
                },
            });
        }
    }
    out.sort_by_key(|p| (p.date, p.at));
    Ok(out)
}

/// The body of a manual punch request, as the «+» of «تردد و کارکرد» sends it (recorded from the
/// user's own filing, 1405/08/27; `fixtures/elmosanat-es-json/write/RegisterIo.AddIo.json`).
/// `PersistBy` and the one `Employees` entry are the employee's `BusinessPartnerId` as a string.
/// The form's `Description` starts as an empty string (never `null`) and is free text, but
/// **`RequestReason` may not be empty: the real server refused an empty one** («علت درخواست نمی
/// تواند خالی باشد», 1405/08/27), so the caller always gives one. There are never coordinates:
/// those belong to the GPS check-in, which the hard rules forbid. `note` is the description.
pub fn add_io_body(
    employee_id: i64,
    date: Date,
    at: Minutes,
    kind: PunchKind,
    reason: &str,
    note: &str,
) -> serde_json::Value {
    let id = employee_id.to_string();
    serde_json::json!({
        "DateTime": clock_text(date, at),
        "Type": match kind { PunchKind::In => 1, PunchKind::Out => 2 },
        "PersistBy": id,
        "PersistByMe": true,
        "useCurrentDateTime": false,
        "hasMobile": false,
        "RequestReason": reason,
        "Description": note,
        "Employees": [{ "key": id, "value": id, "text": id }],
    })
}

// ---- Leave types and leave requests

/// A leave type as the new system files it: what its form sends (`id`, `hourly`, `quota`,
/// `name`) and how Shenavar counts it (`sort`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EsLeaveType {
    /// `VacationId`.
    pub id: i64,
    pub name: String,
    /// `VacationKind` 0 (hours) rather than 1 (whole days).
    pub hourly: bool,
    /// `VacationTypeId`: the quota it draws on.
    pub quota: i64,
    pub sort: LeaveSort,
}

impl EsLeaveType {
    pub fn public(&self) -> provider::LeaveType {
        provider::LeaveType {
            sort: self.sort,
            name: self.name.clone(),
        }
    }
}

/// A name folded for matching: Arabic ي/ك as Persian, no half-spaces.
fn folded(name: &str) -> String {
    name.chars()
        .filter(|c| *c != '\u{200c}')
        .map(|c| match c {
            'ي' => 'ی',
            'ك' => 'ک',
            c => c,
        })
        .collect()
}

/// How Shenavar counts a type, from its kind and name: hours of entitled leave; whole days
/// «بدون حقوق» (unpaid, sick or not), «بانوان»/«خانم» (the women's day), «استعلاجی» (paid sick),
/// or entitled («استحقاقی», or drawing on the hourly entitled type's quota). Anything else (a
/// marriage leave, hourly sick leave) is `None`: left out, never folded into another.
fn leave_sort(t: &VacationType, hourly_quota: Option<i64>) -> Option<LeaveSort> {
    let name = folded(&t.name);
    match t.kind {
        Some(0) if name.contains("استحقاقی") => Some(LeaveSort::Hourly),
        Some(1) if name.contains("بدونحقوق") || name.contains("بدون حقوق") => {
            Some(if name.contains("استعلاجی") {
                LeaveSort::UnpaidSick
            } else {
                LeaveSort::Unpaid
            })
        }
        Some(1) if name.contains("بانوان") || name.contains("خانم") => {
            Some(LeaveSort::Women)
        }
        Some(1) if name.contains("استعلاجی") => Some(LeaveSort::Sick),
        Some(1) if name.contains("استحقاقی") || (t.quota.is_some() && t.quota == hourly_quota) => {
            Some(LeaveSort::Daily)
        }
        _ => None,
    }
}

/// The types the employee may file, in the system's order, each counted (`leave_sort`); one
/// per sort (the first), and none that can't be placed.
pub fn leave_types_of(rows: &[VacationType]) -> Vec<EsLeaveType> {
    let hourly_quota = rows
        .iter()
        .find(|t| t.kind == Some(0) && folded(&t.name).contains("استحقاقی"))
        .and_then(|t| t.quota);
    let mut out: Vec<EsLeaveType> = Vec::new();
    for t in rows {
        let Some(sort) = leave_sort(t, hourly_quota) else {
            tracing::info!(id = t.id, name = %t.name, "a leave type Shenavar doesn't file; left out");
            continue;
        };
        if out.iter().any(|o| o.sort == sort) {
            tracing::info!(id = t.id, name = %t.name, ?sort, "a second leave type of one sort; left out");
            continue;
        }
        out.push(EsLeaveType {
            id: t.id,
            name: t.name.clone(),
            hourly: t.kind == Some(0),
            quota: t.quota.unwrap_or(t.id),
            sort,
        });
    }
    out
}

/// The types as the system listed them on 1405/08/23 (`fixtures/elmosanat-es-json/`), used
/// until its own list is read.
pub fn builtin_leave_types() -> Vec<EsLeaveType> {
    let t = |id, name: &str, kind, quota| VacationType {
        id,
        name: name.into(),
        kind: Some(kind),
        quota: Some(quota),
    };
    leave_types_of(&[
        t(10002, "مرخصی استحقاقی ساعتی", 0, 10002),
        t(10006, "مرخصی استعلاجی روزانه بدون حقوق", 1, 10006),
        t(10007, "مرخصی بدون حقوق روزانه", 1, 10007),
        t(10004, "مرخصی استعلاجی روزلنه با حقوق", 1, 10004),
        t(10003, "مرخصی استحقاقی روزانه", 1, 10002),
        t(10005, "مرخصی بانوان روزانه", 1, 10005),
    ])
}

fn hm(m: Minutes) -> String {
    format!("{:02}:{:02}", m.0 / 60, m.0 % 60)
}

/// The body of a leave request, as the «+» → مرخصی form of «تردد و کارکرد» sends it. **Read from
/// the site's code, never watched being sent**; where the code leaves it open it follows the
/// captured `AddIo` of the same screen (`add_io_body`): `PersistBy` and the one `Employees` entry
/// are the employee's id as a string. Days `yyyy/mm/dd` (ASCII); `times` (`HH:MM`) only for an
/// hourly type, `null` for whole days. `reason` may not be empty (the caller gives one); `note`
/// is the description. No attachment and no substitute (the types need neither).
pub fn add_vacation_body(
    employee_id: i64,
    t: &EsLeaveType,
    days: DateRange,
    times: Option<(Minutes, Minutes)>,
    reason: &str,
    note: &str,
) -> serde_json::Value {
    let id = employee_id.to_string();
    serde_json::json!({
        "VacationId": t.id,
        "VacationKind": if t.hourly { 0 } else { 1 },
        "VacationTypeId": t.quota,
        "VacationName": t.name,
        "BeginDate": jalali_text(days.start),
        "EndDate": jalali_text(days.end),
        "BeginTime": times.map(|(a, _)| hm(a)),
        "EndTime": times.map(|(_, b)| hm(b)),
        "RequestReason": reason,
        "Description": note,
        "AlternateVacationJobPositionId": null,
        "PersistBy": id,
        "PersistByMe": true,
        "Employees": [{ "key": id, "value": id, "text": id }],
        "AttachedFiles": [],
    })
}

/// The body of the «درخواست ها» edit dialog for a pending leave (chunk 2876 of the site, build
/// 20260817100848): the same leave, changed in place. `Id` is the request's
/// `VacationRegistraionId` (else the grid's `Id`); a whole day's times are `"00:00"`, never null;
/// `RequestDate` is today. `reason` may not be empty; `note` is the description.
#[allow(clippy::too_many_arguments)]
pub fn modify_vacation_body(
    employee_id: i64,
    row: &LeaveRow,
    t: &EsLeaveType,
    days: DateRange,
    times: Option<(Minutes, Minutes)>,
    reason: &str,
    note: &str,
    today: Date,
) -> serde_json::Value {
    let id = row.registration_id.or(row.id).unwrap_or(0);
    serde_json::json!({
        "Id": id,
        "GroupGuid": row.group_guid,
        "RegionId": 0,
        "Group": false,
        "EmployeeId": employee_id,
        "EmployeeIds": null,
        "RemoveAttechedPicture": true,
        "VacationRegistrationId": 0,
        "AttachedPictureContentType": "jpg",
        "VacationId": t.id,
        "VacationKind": if t.hourly { 0 } else { 1 },
        "VacationTypeId": t.quota,
        "BeginDate": jalali_text(days.start),
        "EndDate": jalali_text(days.end),
        "BeginTime": times.map_or_else(|| "00:00".into(), |(a, _)| hm(a)),
        "EndTime": times.map_or_else(|| "00:00".into(), |(_, b)| hm(b)),
        "RequestDate": jalali_text(today),
        "RequestReason": reason,
        "Description": note,
        "DontConfirmReq": false,
    })
}

/// The body deleting a request, as the «درخواست ها» screen's delete dialog sends it for every
/// kind (`{"Id": <row.Id>}`).
pub fn remove_body(id: i64) -> serde_json::Value {
    serde_json::json!({ "Id": id })
}

/// What a leave archive row asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeaveAsk {
    pub id: i64,
    pub sort: LeaveSort,
    pub days: DateRange,
    /// An hourly leave's times, when the row has them.
    pub times: Option<(Minutes, Minutes)>,
    pub status: ApprovalStatus,
}

/// The first day and the first `H:MM` in a text such as «1405/08/27 14:00».
fn day_and_time(text: &str) -> (Option<Date>, Option<Minutes>) {
    let mut date = None;
    let mut time = None;
    for word in text.split(|c: char| c.is_whitespace() || c == ',' || c == '-') {
        if date.is_none()
            && let Some(d) = parse_jalali(word)
        {
            date = Some(d);
        } else if time.is_none()
            && word.contains(':')
            && let Ok(Some(m)) = parse_span(without_seconds(word))
            && m < 24 * 60
        {
            time = Some(Minutes(m));
        }
    }
    (date, time)
}

/// «17:00:00» as «17:00»; anything else as it is.
fn without_seconds(word: &str) -> &str {
    match word.match_indices(':').nth(1) {
        Some((i, _)) => &word[..i],
        None => word,
    }
}

fn clock_of(text: &str) -> Option<Minutes> {
    match parse_span(text) {
        Ok(Some(m)) if m < 24 * 60 => Some(Minutes(m)),
        _ => None,
    }
}

/// What a leave archive row asks for, by whichever of its names the row carries
/// (`json::LeaveRow`): the type by id, else by name; the days from the grid's localized texts,
/// else the dialog's; times from `BeginTime`/`EndTime`, else beside the day. A row without an id,
/// a known type or a first day is refused, never guessed.
pub fn leave_request_of(row: &LeaveRow, types: &[EsLeaveType]) -> Result<LeaveAsk, ProviderError> {
    let id = row
        .id
        .or(row.registration_id)
        .ok_or_else(|| malformed("a leave request has no id"))?;
    let name = folded(row.name.trim());
    let t = types
        .iter()
        .find(|t| Some(t.id) == row.type_id)
        .or_else(|| {
            types
                .iter()
                .find(|t| !name.is_empty() && folded(&t.name) == name)
        })
        .ok_or_else(|| malformed(format!("leave request {id}: a type Shenavar doesn't know")))?;
    let pick = |a: &str, b: &str| {
        if a.trim().is_empty() {
            b.to_string()
        } else {
            a.to_string()
        }
    };
    let (start, start_t) = day_and_time(&pick(&row.begin_text, &row.begin_date));
    let (end, end_t) = day_and_time(&pick(&row.end_text, &row.end_date));
    let start = start.ok_or_else(|| malformed(format!("leave request {id} has no first day")))?;
    let end = end.unwrap_or(start).max(start);
    let times = if t.hourly {
        clock_of(&row.begin_time)
            .or(start_t)
            .zip(clock_of(&row.end_time).or(end_t))
            .filter(|(a, b)| a < b)
    } else {
        None
    };
    Ok(LeaveAsk {
        id,
        sort: t.sort,
        days: DateRange { start, end },
        times,
        status: approval(row.state),
    })
}

/// Whether the leave archive can tell a leave already filed, before one is sent: every row reads
/// (`leave_request_of`), and, for an hourly leave, no hourly row of that day lacks its times.
/// The real rows have never been seen, so a row named some other way might be this very leave:
/// then nothing is sent (`Err` says why) rather than risk filing it twice.
pub fn leave_archive_readable(
    rows: &[LeaveRow],
    types: &[EsLeaveType],
    sort: LeaveSort,
    days: DateRange,
) -> Result<(), String> {
    for row in rows {
        let r = leave_request_of(row, types)
            .map_err(|e| format!("a leave request in the archive couldn't be read ({e})"))?;
        if sort == LeaveSort::Hourly
            && r.sort == LeaveSort::Hourly
            && r.times.is_none()
            && r.days.start == days.start
        {
            return Err(format!(
                "hourly leave request {} of that day has no times to compare",
                r.id
            ));
        }
    }
    Ok(())
}

/// Whether `row` asks for exactly this leave (a row that can't be read doesn't). An hourly row
/// without times matches no hourly request.
pub fn is_leave_request_for(
    row: &LeaveRow,
    types: &[EsLeaveType],
    sort: LeaveSort,
    days: DateRange,
    times: Option<(Minutes, Minutes)>,
) -> bool {
    leave_request_of(row, types).is_ok_and(|r| r.sort == sort && r.days == days && r.times == times)
}

/// The leave archive's requests that are still open or were refused, as leaves in `range`
/// (approved ones come from «کارکرد»): a whole-day one gives one leave per day (ids suffixed
/// `@day` when it spans several, as the old adapter does), an hourly one its interval; an hourly
/// row without times, or a row that can't be read, is left out with a warning.
pub fn open_leaves_of(rows: &[LeaveRow], types: &[EsLeaveType], range: DateRange) -> Vec<Leave> {
    let mut out = Vec::new();
    for row in rows {
        let r = match leave_request_of(row, types) {
            Ok(r) => r,
            Err(e) => {
                tracing::warn!(error = %e, "a leave request wasn't understood; left out");
                continue;
            }
        };
        if r.status == ApprovalStatus::Approved {
            continue;
        }
        if r.sort == LeaveSort::Hourly {
            let Some((start, end)) = r.times else {
                tracing::warn!(
                    id = r.id,
                    "an hourly leave request without its times; left out"
                );
                continue;
            };
            if range.contains(r.days.start) {
                out.push(Leave {
                    id: r.id.to_string(),
                    date: r.days.start,
                    kind: LeaveKind::Hourly { start, end },
                    status: r.status,
                });
            }
            continue;
        }
        let many = r.days.start != r.days.end;
        for d in r.days.days().filter(|d| range.contains(*d)) {
            out.push(Leave {
                id: if many {
                    format!("{}@{}", r.id, jalali_text(d))
                } else {
                    r.id.to_string()
                },
                date: d,
                kind: r.sort.kind(Minutes::ZERO, Minutes::ZERO),
                status: r.status,
            });
        }
    }
    out.sort_by(|a, b| (a.date, &a.id).cmp(&(b.date, &b.id)));
    out
}

/// The kind of each whole-day leave «کارکرد» gave (`leaves_of`: only its minutes, so it reads as
/// the daily leave): an approved archive row of a whole-day type that covers the day names it, so
/// a women's day, sick or unpaid leave counts as one (no quota) and shows its name. A day no
/// approved row covers stays the daily leave (filed before the archive's window, or entered by
/// the office). The id stays «کارکرد»'s, and a pending or unreadable row changes nothing.
pub fn name_whole_day_leaves(leaves: &mut [Leave], rows: &[LeaveRow], types: &[EsLeaveType]) {
    let approved: Vec<LeaveAsk> = rows
        .iter()
        .filter_map(|r| leave_request_of(r, types).ok())
        .filter(|r| r.status == ApprovalStatus::Approved && r.sort != LeaveSort::Hourly)
        .collect();
    for l in leaves
        .iter_mut()
        .filter(|l| l.kind == LeaveKind::Daily && l.id.starts_with("es:"))
    {
        if let Some(r) = approved.iter().find(|r| r.days.contains(l.date)) {
            l.kind = r.sort.kind(Minutes::ZERO, Minutes::ZERO);
        }
    }
}

/// The approved hourly leaves of the archive in `range`, with their times. «کارکرد» has a day's
/// leave minutes but not when they were (`leaves_of` leaves hours out), so an hourly leave filed
/// and approved on the system's own site would count nowhere. «کارکرد» still decides whether it
/// stands: a day it calculated with no leave keeps none (an admin may have removed it; logged),
/// a day it hasn't calculated or doesn't have takes it, as a pending one does.
pub fn approved_hourly_leaves_of(
    rows: &[LeaveRow],
    types: &[EsLeaveType],
    days: &[&DayRow],
    range: DateRange,
) -> Vec<Leave> {
    let mut out = Vec::new();
    for row in rows {
        let Ok(r) = leave_request_of(row, types) else {
            continue;
        };
        if r.status != ApprovalStatus::Approved || r.sort != LeaveSort::Hourly {
            continue;
        }
        let Some((start, end)) = r.times else {
            continue;
        };
        let date = r.days.start;
        if !range.contains(date) {
            continue;
        }
        let day = days
            .iter()
            .find(|d| date_of(&d.day).is_ok_and(|d| d == date));
        let removed = day.is_some_and(|d| {
            d.calculated == Some(1) && span(&d.vacation).unwrap_or(Minutes::ZERO) <= Minutes::ZERO
        });
        if removed {
            tracing::info!(id = r.id, day = %jalali_text(date), "an approved hourly leave «کارکرد» doesn't count; left out");
            continue;
        }
        out.push(Leave {
            id: r.id.to_string(),
            date,
            kind: LeaveKind::Hourly { start, end },
            status: ApprovalStatus::Approved,
        });
    }
    out.sort_by(|a, b| (a.date, &a.id).cmp(&(b.date, &b.id)));
    out
}

/// What an archive row asks for: the day, time and direction (`LocalizedFinalRecordIOTypeInText`
/// is «ورود» or «خروج»), or why the row can't be read.
pub fn request_of(row: &ArchiveRow) -> Result<(Date, Minutes, PunchKind), ProviderError> {
    let date = date_of(&row.date)?;
    let at = parse_span(&row.time)
        .map_err(malformed)?
        .map(Minutes)
        .ok_or_else(|| malformed(format!("request {} has no time", row.id)))?;
    let kind = match row.kind.trim() {
        "ورود" => PunchKind::In,
        "خروج" => PunchKind::Out,
        other => return Err(malformed(format!("request direction {other:?}"))),
    };
    Ok((date, at, kind))
}

/// Whether `row` asks for exactly this punch (a row that can't be read doesn't).
pub fn is_request_for(row: &ArchiveRow, date: Date, at: Minutes, kind: PunchKind) -> bool {
    request_of(row).is_ok_and(|r| r == (date, at, kind))
}

/// The archive's requests that are still open or were refused, as punches in `range`: source
/// `Manual`, status `Pending` for every open state and `Rejected` for 3 and 7 (`approval`).
/// Approved rows are left out (approved punches come from «کارکرد»), and so is any row whose day,
/// time and direction equal a punch in `have` (the store keys a punch by those three). Two rows
/// for the same punch give one, the open one winning over a refused one.
pub fn open_requests_of(
    rows: &[ArchiveRow],
    range: DateRange,
    have: &[Punch],
) -> Result<Vec<Punch>, ProviderError> {
    let mut out: Vec<Punch> = Vec::new();
    for row in rows {
        let status = approval(row.state);
        if status == ApprovalStatus::Approved {
            continue;
        }
        let (date, at, kind) = request_of(row)?;
        if !range.contains(date) {
            continue;
        }
        let same = |p: &Punch| (p.date, p.at, p.kind) == (date, at, kind);
        if have.iter().any(same) {
            continue;
        }
        match out.iter_mut().find(|p| same(p)) {
            Some(p) if p.status == ApprovalStatus::Rejected => p.status = status,
            Some(_) => {}
            None => out.push(Punch {
                date,
                at,
                kind,
                status,
                source: PunchSource::Manual,
            }),
        }
    }
    out.sort_by_key(|p| (p.date, p.at));
    Ok(out)
}

/// The mission kind a remote day is filed as: the hourly one named «دورکاری», else the system's
/// default hourly one. `None`: the account has no hourly telework mission.
pub fn telework_mission(types: &[MissionType]) -> Option<&MissionType> {
    let hourly = |t: &&MissionType| t.kind == Some(0);
    types
        .iter()
        .filter(hourly)
        .find(|t| folded(&t.name).replace(' ', "").contains("دورکاری"))
        .or_else(|| types.iter().filter(hourly).find(|t| t.default))
}

/// The body of `RegisterMission/AddMission` for an hourly mission of kind `t` on `date`,
/// `start..end`, as the mission form sends it (chunk 2445 of the site, build 20260817100848; never
/// watched being sent, so Shenavar's first real mission is its test): the fields the form leaves
/// unset are left out, its lists empty, nothing about cost, origin or transport.
pub fn add_mission_body(
    employee_id: i64,
    t: &MissionType,
    date: Date,
    (start, end): (Minutes, Minutes),
    reason: &str,
    note: &str,
) -> serde_json::Value {
    serde_json::json!({
        "MissionId": t.id,
        "OperationType": "add",
        "MissionRegistrationId": 0,
        "MissionType": t.kind.unwrap_or(0),
        "BeginDate": jalali_text(date),
        "EndDate": jalali_text(date),
        "BeginTime": hm(start),
        "EndTime": hm(end),
        "RequestReason": reason,
        "MissionSubject": "",
        "Description": note,
        "DistanceOfSource": 0,
        "MissionResidenceTypeId": null,
        "MissionTransportTypeId": null,
        "InitialMissionCost": 0,
        "MissionTransportTypeReturnTimeId": null,
        "MissionMembersTypeId": null,
        "PersistBy": employee_id.to_string(),
        "MissionRegistrationDetails": [],
        "EmployeeIds": [],
        "SelectedEmployeeIds": [],
        "PersistByMe": true,
        "missionRegistrationCostDetails": [],
        "AttachedFiles": [],
    })
}

/// The body of `RegisterMission/ModifyMission` for a pending mission (the form's edit body,
/// chunk 2445): the add body with `OperationType: "edit"`, the row's
/// `MissionRegistrationId`, `MissionLocationId: null`, and `PersistBy` the user id (the add sends
/// the employee id). Never watched being sent.
pub fn modify_mission_body(
    user_id: i64,
    t: &MissionType,
    registration_id: i64,
    date: Date,
    (start, end): (Minutes, Minutes),
    reason: &str,
    note: &str,
) -> serde_json::Value {
    let mut body = add_mission_body(user_id, t, date, (start, end), reason, note);
    body["OperationType"] = serde_json::json!("edit");
    body["MissionRegistrationId"] = serde_json::json!(registration_id);
    body["MissionLocationId"] = serde_json::Value::Null;
    body
}

/// What a mission archive row asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MissionAsk {
    pub id: i64,
    pub date: Date,
    pub start: Minutes,
    pub end: Minutes,
    pub status: ApprovalStatus,
}

/// An hourly mission of one day, as the archive row has it: `None` for a daily mission (no
/// times), one over several days, or a row without an id, day or times (never guessed).
pub fn mission_of(row: &MissionRow) -> Option<MissionAsk> {
    if row.kind == Some(1) {
        return None;
    }
    let id = row.id.or(row.registration_id)?;
    let (first, from) = day_and_time(&row.begin_text);
    let (last, to) = day_and_time(&row.end_text);
    let start = from.or_else(|| clock_of(&row.begin_time))?;
    let end = to.or_else(|| clock_of(&row.end_time))?;
    let date = first?;
    if last.is_some_and(|l| l != date) || end <= start {
        return None;
    }
    Some(MissionAsk {
        id,
        date,
        start,
        end,
        status: approval(row.state),
    })
}

/// The missions in `range` as punches: an In at each one's start, an Out at its end, with its
/// status (`PunchSource::Mission`). A row that isn't an hourly mission of one day is left out
/// and logged.
pub fn mission_punches_of(rows: &[MissionRow], range: DateRange) -> Vec<Punch> {
    let mut out = Vec::new();
    for row in rows {
        let Some(m) = mission_of(row) else {
            tracing::debug!(name = %row.name, begin = %row.begin_text, end = %row.end_text, "a mission that isn't one day's hours; not counted");
            continue;
        };
        if !range.contains(m.date) {
            continue;
        }
        for (at, kind) in [(m.start, PunchKind::In), (m.end, PunchKind::Out)] {
            out.push(Punch {
                date: m.date,
                at,
                kind,
                status: m.status,
                source: PunchSource::Mission,
            });
        }
    }
    out
}

/// Whole days of approved leave «کارکرد» shows: a work day with no punches whose leave minutes
/// cover the whole required day. Its kind is not in «کارکرد», so it reads as the daily leave
/// until `name_whole_day_leaves` finds it in the archive.
///
/// Hourly leaves are not placed: «کارکرد» has the minutes, not when they were, and the rules
/// need the interval. They wait for the request archive's rows (never filed in the new system
/// when this was written), so they are left out rather than guessed.
pub fn leaves_of(rows: &[DayRow], range: DateRange) -> Result<Vec<Leave>, ProviderError> {
    let mut out = Vec::new();
    for row in rows {
        if row.holiday || !row.io.is_empty() {
            continue;
        }
        let date = date_of(&row.day)?;
        let vacation = span(&row.vacation)?;
        let required = Minutes(i32::try_from(row.considered.unwrap_or(0)).unwrap_or(0));
        if !range.contains(date) || vacation <= Minutes::ZERO {
            continue;
        }
        if required > Minutes::ZERO && vacation >= required {
            out.push(Leave {
                id: format!("es:{}", row.day),
                date,
                kind: LeaveKind::Daily,
                status: ApprovalStatus::Approved,
            });
        } else {
            tracing::debug!(day = %row.day, minutes = vacation.0, "hourly leave in «کارکرد» has no interval; not placed");
        }
    }
    Ok(out)
}

/// The system's own results for the days it has calculated. A day it has not calculated yet has
/// every result empty even with punches, so it is left out, never read as zero.
pub fn day_work_of(rows: &[DayRow], range: DateRange) -> Result<Vec<DayWork>, ProviderError> {
    let mut out = Vec::new();
    for row in rows {
        if row.calculated != Some(1) {
            continue;
        }
        let date = date_of(&row.day)?;
        if !range.contains(date) {
            continue;
        }
        out.push(DayWork {
            date,
            presence: span(&row.presence)?,
            mission: span(&row.mission)?,
            leave: span(&row.vacation)?,
            overtime: span(&row.overtime_allowed)? + span(&row.overtime_not_allowed)?,
            deficit: span(&row.deficit)?,
        });
    }
    Ok(out)
}

/// A year of work days from `Shared/GetEmployeeIoInRange`: `IsHoliday` is every Friday and the
/// official holidays (Thursdays are not marked; the policy's work weekdays decide those).
pub fn calendar_of(range: &IoRange) -> Result<Vec<CalendarDay>, ProviderError> {
    range
        .days
        .iter()
        .map(|d| {
            Ok(CalendarDay {
                date: date_of(&d.day)?,
                workday: !d.holiday,
            })
        })
        .collect()
}

pub fn balance_of(r: &RemainVacation) -> Result<LeaveBalance, ProviderError> {
    Ok(LeaveBalance {
        to_end_of_last_period: span(&r.now)?,
        to_end_of_year: span(&r.to_end_of_year)?,
    })
}

/// The profile, with the work group «کارکرد» names (`work_group_of`), the colleagues' names
/// (`birthdays`) the system greets today and today's occasions (`day_notes`).
pub fn home_of(
    p: &UserProfile,
    work_group: Option<String>,
    birthdays: Vec<String>,
    occasions: Vec<String>,
) -> Home {
    let name = format!("{} {}", p.first_name.trim(), p.last_name.trim());
    let name = name.trim();
    let some = |s: &str| (!s.trim().is_empty()).then(|| s.trim().to_owned());
    Home {
        profile: Profile {
            full_name: some(name),
            personnel_no: some(&p.code),
            work_group,
            job_title: some(&p.job_title),
            phone: some(&p.phone),
            email: some(&p.email),
            // The own birth date and the part aren't in the profile answer.
            ..Profile::default()
        },
        birthdays,
        occasions,
    }
}

/// The work group of the newest day up to `today` that names one, in «کارکرد»'s days.
pub fn work_group_of(rows: &[DayRow], today: Date) -> Option<String> {
    rows.iter()
        .filter_map(|r| {
            let day = parse_jalali(&r.day)?;
            let name = r.work_group.trim();
            (day <= today && !name.is_empty()).then_some((day, name))
        })
        .max_by_key(|(day, _)| *day)
        .map(|(_, name)| folded(name))
}

/// Today's description lines (`NavbarNotification/GetCalendarDayDescription`): the non-empty
/// strings, once each. It answered `[""]` on every capture, so nothing else was ever seen; any
/// other value is skipped.
pub fn day_notes(rows: &[serde_json::Value]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for r in rows {
        if let Some(s) = r.as_str() {
            let s = s.trim();
            if !s.is_empty() && !out.iter().any(|o| o == s) {
                out.push(s.to_owned());
            }
        }
    }
    out
}

/// An overtime row's status: its number when it has one (`approval`), else its text
/// («تایید شده» approved, «رد شده…» rejected, anything else still open).
fn approval_or_text(state: Option<i64>, text: &str) -> ApprovalStatus {
    if state.is_some() {
        return approval(state);
    }
    let t = folded(text).replace('أ', "ا");
    let t = t.split_whitespace().collect::<Vec<_>>().join(" ");
    if t == "تایید شده" {
        ApprovalStatus::Approved
    } else if t.starts_with("رد شده") {
        ApprovalStatus::Rejected
    } else {
        ApprovalStatus::Pending
    }
}

/// An hourly overtime permit of one day, as the archive row has it, with its status. `None` for a
/// row without an id, a day or both times, one whose times don't make a span on that day, and a
/// daily permit («روزانه»: a duration with no times). Never guessed: no row was ever seen filled.
pub fn overtime_of(row: &ExtraWorkRow) -> Option<(ApprovalStatus, OvertimeRequest)> {
    let id = row.id?;
    let (first, start) = day_and_time(&row.begin_text);
    let (last, end) = day_and_time(&row.end_text);
    let date = day_and_time(&row.date).0.or(first)?;
    let (start, end) = (start?, end?);
    if first.is_some_and(|d| d != date) || last.is_some_and(|d| d != date) || end <= start {
        return None;
    }
    Some((
        approval_or_text(row.state, &row.state_text),
        OvertimeRequest {
            id: id.to_string(),
            date,
            start,
            end,
        },
    ))
}

/// The hourly overtime permits in `range`. The rows that aren't one (`overtime_of`) are left
/// out and counted in the log, nothing more: a row carries the user's request.
pub fn overtimes_of(
    rows: &[ExtraWorkRow],
    range: DateRange,
) -> Vec<(ApprovalStatus, OvertimeRequest)> {
    let mut skipped = 0;
    let mut out = Vec::new();
    for row in rows {
        match overtime_of(row) {
            Some(p) if range.contains(p.1.date) => out.push(p),
            Some(_) => {}
            None => skipped += 1,
        }
    }
    if skipped > 0 {
        tracing::info!(
            skipped,
            "overtime permits that aren't one day's hours (a daily permit, or a row not understood) left out"
        );
    }
    out
}

/// Names from today's birthday list. No row was ever seen (the list was empty on every capture),
/// so a row is a string or an object with one of the usual name fields; anything else is skipped.
pub fn birthday_names(rows: &[serde_json::Value]) -> Vec<String> {
    const KEYS: [&str; 4] = ["FullName", "FullEmployeeName", "EmployeeName", "Name"];
    rows.iter()
        .filter_map(|r| match r {
            serde_json::Value::String(s) => Some(s.clone()),
            serde_json::Value::Object(o) => KEYS
                .iter()
                .find_map(|k| o.get(*k).and_then(|v| v.as_str()))
                .map(str::to_owned),
            _ => None,
        })
        .map(|n| n.trim().to_owned())
        .filter(|n| !n.is_empty())
        .collect()
}

// ---- Personnel info («اطلاعات پرسنل», read 1405/09/09)

/// The seven fields of `Auth/GetUserInfo` the account card shows, each read leniently (a string
/// or a number). Everything else in that answer (a password placeholder, national code, every
/// permission) is deliberately not named, so it never reaches a struct, a log or a file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Personnel {
    pub full_name: Option<String>,
    pub personnel_no: Option<String>,
    pub job_title: Option<String>,
    pub org_chart: Option<String>,
    pub work_group: Option<String>,
    pub phone: Option<String>,
    pub email: Option<String>,
}

/// Read `Auth/GetUserInfo`'s answer into `Personnel`: `Data.UserInfo.EmployeeInfo` as the site
/// reads it, else the entity under `EmployeeInfo`, `UserInfo` or `Data` itself (never seen). A
/// value that is neither a string nor a number, or is blank, is none. `None` if the text isn't
/// JSON at all: the caller says only that it was unreadable.
pub fn personnel_of(text: &str) -> Option<Personnel> {
    let root: serde_json::Value = serde_json::from_str(text).ok()?;
    let data = root.get("Data")?;
    let node = data
        .pointer("/UserInfo/EmployeeInfo")
        .or_else(|| data.get("EmployeeInfo"))
        .or_else(|| data.get("UserInfo"))
        .unwrap_or(data);
    let field = |key: &str| {
        node.get(key).and_then(|v| match v {
            serde_json::Value::String(s) => {
                let s = s.trim();
                (!s.is_empty()).then(|| s.to_owned())
            }
            serde_json::Value::Number(n) => Some(n.to_string()),
            _ => None,
        })
    };
    Some(Personnel {
        full_name: field("FullName"),
        personnel_no: field("EmployeeCode"),
        job_title: field("JobPositionName"),
        org_chart: field("OrganizationChartName"),
        work_group: field("WorkgroupName"),
        phone: field("MobileNumber"),
        email: field("Email"),
    })
}

/// The personnel answer's values over the profile's: where it has one, it wins.
pub fn apply_personnel(profile: &mut Profile, p: &Personnel) {
    let over = |dst: &mut Option<String>, src: &Option<String>| {
        if let Some(v) = src {
            *dst = Some(v.clone());
        }
    };
    over(&mut profile.full_name, &p.full_name);
    over(&mut profile.personnel_no, &p.personnel_no);
    over(&mut profile.job_title, &p.job_title);
    over(&mut profile.org_chart, &p.org_chart);
    over(&mut profile.work_group, &p.work_group);
    over(&mut profile.phone, &p.phone);
    over(&mut profile.email, &p.email);
}
