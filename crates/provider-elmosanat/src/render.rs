//! Renders pages in the same shape as the real server, for `mock-elmosanat`.
//!
//! Only the parts the readers in `pages`/`html` rely on are reproduced: the form and its field
//! names, the grid ids and cell order, Persian digits and the server's labels. The round-trip
//! tests below keep the two sides in step; the fixture tests keep the readers on the real pages.

use std::fmt::Write;

use domain::{Date, Minutes, PunchKind};

use crate::pages::{
    CalendarDay, DayWork, Home, LeaveBalance, LeaveRequest, LeaveType, OvertimeRequest,
    ProcessState, PunchRequest, ReportKind, ReportRow,
};
use crate::wire::{self, SearchKind, button, class, col, field, grid, id, label, persian_digits};

const NO_RECORDS: &str = "اطلاعاتی برای نمایش موجود نیست";
/// Rows on a page of an archive grid.
pub const PAGE_SIZE: usize = 20;
/// How the real pager's Next button ends, after the grid's name.
const NEXT_PAGE: &str = "$ctl03$ctl01$ctl20";

/// Whether a postback is a grid's Next button.
pub fn is_next_page(target: &str) -> bool {
    target.ends_with(NEXT_PAGE)
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn date(d: Date) -> String {
    persian_digits(&wire::jalali(d))
}

fn clock(m: Option<Minutes>) -> String {
    m.map(|m| persian_digits(&wire::clock(m)))
        .unwrap_or_default()
}

fn span(m: Minutes) -> String {
    persian_digits(&wire::span(m))
}

fn weekday(d: Date) -> &'static str {
    use domain::Weekday::*;
    // As the server spells them, Arabic yeh included.
    match d.weekday() {
        Saturday => "شنبه",
        Sunday => "يکشنبه",
        Monday => "دوشنبه",
        Tuesday => "سه شنبه",
        Wednesday => "چهارشنبه",
        Thursday => "پنجشنبه",
        Friday => "جمعه",
    }
}

