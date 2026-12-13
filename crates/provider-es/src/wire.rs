//! Route names and small encoders for the new system's API, in one place (like the old
//! adapter's `wire.rs`), so the adapter and the mock can't drift apart.
//!
//! Every route is relative to the API base (`https://eslic.example.com/api/`).

use domain::Date;

pub const LOGIN: &str = "Auth/Login";
pub const REFRESH: &str = "Auth/ReloginWithToken";
pub const LOGOUT: &str = "Auth/LogOut";
pub const REACHABLE: &str = "Home/Test";

pub const PROFILE: &str = "TADashboard/GetUserProfile";
/// «اطلاعات پرسنل» (the avatar menu): the whole user entity, sensitive fields included, so it is
/// read into the seven fields the card shows and never kept, logged or answered back (1405/09/09).
pub const USER_INFO: &str = "Auth/GetUserInfo";
pub const BIRTHDAYS_TODAY: &str = "NavbarNotification/GetAllTodayBirthDateEmployeeList";
/// Today's description in the navbar (`POST {}` → a list of strings; `[""]` when captured).
pub const DAY_DESCRIPTION: &str = "NavbarNotification/GetCalendarDayDescription";
pub const WORKING_YEARS: &str =
    "EmployeeSpecialWorkDeficitManagement/GetAllWorkingYearsForEmployee";
pub const PERIODS: &str = "ShareData/GetPeriodListByWorkingYear";
pub const DAILY: &str = "DailyFunctionality/GetDailyFunctionalityData";
pub const IO_RANGE: &str = "Shared/GetEmployeeIoInRange";
pub const LEAVE_BALANCE: &str = "Shared/GetRemainVacationForChart";

/// Files a manual punch request: the body of the «+» of «تردد و کارکرد» (`map::add_io_body`).
pub const ADD_IO: &str = "RegisterIo/AddIo";
/// Whether a day takes a punch request (`IsRequestable`); the form asks before sending.
pub const IO_RULE: &str = "RegisterIo/GetIoGroupPeriodRule";
/// The punch-request archive: one row per request, pending ones included.
pub const IO_ARCHIVE: &str = "IoSheetsArchive/GetIoSheetsArchiveGridData";
/// Deletes a punch request (`map::remove_body`). Takes **any** punch id, so Shenavar only ever
/// sends one from the open punch-request archive (1405/09/09).
pub const REMOVE_IO: &str = "IoSheetsArchive/RemoveIoSheet";

/// The leave types the employee may file, in the system's order (`json::VacationType`).
pub const LEAVE_TYPES: &str =
    "EmployeePanelVacation/WebGetVacationListByEmployeeIdForVacationRegistration";
/// Whether a leave type takes a request (`IsRequestable`), asked with `vacationId`; the form asks
/// on every type change.
pub const LEAVE_RULE: &str =
    "EmployeePanelVacation/WebGetVacationGroupPeriodRuleForVacationRegistration";
/// The leave-request archive: one row per request (`json::LeaveRow`; shape not seen yet).
pub const LEAVE_ARCHIVE: &str = "EmployeePanelVacation/GetVacationRegisterationSheetsGridData";
/// Files a leave request: the body of the «+» → مرخصی form (`map::add_vacation_body`).
pub const ADD_LEAVE: &str = "EmployeePanelVacation/AddVacation";
/// Edits a pending leave in place, with the «درخواست ها» edit dialog's body
/// (`map::modify_vacation_body`).
pub const MODIFY_LEAVE: &str = "EmployeePanelVacation/ModifyVacation";
/// Deletes a leave request whole, every day of it (`map::remove_body`).
pub const REMOVE_LEAVE: &str = "EmployeePanelVacation/RemoveVacationRegisterationSheetGridData";

/// The mission kinds the employee may file on `beginDate` (`json::MissionType`).
pub const MISSION_TYPES: &str =
    "RegisterMission/WebGetMissionListByEmployeeIdForMissionRegistration";
