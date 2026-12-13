//! The adapter's mapping, on the answers captured from the real system (1405/08/23,
//! `fixtures/elmosanat-es-json/`). No network.

use domain::{ApprovalStatus, Date, DateRange, Minutes, PunchKind, PunchSource};
use provider_es::json::{
    DailyData, DayRow, Envelope, ExtraWorkRow, IoRange, IoRow, RemainVacation, UserProfile,
    WorkingYears,
};
use provider_es::map;
use serde::de::DeserializeOwned;

fn fixture<T: DeserializeOwned>(name: &str) -> T {
    let path = format!(
        "{}/../../fixtures/elmosanat-es-json/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    let capture: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}")),
    )
    .unwrap();
    let envelope: Envelope<T> = serde_json::from_value(capture["response"].clone())
        .unwrap_or_else(|e| panic!("{name}: {e}"));
    envelope.data.unwrap_or_else(|| panic!("{name}: no Data"))
}

fn j(y: i32, m: u8, d: u8) -> Date {
    Date::from_jalali(y, m, d).unwrap()
}

fn year() -> DateRange {
    DateRange {
        start: j(1405, 1, 1),
        end: j(1405, 12, 29),
    }
}

/// «کارکرد» of every captured period (periodId 13–21 are periods 1–9 of 1405).
fn periods() -> Vec<Vec<DayRow>> {
    (13..=21)
        .map(|p| {
            fixture::<DailyData>(&format!(
                "DailyFunctionality.GetDailyFunctionalityData.p{p}.json"
            ))
            .days
        })
        .collect()
}

#[test]
fn every_captured_punch_is_read_whole() {
    let mut all = Vec::new();
    for rows in periods() {
        all.extend(map::punches_of(&rows, year()).expect("every punch has its time and direction"));
    }
    assert_eq!(all.len(), 111, "the captured answers hold 111 punches");
    assert!(
        all.iter().all(|p| p.status == ApprovalStatus::Approved),
        "«کارکرد» holds approved punches"
    );
    assert!(all.iter().all(|p| p.source == PunchSource::Device));
    // 1405/08/11 (not calculated by the system yet) has three pairs.
    let day: Vec<_> = all.iter().filter(|p| p.date == j(1405, 8, 11)).collect();
    assert_eq!(day.len(), 6);
    assert_eq!(day.iter().filter(|p| p.kind == PunchKind::In).count(), 3);
    assert_eq!(day.first().unwrap().at, Minutes::hm(7, 1));
    assert_eq!(day.last().unwrap().at, Minutes::hm(16, 26));
}

#[test]
fn punches_outside_the_range_are_left_out() {
    let rows = &periods()[7]; // period 8, 1405/07/21–08/20
    let one_day = DateRange {
        start: j(1405, 7, 22),
        end: j(1405, 7, 22),
    };
    let p = map::punches_of(rows, one_day).unwrap();
    assert_eq!(p.len(), 2);
    assert_eq!((p[0].at, p[1].at), (Minutes::hm(9, 2), Minutes::hm(17, 40)));
}

#[test]
fn a_punch_missing_its_time_or_direction_is_refused_not_dropped() {
    let row = |time: Option<&str>, kind: Option<i64>| DayRow {
        day: "1405/08/01".into(),
        io: vec![IoRow {
            date: Some("1405/08/01".into()),
            time: time.map(Into::into),
            kind,
            state: Some(2),
            source: Some(0),
        }],
        ..DayRow::default()
    };
    let r = year();
    assert!(map::punches_of(&[row(Some("08:00"), Some(1))], r).is_ok());
    assert!(map::punches_of(&[row(None, Some(1))], r).is_err());
    assert!(map::punches_of(&[row(Some("08:00"), None)], r).is_err());
    assert!(map::punches_of(&[row(Some("08:00"), Some(9))], r).is_err());
}

#[test]
fn request_statuses_map_as_documented() {
    use ApprovalStatus::*;
    assert_eq!(map::approval(Some(2)), Approved);
    assert_eq!(map::approval(Some(3)), Rejected);
    assert_eq!(map::approval(Some(7)), Rejected);
    for open in [Some(0), Some(1), Some(4), Some(5), Some(6), Some(8), None] {
        assert_eq!(map::approval(open), Pending, "{open:?}");
    }
}

#[test]
fn the_systems_results_skip_days_it_has_not_calculated() {
    let rows = &periods()[7];
    let results = map::day_work_of(rows, year()).unwrap();
    let dates: Vec<_> = results.iter().map(|d| d.date).collect();
    // 08/11, 08/13, 08/16 and 08/18 have punches but were never calculated.
    for d in [(8, 11), (8, 13), (8, 16), (8, 18)] {
        assert!(
            !dates.contains(&j(1405, d.0, d.1)),
            "{d:?} is not calculated"
        );
    }
    let day = results.iter().find(|d| d.date == j(1405, 7, 22)).unwrap();
    assert_eq!(day.presence, Minutes::hm(8, 38));
    assert_eq!(day.deficit, Minutes::hm(1, 2));
    assert_eq!(day.overtime, Minutes::hm(0, 40));
    assert_eq!(day.leave, Minutes::ZERO);
}

