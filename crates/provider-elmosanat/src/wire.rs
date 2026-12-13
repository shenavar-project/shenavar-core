//! Every Elm-o-Sanat page path, form field, grid id and label, in one place.
//!
//! The real server is an ASP.NET WebForms site: pages are HTML forms, data arrives by posting a
//! form back (`__EVENTTARGET` = the button) and is read out of Telerik RadGrid tables.
//! Captured from the real server on 1405/07/25; see `docs/elmosanat-real-api.md` and
//! `fixtures/elmosanat-html/`. `mock-elmosanat` renders pages from these same names, so client
//! and fake can't drift.

use domain::{ApprovalStatus, Date, Minutes};

pub const LOGIN: &str = "/eosLogin.aspx";
pub const SECURITY: &str = "/Handlers/SecurityManager.ashx";
pub const HOME: &str = "/eosWinkartWeb/default.aspx";
/// «گزارش کامل ترددها در بازه»: punches and leaves, one row per event.
pub const PUNCH_REPORT: &str = "/eosWinkartWeb/mergeIOInDates.aspx";
/// «مشاهده کارکرد روزانه»: the system's own daily result.
pub const DAY_WORK: &str = "/eosWinkartWeb/eosDayWork.aspx";
/// «آرشیو برگه های مرخصی».
pub const LEAVE_LIST: &str = "/eosWinkartWeb/vacationList.aspx";
/// «آرشیو برگه های ورود و خروج»: manual punch requests.
pub const PUNCH_REQUESTS: &str = "/eosWinkartWeb/ioList.aspx";
/// «برگه درخواست مرخصی»; also hosts the work calendar and the leave balance.
pub const ADD_LEAVE: &str = "/eosWinkartWeb/addVacation.aspx";
/// «برگه ورود و خروج»: manual punch request form.
pub const ADD_PUNCH: &str = "/eosWinkartWeb/addIoInfo.aspx";
/// «آرشیو مجوز های اضافه کار»: overtime permits. Captured empty: columns are found by header.
pub const OVERTIME_REQUESTS: &str = "/eosWinkartWeb/extraWorkReqList.aspx";
/// «برگه درخواست مجوز اضافه کار»: dates, times and `PUNCH_NOTE` (the same name as the punch form).
pub const ADD_OVERTIME: &str = "/eosWinkartWeb/addExtraWorkRequest.aspx";

/// «مشاهده کارکرد دوره ای»: a pay period's totals (`field::PERIOD`, `field::YEARS`, View is
/// `button::SHOW_PERIOD_WORK`). Once shown, «مشاهده جزئیات» (`button::PERIOD_WORK_DETAIL`) sends the
/// browser to `PERIOD_WORK_DETAIL`.
pub const PERIOD_WORK: &str = "/eosWinkartWeb/eosPeriodWork.aspx";
/// «جزئیات کارکرد دوره ای»: `?Period=&perno=&year=`, each base64 (the server builds the link). Its
/// «چاپ» (`id::PRINT_LINK`) opens `PERIOD_REPORT`, which fails (500) in a session that never opened
/// this page (1405/08/20: a fresh login got 500 where a browser that had been here got the report;
/// opening this page first fixed it).
pub const PERIOD_WORK_DETAIL: &str = "/eosWinkartWeb/eosPeriodWorkDetail.aspx";

/// The print-out of a pay period («گزارش کارکرد دوره ای»), what `hlPrint` on the period detail page
/// (`eosPeriodWorkDetail.aspx`) opens in a new tab: a Stimulsoft Reports.Web 2018.2.2 viewer.
/// Query: `Y` the year, `POM=P` (a pay period: `POM=M` and an unknown period or year answer 500)
/// and `P` the period, named by the month it ends in. Seen 1405/08/20. See [`report`].
pub const PERIOD_REPORT: &str = "/eosWinkartWeb/reports/rpPersonelPeriodWorkDetail.aspx";

