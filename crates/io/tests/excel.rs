use domain::{ApprovalStatus, Date, DateRange, Minutes, Punch, PunchKind, PunchSource};
use io::{FORMAT_VERSION, IoError, export_month, import_punches};
use rules::{Policy, evaluate_month};

fn mehr(day: u8) -> Date {
    Date::from_jalali(1405, 7, day).unwrap()
}

fn punches() -> Vec<Punch> {
    let p = |day, kind, h, m, status, source| Punch {
        date: mehr(day),
        at: Minutes::hm(h, m),
        kind,
        status,
        source,
    };
    vec![
        p(
            1,
            PunchKind::In,
            9,
            30,
            ApprovalStatus::Approved,
            PunchSource::Device,
        ),
        p(
            1,
            PunchKind::Out,
            17,
            0,
            ApprovalStatus::Approved,
            PunchSource::Device,
        ),
        p(
            7,
            PunchKind::In,
            8,
            0,
            ApprovalStatus::Pending,
            PunchSource::Manual,
        ),
        p(
            7,
            PunchKind::Out,
            17,
            5,
            ApprovalStatus::Rejected,
            PunchSource::Manual,
        ),
    ]
}

/// Everything a workbook of `punches` is written from, for a test to change.
fn all<'a>(summary: &'a rules::MonthSummary, punches: &'a [Punch]) -> io::Export<'a> {
    io::Export {
        title: "آزمایش",
        summary,
        counted: punches,
        punches,
        leaves: &[],
        overtime: &[],
        waiting: &[],
        sheets: io::Sheets {
            chart: true,
            ..io::Sheets::default()
        },
        period_start_day: 21,
        daily_leave: Minutes::hm(9, 0),
    }
}

/// The cells of a sheet of the workbook at `path`.
fn sheet(path: &std::path::Path, name: &str) -> calamine::Range<calamine::Data> {
    use calamine::Reader;
    calamine::open_workbook_auto(path)
        .unwrap()
        .worksheet_range(name)
        .unwrap()
}

fn export(dir: &tempfile::TempDir) -> std::path::PathBuf {
    let path = dir.path().join("mehr.xlsx");
    let month = DateRange::jalali_month(1405, 7).unwrap();
    let summary = evaluate_month(
        &Policy::default(),
        month,
        &punches(),
        &[],
        mehr(19),
        &[],
        &[],
    );
    export_month(&path, "مهر ۱۴۰۵", &summary, &punches()).unwrap();
    path
}

#[test]
fn export_then_import_round_trips_punches() {
    let dir = tempfile::tempdir().unwrap();
    let path = export(&dir);
    assert_eq!(import_punches(&path).unwrap(), punches());
}

#[test]
fn export_has_versioned_meta_sheet() {
    let dir = tempfile::tempdir().unwrap();
    let path = export(&dir);
    assert_eq!(io::read_format_version(&path).unwrap(), FORMAT_VERSION);
}

#[test]
fn a_foreign_workbook_is_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("other.xlsx");
    let mut wb = rust_xlsxwriter::Workbook::new();
    wb.add_worksheet().write_string(0, 0, "hello").unwrap();
    wb.save(&path).unwrap();
    assert!(matches!(import_punches(&path), Err(IoError::NotShenavar)));
}

#[test]
fn a_newer_format_is_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("future.xlsx");
    let mut wb = rust_xlsxwriter::Workbook::new();
    let meta = wb.add_worksheet().set_name("_meta").unwrap();
    meta.write_string(0, 0, "format_version").unwrap();
    meta.write_number(0, 1, f64::from(FORMAT_VERSION + 1))
        .unwrap();
    wb.add_worksheet().set_name("punches").unwrap();
    wb.save(&path).unwrap();
    assert!(matches!(import_punches(&path), Err(IoError::TooNew(v)) if v == FORMAT_VERSION + 1));
}