#[test]
fn leaves_are_read_only_where_the_day_is_wholly_covered() {
    for rows in periods() {
        assert!(map::leaves_of(&rows, year()).unwrap().is_empty());
    }
    let day = |vacation: &str, with_punches: bool| DayRow {
        day: "1405/08/02".into(),
        calculated: Some(1),
        considered: Some(540),
        vacation: vacation.into(),
        io: if with_punches {
            vec![IoRow {
                date: Some("1405/08/02".into()),
                time: Some("08:00".into()),
                kind: Some(1),
                state: Some(2),
                source: Some(0),
            }]
        } else {
            vec![]
        },
        ..DayRow::default()
    };
    let r = year();
    let whole = map::leaves_of(&[day("9:00", false)], r).unwrap();
    assert_eq!(whole.len(), 1);
    assert_eq!(whole[0].date, j(1405, 8, 2));
    assert_eq!(whole[0].status, ApprovalStatus::Approved);
    // Hourly: the minutes are there, the interval is not, so nothing is guessed.
    assert!(map::leaves_of(&[day("2:00", false)], r).unwrap().is_empty());
    assert!(map::leaves_of(&[day("9:00", true)], r).unwrap().is_empty());
}

#[test]
fn the_calendar_flags_fridays_and_official_holidays() {
    let cal =
        map::calendar_of(&fixture::<IoRange>("Shared.GetEmployeeIoInRange.1405.json")).unwrap();
    assert_eq!(cal.len(), 365);
    assert_eq!(cal.iter().filter(|d| !d.workday).count(), 75);
    // Nowruz and a Friday are off; an ordinary Saturday is not.
    let off = |d: Date| !cal.iter().find(|c| c.date == d).unwrap().workday;
    assert!(off(j(1405, 1, 1)));
    assert!(!off(j(1405, 8, 17)));
    // Thursdays are not marked: the policy's work weekdays decide those.
    let thursday = j(1405, 8, 21);
    assert_eq!(thursday.weekday(), domain::Weekday::Thursday);
    assert!(!off(thursday));
    let friday = j(1405, 8, 22);
    assert_eq!(friday.weekday(), domain::Weekday::Friday);
    assert!(off(friday));
}

#[test]
fn balance_profile_and_years() {
    let b = map::balance_of(&fixture::<RemainVacation>(
        "Shared.GetRemainVacationForChart.json",
    ))
    .unwrap();
    assert_eq!(b.to_end_of_last_period, Minutes::hm(34, 40));
    assert_eq!(b.to_end_of_year, Minutes::hm(86, 40));

    let home = map::home_of(
        &fixture::<UserProfile>("TADashboard.GetUserProfile.json"),
        Some("عمومی".into()),
        vec![],
        vec![],
    );
    assert_eq!(home.profile.full_name.as_deref(), Some("نام نمونه"));
    assert_eq!(home.profile.personnel_no.as_deref(), Some("1000"));
    // The captured account has an e-mail (scrubbed) but no job position or phone: empty is none.
    assert_eq!(home.profile.email.as_deref(), Some("user@example.com"));
    assert_eq!(home.profile.job_title, None);
    assert_eq!(home.profile.phone, None);
    assert_eq!(home.profile.work_group.as_deref(), Some("عمومی"));

    let years = fixture::<WorkingYears>(
        "EmployeeSpecialWorkDeficitManagement.GetAllWorkingYearsForEmployee.json",
    );
    assert_eq!(years.years.len(), 1);
    assert_eq!(years.current, Some(1));
}

#[test]
fn birthday_rows_are_names_or_objects_with_one() {
    use serde_json::json;
    let rows = vec![
        json!("علی"),
        json!({"FullName": "رضا"}),
        json!({"Other": 1}),
        json!(3),
    ];
    assert_eq!(map::birthday_names(&rows), vec!["علی", "رضا"]);
}

#[test]
fn the_work_group_is_the_newest_days_up_to_today() {
    // Every captured day, calculated or not, names «عمومی».
    for rows in periods() {
        let last = rows.iter().filter_map(|r| map_day(&r.day)).max().unwrap();
        assert_eq!(map::work_group_of(&rows, last).as_deref(), Some("عمومی"));
    }
    let row = |day: &str, group: &str| DayRow {
        day: day.into(),
        work_group: group.into(),
        ..DayRow::default()
    };
    let rows = [
        row("1405/08/21", "عمومي"),
        row("1405/08/22", "شیفت"),
        row("1405/08/23", ""),
        row("1405/08/24", "آینده"),
    ];
    // Newest up to today, an empty one skipped, a later day not read, Arabic ي folded.
    assert_eq!(
        map::work_group_of(&rows, j(1405, 8, 23)).as_deref(),
        Some("شیفت")
    );
    assert_eq!(
        map::work_group_of(&rows[..1], j(1405, 8, 23)).as_deref(),
        Some("عمومی")
    );
    assert_eq!(map::work_group_of(&rows, j(1405, 8, 20)), None);
}