/// The only session cookie. `GET LOGIN` with it ends the session.
pub const SESSION_COOKIE: &str = "ASP.NET_SessionId";

/// The period report's viewer: the query that names the report, and the form its Save menu posts
/// to export it (`StiJsViewer.postExport`: `createPostParameters` → `stiweb_*`).
///
/// The page carries a `clientGuid` (the viewer's id for the report it caches), and the same URL
/// answers a POST of `stiweb_action=ExportReport` with the file: no "load the report" step is
/// needed first (tried 1405/08/20 with a fresh page). `Content-Disposition: attachment;
/// filename="Report.pdf"`.
pub mod report {
    use super::ReportFormat;

    pub const YEAR: &str = "Y";
    pub const KIND: &str = "POM";
    pub const PERIOD: &str = "P";
    /// `POM` of a pay period.
    pub const PAY_PERIOD: &str = "P";

    pub const COMPONENT: &str = "stiweb_component";
    pub const ACTION: &str = "stiweb_action";
    pub const PARAMETERS: &str = "stiweb_parameters";
    pub const VIEWER: &str = "Viewer";
    pub const EXPORT: &str = "ExportReport";

    /// The page's inline script gives the report's id as `"clientGuid":"<hex>"`.
    pub const GUID_KEY: &str = "\"clientGuid\":\"";

    /// The path and query of the report of period `period` (from 1, by the month it ends in) of `year`.
    pub fn path(year: i32, period: u8) -> String {
        format!(
            "{}?{YEAR}={year}&{KIND}={PAY_PERIOD}&{PERIOD}={period}",
            super::PERIOD_REPORT
        )
    }

    /// `stiweb_parameters`: the viewer's state as JSON, in base64 (UTF-8), with the export
    /// format and its settings. The same fields the viewer sends (`zoom`, `viewMode`, … mean
    /// nothing to an export, but are kept as the server saw them).
    pub fn parameters(guid: &str, format: ReportFormat) -> String {
        use base64::Engine;
        let json = serde_json::json!({
            "viewerId": "StiWebViewer",
            "formValues": {},
            "clientGuid": guid,
            "drillDownGuid": null,
            "cacheMode": "ObjectCache",
            "cacheTimeout": 30,
            "cacheItemPriority": "Default",
            "pageNumber": 0,
            "zoom": 100,
            "viewMode": "SinglePage",
            "showBookmarks": true,
            "openLinksWindow": "_blank",
            "chartRenderType": "AnimatedVector",
            "reportDisplayMode": "Table",
            "drillDownParameters": [],
            "editableParameters": null,
            "useRelativeUrls": true,
            "passQueryParametersForResources": true,
            "passQueryParametersToReport": false,
            "version": "2018.2.2",
            "reportDesignerMode": false,
            "exportFormat": format.viewer_name(),
            "exportSettings": format.settings(),
        });
        base64::engine::general_purpose::STANDARD.encode(json.to_string())
    }
}

/// A format the report is exported in. The viewer's Save menu offers many more; these are the
/// ones worth having.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ReportFormat {
    Pdf,
    Word,
}

impl ReportFormat {
    pub const EACH: [ReportFormat; 2] = [ReportFormat::Pdf, ReportFormat::Word];