#[test]
fn a_bad_row_names_its_row() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("bad.xlsx");
    let mut wb = rust_xlsxwriter::Workbook::new();
    let meta = wb.add_worksheet().set_name("_meta").unwrap();
    meta.write_string(0, 0, "format_version").unwrap();
    meta.write_number(0, 1, 1.0).unwrap();
    let sheet = wb.add_worksheet().set_name("punches").unwrap();
    for (c, h) in ["date", "time", "kind", "status", "source"]
        .iter()
        .enumerate()
    {
        sheet.write_string(0, c as u16, *h).unwrap();
    }
    for (c, v) in ["2026-09-23", "25:00", "In", "Approved", "Device"]
        .iter()
        .enumerate()
    {
        sheet.write_string(1, c as u16, *v).unwrap();
    }
    wb.save(&path).unwrap();
    assert!(matches!(
        import_punches(&path),
        Err(IoError::BadRow { row: 2, .. })
    ));
}

/// Days with no punches that cost the whole day (every day known) export like any other day.
#[test]
fn export_with_charged_empty_days() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mehr.xlsx");
    let month = DateRange::jalali_month(1405, 7).unwrap();
    let known: Vec<Date> = month.days().collect();
    let summary = evaluate_month(
        &Policy::default(),
        month,
        &punches(),
        &[],
        mehr(19),
        &[],
        &known,
    );
    export_month(&path, "مهر ۱۴۰۵", &summary, &punches()).unwrap();
    assert_eq!(import_punches(&path).unwrap(), punches());
}

/// The summary's averages are over complete days, from the punches that counted.
#[test]
fn stats_average_entry_and_exit_and_total_worked() {
    let p = |day, kind, h, m| Punch {
        date: mehr(day),
        at: Minutes::hm(h, m),
        kind,
        status: ApprovalStatus::Approved,
        source: PunchSource::Device,
    };
    let punches = vec![
        p(1, PunchKind::In, 8, 0),
        p(1, PunchKind::Out, 17, 0), // 0
        p(5, PunchKind::In, 9, 31),
        p(5, PunchKind::Out, 18, 0), // 8:29: deficit 0:31
        p(6, PunchKind::In, 8, 30),  // no exit: incomplete, left out of the averages
    ];
    let month = DateRange::jalali_month(1405, 7).unwrap();
    let summary = evaluate_month(&Policy::default(), month, &punches, &[], mehr(19), &[], &[]);
    let s = io::stats(&summary, &punches, &[]);
    // The 6th is still a problem, and counts what it has: no whole pair, so the whole day.
    assert_eq!(s.counted_days, 3);
    assert_eq!(s.incomplete_days, 1, "the 6th");
    // The other past work days have nothing, and none is known to the cache: no data, not
    // a deficit, and in no total.
    let past_work = summary
        .days
        .iter()
        .filter(|d| {
            d.date < mehr(19) && matches!(d.kind, rules::DayKind::Work | rules::DayKind::Telework)
        })
        .count();
    assert_eq!(s.no_data_days, past_work - 3);
    // (8:00 + 9:31) / 2 = 8:45:30 → 8:46 (rounded); (17:00 + 18:00) / 2 = 17:30.
    assert_eq!(s.avg_in, Some(Minutes::hm(8, 46)));
    assert_eq!(s.in_days, 2);
    assert_eq!(s.avg_out, Some(Minutes::hm(17, 30)));
    assert_eq!(s.worked, Minutes::hm(9, 0) + Minutes::hm(8, 29));
    assert_eq!(s.deficit, Minutes::hm(0, 31) + Minutes::hm(9, 0));
    assert_eq!(s.overtime, Minutes::ZERO);
    assert_eq!(s.balance, Minutes::hm(9, 31));
}