fn map_day(text: &str) -> Option<Date> {
    provider_es::wire::parse_jalali(text)
}

#[test]
fn todays_description_keeps_only_its_text() {
    use serde_json::json;
    // The capture: one empty string.
    let captured: Vec<serde_json::Value> =
        fixture("NavbarNotification.GetCalendarDayDescription.json");
    assert!(map::day_notes(&captured).is_empty());
    let rows = vec![
        json!(" روز دانشجو "),
        json!(""),
        json!("روز دانشجو"),
        json!(3),
    ];
    assert_eq!(map::day_notes(&rows), vec!["روز دانشجو"]);
}

#[test]
fn the_overtime_archive_was_empty_and_reads_as_nothing() {
    let rows: Vec<ExtraWorkRow> =
        fixture("DailyExtraWorkPermission.GetExtraWorkRegisterationSheets.1405.json");
    assert!(rows.is_empty());
    assert!(map::overtimes_of(&rows, year()).is_empty());
}

#[test]
fn an_overtime_row_is_an_hourly_permit_or_left_out() {
    // No row was ever seen filled: these use the grid's field names, in both orders the other
    // archives write a day and a time.
    let row = |v: serde_json::Value| serde_json::from_value::<ExtraWorkRow>(v).unwrap();
    let hourly = row(serde_json::json!({
        "Id": 41, "PermissionTypeInText": "ساعتی", "LocalizedExtraWorkDate": "1405/08/20",
        "LocalizedDayOfWeekInText": "سه شنبه", "ExtraWorkValue": "02:00",
        "LocalizedBeginDateTimeDateInText": "1405/08/20 17:00",
        "LocalizedEndDateTimeDateInText": "19:00:00 - 1405/08/20",
        "LocalizedRequestDateInText": "1405/08/20", "LocalizedAcceptanceStateInText": "ثبت اولیه",
        "AcceptanceState": 0
    }));
    let (status, p) = map::overtime_of(&hourly).unwrap();
    assert_eq!(status, ApprovalStatus::Pending);
    assert_eq!(p.id, "41");
    assert_eq!(p.date, j(1405, 8, 20));
    assert_eq!((p.start, p.end), (Minutes::hm(17, 0), Minutes::hm(19, 0)));

    // The status from its text when the number is missing.
    let text = |s: &str| {
        let mut r = hourly.clone();
        r.state = None;
        r.state_text = s.into();
        map::overtime_of(&r).unwrap().0
    };
    assert_eq!(text("تایید شده"), ApprovalStatus::Approved);
    assert_eq!(text("تأیید شده"), ApprovalStatus::Approved);
    assert_eq!(text("رد شده"), ApprovalStatus::Rejected);
    assert_eq!(text("رد شده توسط جانشین مرخصی"), ApprovalStatus::Rejected);
    assert_eq!(text("در حال بررسی"), ApprovalStatus::Pending);
    let mut approved = hourly.clone();
    approved.state = Some(2);
    assert_eq!(
        map::overtime_of(&approved).unwrap().0,
        ApprovalStatus::Approved
    );

    // A daily permit is a duration with no times: left out, never drawn as «۰۰:۰۰ تا …».
    let daily = row(serde_json::json!({
        "Id": 42, "PermissionTypeInText": "روزانه", "LocalizedExtraWorkDate": "1405/08/21",
        "ExtraWorkValue": "02:00", "LocalizedAcceptanceStateInText": "ثبت اولیه"
    }));
    assert!(map::overtime_of(&daily).is_none());
    // No id, times the wrong way round, or another day's end: left out too.
    let mut no_id = hourly.clone();
    no_id.id = None;
    assert!(map::overtime_of(&no_id).is_none());
    let mut backwards = hourly.clone();
    backwards.end_text = "1405/08/20 16:00".into();
    assert!(map::overtime_of(&backwards).is_none());
    let mut overnight = hourly.clone();
    overnight.end_text = "1405/08/21 01:00".into();
    assert!(map::overtime_of(&overnight).is_none());

    // Only the range's permits; the rest counted, not shown.
    let rows = [hourly.clone(), daily];
    let in_range = map::overtimes_of(&rows, year());
    assert_eq!(in_range.len(), 1);
    let elsewhere = DateRange {
        start: j(1405, 9, 1),
        end: j(1405, 9, 30),
    };
    assert!(map::overtimes_of(&rows, elsewhere).is_empty());
}

// ---- Filing (1405/08/27): what the user's own request looked like, in `write/`.

fn range(a: (i32, u8, u8), b: (i32, u8, u8)) -> DateRange {
    DateRange {
        start: j(a.0, a.1, a.2),
        end: j(b.0, b.1, b.2),
    }
}

fn write_capture(name: &str) -> serde_json::Value {
    let path = format!(
        "{}/../../fixtures/elmosanat-es-json/write/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    serde_json::from_str(&std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}")))
        .unwrap()
}