    /// The viewer's name for it (`exportFormat`).
    pub fn viewer_name(self) -> &'static str {
        match self {
            ReportFormat::Pdf => "Pdf",
            ReportFormat::Word => "Word2007",
        }
    }

    /// The file's extension, without the dot.
    pub fn extension(self) -> &'static str {
        match self {
            ReportFormat::Pdf => "pdf",
            ReportFormat::Word => "docx",
        }
    }

    pub fn mime(self) -> &'static str {
        match self {
            ReportFormat::Pdf => "application/pdf",
            ReportFormat::Word => {
                "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
            }
        }
    }

    /// What a file of this format starts with (`%PDF-`; a `.docx` is a zip, `PK`).
    pub fn magic(self) -> &'static [u8] {
        match self {
            ReportFormat::Pdf => b"%PDF-",
            ReportFormat::Word => b"PK",
        }
    }

    /// `exportSettings`, as the viewer sends its defaults (copied from it, 1405/08/20; the PDF's
    /// `UseUnicode` and embedded fonts are what keep Persian text readable).
    fn settings(self) -> serde_json::Value {
        match self {
            ReportFormat::Pdf => serde_json::json!({
                "ImageCompressionMethod": "Jpeg",
                "UseDigitalSignature": false,
                "KeyLength": "Bit40",
                "DigitalSignatureContactInfo": null,
                "ImageFormat": "Color",
                "UserAccessPrivileges": "All",
                "AllowEditable": "No",
                "ImageQuality": 0.75,
                "StandardPdfFonts": false,
                "EmbeddedFonts": true,
                "AutoPrintMode": "None",
                "PageRange": "All",
                "EmbeddedFiles": [],
                "ImageResolutionMode": "Exactly",
                "CertificatePassword": null,
                "GetCertificateFromCryptoUI": true,
                "UseLocalMachineCertificates": false,
                "ExportRtfTextAsImage": false,
                "ImageResolution": 100,
                "Compressed": true,
                "DitheringType": "FloydSteinberg",
                "SubjectNameString": "",
                "DigitalSignatureLocation": null,
                "PdfACompliance": false,
                "PasswordInputOwner": "",
                "ZUGFeRDCompliance": false,
                "CreatorString": "",
                "CertificateData": null,
                "DigitalSignatureReason": null,
                "DigitalSignatureSignedBy": null,
                "KeywordsString": "",
                "PasswordInputUser": "",
                "UseUnicode": true,
                "PdfComplianceMode": "None",
            }),
            ReportFormat::Word => serde_json::json!({
                "ImageResolution": 100,
                "PageRange": "All",
                "ImageQuality": 0.75,
                "RestrictEditing": "No",
                "RemoveEmptySpaceAtBottom": true,
                "UsePageHeadersAndFooters": false,
            }),
        }
    }
}

/// `SECURITY?methodName=…`
pub mod security {
    pub const USER_ENCRYPTION: &str = "GetUserEncryptionType";
    pub const SYSTEM_ENCRYPTION: &str = "GetSystemEncryptionType";
    /// `Result` of `GetUserEncryptionType`, and the bare body of `GetSystemEncryptionType`.
    pub const OLD_ENCODING: u8 = 0;
    pub const SHA256: u8 = 1;
}

/// Reply of `GetUserEncryptionType`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct UserEncryption {
    pub success: bool,
    pub result: u8,
    pub message: Option<String>,
}

pub mod field {
    pub const EVENT_TARGET: &str = "__EVENTTARGET";
    pub const EVENT_ARGUMENT: &str = "__EVENTARGUMENT";
    pub const VIEWSTATE: &str = "__VIEWSTATE";
    pub const EVENT_VALIDATION: &str = "__EVENTVALIDATION";

    // Login form (no `ContentPlaceHolder1` prefix).
    pub const USERNAME: &str = "txtUserName";
    pub const ENCRYPTED_PASS: &str = "encryptedPass";
    pub const ENCRYPTED_NEW_PASS: &str = "encryptedNewPass";
    pub const SUBMIT_CLICKED: &str = "submitClicked";