/// A pay-period title (with `/` and over 31 characters) goes in the summary, not a sheet name,
/// and every optional sheet can be written.
#[test]
fn export_every_sheet_with_a_period_title() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("period.xlsx");
    let range = DateRange::period(1405, 7, 21).unwrap();
    let summary = evaluate_month(
        &Policy::default(),
        range,
        &punches(),
        &[],
        mehr(19),
        &[],
        &[],
    );
    let leaves = vec![domain::Leave {
        id: "1".into(),
        date: mehr(7),
        kind: domain::LeaveKind::Hourly {
            start: Minutes::hm(8, 0),
            end: Minutes::hm(9, 0),
        },
        status: ApprovalStatus::Pending,
    }];
    io::export(
        &path,
        &io::Export {
            title: "دوره مهر 1405 (1405/06/21 تا 1405/07/20)",
            summary: &summary,
            counted: &punches(),
            punches: &punches(),
            leaves: &leaves,
            overtime: &[],
            waiting: &[],
            sheets: io::Sheets {
                days: true,
                punches: true,
                requests: true,
                chart: true,
            },
            period_start_day: 21,
            daily_leave: Minutes::hm(9, 0),
        },
    )
    .unwrap();
    assert_eq!(import_punches(&path).unwrap(), punches());
    let bytes = std::fs::read(&path).unwrap();
    let t = io::table::read(&bytes, None).unwrap();
    assert_eq!(
        t.sheets,
        ["دوره مهر 1405", "خلاصه", "ترددها", "درخواست‌ها", "نمودار"]
    );
}

/// A Shenavar export reads back on the import screen: its days sheet is found, its columns
/// mapped, and each day's first in and last out read.
#[test]
fn the_days_sheet_reads_back_as_a_table() {
    let dir = tempfile::tempdir().unwrap();
    let path = export(&dir);
    let bytes = std::fs::read(&path).unwrap();
    let t = io::table::read(&bytes, None).unwrap();
    assert_eq!(t.sheet, "مهر 1405");
    let m = io::table::suggest(&t.headers);
    let rows = t.rows(m);
    let first = rows
        .iter()
        .find(|r| r.date.value() == Some(mehr(1)))
        .unwrap();
    assert_eq!(first.arrival.value(), Some(Minutes::hm(9, 30)));
    assert_eq!(first.departure.value(), Some(Minutes::hm(17, 0)));
    assert_eq!(first.remote, Some(false));
    // The 7th's exit was rejected: only the arrival counts.
    let seventh = rows
        .iter()
        .find(|r| r.date.value() == Some(mehr(7)))
        .unwrap();
    assert_eq!(seventh.arrival.value(), Some(Minutes::hm(8, 0)));
    assert_eq!(seventh.departure, io::table::Cell::Empty);
}

/// A user's own sheet: English headers, real Excel times and dates.
#[test]
fn a_users_sheet_with_excel_dates_and_times() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mine.xlsx");
    let mut wb = rust_xlsxwriter::Workbook::new();
    let s = wb.add_worksheet().set_name("Sheet1").unwrap();
    let date_fmt = rust_xlsxwriter::Format::new().set_num_format("yyyy-mm-dd");
    let time_fmt = rust_xlsxwriter::Format::new().set_num_format("hh:mm");
    for (c, h) in ["Date", "Time In", "Time Out", "Kind"].iter().enumerate() {
        s.write_string(0, c as u16, *h).unwrap();
    }
    let d = rust_xlsxwriter::ExcelDateTime::from_ymd(2026, 10, 4).unwrap();
    s.write_datetime_with_format(1, 0, &d, &date_fmt).unwrap();
    let t_in = rust_xlsxwriter::ExcelDateTime::from_hms(8, 15, 0).unwrap();
    let t_out = rust_xlsxwriter::ExcelDateTime::from_hms(17, 40, 0).unwrap();
    s.write_datetime_with_format(1, 1, &t_in, &time_fmt)
        .unwrap();
    s.write_datetime_with_format(1, 2, &t_out, &time_fmt)
        .unwrap();
    s.write_string(1, 3, "Remote").unwrap();
    s.write_string(2, 0, "۱۴۰۵/۰۷/۱۳").unwrap();
    s.write_string(2, 1, "۸:۰۵").unwrap();
    s.write_string(2, 3, "حضوری").unwrap();
    wb.save(&path).unwrap();

    let t = io::table::read(&std::fs::read(&path).unwrap(), None).unwrap();
    let rows = t.rows(io::table::suggest(&t.headers));
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].row, 2);
    assert_eq!(rows[0].date.value(), Date::new(2026, 10, 4));
    assert_eq!(rows[0].arrival.value(), Some(Minutes::hm(8, 15)));
    assert_eq!(rows[0].departure.value(), Some(Minutes::hm(17, 40)));
    assert_eq!(rows[0].remote, Some(true));
    assert_eq!(rows[1].date.value(), Some(mehr(13)));
    assert_eq!(rows[1].arrival.value(), Some(Minutes::hm(8, 5)));
    assert_eq!(rows[1].departure, io::table::Cell::Empty);
    assert_eq!(rows[1].remote, Some(false));
}