/// The fixture's `{E}` placeholder, replaced by an employee id (as a string, where it was one).
fn with_id(v: &serde_json::Value, id: &str) -> serde_json::Value {
    match v {
        serde_json::Value::String(s) if s == "{E}" => serde_json::json!(id),
        serde_json::Value::Array(a) => a.iter().map(|x| with_id(x, id)).collect(),
        serde_json::Value::Object(o) => o
            .iter()
            .map(|(k, x)| (k.clone(), with_id(x, id)))
            .collect::<serde_json::Map<_, _>>()
            .into(),
        other => other.clone(),
    }
}

#[test]
fn the_request_body_is_the_one_the_plus_form_sent() {
    let capture = write_capture("RegisterIo.AddIo.json");
    let want = with_id(&capture["body"], "4242");
    // The reason is what the user typed into that form: the server wants one.
    assert_eq!(want["RequestReason"], "دورکاری");
    let got = map::add_io_body(
        4242,
        j(1405, 8, 24),
        Minutes::hm(8, 0),
        PunchKind::In,
        "دورکاری",
        "",
    );
    assert_eq!(got, want, "every key and type is the real request's");

    // An exit is Type 2, the reason and the note go to their own fields, and there are never
    // coordinates (that is the GPS check-in).
    let exit = map::add_io_body(
        4242,
        j(1405, 8, 24),
        Minutes::hm(17, 5),
        PunchKind::Out,
        "ثبت دستی تردد",
        "note",
    );
    assert_eq!(exit["Type"], 2);
    assert_eq!(exit["DateTime"], "1405/08/24 17:05:00");
    assert_eq!(exit["RequestReason"], "ثبت دستی تردد");
    assert_eq!(exit["Description"], "note");
    assert!(exit.get("Latitude").is_none() && exit.get("Longitude").is_none());
    assert_eq!(exit["hasMobile"], false);
}

#[test]
fn the_dialogs_body_that_the_real_server_refused_is_not_what_we_build() {
    let refused = write_capture("RegisterIo.AddIo.refused-417.json");
    assert_eq!(refused["status"], 417);
    let ours = map::add_io_body(
        4242,
        j(1405, 8, 24),
        Minutes::hm(8, 0),
        PunchKind::In,
        "دورکاری",
        "",
    );
    assert!(ours.get("OrgDateTimeInText").is_none() && ours.get("OrgRecordIOType").is_none());
}

#[test]
fn the_first_real_archive_row_is_a_pending_entry() {
    use domain::Punch;
    use provider_es::json::ArchiveRow;
    let rows: Vec<ArchiveRow> =
        fixture("write/IoSheetsArchive.GetIoSheetsArchiveGridData.after-add.json");
    assert_eq!(rows.len(), 1);
    assert_eq!(
        map::request_of(&rows[0]).unwrap(),
        (j(1405, 8, 24), Minutes::hm(8, 0), PunchKind::In)
    );
    // State 0 «ثبت اولیه» is open: it counts as a pending punch by hand.
    let pending = Punch {
        date: j(1405, 8, 24),
        at: Minutes::hm(8, 0),
        kind: PunchKind::In,
        status: ApprovalStatus::Pending,
        source: PunchSource::Manual,
    };
    assert_eq!(
        map::open_requests_of(&rows, year(), &[]).unwrap(),
        vec![pending]
    );
    // Not in the range asked for, or already a punch in «کارکرد» (the store keys a punch by
    // day, time and direction): none.
    assert!(
        map::open_requests_of(&rows, range((1405, 7, 1), (1405, 7, 30)), &[])
            .unwrap()
            .is_empty()
    );
    let have = Punch {
        status: ApprovalStatus::Approved,
        source: PunchSource::Device,
        ..pending
    };
    assert!(
        map::open_requests_of(&rows, year(), &[have])
            .unwrap()
            .is_empty()
    );
}

#[test]
fn approved_rows_are_left_to_karkard_refused_ones_are_rejected_and_one_punch_is_one_row() {
    use provider_es::json::ArchiveRow;
    let row = |id: i64, state: i64, time: &str, kind: &str| ArchiveRow {
        id,
        date: "۱۴۰۵/۰۸/۲۴".into(), // Persian digits are read too
        time: time.into(),
        state: Some(state),
        kind: kind.into(),
    };
    let rows = [
        row(1, 2, "08:00", "ورود"), // approved: «کارکرد» has it
        row(2, 3, "09:00", "ورود"), // rejected
        row(3, 7, "10:00", "خروج"), // rejected by the replacement…
        row(4, 0, "10:00", "خروج"), // …and asked again: the open one wins
        row(5, 6, "11:00", "ورود"), // two open rows for one punch are one
        row(6, 5, "11:00", "ورود"),
    ];
    let open = map::open_requests_of(&rows, year(), &[]).unwrap();
    let got: Vec<_> = open.iter().map(|p| (p.at, p.kind, p.status)).collect();
    assert_eq!(
        got,
        vec![
            (Minutes::hm(9, 0), PunchKind::In, ApprovalStatus::Rejected),
            (Minutes::hm(10, 0), PunchKind::Out, ApprovalStatus::Pending),
            (Minutes::hm(11, 0), PunchKind::In, ApprovalStatus::Pending),
        ]
    );
    // A row that can't be read is refused, not skipped: a request never goes missing quietly.
    let bad = ArchiveRow {
        kind: "؟".into(),
        ..row(7, 0, "08:00", "ورود")
    };
    assert!(map::open_requests_of(&[bad], year(), &[]).is_err());
}