    pub const BEGIN_DATE: &str = "ctl00$ContentPlaceHolder1$txtbeginDate";
    pub const END_DATE: &str = "ctl00$ContentPlaceHolder1$txtEndDate";
    pub const BEGIN_TIME: &str = "ctl00$ContentPlaceHolder1$txtBeginTime";
    pub const END_TIME: &str = "ctl00$ContentPlaceHolder1$txtEndTime";
    /// Archive filter, see [`super::SearchKind`]. (sic)
    pub const SEARCH_KIND: &str = "ctl00$ContentPlaceHolder1$ddlSerachKind";
    pub const LEAVE_TYPE: &str = "ctl00$ContentPlaceHolder1$ddlVacationList";
    /// Leave form note. (sic)
    pub const LEAVE_NOTE: &str = "ctl00$ContentPlaceHolder1$txtDescrption";
    /// Manual punch direction: [`super::DIRECTION_IN`] / [`super::DIRECTION_OUT`].
    pub const DIRECTION: &str = "ctl00$ContentPlaceHolder1$rdbIO";
    pub const PUNCH_NOTE: &str = "ctl00$ContentPlaceHolder1$txtDescript";
    /// `PERIOD_WORK`'s period (1–12; the real one lists only the periods it has) and year
    /// (changing it posts back: `button::YEARS`).
    pub const PERIOD: &str = "ctl00$ContentPlaceHolder1$ddlPeriod";
    pub const YEARS: &str = "ctl00$ContentPlaceHolder1$ddlYears";
}

/// `__EVENTTARGET` values: the button (or dropdown) whose postback the server runs.
pub mod button {
    pub const VIEW: &str = "ctl00$ContentPlaceHolder1$btnSubmit";
    pub const SEARCH: &str = "ctl00$ContentPlaceHolder1$btnSearchRequest";
    pub const WORK_CALENDAR: &str = "ctl00$ContentPlaceHolder1$btnWorkCalendar";
    /// Changing the leave type posts back; choosing hourly adds the time fields.
    pub const LEAVE_TYPE: &str = "ctl00$ContentPlaceHolder1$ddlVacationList";
    /// «ثبت مرخصی» on the leave form, «ثبت» on the punch form.
    pub const SUBMIT: &str = "ctl00$ContentPlaceHolder1$btnSubmit";
    /// «حذف برگه»: withdraws the request selected in an archive (`grid_target`, `row_click`).
    /// Seen 1405/08/16 on `ioList` and `vacationList` once a row was selected; a plain
    /// `__doPostBack`, no confirm step. Its answer was never captured: the client re-reads the
    /// archive to know whether the request went.
    pub const DELETE: &str = "ctl00$ContentPlaceHolder1$btnDelete";
    /// «ویرایش برگه», beside it. Not used: what it opens was never captured.
    pub const EDIT: &str = "ctl00$ContentPlaceHolder1$btnEdit";
    /// «نمایش کارکرد» on `PERIOD_WORK`.
    pub const SHOW_PERIOD_WORK: &str = "ctl00$ContentPlaceHolder1$btnShowPeriodWork";
    /// «مشاهده جزئیات», shown with a period's totals: redirects to `PERIOD_WORK_DETAIL`.
    pub const PERIOD_WORK_DETAIL: &str = "ctl00$ContentPlaceHolder1$btnMahWorkDetail";
    /// Changing `field::YEARS` posts back to it (`onchange`), refilling the periods.
    pub const YEARS: &str = "ctl00$ContentPlaceHolder1$ddlYears";
}

/// The archives' grids as postback targets: a row click posts back to the grid (its
/// `EnablePostBackOnRowClick`) with `row_click(n)`, which selects row `n` (its `…_ctl00__n`) and
/// fills the details panel with «حذف برگه» and «ویرایش برگه» (seen 1405/08/16).
pub mod grid_target {
    pub const PUNCH_REQUESTS: &str = "ctl00$ContentPlaceHolder1$grdIOrequest";
    pub const LEAVES: &str = "ctl00$ContentPlaceHolder1$grdVacationList";
}

/// The `__EVENTARGUMENT` of a click on row `index` (from 0) of the grid's current page.
pub fn row_click(index: usize) -> String {
    format!("RowClick;{index}")
}

pub mod grid {
    pub const PUNCH_REPORT: &str = "ctl00_ContentPlaceHolder1_grdIOInfo_ctl00";
    pub const DAY_WORK: &str = "ctl00_ContentPlaceHolder1_grdWorkDetail_ctl00";
    pub const LEAVES: &str = "ctl00_ContentPlaceHolder1_grdVacationList_ctl00";
    pub const PUNCH_REQUESTS: &str = "ctl00_ContentPlaceHolder1_grdIOrequest_ctl00";
    pub const OVERTIME: &str = "ctl00_ContentPlaceHolder1_grdExtraWorks_ctl00";
    pub const WORK_CALENDAR: &str = "ctl00_ContentPlaceHolder1_workCalendar_calendarGrid_ctl00";
}

