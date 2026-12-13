//! The new system's answers, as far as Shenavar reads them. Every answer is
//! `{"Message": …, "Data": …}`; entities carry JSON.NET noise (`$id`, `ChangeTracker`, …) that
//! serde ignores because only the fields read are named.
//!
//! A field that is missing or null is `None` or empty, never an error, except where the
//! mapping (`map`) refuses to guess: a punch without its time or direction is `Malformed`.

use serde::{Deserialize, Deserializer};

/// `null` and a missing field are the type's default.
fn null_default<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Ok(Option::<T>::deserialize(d)?.unwrap_or_default())
}

#[derive(Debug, Deserialize)]
pub struct Envelope<T> {
    #[serde(rename = "Message", default, deserialize_with = "null_default")]
    pub message: String,
    #[serde(rename = "Data")]
    pub data: Option<T>,
}

// ---- Auth

#[derive(Debug, Deserialize)]
pub struct LoginData {
    #[serde(rename = "AuthInfo")]
    pub auth: AuthInfo,
    #[serde(rename = "UserInfo", default)]
    pub user: Option<UserInfo>,
}

#[derive(Debug, Deserialize)]
pub struct AuthInfo {
    #[serde(rename = "AccessToken")]
    pub access: String,
    #[serde(rename = "RefreshToken", default, deserialize_with = "null_default")]
    pub refresh: String,
    #[serde(rename = "UserId", default)]
    pub user_id: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct UserInfo {
    #[serde(rename = "BusinessPartnerId", default)]
    pub employee_id: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct RefreshData {
    #[serde(rename = "AccessToken")]
    pub access: String,
    #[serde(rename = "RefreshToken", default, deserialize_with = "null_default")]
    pub refresh: String,
}

// ---- Requests

/// `RegisterIo/GetIoGroupPeriodRule` (whether the day takes a punch request) and
/// `EmployeePanelVacation/WebGetVacationGroupPeriodRuleForVacationRegistration` (whether a leave
/// type takes one): both answer `IsRequestable`.
#[derive(Debug, Deserialize)]
pub struct IoRule {
    #[serde(rename = "IsRequestable", default)]
    pub requestable: Option<bool>,
}

/// One row of the punch-request archive (`IoSheetsArchive/GetIoSheetsArchiveGridData`), as the
/// first real one looked (1405/08/27): no reason or description, and the kind only as the
/// localized «ورود»/«خروج».
#[derive(Debug, Deserialize)]
pub struct ArchiveRow {
    #[serde(rename = "Id")]
    pub id: i64,
    /// «1405/08/24», the day the punch is for.
    #[serde(
        rename = "LocalizedFinalDateInText",
        default,
        deserialize_with = "null_default"
    )]
    pub date: String,
    /// «08:00».
    #[serde(rename = "FinalTimeInText", default, deserialize_with = "null_default")]
    pub time: String,
    /// The request statuses' numbers (`map::approval`); 0 is «ثبت اولیه».
    #[serde(rename = "AcceptanceState", default)]
    pub state: Option<i64>,
    /// «ورود» or «خروج».
    #[serde(
        rename = "LocalizedFinalRecordIOTypeInText",
        default,
        deserialize_with = "null_default"
    )]
    pub kind: String,
}

/// One leave type of `EmployeePanelVacation/WebGetVacationListByEmployeeIdForVacationRegistration`.
#[derive(Debug, Clone, Deserialize)]
pub struct VacationType {
    #[serde(rename = "Id")]
    pub id: i64,
    /// «مرخصی استحقاقی روزانه».
    #[serde(rename = "Name", default, deserialize_with = "null_default")]
    pub name: String,
    /// 0 hourly, 1 daily (`ShareData/GetVacationKind`).
    #[serde(rename = "VacationKind", default)]
    pub kind: Option<i64>,
    /// The quota it draws on: the daily entitled type shares the hourly one's.
    #[serde(rename = "VacationTypeId", default)]
    pub quota: Option<i64>,
}