#[test]
fn the_archive_window_covers_the_punchs_day_and_today() {
    let w = |a: (i32, u8, u8), b: (i32, u8, u8), this_year: i32| {
        let r = range(a, b);
        provider_es::archive_window(r, this_year)
    };
    // This year: whole of it.
    assert_eq!(
        w((1405, 8, 21), (1405, 8, 21), 1405),
        (j(1405, 1, 1), j(1405, 12, 29))
    );
    // An old day is filed today, in a later year: the window reaches it.
    assert_eq!(
        w((1404, 3, 1), (1404, 3, 31), 1405),
        (j(1404, 1, 1), j(1405, 12, 29))
    );
    // A range running into next year reaches its end.
    let last = domain::jalali_month_len(1406, 12);
    assert_eq!(
        w((1405, 12, 1), (1406, 1, 10), 1405),
        (j(1405, 1, 1), j(1406, 12, last))
    );
}

#[test]
fn the_captured_leave_types_are_classified_and_none_is_guessed() {
    use provider::LeaveSort as S;
    let rows: Vec<provider_es::json::VacationType> =
        fixture("EmployeePanelVacation.WebGetVacationListByEmployeeIdForVacationRegistration.json");
    let types = map::leave_types_of(&rows);
    let got: Vec<(i64, S)> = types.iter().map(|t| (t.id, t.sort)).collect();
    assert_eq!(
        got,
        [
            (10002, S::Hourly),
            (10006, S::UnpaidSick),
            (10007, S::Unpaid),
            (10004, S::Sick),
            (10003, S::Daily),
            (10005, S::Women),
        ]
    );
    // The daily entitled type draws on the hourly one's quota.
    let daily = types.iter().find(|t| t.sort == S::Daily).unwrap();
    assert_eq!((daily.quota, daily.hourly), (10002, false));
    // The built-in list (used until the system's is read) is the same.
    assert_eq!(map::builtin_leave_types(), types);

    // A type it can't place is left out, never folded into another.
    let odd: Vec<provider_es::json::VacationType> = serde_json::from_value(serde_json::json!([
        { "Id": 1, "Name": "مرخصی ازدواج", "VacationKind": 1, "VacationTypeId": 1 },
        { "Id": 2, "Name": "مرخصی استعلاجی ساعتی", "VacationKind": 0, "VacationTypeId": 2 },
    ]))
    .unwrap();
    assert!(map::leave_types_of(&odd).is_empty());
}

#[test]
fn a_leave_archive_row_is_read_whatever_names_its_fields() {
    use provider::LeaveSort as S;
    let types = map::builtin_leave_types();
    let row = |v: serde_json::Value| -> provider_es::json::LeaveRow {
        serde_json::from_value(v).unwrap()
    };

    // The grid's columns: the type by name, the days localized.
    let r = map::leave_request_of(
        &row(serde_json::json!({
            "Id": 71, "Name": "مرخصی استحقاقی روزانه", "LocalizedBeginDateInText": "1405/08/25",
            "LocalizedEndDateInText": "1405/08/26", "AcceptanceState": 0
        })),
        &types,
    )
    .unwrap();
    assert_eq!(r.id, 71);
    assert_eq!(r.sort, S::Daily);
    assert_eq!(r.days, range((1405, 8, 25), (1405, 8, 26)));
    assert_eq!(r.times, None);
    assert_eq!(r.status, ApprovalStatus::Pending);

    // The edit dialog's: its id, the type by id, times on their own, Persian digits.
    let r = map::leave_request_of(
        &row(serde_json::json!({
            "VacationRegistraionId": 72, "VacationId": 10002, "BeginDateInText": "۱۴۰۵/۰۸/۲۶",
            "EndDateInText": "۱۴۰۵/۰۸/۲۶", "BeginTime": "08:00", "EndTime": "10:30", "AcceptanceState": 3
        })),
        &types,
    )
    .unwrap();
    assert_eq!((r.id, r.sort), (72, S::Hourly));
    assert_eq!(r.times, Some((Minutes::hm(8, 0), Minutes::hm(10, 30))));
    assert_eq!(r.status, ApprovalStatus::Rejected);

    // A localized day with its time beside it.
    let r = map::leave_request_of(
        &row(serde_json::json!({
            "Id": 73, "VacationId": 10002, "LocalizedBeginDateInText": "1405/08/27 14:00",
            "LocalizedEndDateInText": "1405/08/27 17:00"
        })),
        &types,
    )
    .unwrap();
    assert_eq!(r.times, Some((Minutes::hm(14, 0), Minutes::hm(17, 0))));

    // No id, or no day: not placed.
    assert!(map::leave_request_of(&row(serde_json::json!({ "Name": "مرخصی بدون حقوق روزانه", "LocalizedBeginDateInText": "1405/08/25" })), &types).is_err());
    assert!(
        map::leave_request_of(
            &row(serde_json::json!({ "Id": 9, "Name": "مرخصی بدون حقوق روزانه" })),
            &types
        )
        .is_err()
    );
}