/// The days sheet as the user's own sheet has it: real dates and times, worked time, overtime
/// and deficit apart, leave, and why a day is off or left out.
#[test]
fn the_days_sheet_has_real_dates_times_and_leave() {
    use calamine::{Data, Reader, open_workbook_auto};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("aban.xlsx");
    let aban = |day| Date::from_jalali(1405, 8, day).unwrap();
    let p = |day, h, m, kind| Punch {
        date: aban(day),
        at: Minutes::hm(h, m),
        kind,
        status: ApprovalStatus::Approved,
        source: PunchSource::Device,
    };
    let punches = vec![
        // 3 Aban (Saturday): 08:30–15:30 → 6:30 worked, 2:30 deficit.
        p(3, 8, 30, PunchKind::In),
        p(3, 15, 30, PunchKind::Out),
        // 4 Aban: 08:00–18:00 → 1:00 overtime.
        p(4, 8, 0, PunchKind::In),
        p(4, 18, 0, PunchKind::Out),
        // 5 Aban: in at 11:00 after a morning leave.
        p(5, 11, 0, PunchKind::In),
        p(5, 17, 0, PunchKind::Out),
        // 10 Aban: two pairs.
        p(10, 8, 0, PunchKind::In),
        p(10, 12, 0, PunchKind::Out),
        p(10, 13, 0, PunchKind::In),
        p(10, 17, 30, PunchKind::Out),
    ];
    let leaves = vec![
        domain::Leave {
            id: "1".into(),
            date: aban(5),
            kind: domain::LeaveKind::Hourly {
                start: Minutes::hm(8, 0),
                end: Minutes::hm(11, 0),
            },
            status: ApprovalStatus::Pending,
        },
        domain::Leave {
            id: "2".into(),
            date: aban(6),
            kind: domain::LeaveKind::Daily,
            status: ApprovalStatus::Approved,
        },
    ];
    let range = DateRange::jalali_month(1405, 8).unwrap();
    let summary = evaluate_month(
        &Policy::default(),
        range,
        &punches,
        &leaves,
        aban(20),
        &[aban(22)],
        &[],
    );
    io::export(
        &path,
        &io::Export {
            title: "آبان 1405",
            summary: &summary,
            counted: &punches,
            punches: &punches,
            leaves: &leaves,
            overtime: &[],
            waiting: &[],
            sheets: io::Sheets::default(),
            period_start_day: 1,
            daily_leave: Minutes::hm(9, 0),
        },
    )
    .unwrap();

    let mut wb = open_workbook_auto(&path).unwrap();
    assert_eq!(wb.sheet_names()[0], "آبان 1405");
    let r = wb.worksheet_range("آبان 1405").unwrap();
    let header: Vec<String> = (0..15)
        .map(|c| r.get((0, c)).unwrap().to_string())
        .collect();
    assert_eq!(
        &header[..10],
        [
            "تاریخ",
            "تاریخ شمسی",
            "روز",
            "نوع روز",
            "ورود",
            "خروج",
            "کارکرد",
            "اضافه‌کار",
            "کسری",
            "مرخصی"
        ]
    );
    let row = |day: u32| day as usize; // row n is the nth of Aban
    let minutes = |d: &Data| match d {
        Data::DateTime(t) => (t.as_f64() * 1440.0).round() as i32,
        Data::Float(f) => (f * 1440.0).round() as i32,
        Data::Empty => -1,
        other => panic!("{other:?}"),
    };
    let cell = |day: u32, col: u32| r.get((row(day), col as usize)).unwrap().clone();
    // A real date, then the Jalali one as text.
    match cell(3, 0) {
        Data::DateTime(d) => {
            let epoch = Date::new(1899, 12, 30).unwrap();
            assert_eq!(epoch.add_days(d.as_f64() as i32), aban(3));
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(cell(3, 1).to_string(), "1405/08/03");
    let mins = |day, col| minutes(&cell(day, col));
    assert_eq!((mins(3, 4), mins(3, 5)), (8 * 60 + 30, 15 * 60 + 30));
    // Worked 7:00 and the fixed day's 2:30 counted twice (a single pair, so the sample
    // sheet's formula agrees), deficit 4:00.
    assert_eq!((mins(3, 6), mins(3, 7), mins(3, 8)), (420, 0, 240));
    assert_eq!((mins(4, 6), mins(4, 7), mins(4, 8)), (600, 60, 0));
    // A morning leave counts as worked time, and is in the leave column with its times.
    assert_eq!((mins(5, 6), mins(5, 8), mins(5, 9)), (540, 0, 180));
    assert_eq!(
        cell(5, 10).to_string(),
        "ساعتی 08:00 تا 11:00 (در انتظار تأیید)"
    );
    // A daily leave costs the day of quota.
    assert_eq!(mins(6, 9), 540);
    assert_eq!(cell(6, 10).to_string(), "روزانه");
    // Two pairs: first in, last out, and every punch in the note.
    assert_eq!((mins(10, 4), mins(10, 5), mins(10, 8)), (480, 1050, 30));
    assert!(cell(10, 11).to_string().contains("ورود 13:00"));
    // Its hour out at noon has no leave over it: the note says it needs one (1405/09/25).
    assert!(
        cell(10, 11)
            .to_string()
            .contains("بیرون رفتن بی‌مرخصی: مرخصی ساعتی می‌خواهد"),
        "{}",
        cell(10, 11)
    );
    // A day off is named, here a holiday on a Thursday.
    assert!(
        cell(22, 11).to_string().contains("شهادت حضرت فاطمه"),
        "{}",
        cell(22, 11)
    );
    // Totals under the last day.
    let total = 30 + 1;
    assert_eq!(r.get((total, 0)).unwrap().to_string(), "جمع");
}

/// A big sheet with wordy headers and a long sheet name still reads, and its columns are found.
#[test]
fn a_big_wordy_sheet_reads() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("big.xlsx");
    let mut wb = rust_xlsxwriter::Workbook::new();
    let s = wb
        .add_worksheet()
        .set_name("ساعت‌های ورود و خروج سال ۱۴۰۵")
        .unwrap();
    let headers = [
        "تاریخ شمسی روز کاری مطابق تقویم رسمی کشور",
        "ساعت ورود به محل کار یا شروع دورکاری",
        "ساعت خروج از محل کار یا پایان دورکاری",
        "نوع روز (حضوری یا دورکاری)",
        "توضیحات بسیار طولانی که در فایل کاربر آمده است و هیچ ربطی به ساعت ندارد",
    ];
    for (c, h) in headers.iter().enumerate() {
        s.write_string(0, c as u16, *h).unwrap();
    }
    for r in 1..=600u32 {
        let d = Date::from_jalali(1405, 1, 1)
            .unwrap()
            .add_days(r as i32 - 1)
            .jalali();
        s.write_string(r, 0, format!("{}/{:02}/{:02}", d.year, d.month, d.day))
            .unwrap();
        s.write_string(r, 1, "08:00").unwrap();
        s.write_string(r, 2, "17:00").unwrap();
        s.write_string(r, 3, "حضوری").unwrap();
        s.write_string(r, 4, "متن ".repeat(40)).unwrap();
    }
    wb.save(&path).unwrap();
    let t = io::table::read(&std::fs::read(&path).unwrap(), None).unwrap();
    assert_eq!(t.len(), 600);
    let m = io::table::suggest(&t.headers);
    assert_eq!(
        (m.date, m.arrival, m.departure, m.kind),
        (Some(0), Some(1), Some(2), Some(3))
    );
    assert!(
        t.rows(m)
            .iter()
            .all(|r| r.arrival.value() == Some(Minutes::hm(8, 0)))
    );
}

#[test]
fn sheets_lists_the_visible_ones_without_reading_rows() {
    let dir = tempfile::tempdir().unwrap();
    let path = export(&dir);
    let bytes = std::fs::read(&path).unwrap();
    let sheets = io::table::sheets(&bytes).unwrap();
    assert!(!sheets.is_empty());
    assert!(
        sheets.iter().all(|s| s != "_meta"),
        "the hidden meta sheet is never offered: {sheets:?}"
    );
    // Reading a named sheet reads that one, and lists the same sheets.
    let t = io::table::read(&bytes, Some(&sheets[0])).unwrap();
    assert_eq!(t.sheets, sheets);
    assert_eq!(t.sheet, sheets[0]);
    assert!(io::table::sheets(b"not a workbook").is_err());
}

/// A stray cell far to the right (column 16,000) doesn't make every row that wide: columns past
/// `MAX_COLUMNS` from the first one with a value aren't read. The sheet may start further in.
#[test]
fn a_stray_far_cell_is_not_read() {
    let mut wb = rust_xlsxwriter::Workbook::new();
    let s = wb.add_worksheet();
    for (c, h) in ["تاریخ", "ورود", "خروج"].iter().enumerate() {
        s.write_string(2, c as u16 + 1, *h).unwrap();
    }
    for r in 3..2003u32 {
        s.write_string(r, 1, "1405/07/12").unwrap();
        s.write_string(r, 2, "08:00").unwrap();
        s.write_string(r, 3, "17:00").unwrap();
        s.write_string(r, 16_000, "x").unwrap();
    }
    let bytes = wb.save_to_buffer().unwrap();
    let start = std::time::Instant::now();
    let t = io::table::read(&bytes, None).unwrap();
    assert!(start.elapsed() < std::time::Duration::from_secs(5));
    assert_eq!(t.headers, ["تاریخ", "ورود", "خروج"]);
    assert_eq!(t.len(), 2000);
    let rows = t.rows(io::table::suggest(&t.headers));
    assert_eq!(rows[0].row, 4, "numbered as in the sheet");
    assert_eq!(rows[0].arrival.value(), Some(Minutes::hm(8, 0)));
}

/// A period is one sheet whatever the app's own periods are: 21 Shahrivar to 20 Mehr came out as two, one
/// a month, when they were Jalali months (1405/10/08). A longer range has a sheet a period.
#[test]
fn a_range_no_longer_than_a_period_is_one_sheet() {
    let names = |from: (u8, u8), until: (u8, u8), start_day| {
        let day = |(m, d)| Date::from_jalali(1405, m, d).unwrap();
        let range = DateRange {
            start: day(from),
            end: day(until),
        };
        let s = evaluate_month(&Policy::default(), range, &[], &[], mehr(19), &[], &[]);
        let sheets = io::period_sheets(&s, start_day);
        let days: usize = sheets.iter().map(|(_, d)| d.len()).sum();
        assert_eq!(days, s.days.len(), "every day once");
        assert!(sheets.iter().all(|(n, _)| n.chars().count() <= 31));
        sheets.into_iter().map(|(n, _)| n).collect::<Vec<_>>()
    };
    for start_day in [1, 21, 25] {
        // The system's pay period, and a Jalali month.
        assert_eq!(names((6, 21), (7, 20), start_day), ["دوره مهر 1405"]);
        assert_eq!(names((7, 1), (7, 30), start_day), ["مهر 1405"]);
        assert_eq!(names((3, 1), (3, 31), start_day), ["خرداد 1405"]);
    }
    assert_eq!(names((7, 1), (7, 19), 21), ["دوره مهر 1405"], "part of one");
    assert_eq!(names((6, 25), (7, 5), 1), ["25 شهریور تا 5 مهر 1405"]);
    assert_eq!(
        names((6, 21), (8, 20), 1),
        ["دوره مهر 1405", "دوره آبان 1405"]
    );
    assert_eq!(names((7, 1), (8, 30), 21), ["مهر 1405", "آبان 1405"]);
    assert_eq!(names((1, 1), (12, 29), 21).len(), 12);
    assert_eq!(
        names((7, 5), (8, 25), 21).len(),
        3,
        "the user's own periods"
    );
}

/// The chart ends where the balance does, problem days included; a day that owes the whole day, one still
/// on its way and a time from the user's note all say so beside it.
#[test]
fn every_figure_has_its_reason_and_the_chart_ends_at_the_balance() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("reasons.xlsx");
    let p = |day, h, m, kind| Punch {
        date: mehr(day),
        at: Minutes::hm(h, m),
        kind,
        status: ApprovalStatus::Approved,
        source: PunchSource::Device,
    };
    let punches = vec![
        p(1, 8, 0, PunchKind::In),
        p(1, 18, 0, PunchKind::Out),
        p(6, 8, 30, PunchKind::In), // no exit: a problem day that counts the whole day
    ];
    let mut counted = punches.clone();
    counted.push(p(7, 8, 0, PunchKind::In));
    counted.push(p(7, 17, 0, PunchKind::Out));
    let known: Vec<Date> = (1..=15).map(mehr).collect();
    let range = DateRange::period(1405, 7, 21).unwrap();
    let summary = evaluate_month(
        &Policy::default(),
        range,
        &counted,
        &[],
        mehr(19),
        &[],
        &known,
    );
    let waiting = [mehr(18)];
    let e = io::Export {
        counted: &counted,
        waiting: &waiting,
        ..all(&summary, &punches)
    };
    io::export(&path, &e).unwrap();

    let days = sheet(&path, "دوره مهر 1405");
    let note = |day: u8| {
        let r = days
            .rows()
            .find(|r| r[1].to_string() == format!("1405/07/{day:02}"))
            .unwrap();
        r[11].to_string()
    };
    assert_eq!(note(1), "");
    assert_eq!(note(4), "بدون ورود و خروج", "nine hours owed, and why");
    assert!(note(6).starts_with("ناقص: خروج ثبت نشده"));
    assert_eq!(note(7), "از یادداشت خودت: ورود 08:00، خروج 17:00");
    assert_eq!(note(18), "تردد در راه (هنوز در تراز نیست)");

    let chart = sheet(&path, "نمودار");
    let last = chart.rows().next_back().unwrap()[2].to_string();
    let hours: f64 = last.parse().unwrap();
    assert!((hours + f64::from(summary.balance.0) / 60.0).abs() < 1e-6);
    assert!(hours < 0.0, "a deficit is negative, as the app shows it");

    let total = sheet(&path, "خلاصه");
    let line = |name: &str| {
        let r = total.rows().find(|r| r[0] == name).unwrap();
        (r[1].to_string(), r[2].to_string())
    };
    assert_eq!(line("تراز").1, (-summary.balance.0).to_string());
    assert_eq!(line("روزهای در راه").0, "1");
    assert_eq!(line("روزهای ناقص").0, "1");
}