/// One row of the leave-request archive (`EmployeePanelVacation/GetVacationRegisterationSheetsGridData`).
/// **Never seen filled** (every capture was empty), so every field is optional and both names the
/// site's code uses are read: the grid's (`Id`, `Name`, `Localized…DateInText`) and the edit
/// dialog's (`VacationRegistraionId` (sic), `VacationId`, `…DateInText`, `BeginTime`/`EndTime`).
#[derive(Debug, Clone, Default, Deserialize)]
pub struct LeaveRow {
    #[serde(rename = "Id", default)]
    pub id: Option<i64>,
    #[serde(rename = "VacationRegistraionId", default)]
    pub registration_id: Option<i64>,
    #[serde(rename = "VacationId", default)]
    pub type_id: Option<i64>,
    #[serde(rename = "Name", default, deserialize_with = "null_default")]
    pub name: String,
    #[serde(
        rename = "LocalizedBeginDateInText",
        default,
        deserialize_with = "null_default"
    )]
    pub begin_text: String,
    #[serde(
        rename = "LocalizedEndDateInText",
        default,
        deserialize_with = "null_default"
    )]
    pub end_text: String,
    #[serde(rename = "BeginDateInText", default, deserialize_with = "null_default")]
    pub begin_date: String,
    #[serde(rename = "EndDateInText", default, deserialize_with = "null_default")]
    pub end_date: String,
    #[serde(rename = "BeginTime", default, deserialize_with = "null_default")]
    pub begin_time: String,
    #[serde(rename = "EndTime", default, deserialize_with = "null_default")]
    pub end_time: String,
    #[serde(rename = "AcceptanceState", default)]
    pub state: Option<i64>,
    /// The group the request was filed in, as the edit dialog sends it back.
    #[serde(rename = "GroupGuid", default)]
    pub group_guid: Option<String>,
}

/// One mission kind of `RegisterMission/WebGetMissionListByEmployeeIdForMissionRegistration`:
/// `{Id 10002, Name «دورکاری», MissionType 0, IsDefaultMission true}` for the captured account.
#[derive(Debug, Clone, Deserialize)]
pub struct MissionType {
    #[serde(rename = "Id")]
    pub id: i64,
    #[serde(rename = "Name", default, deserialize_with = "null_default")]
    pub name: String,
    /// 0 hourly («ساعتی»: a day and times), 1 daily (whole days).
    #[serde(rename = "MissionType", default)]
    pub kind: Option<i64>,
    #[serde(rename = "IsDefaultMission", default)]
    pub default: bool,
}

/// `RegisterMission/WebGetMissionGroupPeriodRuleForMissionRegistration`: whether the kind takes a
/// request on that day (the other flags, attachments, subject, cost…, were all off).
#[derive(Debug, Deserialize)]
pub struct MissionRule {
    #[serde(rename = "IsRequestable", default)]
    pub requestable: Option<bool>,
    #[serde(rename = "MissionActivation", default)]
    pub active: Option<bool>,
}

/// One row of the mission archive (`MissionSheetsArchive/GetMissionSheetsArchiveGridData`), as the
/// first real one looked (1405/09/07): «08:00 - 1405/08/26» to «17:00 - 1405/08/26», hourly.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct MissionRow {
    #[serde(rename = "Id", default)]
    pub id: Option<i64>,
    #[serde(rename = "MissionRegisterationId", default)]
    pub registration_id: Option<i64>,
    #[serde(rename = "Name", default, deserialize_with = "null_default")]
    pub name: String,
    #[serde(
        rename = "LocalizedBeginDateInText",
        default,
        deserialize_with = "null_default"
    )]
    pub begin_text: String,
    #[serde(
        rename = "LocalizedEndDateInText",
        default,
        deserialize_with = "null_default"
    )]
    pub end_text: String,
    #[serde(rename = "BeginTimeInText", default, deserialize_with = "null_default")]
    pub begin_time: String,
    #[serde(rename = "EndTimeInText", default, deserialize_with = "null_default")]
    pub end_time: String,
    /// 0 hourly, 1 daily.
    #[serde(rename = "MissionType", default)]
    pub kind: Option<i64>,
    /// The request statuses' numbers (`map::approval`); 0 is «ثبت اولیه».
    #[serde(rename = "AcceptanceState", default)]
    pub state: Option<i64>,
}