#[test]
fn open_leave_requests_are_whole_days_or_timed_hours() {
    use domain::LeaveKind as K;
    let types = map::builtin_leave_types();
    let rows: Vec<provider_es::json::LeaveRow> = serde_json::from_value(serde_json::json!([
        // Two unpaid days, pending.
        { "Id": 1, "VacationId": 10007, "LocalizedBeginDateInText": "1405/08/25", "LocalizedEndDateInText": "1405/08/26", "AcceptanceState": 0 },
        // Approved: «کارکرد» has it, so it isn't read from here.
        { "Id": 2, "VacationId": 10003, "LocalizedBeginDateInText": "1405/08/27", "LocalizedEndDateInText": "1405/08/27", "AcceptanceState": 2 },
        // Hourly without its times: left out rather than guessed.
        { "Id": 3, "VacationId": 10002, "LocalizedBeginDateInText": "1405/08/28", "AcceptanceState": 0 },
        // Outside the range.
        { "Id": 4, "VacationId": 10004, "LocalizedBeginDateInText": "1405/09/10", "AcceptanceState": 0 },
        // Refused hourly with times.
        { "Id": 5, "VacationId": 10002, "LocalizedBeginDateInText": "1405/08/29", "BeginTime": "15:00", "EndTime": "17:00", "AcceptanceState": 7 },
    ]))
    .unwrap();
    let leaves = map::open_leaves_of(&rows, &types, range((1405, 8, 1), (1405, 8, 30)));
    let got: Vec<(Date, K, ApprovalStatus, String)> = leaves
        .iter()
        .map(|l| (l.date, l.kind, l.status, l.id.clone()))
        .collect();
    assert_eq!(
        got,
        [
            (
                j(1405, 8, 25),
                K::Unpaid,
                ApprovalStatus::Pending,
                "1@1405/08/25".into()
            ),
            (
                j(1405, 8, 26),
                K::Unpaid,
                ApprovalStatus::Pending,
                "1@1405/08/26".into()
            ),
            (
                j(1405, 8, 29),
                K::Hourly {
                    start: Minutes::hm(15, 0),
                    end: Minutes::hm(17, 0)
                },
                ApprovalStatus::Rejected,
                "5".into()
            ),
        ]
    );
}

/// «کارکرد» has only a whole-day leave's minutes, so it reads as the daily leave; the approved
/// archive row covering the day names it (a tester's women's day showed as «روزانه», 1405/09/18).
#[test]
fn approved_whole_day_leaves_take_their_kind_from_the_archive() {
    use domain::LeaveKind as K;
    let types = map::builtin_leave_types();
    let rows: Vec<provider_es::json::LeaveRow> = serde_json::from_value(serde_json::json!([
        { "Id": 1, "VacationId": 10005, "LocalizedBeginDateInText": "1405/08/23", "AcceptanceState": 2 },
        { "Id": 2, "VacationId": 10004, "LocalizedBeginDateInText": "1405/09/07", "LocalizedEndDateInText": "1405/09/08", "AcceptanceState": 2 },
        { "Id": 3, "VacationId": 10003, "LocalizedBeginDateInText": "1405/09/10", "AcceptanceState": 2 },
        // Still waiting: not what «کارکرد» approved.
        { "Id": 4, "VacationId": 10005, "LocalizedBeginDateInText": "1405/09/12", "AcceptanceState": 0 },
        // Hours of one day don't name a whole-day leave.
        { "Id": 5, "VacationId": 10002, "LocalizedBeginDateInText": "1405/09/14", "BeginTime": "08:00", "EndTime": "10:00", "AcceptanceState": 2 },
        // A row Shenavar can't read changes nothing.
        { "Id": 6, "VacationId": 99999, "LocalizedBeginDateInText": "1405/09/16", "AcceptanceState": 2 },
    ]))
    .unwrap();
    let day = |m, d| domain::Leave {
        id: format!("es:1405/{m:02}/{d:02}"),
        date: j(1405, m, d),
        kind: K::Daily,
        status: ApprovalStatus::Approved,
    };
    let mut leaves = vec![
        day(8, 23),
        day(9, 7),
        day(9, 8),
        day(9, 10),
        day(9, 12),
        day(9, 14),
        day(9, 16),
        day(9, 20),
    ];
    map::name_whole_day_leaves(&mut leaves, &rows, &types);
    let got: Vec<(u8, u8, K)> = leaves
        .iter()
        .map(|l| (l.date.jalali().month, l.date.jalali().day, l.kind))
        .collect();
    assert_eq!(
        got,
        [
            (8, 23, K::Women),
            (9, 7, K::Sick),
            (9, 8, K::Sick),
            (9, 10, K::Daily),
            (9, 12, K::Daily),
            (9, 14, K::Daily),
            (9, 16, K::Daily),
            (9, 20, K::Daily),
        ]
    );
    // The ids stay «کارکرد»'s, so the day keeps one leave across syncs.
    assert_eq!(leaves[0].id, "es:1405/08/23");
}