/// Element ids of single values.
pub mod id {
    pub const FULL_NAME: &str = "ctl00_lblName";
    pub const PERSONNEL_NO: &str = "ctl00_lblPerno";
    /// «مانده مرخصی تا پایان دوره قبل».
    pub const BALANCE_TO_PERIOD: &str = "ctl00_ContentPlaceHolder1_lblremainUptoPeriod";
    /// The details panel of a selected punch request (`ioList`): its date, time and «ورود» /
    /// «خروج».
    pub const PANEL_DATE: &str = "ctl00_ContentPlaceHolder1_lblDATE";
    pub const PANEL_TIME: &str = "ctl00_ContentPlaceHolder1_lblTIME";
    pub const PANEL_DIRECTION: &str = "ctl00_ContentPlaceHolder1_lblIOType";
    /// «چاپ» on `PERIOD_WORK_DETAIL`: a link to that period's `PERIOD_REPORT`.
    pub const PRINT_LINK: &str = "ctl00_ContentPlaceHolder1_hlPrint";
    /// The details panel of a selected leave (`vacationList`): its request number.
    pub const PANEL_PAGE_NO: &str = "ctl00_ContentPlaceHolder1_lblpageNo";
    /// «مانده مرخصی تا پایان سال».
    pub const BALANCE_TO_YEAR: &str = "ctl00_ContentPlaceHolder1_lblremainUptoYearbyPeriod";
}

/// Cell positions, in DOM order (the page renders them right to left).
pub mod col {
    /// `PUNCH_REPORT` grid.
    pub mod report {
        pub const STAGE: usize = 0;
        pub const STATUS: usize = 1;
        pub const KIND: usize = 2;
        pub const END_DATE: usize = 3;
        /// Out time, or the end of a leave.
        pub const END_TIME: usize = 4;
        /// In time, or the start of a leave.
        pub const START_TIME: usize = 5;
        pub const DATE: usize = 6;
        pub const LEN: usize = 8;
    }
    /// `DAY_WORK` grid.
    pub mod day_work {
        pub const PRESENCE: usize = 0;
        pub const MISSION: usize = 1;
        pub const LEAVE: usize = 2;
        pub const OVERTIME: usize = 3;
        pub const DEFICIT: usize = 4;
        pub const DATE: usize = 6;
        pub const LEN: usize = 7;
    }
    /// `LEAVES` grid.
    pub mod leaves {
        pub const STATUS: usize = 1;
        pub const END_TIME: usize = 3;
        pub const END_DATE: usize = 4;
        pub const START_TIME: usize = 5;
        pub const START_DATE: usize = 6;
        pub const ID: usize = 9;
        pub const KIND: usize = 10;
        pub const LEN: usize = 11;
    }
    /// `PUNCH_REQUESTS` grid.
    pub mod punch_requests {
        pub const STATUS: usize = 4;
        pub const DIRECTION: usize = 8;
        pub const TIME: usize = 9;
        pub const DATE: usize = 10;
        pub const ID: usize = 11;
        pub const LEN: usize = 12;
    }
    /// `WORK_CALENDAR` grid.
    pub mod calendar {
        pub const STATUS: usize = 0;
        pub const DATE: usize = 1;
        pub const LEN: usize = 3;
    }
}