// ---- Overtime permits

/// One row of the overtime-permit archive (`DailyExtraWorkPermission/GetExtraWorkRegisterationSheets`).
/// **Never seen filled** (the account has no overtime type, so every capture was empty): the fields
/// are the «درخواست ها» grid's columns (chunk `1201`), plus `AcceptanceState`, which the punch
/// archive's real row carried though its grid didn't list it. Every one is optional.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct ExtraWorkRow {
    #[serde(rename = "Id", default)]
    pub id: Option<i64>,
    /// «روزانه» (a duration on a date) or «ساعتی» (begin and end times).
    #[serde(
        rename = "PermissionTypeInText",
        default,
        deserialize_with = "null_default"
    )]
    pub kind: String,
    /// The permit's day, «1405/08/20».
    #[serde(
        rename = "LocalizedExtraWorkDate",
        default,
        deserialize_with = "null_default"
    )]
    pub date: String,
    #[serde(
        rename = "LocalizedBeginDateTimeDateInText",
        default,
        deserialize_with = "null_default"
    )]
    pub begin_text: String,
    #[serde(
        rename = "LocalizedEndDateTimeDateInText",
        default,
        deserialize_with = "null_default"
    )]
    pub end_text: String,
    /// The request statuses' numbers (`map::approval`), when the row has it.
    #[serde(rename = "AcceptanceState", default)]
    pub state: Option<i64>,
    /// «ثبت اولیه», «تایید شده», …: the status when the number is missing.
    #[serde(
        rename = "LocalizedAcceptanceStateInText",
        default,
        deserialize_with = "null_default"
    )]
    pub state_text: String,
}

// ---- Years and periods

#[derive(Debug, Deserialize)]
pub struct WorkingYears {
    #[serde(rename = "WorkingYears", default, deserialize_with = "null_default")]
    pub years: Vec<WorkingYear>,
    #[serde(rename = "CurrentWorkingYearId", default)]
    pub current: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct WorkingYear {
    #[serde(rename = "Id")]
    pub id: i64,
    /// «1405 …»: the year, then the company's name.
    #[serde(rename = "Text", default, deserialize_with = "null_default")]
    pub text: String,
}

#[derive(Debug, Deserialize)]
pub struct PeriodRow {
    #[serde(rename = "Id")]
    pub id: i64,
    #[serde(rename = "StartDateText", default, deserialize_with = "null_default")]
    pub start: String,
    #[serde(rename = "StopDateText", default, deserialize_with = "null_default")]
    pub stop: String,
}

// ---- Daily results («کارکرد»)

#[derive(Debug, Deserialize)]
pub struct DailyData {
    #[serde(
        rename = "DailyFunctionalities",
        default,
        deserialize_with = "null_default"
    )]
    pub days: Vec<DayRow>,
}