/// «کارکرد» has a day's leave minutes, not when they were, so an hourly leave approved on the
/// system's own site is read from the archive with its times (a tester's 1405/09/09: in at 11:45
/// after a leave from 08:00, charged 6:53 while the system charged nothing, 1405/09/18). A day
/// «کارکرد» calculated with no leave keeps none: an admin may have removed it.
#[test]
fn approved_hourly_leaves_come_from_the_archive_where_karkard_agrees() {
    use domain::LeaveKind as K;
    let types = map::builtin_leave_types();
    let rows: Vec<provider_es::json::LeaveRow> = serde_json::from_value(serde_json::json!([
        // «کارکرد» counted 3:45 of leave that day.
        { "Id": 1, "VacationId": 10002, "LocalizedBeginDateInText": "1405/09/09", "BeginTime": "08:00", "EndTime": "11:45", "AcceptanceState": 2 },
        // Not calculated yet: counts, as a pending one does.
        { "Id": 2, "VacationId": 10002, "LocalizedBeginDateInText": "1405/09/16", "BeginTime": "15:00", "EndTime": "17:00", "AcceptanceState": 2 },
        // Calculated with no leave: removed by an admin, so not counted.
        { "Id": 3, "VacationId": 10002, "LocalizedBeginDateInText": "1405/09/10", "BeginTime": "08:00", "EndTime": "09:00", "AcceptanceState": 2 },
        // A day «کارکرد» doesn't have at all: counts.
        { "Id": 4, "VacationId": 10002, "LocalizedBeginDateInText": "1405/09/17", "BeginTime": "16:00", "EndTime": "17:00", "AcceptanceState": 2 },
        // Pending ones come from open_leaves_of, whole days from «کارکرد», hours without times never.
        { "Id": 5, "VacationId": 10002, "LocalizedBeginDateInText": "1405/09/11", "BeginTime": "08:00", "EndTime": "10:25", "AcceptanceState": 0 },
        { "Id": 6, "VacationId": 10003, "LocalizedBeginDateInText": "1405/09/07", "AcceptanceState": 2 },
        { "Id": 7, "VacationId": 10002, "LocalizedBeginDateInText": "1405/09/14", "AcceptanceState": 2 },
        // Outside the range.
        { "Id": 8, "VacationId": 10002, "LocalizedBeginDateInText": "1405/10/01", "BeginTime": "08:00", "EndTime": "09:00", "AcceptanceState": 2 },
    ]))
    .unwrap();
    let days: Vec<provider_es::json::DayRow> = serde_json::from_value(serde_json::json!([
        { "DayInText": "1405/09/09", "UiShiftCalculation": 1, "ConsideredWork": 540, "VacAmtTotalVacationToHourAndMinute": "03:45" },
        { "DayInText": "1405/09/10", "UiShiftCalculation": 1, "ConsideredWork": 540, "VacAmtTotalVacationToHourAndMinute": "00:00" },
        { "DayInText": "1405/09/16", "ConsideredWork": 540 },
    ]))
    .unwrap();
    let days: Vec<&provider_es::json::DayRow> = days.iter().collect();
    let leaves =
        map::approved_hourly_leaves_of(&rows, &types, &days, range((1405, 9, 1), (1405, 9, 30)));
    let got: Vec<(u8, K, ApprovalStatus, String)> = leaves
        .iter()
        .map(|l| (l.date.jalali().day, l.kind, l.status, l.id.clone()))
        .collect();
    let hours = |a, b| K::Hourly {
        start: Minutes::hm(a, 0),
        end: Minutes::hm(b, if b == 11 { 45 } else { 0 }),
    };
    assert_eq!(
        got,
        [
            (9, hours(8, 11), ApprovalStatus::Approved, "1".into()),
            (16, hours(15, 17), ApprovalStatus::Approved, "2".into()),
            (17, hours(16, 17), ApprovalStatus::Approved, "4".into()),
        ]
    );
}