/// Text labels as the server writes them (with Arabic ي/ك where it uses them).
/// Compare with [`same_label`], never `==`.
pub mod label {
    pub const IN: &str = "ورود";
    pub const OUT: &str = "خروج";
    pub const HOURLY_LEAVE: &str = "مرخصي ساعتي";
    pub const DAILY_LEAVE: &str = "مرخصي روزانه";
    /// Processed by the system.
    pub const TRANSFERRED: &str = "انتقال داده شده";
    /// Read from the device, not processed yet (the page shows these rows green: «تائید نشده»).
    pub const NOT_TRANSFERRED: &str = "تخليه قبل از انتقال";
    pub const FINAL_APPROVAL: &str = "تائيد نهايي";
    pub const LEAVE_HOURLY: &str = "استحقاقي ساعتي";
    pub const LEAVE_DAILY: &str = "استحقاقي روزانه";
    pub const LEAVE_SICK: &str = "استعلاجي";
    /// The women's day off, as the leave form's list and the archive name it.
    pub const LEAVE_WOMEN: &str = "استعلاجي خانم ها";
    pub const WORKDAY: &str = "روز کاری";
    /// Column headers of the `OVERTIME` grid (no data row has been seen, so cells are found by
    /// these, not by position).
    pub const COL_ID: &str = "شماره برگه";
    pub const COL_START_DATE: &str = "تاریخ شروع";
    pub const COL_START_TIME: &str = "ساعت شروع";
    pub const COL_END_DATE: &str = "تاریخ پایان";
    pub const COL_END_TIME: &str = "ساعت پایان";
    pub const HOLIDAY: &str = "تعطیل رسمی";
    /// `HOME`'s «مشخصات فردی» table: each value is the cell before its label.
    pub const PROFILE_NAME: &str = "نام و نام خانوادگی:";
    pub const PROFILE_BIRTH_DATE: &str = "تاریخ تولد:";
    pub const PROFILE_PERSONNEL_NO: &str = "شماره پرسنلی:";
    pub const PROFILE_PART: &str = "قسمت:";
    pub const PROFILE_WORK_GROUP: &str = "گروه کاری:";
    /// `HOME` greets colleagues on their birthday: «سالروز تولد<name> مبارک باد» (no space
    /// before the name).
    pub const BIRTHDAY_BEFORE: &str = "سالروز تولد";
    pub const BIRTHDAY_AFTER: &str = "مبارک باد";
}

/// Cell classes of `HOME`'s profile table.
pub mod class {
    /// A label («تاریخ تولد:»); its value is the cell before it.
    pub const LABEL: &str = "LeftTD";
    /// A value, and the rows under the table (the birthday lines).
    pub const VALUE: &str = "RightTD";
    /// A paged grid's Next button.
    pub const PAGE_NEXT: &str = "rgPageNext";
    /// «صفحه ۱ از ۷, مورد ۱ تا ۲۰ از ۱۳۰»: the numbers are its `<strong>`s, in that order.
    pub const PAGE_INFO: &str = "rgInfoPart";
}

/// `ddlVacationList` values.
pub const LEAVE_TYPE_HOURLY: &str = "1";
pub const LEAVE_TYPE_DAILY: &str = "2";
/// «استعلاجي» (whole days, like daily).
pub const LEAVE_TYPE_SICK: &str = "3";
/// «استعلاجي خانم ها», the women's day off: whole days, like sick leave. Listed in every captured
/// `addVacation` page; its form after choosing it and its archive row were never captured, so the
/// submit checks the date fields are there before filling them.
pub const LEAVE_TYPE_WOMEN: &str = "4";
/// `rdbIO` values.
pub const DIRECTION_IN: &str = "1";
pub const DIRECTION_OUT: &str = "2";

/// `ddlSerachKind` on the archive pages. The status of an archived request is taken from which
/// filter returned it: only «تائيد نهايي» has been seen as status text, the others are unknown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchKind {
    /// «درخواست های جدید و در حال پیگیری».
    InProgress,
    /// «درخواست های تائید شده».
    Approved,
    /// «درخواست های پذیرفته نشده».
    Rejected,
    /// «درخواست های برگشت خورده»: sent back to the requester.
    Returned,
    /// «تمامی …».
    All,
    /// «درخواست های در حالت تعلیق».
    Suspended,
}