/// One day of «کارکرد». Durations are `"H:MM"` strings.
#[derive(Debug, Default, Deserialize)]
pub struct DayRow {
    #[serde(rename = "DayInText", default, deserialize_with = "null_default")]
    pub day: String,
    /// 1 = calculated; absent or 0 = not calculated yet (every result empty, even with punches).
    #[serde(rename = "UiShiftCalculation", default)]
    pub calculated: Option<i64>,
    #[serde(rename = "IsHoliday", default, deserialize_with = "null_default")]
    pub holiday: bool,
    /// The day's required minutes (540).
    #[serde(rename = "ConsideredWork", default)]
    pub considered: Option<i64>,
    #[serde(
        rename = "TotalPresenceMinToHourAndMinute",
        default,
        deserialize_with = "null_default"
    )]
    pub presence: String,
    #[serde(
        rename = "WdAmtWorkDeficitToHourAndMinute",
        default,
        deserialize_with = "null_default"
    )]
    pub deficit: String,
    #[serde(
        rename = "EwAmtAlwExtraWorkToHourAndMinute",
        default,
        deserialize_with = "null_default"
    )]
    pub overtime_allowed: String,
    #[serde(
        rename = "EwAmtNalwExtraWorkToHourAndMinute",
        default,
        deserialize_with = "null_default"
    )]
    pub overtime_not_allowed: String,
    #[serde(
        rename = "VacAmtTotalVacationToHourAndMinute",
        default,
        deserialize_with = "null_default"
    )]
    pub vacation: String,
    #[serde(
        rename = "MisAmtTotalMissionToHourAndMinute",
        default,
        deserialize_with = "null_default"
    )]
    pub mission: String,
    #[serde(rename = "IoRecords", default, deserialize_with = "null_default")]
    pub io: Vec<IoRow>,
    /// «عمومی»: the work group the day was counted in (on every day, calculated or not).
    #[serde(
        rename = "WorkgroupNameInText",
        default,
        deserialize_with = "null_default"
    )]
    pub work_group: String,
}

/// One punch in «کارکرد». The date part of `FinalTime` is always today, so only the `…InText`
/// fields are read.
#[derive(Debug, Default, Deserialize)]
pub struct IoRow {
    #[serde(rename = "FinalDateInText", default)]
    pub date: Option<String>,
    #[serde(rename = "FinalTimeInText", default)]
    pub time: Option<String>,
    /// 1 = in, 2 = out.
    #[serde(rename = "FinalRecordIOType", default)]
    pub kind: Option<i64>,
    /// The request statuses' numbers (2 = approved).
    #[serde(rename = "AcceptanceState", default)]
    pub state: Option<i64>,
    /// 0 = the device («ساعت»).
    #[serde(rename = "IOSourceType", default)]
    pub source: Option<i64>,
}

// ---- Calendar

#[derive(Debug, Deserialize)]
pub struct IoRange {
    #[serde(rename = "UiIoWorkDays", default, deserialize_with = "null_default")]
    pub days: Vec<IoRangeDay>,
}

#[derive(Debug, Deserialize)]
pub struct IoRangeDay {
    #[serde(rename = "DayInText", default, deserialize_with = "null_default")]
    pub day: String,
    #[serde(rename = "IsHoliday", default, deserialize_with = "null_default")]
    pub holiday: bool,
}

// ---- Balance and profile

#[derive(Debug, Deserialize)]
pub struct RemainVacation {
    #[serde(
        rename = "FormattedCurrentRemaining",
        default,
        deserialize_with = "null_default"
    )]
    pub now: String,
    #[serde(
        rename = "FormattedCurrentRemainingToEndYear",
        default,
        deserialize_with = "null_default"
    )]
    pub to_end_of_year: String,
}

#[derive(Debug, Deserialize)]
pub struct UserProfile {
    #[serde(rename = "BusinessPartnerId", default)]
    pub employee_id: Option<i64>,
    #[serde(rename = "EmployeeCode", default, deserialize_with = "null_default")]
    pub code: String,
    #[serde(rename = "FirstName", default, deserialize_with = "null_default")]
    pub first_name: String,
    #[serde(rename = "LastName", default, deserialize_with = "null_default")]
    pub last_name: String,
    /// «پست سازمانی»; empty for the captured account.
    #[serde(rename = "JobPositionName", default, deserialize_with = "null_default")]
    pub job_title: String,
    /// Empty for the captured account. Never logged.
    #[serde(rename = "PhoneNumber", default, deserialize_with = "null_default")]
    pub phone: String,
    /// Never logged.
    #[serde(rename = "Email", default, deserialize_with = "null_default")]
    pub email: String,
}

/// Where the SPA says its API is (`config.json`; no envelope).
#[derive(Debug, Deserialize)]
pub struct SpaConfig {
    #[serde(rename = "baseUrl")]
    pub base_url: String,
}
