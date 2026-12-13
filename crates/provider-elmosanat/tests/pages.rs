//! The page readers against real pages captured from the server (`fixtures/elmosanat-html/`).

use domain::{Date, Minutes, PunchKind};
use provider_elmosanat::html::{self, Form};
use provider_elmosanat::pages::{self, LeaveType, ProcessState, ReportKind};
use provider_elmosanat::wire::{self, field};

fn fixture(name: &str) -> String {
    let path = format!(
        "{}/../../fixtures/elmosanat-html/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

fn d(y: i32, m: u8, day: u8) -> Date {
    Date::from_jalali(y, m, day).unwrap()
}

#[test]
fn empty_grids_on_get_are_empty_not_errors() {
    assert!(
        pages::punch_report(&fixture("mergeIOInDates.get.html"))
            .unwrap()
            .is_empty()
    );
    assert!(
        pages::leave_requests(&fixture("vacationList.get.html"))
            .unwrap()
            .is_empty()
    );
    assert!(
        pages::punch_requests(&fixture("ioList.get.html"))
            .unwrap()
            .is_empty()
    );
}

#[test]
fn wrong_page_is_an_error() {
    assert!(pages::punch_report(&fixture("eosDayWork.post.html")).is_err());
    assert!(pages::day_work(&fixture("eosLogin.get.html")).is_err());
}

#[test]
fn punch_report_for_mehr() {
    let rows = pages::punch_report(&fixture("mergeIOInDates.post.html")).unwrap();
    assert_eq!(rows.len(), 32);
    let first = &rows[0];
    assert_eq!(first.date, d(1405, 7, 1));
    assert_eq!(first.punch(), Some((PunchKind::In, Minutes::hm(7, 13))));
    assert_eq!(first.state, ProcessState::Transferred);
    assert_eq!(rows[1].punch(), Some((PunchKind::Out, Minutes::hm(17, 45))));

    let leave = rows
        .iter()
        .find(|r| r.date == d(1405, 7, 19) && r.kind == ReportKind::HourlyLeave)
        .unwrap();
    assert_eq!(
        (leave.start, leave.end),
        (Some(Minutes::hm(8, 0)), Some(Minutes::hm(11, 26)))
    );

    let last: Vec<_> = rows.iter().rev().take(2).collect();
    assert!(last.iter().all(|r| r.date == d(1405, 7, 22)));
    assert!(last.iter().all(|r| r.state == ProcessState::NotTransferred));
    assert_eq!(last[1].punch(), Some((PunchKind::In, Minutes::hm(9, 2))));
    assert_eq!(last[0].punch(), Some((PunchKind::Out, Minutes::hm(17, 40))));
}

#[test]
fn punch_report_for_nineteen_months() {
    let rows = pages::punch_report(&fixture("mergeIOInDates.1404-1405.post.html")).unwrap();
    assert_eq!(rows.len(), 753);
    let count = |k: ReportKind| rows.iter().filter(|r| r.kind == k).count();
    assert_eq!(count(ReportKind::In), 361);
    assert_eq!(count(ReportKind::Out), 361);
    assert_eq!(count(ReportKind::DailyLeave), 17);
    assert_eq!(count(ReportKind::HourlyLeave), 14);
    let multi_day = rows
        .iter()
        .find(|r| r.kind == ReportKind::DailyLeave && r.date == d(1404, 2, 13))
        .unwrap();
    assert_eq!(multi_day.end_date, Some(d(1404, 2, 14)));
    assert_eq!((multi_day.start, multi_day.end), (None, None));
}

#[test]
fn punch_requests_are_manual_punches() {
    let rows = pages::punch_requests(&fixture("ioList.post.html")).unwrap();
    assert_eq!(rows.len(), 20);
    assert_eq!(rows[0].id, "111415");
    assert_eq!(rows[0].date, d(1405, 7, 20));
    assert_eq!(rows[0].at, Minutes::hm(10, 7));
    assert_eq!(rows[0].kind, PunchKind::In);
    assert_eq!(rows[1].kind, PunchKind::Out);
}

#[test]
fn leave_archive() {
    let rows = pages::leave_requests(&fixture("vacationList.post.html")).unwrap();
    assert_eq!(rows.len(), 11);
    let hourly = &rows[0];
    assert_eq!(hourly.id, "3803");
    assert_eq!(hourly.kind, LeaveType::Hourly);
    assert_eq!(hourly.start_date, d(1405, 7, 20));
    assert_eq!(hourly.start_time, Some(Minutes::hm(8, 0)));
    assert_eq!(hourly.end_time, Some(Minutes::hm(10, 7)));
    let sick = rows.iter().find(|r| r.id == "598").unwrap();
    assert_eq!(sick.kind, LeaveType::Sick);
    assert_eq!(
        (sick.start_date, sick.end_date),
        (d(1405, 2, 15), d(1405, 2, 19))
    );
    assert_eq!(sick.start_time, None);
}

#[test]
fn day_work_is_the_systems_own_result() {
    let rows = pages::day_work(&fixture("eosDayWork.post.html")).unwrap();
    assert_eq!(rows.len(), 20);
    let first = rows[0];
    assert_eq!(first.date, d(1405, 7, 1));
    assert_eq!(first.presence, Minutes::hm(9, 0));
    assert_eq!(first.overtime, Minutes::hm(1, 32));
    assert_eq!(first.deficit, Minutes::ZERO);
    let leave_day = rows.iter().find(|r| r.date == d(1405, 7, 19)).unwrap();
    assert_eq!(
        (leave_day.presence, leave_day.leave),
        (Minutes::hm(5, 34), Minutes::hm(3, 26))
    );

    // The server remembers the last query per session: a GET after a View shows its rows again.
    assert_eq!(
        pages::day_work(&fixture("eosDayWork.get.html")).unwrap(),
        rows
    );

    let long = pages::day_work(&fixture("eosDayWork.1404-1405.post.html")).unwrap();
    assert_eq!(long.len(), 571);
}

#[test]
fn work_calendar_has_every_day_of_the_year() {
    let days = pages::work_calendar(&fixture("addVacation.work-calendar.post.html")).unwrap();
    assert_eq!(days.len(), 365);
    assert_eq!(days.iter().filter(|x| x.workday).count(), 246);
    assert_eq!(days[0].date, d(1405, 1, 1));
    assert!(!days[0].workday);
    let mehr_1 = days.iter().find(|x| x.date == d(1405, 7, 1)).unwrap();
    assert!(mehr_1.workday);
}

#[test]
fn leave_balance_and_name() {
    let page = fixture("addVacation.get.html");
    let b = pages::leave_balance(&page).unwrap();
    assert_eq!(b.to_end_of_last_period, Minutes::hm(118, 17));
    assert_eq!(b.to_end_of_year, Minutes::hm(204, 57));
    assert_eq!(pages::full_name(&page).as_deref(), Some("کاربر نمونه"));
}

#[test]
fn forms_carry_what_the_postbacks_need() {
    assert!(html::is_login_page(&fixture("eosLogin.get.html")));
    assert!(!html::is_login_page(&fixture("eosDayWork.get.html")));
    // A wrong password answers 200 with the login page again (now with a captcha), which the
    // client reports as invalid credentials.
    let failed = fixture("eosLogin.post-failed.html");
    assert!(html::is_login_page(&failed));
    assert!(failed.contains("txtCaptcha") && !fixture("eosLogin.get.html").contains("txtCaptcha"));

    let login = Form::parse(&fixture("eosLogin.get.html")).unwrap();
    for f in [
        field::USERNAME,
        field::ENCRYPTED_PASS,
        field::ENCRYPTED_NEW_PASS,
        field::SUBMIT_CLICKED,
    ] {
        assert!(login.has(f), "{f}");
    }
    assert!(
        !login.has("btnSubmit"),
        "the browser does not post the login button"
    );

    let report = Form::parse(&fixture("mergeIOInDates.get.html")).unwrap();
    assert_eq!(report.get(field::BEGIN_DATE), Some("1405/07/25"));
    assert!(report.has(field::END_DATE));

    let archive = Form::parse(&fixture("vacationList.get.html")).unwrap();
    assert_eq!(archive.get(field::SEARCH_KIND), Some("1"));

    let leave = Form::parse(&fixture("addVacation.get.html")).unwrap();
    assert!(!leave.has(field::BEGIN_TIME));
    let hourly = Form::parse(&fixture("addVacation.hourly.post.html")).unwrap();
    assert_eq!(hourly.get(field::LEAVE_TYPE), Some(wire::LEAVE_TYPE_HOURLY));
    assert!(hourly.has(field::BEGIN_TIME) && hourly.has(field::END_TIME));

    let punch = Form::parse(&fixture("addIoInfo.get.html")).unwrap();
    assert_eq!(punch.get(field::DIRECTION), Some(wire::DIRECTION_IN));
    for f in [field::BEGIN_DATE, field::BEGIN_TIME, field::PUNCH_NOTE] {
        assert!(punch.has(f), "punch form: {f}");
    }

    // Every field the client fills in an overtime permit request (never submitted yet).
    let overtime = Form::parse(&fixture("addExtraWorkRequest.get.html")).unwrap();
    for f in [
        field::BEGIN_DATE,
        field::END_DATE,
        field::BEGIN_TIME,
        field::END_TIME,
        field::PUNCH_NOTE,
    ] {
        assert!(overtime.has(f), "overtime form: {f}");
    }
    // Daily and sick leave: the dates and the note (the form before choosing a type).
    for f in [field::BEGIN_DATE, field::END_DATE, field::LEAVE_NOTE] {
        assert!(leave.has(f), "leave form: {f}");
    }
}

/// The overtime archive was captured with no rows: its columns are known only by header.
#[test]
fn overtime_archive_is_read_by_header() {
    assert_eq!(
        pages::overtime_requests(&fixture("extraWorkReqList.post.html")).unwrap(),
        vec![]
    );
    assert!(pages::overtime_requests(&fixture("vacationList.post.html")).is_err());
}

#[test]
fn home_profile_and_birthdays() {
    let home = pages::home(&fixture("default.get.html")).unwrap();
    assert_eq!(
        home.profile,
        pages::Profile {
            full_name: Some("کاربر نمونه".into()),
            personnel_no: Some("999".into()),
            birth_date: Some(d(1370, 8, 5)),
            part: Some("Other".into()),
            // The page writes «عمومي» with an Arabic ي.
            work_group: Some("عمومی".into()),
            ..Default::default()
        }
    );
    assert_eq!(home.birthdays, ["همکار نمونه"]);
    // Other pages have no profile table.
    assert!(pages::home(&fixture("addIoInfo.get.html")).is_err());
}

#[test]
fn the_punch_archive_is_paged() {
    let grid = wire::grid::PUNCH_REQUESTS;
    assert_eq!(html::pager(&fixture("ioList.get.html"), grid), None);
    let pager = html::pager(&fixture("ioList.post.html"), grid).unwrap();
    assert_eq!((pager.page, pager.pages), (1, 7));
    assert_eq!(
        pager.next,
        "ctl00$ContentPlaceHolder1$grdIOrequest$ctl00$ctl03$ctl01$ctl20"
    );
}

/// Read on 1405/07/25: up to the last holiday HR had entered (1405/06/08), the server's days off
/// are the built-in list's, plus the closures of 1405/04/13–16 that no list has. Nothing later
/// was marked yet (`app_core::build::holidays` lets the list fill in from there).
#[test]
fn the_built_in_holidays_are_the_servers_days_off() {
    use domain::{Weekday, holidays};
    let days = pages::work_calendar(&fixture("addVacation.work-calendar.post.html")).unwrap();
    let weekday = |d: domain::Date| !matches!(d.weekday(), Weekday::Thursday | Weekday::Friday);
    let entered = d(1405, 6, 8);
    let server: Vec<domain::Date> = days
        .iter()
        .filter(|x| !x.workday && weekday(x.date))
        .map(|x| x.date)
        .collect();
    assert_eq!(server.last(), Some(&entered));
    let closures: Vec<_> = (13..=16).map(|day| d(1405, 4, day)).collect();
    let mut expected: Vec<domain::Date> = days
        .iter()
        .map(|x| x.date)
        .filter(|&x| x <= entered && weekday(x) && holidays::name(x).is_some())
        .chain(closures)
        .collect();
    expected.sort();
    assert_eq!(server, expected);
}

/// A row click on the real archives (1405/08/16): the row is selected, its details panel shows
/// the request, and «حذف برگه» is offered.
#[test]
fn a_row_click_selects_the_request() {
    let open = pages::punch_requests(&fixture("ioList.open.post.html")).unwrap();
    assert_eq!(open.len(), 20);
    assert_eq!(open[0].id, "114221");
    let s = pages::selected_punch_request(&fixture("ioList.select-row.post.html"));
    assert_eq!(s.id.as_deref(), Some("114221"));
    assert_eq!(s.date, Some(d(1405, 8, 16)));
    assert_eq!(s.at, Some(Minutes::hm(10, 31)));
    assert_eq!(s.kind, Some(domain::PunchKind::In));
    assert!(s.can_delete);
    // Before a click nothing is selected, and there is nothing to delete.
    let none = pages::selected_punch_request(&fixture("ioList.open.post.html"));
    assert_eq!((none.id, none.can_delete), (None, false));

    let leaves = pages::leave_requests(&fixture("vacationList.open.post.html")).unwrap();
    assert_eq!(leaves[0].id, "4217");
    let s = pages::selected_leave(&fixture("vacationList.select-row.post.html"));
    assert_eq!(s.id.as_deref(), Some("4217"));
    assert_eq!(s.page_no.as_deref(), Some("4217"));
    assert!(s.can_delete);
}

/// The real summary page: the year and period fields, and «مشاهده جزئیات» only once a period is
/// shown (that button redirects to the detail page, whose «چاپ» is the report).
#[test]
fn period_work_leads_to_its_details() {
    use provider_elmosanat::html::{Form, has_control};
    use provider_elmosanat::wire::{button, field};
    let get = fixture("eosPeriodWork.get.html");
    let form = Form::parse(&get).unwrap();
    assert!(form.has(field::PERIOD) && form.has(field::YEARS));
    assert!(has_control(&get, button::SHOW_PERIOD_WORK));
    assert!(!has_control(&get, button::PERIOD_WORK_DETAIL));
    let shown = fixture("eosPeriodWork.post.html");
    assert!(has_control(&shown, button::PERIOD_WORK_DETAIL));
}