/// The requests' sheet has every kind: leaves, manual punches, a mission as one line, overtime.
#[test]
fn the_requests_sheet_has_missions_and_overtime() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("requests.xlsx");
    let p = |h, kind, source| Punch {
        date: mehr(7),
        at: Minutes::hm(h, 0),
        kind,
        status: ApprovalStatus::Approved,
        source,
    };
    let punches = vec![
        p(8, PunchKind::In, PunchSource::Mission),
        p(17, PunchKind::Out, PunchSource::Mission),
        p(18, PunchKind::In, PunchSource::Unlisted),
    ];
    let range = DateRange::jalali_month(1405, 7).unwrap();
    let summary = evaluate_month(&Policy::default(), range, &punches, &[], mehr(19), &[], &[]);
    let overtime = [io::Overtime {
        date: mehr(6),
        start: Minutes::hm(17, 0),
        end: Minutes::hm(19, 0),
        status: ApprovalStatus::Rejected,
    }];
    let e = io::Export {
        overtime: &overtime,
        ..all(&summary, &punches)
    };
    io::export(&path, &e).unwrap();
    let rows: Vec<Vec<String>> = sheet(&path, "درخواست‌ها")
        .rows()
        .skip(1)
        .map(|r| r[1..].iter().map(|c| c.to_string()).collect())
        .collect();
    assert_eq!(
        rows,
        [
            [
                "1405/07/06",
                "دوشنبه",
                "مجوز اضافه‌کار",
                "17:00 تا 19:00",
                "ردشده"
            ],
            [
                "1405/07/07",
                "سه‌شنبه",
                "مأموریت دورکاری",
                "08:00 تا 17:00",
                "تأییدشده"
            ],
            ["1405/07/07", "سه‌شنبه", "ورود دستی", "18:00", "تأییدشده"],
        ]
    );
    // Every source reads back.
    assert_eq!(import_punches(&path).unwrap(), punches);
}