impl SearchKind {
    /// Every filter that maps to one status; together they cover `All`.
    pub const EACH: [SearchKind; 5] = [
        SearchKind::InProgress,
        SearchKind::Approved,
        SearchKind::Rejected,
        SearchKind::Returned,
        SearchKind::Suspended,
    ];

    pub fn value(self) -> &'static str {
        match self {
            SearchKind::InProgress => "1",
            SearchKind::Approved => "2",
            SearchKind::Rejected => "3",
            SearchKind::Returned => "4",
            SearchKind::All => "5",
            SearchKind::Suspended => "7",
        }
    }

    pub fn from_value(v: &str) -> Option<SearchKind> {
        [SearchKind::All]
            .into_iter()
            .chain(SearchKind::EACH)
            .find(|k| k.value() == v)
    }

    /// `None` for `All`. A returned request no longer counts; a suspended one is still open.
    pub fn status(self) -> Option<ApprovalStatus> {
        match self {
            SearchKind::InProgress | SearchKind::Suspended => Some(ApprovalStatus::Pending),
            SearchKind::Approved => Some(ApprovalStatus::Approved),
            SearchKind::Rejected | SearchKind::Returned => Some(ApprovalStatus::Rejected),
            SearchKind::All => None,
        }
    }
}

/// Persian (and Arabic-Indic) digits → ASCII; Arabic ي/ك → Persian ی/ک; whitespace collapsed.
/// The zero-width non-joiner stays: it is part of how Persian words are spelled.
pub fn normalize(s: &str) -> String {
    let mapped: String = s
        .chars()
        .map(|c| match c {
            '۰'..='۹' => char::from(b'0' + (c as u32 - '۰' as u32) as u8),
            '٠'..='٩' => char::from(b'0' + (c as u32 - '٠' as u32) as u8),
            'ي' => 'ی',
            'ك' => 'ک',
            c => c,
        })
        .collect();
    mapped.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Labels match regardless of ي/ی, ك/ک and spacing.
pub fn same_label(a: &str, b: &str) -> bool {
    normalize(a) == normalize(b)
}

/// ASCII digits → Persian digits, as the server renders numbers.
pub fn persian_digits(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            '0'..='9' => char::from_u32('۰' as u32 + (c as u32 - '0' as u32)).expect("digit"),
            c => c,
        })
        .collect()
}

/// `Date` → `"1405/07/01"` (ASCII digits, as the form inputs take them).
pub fn jalali(d: Date) -> String {
    let j = d.jalali();
    format!("{:04}/{:02}/{:02}", j.year, j.month, j.day)
}

/// `"1405/07/01"` or `"۱۴۰۵/۰۷/۰۱"` → `Date`.
pub fn parse_jalali(s: &str) -> Result<Date, String> {
    let n = normalize(s);
    let bad = || format!("bad Jalali date {s:?}");
    let parts: Vec<&str> = n.split('/').collect();
    let [y, m, d] = parts[..] else {
        return Err(bad());
    };
    let y = y.parse().map_err(|_| bad())?;
    let m = m.parse().map_err(|_| bad())?;
    let d = d.parse().map_err(|_| bad())?;
    Date::from_jalali(y, m, d).ok_or_else(bad)
}

/// Clock minutes → `"08:05"`.
pub fn clock(m: Minutes) -> String {
    format!("{:02}:{:02}", m.0 / 60, m.0 % 60)
}

/// `"08:05"` or `"۰۸:۰۵"` → clock minutes.
pub fn parse_clock(s: &str) -> Result<Minutes, String> {
    let m = parse_span(s)?;
    if m.0 >= 24 * 60 {
        return Err(format!("bad time {s:?}"));
    }
    Ok(m)
}