/// Whether a mission kind takes a request on a day (`IsRequestable`), asked with `missionId` and
/// `beginDate`.
pub const MISSION_RULE: &str = "RegisterMission/WebGetMissionGroupPeriodRuleForMissionRegistration";
/// The mission archive: one row per mission, every state (`json::MissionRow`).
pub const MISSION_ARCHIVE: &str = "MissionSheetsArchive/GetMissionSheetsArchiveGridData";
/// Files a mission: the body of the mission form (`map::add_mission_body`).
pub const ADD_MISSION: &str = "RegisterMission/AddMission";
/// Edits a pending mission in place, with the form's edit body (`map::modify_mission_body`).
pub const MODIFY_MISSION: &str = "RegisterMission/ModifyMission";
/// Deletes a mission (`map::remove_body`).
pub const REMOVE_MISSION: &str = "RegisterMission/RemoveMission";
/// The overtime-permit archive (`POST`, body `{}`, the range in the query; `json::ExtraWorkRow`,
/// shape not seen yet). Filing (`DailyExtraWorkPermission/AddExtraWork`) isn't built.
pub const OVERTIME_ARCHIVE: &str = "DailyExtraWorkPermission/GetExtraWorkRegisterationSheets";

/// The SPA's own config, which names the API (`baseUrl`). No auth.
pub const CONFIG: &str = "config.json";

/// `1405/08/20`, ASCII digits, as the API takes dates in queries and bodies.
pub fn jalali_text(d: Date) -> String {
    let j = d.jalali();
    format!("{:04}/{:02}/{:02}", j.year, j.month, j.day)
}

/// `1405/08/24 08:00:00`, ASCII digits: a punch request's `DateTime`.
pub fn clock_text(d: Date, at: domain::Minutes) -> String {
    format!("{} {:02}:{:02}:00", jalali_text(d), at.0 / 60, at.0 % 60)
}

/// Persian and Arabic-Indic digits to ASCII, the rest as it is. The login page does this to both
/// fields, so a user typing «۱۰۰۰» logs in.
pub fn ascii_digits(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            '۰'..='۹' => char::from(b'0' + (c as u32 - '۰' as u32) as u8),
            '٠'..='٩' => char::from(b'0' + (c as u32 - '٠' as u32) as u8),
            c => c,
        })
        .collect()
}

/// `1405/08/20` (either digits) to a date.
pub fn parse_jalali(text: &str) -> Option<Date> {
    let t = ascii_digits(text.trim());
    let mut parts = t.split('/');
    let (y, m, d) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() {
        return None;
    }
    Date::from_jalali(y.parse().ok()?, m.parse().ok()?, d.parse().ok()?)
}

/// `"8:38"`, `"138:40"` to minutes. Empty is none; anything else that isn't `H:MM` is an error.
pub fn parse_span(text: &str) -> Result<Option<i32>, String> {
    let t = ascii_digits(text.trim());
    if t.is_empty() {
        return Ok(None);
    }
    let bad = || format!("not a duration: {text:?}");
    let (h, m) = t.split_once(':').ok_or_else(bad)?;
    let (h, m): (i32, i32) = (h.parse().map_err(|_| bad())?, m.parse().map_err(|_| bad())?);
    if h < 0 || !(0..60).contains(&m) {
        return Err(bad());
    }
    Ok(Some(h * 60 + m))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digits_dates_and_spans() {
        assert_eq!(ascii_digits("۱۰۰۰ ٢٣"), "1000 23");
        let d = parse_jalali("۱۴۰۵/۰۸/۲۰").unwrap();
        assert_eq!(jalali_text(d), "1405/08/20");
        assert_eq!(parse_jalali("1405/13/01"), None);
        assert_eq!(parse_jalali("1405/08"), None);
        assert_eq!(parse_span("138:40"), Ok(Some(138 * 60 + 40)));
        assert_eq!(parse_span(" 0:05 "), Ok(Some(5)));
        assert_eq!(parse_span(""), Ok(None));
        assert!(parse_span("9.5").is_err());
        assert!(parse_span("1:75").is_err());
    }
}