/// A workbook of the first format (1.1.1 and before) still gives its punches back.
#[test]
fn the_first_format_still_reads() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("old.xlsx");
    let mut wb = rust_xlsxwriter::Workbook::new();
    let meta = wb.add_worksheet().set_name("_meta").unwrap();
    meta.write_string(0, 0, "format_version").unwrap();
    meta.write_number(0, 1, 1.0).unwrap();
    let s = wb.add_worksheet().set_name("punches").unwrap();
    for (r, row) in [
        ["jalali", "date", "time", "kind", "status", "source"],
        [
            "1405/07/01",
            "2026-09-23",
            "09:30",
            "In",
            "Approved",
            "Device",
        ],
    ]
    .iter()
    .enumerate()
    {
        for (c, v) in row.iter().enumerate() {
            s.write_string(r as u32, c as u16, *v).unwrap();
        }
    }
    wb.save(&path).unwrap();
    assert_eq!(import_punches(&path).unwrap(), punches()[..1]);
}

/// The header is where the sheet has it: under a title and an empty row, or in two rows; and the lines
/// under the days that add them up are no days. Our own export's three are such lines.
#[test]
fn a_header_is_found_and_total_lines_are_left() {
    let read = |rows: &[&[&str]]| {
        let mut wb = rust_xlsxwriter::Workbook::new();
        let s = wb.add_worksheet();
        for (r, row) in rows.iter().enumerate() {
            for (c, v) in row.iter().enumerate().filter(|(_, v)| !v.is_empty()) {
                s.write_string(r as u32, c as u16, *v).unwrap();
            }
        }
        let t = io::table::read(&wb.save_to_buffer().unwrap(), None).unwrap();
        t.rows(io::table::suggest(&t.headers))
            .into_iter()
            .map(|r| {
                (
                    r.row,
                    r.date.value(),
                    r.arrival.value(),
                    r.departure.value(),
                )
            })
            .collect::<Vec<_>>()
    };
    let day = |row| {
        (
            row,
            Some(mehr(12)),
            Some(Minutes::hm(8, 0)),
            Some(Minutes::hm(17, 0)),
        )
    };
    let titled: &[&[&str]] = &[
        &["گزارش تاریخ و ساعت ورود و خروج مهر"],
        &["نام:", "کاربر"],
        &[],
        &["تاریخ", "ورود", "خروج"],
        &["1405/07/12", "8:00", "17:00"],
        &["جمع کل", "", "9:00"],
        &["میانگین", "8:00", "17:00"],
    ];
    assert_eq!(read(titled), [day(5)]);
    let two_rows: &[&[&str]] = &[
        &["تاريخ", "تردد"],
        &["", "ورود", "خروج"],
        &["1405/07/12", "8:00", "17:00"],
    ];
    assert_eq!(read(two_rows), [day(3)]);

    let dir = tempfile::tempdir().unwrap();
    let t = io::table::read(&std::fs::read(export(&dir)).unwrap(), None).unwrap();
    let rows = t.rows(io::table::suggest(&t.headers));
    assert_eq!(rows.len(), 30, "the days of Mehr and nothing else");
    assert!(rows.iter().all(|r| r.unread().is_none()));
}