#[test]
fn a_leave_archive_it_cannot_read_stops_a_filing_rather_than_risk_a_second_one() {
    use provider::LeaveSort as S;
    let types = map::builtin_leave_types();
    let rows = |v: serde_json::Value| -> Vec<provider_es::json::LeaveRow> {
        serde_json::from_value(v).unwrap()
    };
    let day = range((1405, 8, 25), (1405, 8, 25));

    // Empty, or every row read: the check passes.
    assert!(map::leave_archive_readable(&[], &types, S::Daily, day).is_ok());
    let good = rows(serde_json::json!([
        { "Id": 1, "VacationId": 10003, "LocalizedBeginDateInText": "1405/08/20", "AcceptanceState": 0 }
    ]));
    assert!(map::leave_archive_readable(&good, &types, S::Daily, day).is_ok());

    // A row named some other way than the code suggests: it might be this very leave, so nothing goes.
    let odd = rows(serde_json::json!([
        { "RequestId": 2, "VacationTitle": "مرخصی استحقاقی روزانه", "FromDate": "1405/08/25" }
    ]));
    assert!(map::leave_archive_readable(&odd, &types, S::Daily, day).is_err());

    // An hourly row of that day without its times can't be told from the one being filed.
    let untimed = rows(serde_json::json!([
        { "Id": 3, "VacationId": 10002, "LocalizedBeginDateInText": "1405/08/25", "AcceptanceState": 0 }
    ]));
    assert!(map::leave_archive_readable(&untimed, &types, S::Hourly, day).is_err());
    assert!(map::leave_archive_readable(&untimed, &types, S::Daily, day).is_ok());
}

// ---- Missions (captured 1405/09/07: the user's own «دورکاری» of 1405/08/26)

#[test]
fn the_telework_mission_is_the_hourly_one_named_so() {
    let types: Vec<provider_es::json::MissionType> =
        fixture("RegisterMission.WebGetMissionListByEmployeeIdForMissionRegistration.json");
    assert_eq!(types.len(), 2, "دورکاری and the trip abroad");
    let t = map::telework_mission(&types).expect("the account has one");
    assert_eq!((t.id, t.name.as_str(), t.kind), (10002, "دورکاری", Some(0)));
    // Without one named so, the default hourly kind; a daily kind never.
    let others: Vec<_> = types
        .iter()
        .cloned()
        .map(|mut t| {
            t.name = format!("نوع {}", t.id);
            t
        })
        .collect();
    assert_eq!(map::telework_mission(&others).map(|t| t.id), Some(10002));
    let daily: Vec<_> = types
        .iter()
        .filter(|t| t.kind == Some(1))
        .cloned()
        .collect();
    assert!(map::telework_mission(&daily).is_none());
}

#[test]
fn the_real_mission_row_is_an_entry_and_an_exit_pending() {
    let rows: Vec<provider_es::json::MissionRow> =
        fixture("MissionSheetsArchive.GetMissionSheetsArchiveGridData.1405.json");
    assert_eq!(rows.len(), 1);
    let m = map::mission_of(&rows[0]).expect("an hourly mission of one day");
    assert_eq!(
        (m.id, m.date, m.start, m.end, m.status),
        (
            4,
            j(1405, 8, 26),
            Minutes::hm(8, 0),
            Minutes::hm(17, 0),
            ApprovalStatus::Pending
        )
    );
    let p = map::mission_punches_of(&rows, year());
    assert_eq!(p.len(), 2);
    assert!(
        p.iter()
            .all(|p| p.source == PunchSource::Mission && p.date == j(1405, 8, 26))
    );
    assert_eq!((p[0].kind, p[1].kind), (PunchKind::In, PunchKind::Out));
    // Out of the range asked: nothing.
    let other = DateRange {
        start: j(1405, 8, 27),
        end: j(1405, 8, 30),
    };
    assert!(map::mission_punches_of(&rows, other).is_empty());
    // A daily mission (no times) isn't a remote day's: left out.
    let mut daily = rows[0].clone();
    daily.kind = Some(1);
    assert!(map::mission_of(&daily).is_none());
}

#[test]
fn the_mission_body_is_the_forms() {
    let types: Vec<provider_es::json::MissionType> =
        fixture("RegisterMission.WebGetMissionListByEmployeeIdForMissionRegistration.json");
    let t = map::telework_mission(&types).unwrap();
    let body = map::add_mission_body(
        100001,
        t,
        j(1405, 8, 26),
        (Minutes::hm(8, 0), Minutes::hm(17, 0)),
        "دورکاری",
        "",
    );
    assert_eq!(body["MissionId"], 10002);
    assert_eq!(body["MissionType"], 0);
    assert_eq!(body["BeginDate"], "1405/08/26");
    assert_eq!(body["EndDate"], "1405/08/26");
    assert_eq!(body["BeginTime"], "08:00");
    assert_eq!(body["EndTime"], "17:00");
    assert_eq!(body["PersistBy"], "100001");
    assert_eq!(body["PersistByMe"], true);
    assert_eq!(body["OperationType"], "add");
    assert_eq!(body.as_object().unwrap().len(), 24);
}

#[test]
fn the_mission_rule_says_requestable() {
    let rule: provider_es::json::MissionRule =
        fixture("RegisterMission.WebGetMissionGroupPeriodRuleForMissionRegistration.json");
    assert_eq!((rule.requestable, rule.active), (Some(true), Some(true)));
}