/// A duration `"201:30"` (hours may exceed 23) → minutes. `"-"`-prefixed spans are negative.
pub fn parse_span(s: &str) -> Result<Minutes, String> {
    let n = normalize(s);
    let bad = || format!("bad time {s:?}");
    let (neg, body) = match n.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, n.as_str()),
    };
    let (h, m) = body.split_once(':').ok_or_else(bad)?;
    let (h, m): (i32, i32) = (h.parse().map_err(|_| bad())?, m.parse().map_err(|_| bad())?);
    if h < 0 || !(0..60).contains(&m) {
        return Err(bad());
    }
    let v = Minutes::hm(h, m);
    Ok(if neg { -v } else { v })
}

/// Minutes → `"201:30"`, the way the server prints spans.
pub fn span(m: Minutes) -> String {
    let sign = if m.0 < 0 { "-" } else { "" };
    format!("{sign}{:02}:{:02}", m.0.abs() / 60, m.0.abs() % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digits_and_letters_normalize() {
        assert_eq!(normalize(" ۱۴۰۵/۰۷/۲۲ "), "1405/07/22");
        assert_eq!(normalize("يکشنبه"), "یکشنبه");
        assert!(same_label("تائيد نهايي", "تائید نهایی"));
        assert!(same_label("سه  شنبه", "سه شنبه"));
        assert_eq!(persian_digits("08:53"), "۰۸:۵۳");
    }

    #[test]
    fn dates_and_times_parse_in_either_digit_set() {
        let d = Date::from_jalali(1405, 7, 1).unwrap();
        assert_eq!(parse_jalali("۱۴۰۵/۰۷/۰۱").unwrap(), d);
        assert_eq!(parse_jalali(&jalali(d)).unwrap(), d);
        assert_eq!(parse_clock("۰۸:۵۳").unwrap(), Minutes::hm(8, 53));
        assert_eq!(parse_span("201:30").unwrap(), Minutes::hm(201, 30));
        assert_eq!(span(Minutes::hm(201, 30)), "201:30");
        assert_eq!(span(Minutes(-5)), "-00:05");
        assert_eq!(parse_span("-00:05").unwrap(), Minutes(-5));
    }

    #[test]
    fn bad_values_are_errors_not_panics() {
        assert!(parse_jalali("1405-07-01").is_err());
        assert!(parse_jalali("1404/12/30").is_err());
        assert!(parse_clock("24:00").is_err());
        assert!(parse_clock("8").is_err());
        assert!(parse_span("1:60").is_err());
    }

    #[test]
    fn the_report_export_asks_as_the_viewer_does() {
        use base64::Engine;
        assert_eq!(
            report::path(1405, 7),
            "/eosWinkartWeb/reports/rpPersonelPeriodWorkDetail.aspx?Y=1405&POM=P&P=7"
        );
        for format in ReportFormat::EACH {
            let blob = report::parameters("abc12345", format);
            let json: serde_json::Value = serde_json::from_slice(
                &base64::engine::general_purpose::STANDARD
                    .decode(blob)
                    .unwrap(),
            )
            .unwrap();
            assert_eq!(json["viewerId"], "StiWebViewer");
            assert_eq!(json["clientGuid"], "abc12345");
            assert_eq!(json["exportFormat"], format.viewer_name());
            assert_eq!(json["exportSettings"]["PageRange"], "All");
            assert_eq!(json["version"], "2018.2.2");
        }
        // Persian text stays readable only in a Unicode PDF with its fonts inside.
        let pdf: serde_json::Value = serde_json::from_slice(
            &base64::engine::general_purpose::STANDARD
                .decode(report::parameters("g", ReportFormat::Pdf))
                .unwrap(),
        )
        .unwrap();
        assert_eq!(pdf["exportSettings"]["UseUnicode"], true);
        assert_eq!(pdf["exportSettings"]["EmbeddedFonts"], true);
        assert_eq!(ReportFormat::Pdf.extension(), "pdf");
        assert_eq!(ReportFormat::Word.extension(), "docx");
    }

    #[test]
    fn search_kinds_round_trip() {
        for k in SearchKind::EACH {
            assert_eq!(SearchKind::from_value(k.value()), Some(k));
            assert!(k.status().is_some());
        }
        assert_eq!(SearchKind::All.status(), None);
    }
}