/// A form control.
pub enum Input<'a> {
    Hidden(&'a str, &'a str),
    Text(&'a str, &'a str),
    TextArea(&'a str, &'a str),
    Select(&'a str, &'a [(&'a str, &'a str)], &'a str),
    Radio(&'a str, &'a [(&'a str, &'a str)], &'a str),
    /// `type=button` that posts back with its own name as `__EVENTTARGET`.
    Button(&'a str, &'a str),
}

fn input(out: &mut String, i: &Input<'_>) {
    let id = |name: &str| name.replace('$', "_");
    match *i {
        Input::Hidden(n, v) => {
            let _ = write!(
                out,
                r#"<input type="hidden" name="{n}" id="{}" value="{}" />"#,
                id(n),
                esc(v)
            );
        }
        Input::Text(n, v) => {
            let _ = write!(
                out,
                r#"<input name="{n}" type="text" id="{}" value="{}" />"#,
                id(n),
                esc(v)
            );
        }
        Input::TextArea(n, v) => {
            let _ = write!(
                out,
                r#"<textarea name="{n}" id="{}">{}</textarea>"#,
                id(n),
                esc(v)
            );
        }
        Input::Select(n, opts, sel) => {
            let _ = write!(out, r#"<select name="{n}" id="{}">"#, id(n));
            for (v, text) in opts {
                let s = if *v == sel {
                    r#" selected="selected""#
                } else {
                    ""
                };
                let _ = write!(out, r#"<option{s} value="{v}">{}</option>"#, esc(text));
            }
            out.push_str("</select>");
        }
        Input::Radio(n, opts, sel) => {
            for (k, (v, text)) in opts.iter().enumerate() {
                let rid = format!("{}_{k}", id(n));
                let c = if *v == sel {
                    r#" checked="checked""#
                } else {
                    ""
                };
                let _ = write!(
                    out,
                    r#"<input id="{rid}" type="radio" name="{n}" value="{v}"{c} /><label for="{rid}">{}</label>"#,
                    esc(text)
                );
            }
        }
        Input::Button(n, text) => {
            let _ = write!(
                out,
                r#"<input type="button" name="{n}" value="{}" onclick="javascript:__doPostBack('{n}','')" id="{}" />"#,
                esc(text),
                id(n)
            );
        }
    }
}

/// A RadGrid table. `rows` are cell texts in DOM order.
pub fn grid_table(grid_id: &str, headers: &[&str], rows: &[Vec<String>]) -> String {
    grid_html(grid_id, headers, rows, "", None)
}

/// Page `page` (from 0) of an archive grid, with the pager when the rows don't fit on one. Past
/// the end it shows the last page, as RadGrid does.
fn paged_grid(grid_id: &str, headers: &[&str], rows: &[Vec<String>], page: usize) -> String {
    paged_grid_selected(grid_id, headers, rows, page, None)
}

/// `paged_grid` with row `selected` (an index on the page shown) selected, as a row click
/// leaves it.
fn paged_grid_selected(
    grid_id: &str,
    headers: &[&str],
    rows: &[Vec<String>],
    page: usize,
    selected: Option<usize>,
) -> String {
    let pages = rows.len().div_ceil(PAGE_SIZE).max(1);
    let page = page.min(pages - 1);
    let first = page * PAGE_SIZE;
    let last = rows.len().min(first + PAGE_SIZE);
    let pager = if pages > 1 {
        format!(
            r#"<tfoot><tr class="rgPager"><td colspan="{}"><input type="button" name="{}{NEXT_PAGE}" value=" " title="صفحه بعد" class="{}"><div class="rgWrap {}">صفحه <strong>{}</strong> از <strong>{pages}</strong>, مورد<strong>{}</strong>تا <strong>{last}</strong> از <strong>{}</strong>.</div></td></tr></tfoot>"#,
            headers.len(),
            grid_id.replace('_', "$"),
            class::PAGE_NEXT,
            class::PAGE_INFO,
            page + 1,
            first + 1,
            rows.len(),
        )
    } else {
        String::new()
    };
    grid_html(grid_id, headers, &rows[first..last], &pager, selected)
}

/// Each row's id is `{grid_id}__{i}`, as RadGrid numbers them (a row click names `i`).
fn grid_html(
    grid_id: &str,
    headers: &[&str],
    rows: &[Vec<String>],
    tfoot: &str,
    selected: Option<usize>,
) -> String {
    let mut out = format!(r#"<table class="rgMasterTable" id="{grid_id}"><thead><tr>"#);
    for h in headers {
        let _ = write!(out, r#"<th scope="col" class="rgHeader">{}</th>"#, esc(h));
    }
    let _ = write!(out, "</tr></thead>{tfoot}<tbody>");
    if rows.is_empty() {
        let _ = write!(
            out,
            r#"<tr class="rgNoRecords"><td colspan="{}">{NO_RECORDS}</td></tr>"#,
            headers.len()
        );
    }
    for (i, r) in rows.iter().enumerate() {
        let class = if i % 2 == 0 { "rgRow" } else { "rgAltRow" };
        let sel = if selected == Some(i) {
            " rgSelectedRow"
        } else {
            ""
        };
        let _ = write!(out, r#"<tr class="{class}{sel}" id="{grid_id}__{i}">"#);
        for c in r {
            let _ = write!(out, r#"<td align="center">{}</td>"#, esc(c));
        }
        out.push_str("</tr>");
    }
    out.push_str("</tbody></table>");
    out
}

/// An app page (`/eosWinkartWeb/…`): header with the user's name, then the form.
pub fn app_page(full_name: &str, viewstate: &str, inputs: &[Input<'_>], extra: &str) -> String {
    let mut form = String::new();
    for i in inputs {
        input(&mut form, i);
    }
    format!(
        r#"<!DOCTYPE html>
<html dir="rtl"><head><meta charset="utf-8" /><title>سیستم حضور و غیاب تحت وب</title></head><body>
<form method="post" action="./page.aspx" id="form1">
<input type="hidden" name="{et}" id="{et}" value="" />
<input type="hidden" name="{ea}" id="{ea}" value="" />
<input type="hidden" name="{vs}" id="{vs}" value="{viewstate}" />
<input type="hidden" name="__VIEWSTATEGENERATOR" id="__VIEWSTATEGENERATOR" value="MOCK" />
<input type="hidden" name="{ev}" id="{ev}" value="{viewstate}" />
<span id="{name_id}">{name}</span> با شماره پرسنلی: <span id="{perno}">۹۹۹</span>
{form}
{extra}
</form></body></html>"#,
        et = field::EVENT_TARGET,
        ea = field::EVENT_ARGUMENT,
        vs = field::VIEWSTATE,
        ev = field::EVENT_VALIDATION,
        name_id = id::FULL_NAME,
        perno = id::PERSONNEL_NO,
        name = esc(full_name),
    )
}

/// `/eosLogin.aspx`. `error` is shown after a failed login, which also asks for a captcha, as the real
/// page does (only in that session: a fresh one gets the plain page).
pub fn login_page(viewstate: &str, error: Option<&str>) -> String {
    format!(
        r#"<!DOCTYPE html>
<html dir="rtl"><head><meta charset="utf-8" /><title>سیستم حضور و غیاب تحت وب</title></head><body>
<form name="form1" method="post" action="./eosLogin.aspx" id="form1" autocomplete="off">
<input type="hidden" name="__LASTFOCUS" id="__LASTFOCUS" value="" />
<input type="hidden" name="{et}" id="{et}" value="" />
<input type="hidden" name="{ea}" id="{ea}" value="" />
<input type="hidden" name="{vs}" id="{vs}" value="{viewstate}" />
<input type="hidden" name="__VIEWSTATEGENERATOR" id="__VIEWSTATEGENERATOR" value="MOCK" />
<input type="hidden" name="{ev}" id="{ev}" value="{viewstate}" />
<input type="hidden" name="{ep}" id="{ep}" value="" />
<input type="hidden" name="{enp}" id="{enp}" value="" />
<input type="hidden" name="{sc}" id="{sc}" value="" />
<input name="{user}" type="text" id="{user}" />
<input type="password" id="txtPassword" />
{captcha}<input type="submit" name="btnSubmit" value="ورود" onclick="btnLogin_click(); return false;" id="btnSubmit" />
<span id="lblError" style="color:Red;">{error}</span>
</form></body></html>"#,
        et = field::EVENT_TARGET,
        ea = field::EVENT_ARGUMENT,
        vs = field::VIEWSTATE,
        ev = field::EVENT_VALIDATION,
        ep = field::ENCRYPTED_PASS,
        enp = field::ENCRYPTED_NEW_PASS,
        sc = field::SUBMIT_CLICKED,
        user = field::USERNAME,
        error = esc(error.unwrap_or("")),
        captcha = if error.is_some() {
            r#"<img id="imgCaptcha" src="eosWinkartClass/CaptchaHandler.ashx" alt="Captcha" />
<input name="txtCaptcha" type="text" id="txtCaptcha" />
"#
        } else {
            ""
        },
    )
}

fn date_inputs<'a>(begin: &'a str, end: &'a str) -> [Input<'a>; 2] {
    [
        Input::Text(field::BEGIN_DATE, begin),
        Input::Text(field::END_DATE, end),
    ]
}

/// `PUNCH_REPORT` with the rows of one View.
pub fn punch_report(
    full_name: &str,
    vs: &str,
    begin: &str,
    end: &str,
    rows: &[ReportRow],
) -> String {
    let cells: Vec<Vec<String>> = rows
        .iter()
        .map(|r| {
            let mut c = vec![String::new(); col::report::LEN];
            c[col::report::STAGE] = match r.kind {
                ReportKind::HourlyLeave | ReportKind::DailyLeave => "تائید نهایی".into(),
                _ => String::new(),
            };
            c[col::report::STATUS] = match r.state {
                ProcessState::Transferred => label::TRANSFERRED.into(),
                ProcessState::NotTransferred => label::NOT_TRANSFERRED.into(),
                ProcessState::Other => "نامشخص".into(),
            };
            c[col::report::KIND] = match &r.kind {
                ReportKind::In => label::IN.into(),
                ReportKind::Out => label::OUT.into(),
                ReportKind::HourlyLeave => label::HOURLY_LEAVE.into(),
                ReportKind::DailyLeave => label::DAILY_LEAVE.into(),
                ReportKind::Other(s) => s.clone(),
            };
            c[col::report::END_DATE] = r.end_date.map(date).unwrap_or_default();
            c[col::report::END_TIME] = clock(r.end);
            c[col::report::START_TIME] = clock(r.start);
            c[col::report::DATE] = date(r.date);
            c[7] = weekday(r.date).into();
            c
        })
        .collect();
    let headers = [
        "مرحله",
        "وضعیت",
        "نوع",
        "تاریخ خروج",
        "ساعت خروج",
        "ساعت ورود",
        "تاریخ",
        "روز",
    ];
    let [b, e] = date_inputs(begin, end);
    app_page(
        full_name,
        vs,
        &[b, e, Input::Button(button::VIEW, "مشاهده")],
        &grid_table(grid::PUNCH_REPORT, &headers, &cells),
    )
}

/// `DAY_WORK` with the rows of one View.
pub fn day_work(full_name: &str, vs: &str, begin: &str, end: &str, rows: &[DayWork]) -> String {
    let cells: Vec<Vec<String>> = rows
        .iter()
        .map(|r| {
            let mut c = vec![String::new(); col::day_work::LEN];
            c[col::day_work::PRESENCE] = span(r.presence);
            c[col::day_work::MISSION] = span(r.mission);
            c[col::day_work::LEAVE] = span(r.leave);
            c[col::day_work::OVERTIME] = span(r.overtime);
            c[col::day_work::DEFICIT] = span(r.deficit);
            c[5] = weekday(r.date).into();
            c[col::day_work::DATE] = date(r.date);
            c
        })
        .collect();
    let headers = [
        "میزان حضور",
        "ماموریت",
        "مرخصی",
        "کل اضافه کار",
        "کل کسر کار",
        "روز هفته",
        "تاریخ",
    ];
    let [b, e] = date_inputs(begin, end);
    app_page(
        full_name,
        vs,
        &[b, e, Input::Button(button::VIEW, "مشاهده")],
        &grid_table(grid::DAY_WORK, &headers, &cells),
    )
}

const SEARCH_KINDS: [(&str, &str); 6] = [
    ("1", "درخواست های جدید و در حال پیگیری"),
    ("2", "درخواست های تائید شده"),
    ("3", "درخواست های پذیرفته نشده"),
    ("4", "درخواست های برگشت خورده"),
    ("5", "تمامی درخواست ها"),
    ("7", "درخواست های در حالت تعلیق"),
];

fn status_text(kind: SearchKind) -> &'static str {
    match kind {
        SearchKind::Approved => label::FINAL_APPROVAL,
        SearchKind::Rejected => "پذیرفته نشده",
        SearchKind::Returned => "برگشت خورده",
        SearchKind::Suspended => "تعلیق",
        SearchKind::InProgress | SearchKind::All => "در حال پیگیری",
    }
}

fn archive_page(
    full_name: &str,
    vs: &str,
    begin: &str,
    end: &str,
    kind: SearchKind,
    grid: String,
) -> String {
    let [b, e] = date_inputs(begin, end);
    app_page(
        full_name,
        vs,
        &[
            b,
            e,
            Input::Select(field::SEARCH_KIND, &SEARCH_KINDS, kind.value()),
            Input::Button(button::SEARCH, "جستجو"),
        ],
        &grid,
    )
}

/// `LEAVE_LIST` after a Search with filter `kind`.
pub fn leave_list(
    full_name: &str,
    vs: &str,
    begin: &str,
    end: &str,
    kind: SearchKind,
    page: usize,
    rows: &[LeaveRequest],
) -> String {
    leave_list_selected(full_name, vs, begin, end, kind, page, rows, None)
}

/// `leave_list` after a click on row `selected` of the page shown: that row selected, and the
/// details panel with its request number, «حذف برگه» and «ویرایش برگه» (as seen 1405/08/16).
#[allow(clippy::too_many_arguments)]
pub fn leave_list_selected(
    full_name: &str,
    vs: &str,
    begin: &str,
    end: &str,
    kind: SearchKind,
    page: usize,
    rows: &[LeaveRequest],
    selected: Option<usize>,
) -> String {
    let cells: Vec<Vec<String>> = rows
        .iter()
        .map(|r| {
            let mut c = vec![String::new(); col::leaves::LEN];
            c[col::leaves::STATUS] = status_text(kind).into();
            c[2] = persian_digits(&wire::jalali(r.start_date)[5..]);
            c[col::leaves::END_TIME] = clock(r.end_time);
            c[col::leaves::END_DATE] = date(r.end_date);
            c[col::leaves::START_TIME] = clock(r.start_time);
            c[col::leaves::START_DATE] = date(r.start_date);
            c[7] = persian_digits(&r.start_date.jalali().year.to_string());
            c[8] = "۱".into();
            c[col::leaves::ID] = r.id.clone();
            c[col::leaves::KIND] = match &r.kind {
                LeaveType::Hourly => label::LEAVE_HOURLY.into(),
                LeaveType::Daily => label::LEAVE_DAILY.into(),
                LeaveType::Sick => label::LEAVE_SICK.into(),
                LeaveType::Women => label::LEAVE_WOMEN.into(),
                LeaveType::Other(s) => s.clone(),
            };
            c
        })
        .collect();
    let headers = [
        "توضیحات",
        "وضعیت",
        "تاریخ درخواست",
        "ساعت پایان",
        "تاریخ پایان",
        "ساعت شروع",
        "تاریخ شروع",
        "سال",
        "نوع دیتابیس",
        "شماره برگه",
        "نوع مرخصی",
    ];
    let panel = selected
        .and_then(|i| rows.get(page * PAGE_SIZE + i))
        .map(|r| {
            details_panel(
                "ctl00_ContentPlaceHolder1_pnlvacationDetail",
                &[(id::PANEL_PAGE_NO, persian_digits(&r.id))],
            )
        })
        .unwrap_or_default();
    archive_page(
        full_name,
        vs,
        begin,
        end,
        kind,
        format!(
            "{}{panel}",
            paged_grid_selected(grid::LEAVES, &headers, &cells, page, selected)
        ),
    )
}

/// A selected request's details, as spans by id, and its two buttons.
fn details_panel(panel_id: &str, spans: &[(&str, String)]) -> String {
    let mut out = format!(r#"<div id="{panel_id}">"#);
    for (span_id, text) in spans {
        let _ = write!(out, r#"<span id="{span_id}">{}</span>"#, esc(text));
    }
    for (name, label) in [(button::DELETE, "حذف برگه"), (button::EDIT, "ویرایش برگه")]
    {
        input(&mut out, &Input::Button(name, label));
    }
    out.push_str("</div>");
    out
}

/// `PUNCH_REQUESTS` after a Search with filter `kind`.
pub fn punch_requests(
    full_name: &str,
    vs: &str,
    begin: &str,
    end: &str,
    kind: SearchKind,
    page: usize,
    rows: &[PunchRequest],
) -> String {
    punch_requests_selected(full_name, vs, begin, end, kind, page, rows, None)
}

/// `punch_requests` after a click on row `selected` of the page shown: that row selected, and
/// the details panel with its date, time and direction, «حذف برگه» and «ویرایش برگه».
#[allow(clippy::too_many_arguments)]
pub fn punch_requests_selected(
    full_name: &str,
    vs: &str,
    begin: &str,
    end: &str,
    kind: SearchKind,
    page: usize,
    rows: &[PunchRequest],
    selected: Option<usize>,
) -> String {
    let cells: Vec<Vec<String>> = rows
        .iter()
        .map(|r| {
            let mut c = vec![String::new(); col::punch_requests::LEN];
            c[1] = "1".into();
            c[2] = "10".into();
            c[3] = match r.kind {
                PunchKind::In => "1".into(),
                PunchKind::Out => "2".into(),
            };
            c[col::punch_requests::STATUS] = status_text(kind).into();
            c[5] = date(r.date);
            c[6] = "۰۹:۰۰".into();
            c[col::punch_requests::DIRECTION] = match r.kind {
                PunchKind::In => label::IN.into(),
                PunchKind::Out => label::OUT.into(),
            };
            c[col::punch_requests::TIME] = clock(Some(r.at));
            c[col::punch_requests::DATE] = date(r.date);
            c[col::punch_requests::ID] = r.id.clone();
            c
        })
        .collect();
    let headers = [
        "سال",
        "نوع پایگاه داده",
        "",
        "",
        "وضعیت",
        "تاریخ ثبت",
        "ساعت ثبت",
        "نوع برگه",
        "ورود/خروج",
        "ساعت",
        "تاریخ",
        "",
    ];
    let panel = selected
        .and_then(|i| rows.get(page * PAGE_SIZE + i))
        .map(|r| {
            details_panel(
                "ctl00_ContentPlaceHolder1_pnlIoDetail",
                &[
                    (id::PANEL_DATE, date(r.date)),
                    (id::PANEL_TIME, clock(Some(r.at))),
                    (
                        id::PANEL_DIRECTION,
                        match r.kind {
                            PunchKind::In => label::IN.into(),
                            PunchKind::Out => label::OUT.into(),
                        },
                    ),
                ],
            )
        })
        .unwrap_or_default();
    archive_page(
        full_name,
        vs,
        begin,
        end,
        kind,
        format!(
            "{}{panel}",
            paged_grid_selected(grid::PUNCH_REQUESTS, &headers, &cells, page, selected)
        ),
    )
}

const LEAVE_TYPES: [(&str, &str); 5] = [
    ("0", "انتخاب کنید"),
    (wire::LEAVE_TYPE_DAILY, "استحقاقي روزانه"),
    (wire::LEAVE_TYPE_HOURLY, "استحقاقي ساعتي"),
    (wire::LEAVE_TYPE_SICK, "استعلاجي"),
    (wire::LEAVE_TYPE_WOMEN, label::LEAVE_WOMEN),
];

/// `ADD_LEAVE`. `leave_type` is the selected `ddlVacationList` value; hourly adds the time
/// fields. `calendar` fills the work-calendar panel (after `btnWorkCalendar`). `message`
/// is the server's answer to a submit.
pub fn leave_form(
    full_name: &str,
    vs: &str,
    leave_type: &str,
    balance: LeaveBalance,
    calendar: Option<&[CalendarDay]>,
    message: Option<&str>,
) -> String {
    let mut inputs = vec![Input::Select(field::LEAVE_TYPE, &LEAVE_TYPES, leave_type)];
    if leave_type == wire::LEAVE_TYPE_HOURLY {
        inputs.push(Input::Text(field::BEGIN_TIME, ""));
        inputs.push(Input::Text(field::END_TIME, ""));
    }
    inputs.extend([
        Input::Text(field::BEGIN_DATE, ""),
        Input::Text(field::END_DATE, ""),
        Input::TextArea(field::LEAVE_NOTE, ""),
        Input::Button(button::SUBMIT, "ثبت مرخصی"),
        Input::Button(button::WORK_CALENDAR, "تقویم کاری"),
    ]);
    let mut extra = format!(
        r#"مانده مرخصی تا پایان دوره قبل: <span id="{}">{}</span> مانده مرخصی تا پایان سال : <span id="{}">{}</span>"#,
        id::BALANCE_TO_PERIOD,
        span(balance.to_end_of_last_period),
        id::BALANCE_TO_YEAR,
        span(balance.to_end_of_year),
    );
    if let Some(m) = message {
        let _ = write!(
            extra,
            r#"<span id="ctl00_ContentPlaceHolder1_lblMessage" style="color:Red;">{}</span>"#,
            esc(m)
        );
    }
    extra.push_str(r#"<div id="ctl00_ContentPlaceHolder1_workCalendarPanel">"#);
    if let Some(days) = calendar {
        let cells: Vec<Vec<String>> = days
            .iter()
            .map(|d| {
                vec![
                    if d.workday {
                        label::WORKDAY
                    } else {
                        label::HOLIDAY
                    }
                    .into(),
                    date(d.date),
                    weekday(d.date).into(),
                ]
            })
            .collect();
        extra.push_str(&grid_table(
            grid::WORK_CALENDAR,
            &["وضعیت", "تاریخ", "روز هفته"],
            &cells,
        ));
    }
    extra.push_str("</div>");
    app_page(full_name, vs, &inputs, &extra)
}

const DIRECTIONS: [(&str, &str); 2] = [(wire::DIRECTION_IN, "ورود"), (wire::DIRECTION_OUT, "خروج")];

/// `ADD_PUNCH`. `message` is the server's answer to a submit.
pub fn punch_form(full_name: &str, vs: &str, message: Option<&str>) -> String {
    let extra = message
        .map(|m| {
            format!(
                r#"<span id="ctl00_ContentPlaceHolder1_lblError">{}</span><font color="Red">*</font>"#,
                esc(m)
            )
        })
        .unwrap_or_default();
    app_page(
        full_name,
        vs,
        &[
            Input::Text(field::BEGIN_DATE, ""),
            Input::Text(field::BEGIN_TIME, ""),
            Input::Radio(field::DIRECTION, &DIRECTIONS, wire::DIRECTION_IN),
            Input::TextArea(field::PUNCH_NOTE, ""),
            Input::Button(button::SUBMIT, "ثبت"),
        ],
        &extra,
    )
}

/// `ADD_OVERTIME`. `message` is the server's answer to a submit.
pub fn overtime_form(full_name: &str, vs: &str, message: Option<&str>) -> String {
    let extra = message
        .map(|m| {
            format!(
                r#"<span id="ctl00_ContentPlaceHolder1_lblMessage" style="color:Red;">{}</span>"#,
                esc(m)
            )
        })
        .unwrap_or_default();
    app_page(
        full_name,
        vs,
        &[
            Input::Text(field::BEGIN_DATE, ""),
            Input::Text(field::END_DATE, ""),
            Input::Text(field::BEGIN_TIME, ""),
            Input::Text(field::END_TIME, ""),
            Input::TextArea(field::PUNCH_NOTE, ""),
            Input::Button(button::SUBMIT, "ثبت"),
            Input::Button(button::WORK_CALENDAR, "تقویم کاری"),
        ],
        &extra,
    )
}

/// `OVERTIME_REQUESTS` after a Search with filter `kind`: the captured page's eleven columns,
/// in its header order.
pub fn overtime_requests(
    full_name: &str,
    vs: &str,
    begin: &str,
    end: &str,
    kind: SearchKind,
    page: usize,
    rows: &[OvertimeRequest],
) -> String {
    let headers = [
        "سال",
        "وضعیت",
        "تاریخ درخواست",
        label::COL_END_TIME,
        label::COL_END_DATE,
        label::COL_START_TIME,
        label::COL_START_DATE,
        label::COL_ID,
        "",
        "",
        "",
    ];
    let cells: Vec<Vec<String>> = rows
        .iter()
        .map(|r| {
            let mut c = vec![String::new(); headers.len()];
            c[0] = persian_digits(&r.date.jalali().year.to_string());
            c[1] = status_text(kind).into();
            c[2] = persian_digits(&wire::jalali(r.date)[5..]);
            c[3] = clock(Some(r.end));
            c[4] = date(r.date);
            c[5] = clock(Some(r.start));
            c[6] = date(r.date);
            c[7] = r.id.clone();
            c
        })
        .collect();
    archive_page(
        full_name,
        vs,
        begin,
        end,
        kind,
        paged_grid(grid::OVERTIME, &headers, &cells, page),
    )
}

/// `HOME` (profile page): the «مشخصات فردی» table as the real page lays it out (value cell,
/// then its label), then one birthday line per colleague.
pub fn home(full_name: &str, vs: &str, home: &Home) -> String {
    let p = &home.profile;
    let v = |s: &Option<String>| esc(s.as_deref().unwrap_or(""));
    let pair = |value: String, name: &str| {
        format!(
            r#"<td class="{val}">{value}</td><td class="{lab}">{name}</td>"#,
            val = class::VALUE,
            lab = class::LABEL,
        )
    };
    let mut extra = String::from(r#"<table><tr><td colspan="6">مشخصات فردی&nbsp;<hr></td></tr>"#);
    let _ = write!(
        extra,
        r#"<tr><td></td><td></td><td></td>{}</tr>"#,
        pair(v(&p.full_name), label::PROFILE_NAME),
    );
    let _ = write!(
        extra,
        r#"<tr><td></td>{}{}</tr>"#,
        pair(
            p.birth_date.map(date).unwrap_or_default(),
            label::PROFILE_BIRTH_DATE
        ),
        pair(
            persian_digits(&v(&p.personnel_no)),
            label::PROFILE_PERSONNEL_NO
        ),
    );
    let _ = write!(
        extra,
        r#"<tr><td></td>{}{}</tr>"#,
        pair(v(&p.part), label::PROFILE_PART),
        pair(v(&p.work_group), label::PROFILE_WORK_GROUP),
    );
    for name in &home.birthdays {
        let _ = write!(
            extra,
            r#"<tr><td colspan="6" class="{val}">{before}{name} {after} <br></td></tr>"#,
            val = class::VALUE,
            before = label::BIRTHDAY_BEFORE,
            name = esc(name),
            after = label::BIRTHDAY_AFTER,
        );
    }
    extra.push_str("</table>");
    app_page(full_name, vs, &[], &extra)
}

/// `PERIOD_WORK`: the year and period chosen, and once `shown`, «مشاهده جزئیات».
pub fn period_work(full_name: &str, vs: &str, year: i32, period: u8, shown: bool) -> String {
    let years: Vec<(String, String)> = (1401..=1406)
        .map(|y: i32| (y.to_string(), persian_digits(&y.to_string())))
        .collect();
    let periods: Vec<(String, String)> = (1..=12u8)
        .map(|p| (p.to_string(), persian_digits(&p.to_string())))
        .collect();
    let years: Vec<(&str, &str)> = years
        .iter()
        .map(|(v, t)| (v.as_str(), t.as_str()))
        .collect();
    let periods: Vec<(&str, &str)> = periods
        .iter()
        .map(|(v, t)| (v.as_str(), t.as_str()))
        .collect();
    let (y, p) = (year.to_string(), period.to_string());
    let mut inputs = vec![
        Input::Select(field::PERIOD, &periods, &p),
        Input::Select(field::YEARS, &years, &y),
        Input::Button(button::SHOW_PERIOD_WORK, "نمایش کارکرد"),
    ];
    if shown {
        inputs.push(Input::Button(button::PERIOD_WORK_DETAIL, "مشاهده جزئیات"));
    }
    app_page(full_name, vs, &inputs, "")
}

/// `PERIOD_WORK_DETAIL` of `year`/`period`: what the client needs of it is «چاپ».
pub fn period_work_detail(full_name: &str, vs: &str, year: i32, period: u8) -> String {
    let link = format!(
        r#"<a id="{}" href="reports/rpPersonelPeriodWorkDetail.aspx?Y={year}&amp;POM=P&amp;P={period}" target="_blank"><img src="../App_Themes/eosMainThem/icons/45491.png" /></a>"#,
        id::PRINT_LINK
    );
    app_page(full_name, vs, &[], &link)
}

/// The period report's page: the Stimulsoft viewer, which names the report it caches as
/// `clientGuid` (the only thing the client reads from it). `query` is the page's own query
/// (`Y=1405&POM=P&P=7`), which the viewer's form posts back to.
pub fn period_report_page(query: &str, guid: &str) -> String {
    format!(
        concat!(
            r#"<!DOCTYPE html PUBLIC "-//W3C//DTD XHTML 1.0 Transitional//EN" "http://www.w3.org/TR/xhtml1/DTD/xhtml1-transitional.dtd">"#,
            r#"<html xmlns="http://www.w3.org/1999/xhtml"><head><title> وب کارت </title></head><body>"#,
            r#"<form name="form1" method="post" action="./rpPersonelPeriodWorkDetail.aspx?{query}" id="form1">"#,
            r#"<div><input type="hidden" name="__VIEWSTATE" id="__VIEWSTATE" value="/wEmock" /></div>"#,
            r#"<span id="StiWebViewer" style="display:inline-block;height:700px;width:100%;"></span>"#,
            r#"<script type="text/javascript">var jsStiWebViewer = new StiJsViewer({{options:{{"viewerId":"StiWebViewer","#,
            r#""clientGuid":"{guid}","theme":"Office2013WhiteBlue"}}}});</script>"#,
            r#"</form></body></html>"#
        ),
        query = esc(query),
        guid = guid
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::html::{Form, is_login_page};
    use crate::pages;

    fn d(day: u8) -> Date {
        Date::from_jalali(1405, 7, day).unwrap()
    }

    #[test]
    fn the_period_work_pages_lead_to_the_print_out() {
        let page = period_work("نام", "vs", 1405, 7, false);
        let form = Form::parse(&page).unwrap();
        assert_eq!(form.get(field::PERIOD), Some("7"));
        assert_eq!(form.get(field::YEARS), Some("1405"));
        assert!(!crate::html::has_control(&page, button::PERIOD_WORK_DETAIL));
        let shown = period_work("نام", "vs", 1405, 7, true);
        assert!(crate::html::has_control(&shown, button::PERIOD_WORK_DETAIL));
        let detail = period_work_detail("نام", "vs", 1405, 7);
        assert_eq!(
            pages::print_link(&detail).as_deref(),
            Some("reports/rpPersonelPeriodWorkDetail.aspx?Y=1405&POM=P&P=7")
        );
        assert_eq!(pages::print_link(&page), None);
    }

    #[test]
    fn the_period_report_page_names_its_report() {
        let guid = "454c4c65c9f34efda7dc94aa3b7adbc3";
        let page = period_report_page("Y=1405&POM=P&P=7", guid);
        assert_eq!(pages::report_guid(&page).unwrap(), guid);
        assert!(!is_login_page(&page));
        assert!(page.contains("rpPersonelPeriodWorkDetail.aspx?Y=1405&amp;POM=P&amp;P=7"));
        // A page that names none, or a mangled one, is refused rather than guessed at.
        assert!(pages::report_guid("<html><body>x</body></html>").is_err());
        assert!(pages::report_guid(r#"{"clientGuid":"ab"}"#).is_err());
        assert!(pages::report_guid(r#"{"clientGuid":"abcdef0123"#).is_err());
    }

    #[test]
    fn report_round_trips() {
        let rows = vec![
            ReportRow {
                date: d(1),
                kind: ReportKind::In,
                start: Some(Minutes::hm(7, 0)),
                end: None,
                end_date: None,
                state: ProcessState::Transferred,
            },
            ReportRow {
                date: d(1),
                kind: ReportKind::Out,
                start: None,
                end: Some(Minutes::hm(17, 32)),
                end_date: Some(d(1)),
                state: ProcessState::NotTransferred,
            },
            ReportRow {
                date: d(2),
                kind: ReportKind::DailyLeave,
                start: None,
                end: None,
                end_date: Some(d(3)),
                state: ProcessState::Transferred,
            },
        ];
        let page = punch_report("نام", "vs", "1405/07/01", "1405/07/30", &rows);
        assert_eq!(pages::punch_report(&page).unwrap(), rows);
        assert_eq!(pages::full_name(&page).as_deref(), Some("نام"));
        let form = Form::parse(&page).unwrap();
        assert_eq!(form.get(field::BEGIN_DATE), Some("1405/07/01"));
        assert!(
            pages::punch_report(&punch_report("n", "vs", "", "", &[]))
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn home_round_trips() {
        let home = Home {
            profile: crate::pages::Profile {
                full_name: Some("کاربر نمونه".into()),
                personnel_no: Some("385".into()),
                birth_date: Some(Date::from_jalali(1370, 7, 19).unwrap()),
                part: Some("Other".into()),
                work_group: Some("عمومی".into()),
                ..Default::default()
            },
            birthdays: vec!["همکار یک".into(), "همکار دو".into()],
            occasions: vec![],
        };
        let page = super::home("کاربر نمونه", "vs", &home);
        assert_eq!(pages::home(&page).unwrap(), home);
        let empty = Home {
            profile: crate::pages::Profile {
                personnel_no: Some("1".into()),
                ..Default::default()
            },
            birthdays: vec![],
            occasions: vec![],
        };
        assert_eq!(pages::home(&super::home("n", "vs", &empty)).unwrap(), empty);
    }

    #[test]
    fn archives_round_trip() {
        let leaves = vec![
            LeaveRequest {
                id: "3803".into(),
                kind: LeaveType::Hourly,
                start_date: d(20),
                start_time: Some(Minutes::hm(8, 0)),
                end_date: d(20),
                end_time: Some(Minutes::hm(10, 30)),
            },
            LeaveRequest {
                id: "L-x-1".into(),
                kind: LeaveType::Sick,
                start_date: d(2),
                start_time: None,
                end_date: d(4),
                end_time: None,
            },
            LeaveRequest {
                id: "L-w-1".into(),
                kind: LeaveType::Women,
                start_date: d(7),
                start_time: None,
                end_date: d(7),
                end_time: None,
            },
        ];
        let page = leave_list(
            "n",
            "vs",
            "1405/06/01",
            "1405/09/01",
            SearchKind::Approved,
            0,
            &leaves,
        );
        assert_eq!(pages::leave_requests(&page).unwrap(), leaves);
        assert_eq!(
            Form::parse(&page).unwrap().get(field::SEARCH_KIND),
            Some("2")
        );

        let punches = vec![PunchRequest {
            id: "111415".into(),
            date: d(20),
            at: Minutes::hm(10, 30),
            kind: PunchKind::Out,
        }];
        let page = punch_requests("n", "vs", "", "", SearchKind::InProgress, 0, &punches);
        assert_eq!(pages::punch_requests(&page).unwrap(), punches);

        let overtime = vec![OvertimeRequest {
            id: "412".into(),
            date: d(22),
            start: Minutes::hm(17, 0),
            end: Minutes::hm(19, 30),
        }];
        let page = overtime_requests("n", "vs", "", "", SearchKind::Approved, 0, &overtime);
        assert_eq!(pages::overtime_requests(&page).unwrap(), overtime);
        assert_eq!(
            pages::overtime_requests(&overtime_requests(
                "n",
                "vs",
                "",
                "",
                SearchKind::All,
                0,
                &[]
            ))
            .unwrap(),
            vec![]
        );
    }

    #[test]
    fn day_work_calendar_and_balance_round_trip() {
        let rows = vec![DayWork {
            date: d(1),
            presence: Minutes::hm(9, 0),
            mission: Minutes::ZERO,
            leave: Minutes::hm(0, 42),
            overtime: Minutes::hm(1, 32),
            deficit: Minutes(1),
        }];
        assert_eq!(
            pages::day_work(&day_work("n", "vs", "", "", &rows)).unwrap(),
            rows
        );

        let balance = LeaveBalance {
            to_end_of_last_period: Minutes::hm(118, 17),
            to_end_of_year: Minutes::hm(204, 57),
        };
        let cal = vec![
            CalendarDay {
                date: d(1),
                workday: true,
            },
            CalendarDay {
                date: d(2),
                workday: false,
            },
        ];
        let page = leave_form(
            "n",
            "vs",
            wire::LEAVE_TYPE_HOURLY,
            balance,
            Some(&cal),
            None,
        );
        assert_eq!(pages::leave_balance(&page).unwrap(), balance);
        assert_eq!(pages::work_calendar(&page).unwrap(), cal);
        let form = Form::parse(&page).unwrap();
        assert!(form.has(field::BEGIN_TIME));
        let daily = Form::parse(&leave_form(
            "n",
            "vs",
            wire::LEAVE_TYPE_DAILY,
            balance,
            None,
            None,
        ))
        .unwrap();
        assert!(!daily.has(field::BEGIN_TIME));
    }

    #[test]
    fn login_and_punch_forms() {
        let page = login_page("vs", Some("اسم کاربری یا رمز ورود صحیح نمی باشد"));
        assert!(is_login_page(&page));
        let form = Form::parse(&page).unwrap();
        assert!(form.has(field::ENCRYPTED_PASS) && !form.has("btnSubmit"));
        let punch = Form::parse(&punch_form("n", "vs", None)).unwrap();
        assert_eq!(punch.get(field::DIRECTION), Some(wire::DIRECTION_IN));
        assert!(!is_login_page(&home("n", "vs", &Home::default())));
    }
}
