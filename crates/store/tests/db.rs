use domain::{
    ApprovalStatus, Date, DateRange, Leave, LeaveKind, Minutes, Punch, PunchKind, PunchSource,
};
use store::Store;

fn mehr(day: u8) -> Date {
    Date::from_jalali(1405, 7, day).unwrap()
}

fn punch(day: u8, kind: PunchKind, h: i32) -> Punch {
    Punch {
        date: mehr(day),
        at: Minutes::hm(h, 0),
        kind,
        status: ApprovalStatus::Approved,
        source: PunchSource::Device,
    }
}

fn leave(id: &str, day: u8, kind: LeaveKind) -> Leave {
    Leave {
        id: id.into(),
        date: mehr(day),
        kind,
        status: ApprovalStatus::Pending,
    }
}

fn range(a: u8, b: u8) -> DateRange {
    DateRange {
        start: mehr(a),
        end: mehr(b),
    }
}

#[tokio::test]
async fn replace_range_then_read_back() {
    let s = Store::in_memory().await.unwrap();
    let punches = vec![
        punch(1, PunchKind::In, 8),
        punch(1, PunchKind::Out, 17),
        punch(4, PunchKind::In, 9),
    ];
    let leaves = vec![
        leave(
            "L1",
            4,
            LeaveKind::Hourly {
                start: Minutes::hm(8, 0),
                end: Minutes::hm(9, 0),
            },
        ),
        leave("L2", 12, LeaveKind::Daily),
    ];
    s.replace_range(range(1, 30), &punches, &leaves)
        .await
        .unwrap();
    assert_eq!(s.punches(range(1, 30)).await.unwrap(), punches);
    assert_eq!(s.leaves(range(1, 30)).await.unwrap(), leaves);
    assert_eq!(s.punches(range(2, 30)).await.unwrap(), vec![punches[2]]);
}

#[tokio::test]
async fn replace_range_only_touches_that_range() {
    let s = Store::in_memory().await.unwrap();
    s.replace_range(
        range(1, 30),
        &[punch(1, PunchKind::In, 8), punch(20, PunchKind::In, 8)],
        &[],
    )
    .await
    .unwrap();
    // A later sync of just 15–30 that no longer has the 20 Mehr punch.
    s.replace_range(range(15, 30), &[], &[]).await.unwrap();
    assert_eq!(
        s.punches(range(1, 30)).await.unwrap(),
        vec![punch(1, PunchKind::In, 8)]
    );
}

#[tokio::test]
async fn replace_is_idempotent_and_updates_status() {
    let s = Store::in_memory().await.unwrap();
    let mut p = punch(1, PunchKind::In, 8);
    p.status = ApprovalStatus::Pending;
    s.replace_range(range(1, 1), &[p], &[]).await.unwrap();
    p.status = ApprovalStatus::Approved;
    s.replace_range(range(1, 1), &[p, p], &[]).await.unwrap();
    assert_eq!(s.punches(range(1, 1)).await.unwrap(), vec![p]);
}

#[tokio::test]
async fn sync_state_round_trip() {
    let s = Store::in_memory().await.unwrap();
    assert_eq!(s.last_sync().await.unwrap(), None);
    s.set_last_sync(1_791_700_000).await.unwrap();
    assert_eq!(s.last_sync().await.unwrap(), Some(1_791_700_000));
}

/// The ranges whose punches were fetched, merged where they touch or overlap.
#[tokio::test]
async fn synced_ranges_merge() {
    let s = Store::in_memory().await.unwrap();
    assert_eq!(s.synced().await.unwrap(), vec![]);
    s.add_synced(range(1, 10)).await.unwrap();
    s.add_synced(range(20, 25)).await.unwrap();
    assert_eq!(s.synced().await.unwrap(), vec![range(1, 10), range(20, 25)]);
    s.add_synced(range(5, 20)).await.unwrap();
    assert_eq!(s.synced().await.unwrap(), vec![range(1, 25)]);
    s.add_synced(range(26, 30)).await.unwrap();
    assert_eq!(s.synced().await.unwrap(), vec![range(1, 30)]);
    s.clear().await.unwrap();
    assert_eq!(s.synced().await.unwrap(), vec![]);
}

#[tokio::test]
async fn data_survives_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("shenavar.db");
    let s = Store::open(&path).await.unwrap();
    s.replace_range(range(1, 1), &[punch(1, PunchKind::In, 8)], &[])
        .await
        .unwrap();
    s.close().await;
    let s = Store::open(&path).await.unwrap();
    assert_eq!(s.punches(range(1, 1)).await.unwrap().len(), 1);
}

#[tokio::test]
async fn existing_db_is_backed_up_before_pending_migrations() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("shenavar.db");
    // A database created before any migration ran (e.g. by an older build).
    {
        let s = Store::open_without_migrating(&path).await.unwrap();
        s.close().await;
    }
    let s = Store::open(&path).await.unwrap();
    s.close().await;
    let backups: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with("shenavar.db.bak-")
        })
        .collect();
    assert_eq!(backups.len(), 1, "one backup before migrating");

    // Nothing pending on the next open: no new backup.
    let s = Store::open(&path).await.unwrap();
    s.close().await;
    let count = std::fs::read_dir(dir.path())
        .unwrap()
        .filter(|e| {
            e.as_ref()
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with("shenavar.db.bak-")
        })
        .count();
    assert_eq!(count, 1);
}

#[tokio::test]
async fn fresh_db_needs_no_backup() {
    let dir = tempfile::tempdir().unwrap();
    let s = Store::open(&dir.path().join("new.db")).await.unwrap();
    s.close().await;
    let count = std::fs::read_dir(dir.path()).unwrap().count();
    assert!(count >= 1);
    assert!(
        std::fs::read_dir(dir.path()).unwrap().all(|e| !e
            .unwrap()
            .file_name()
            .to_string_lossy()
            .contains(".bak-"))
    );
}

#[tokio::test]
async fn calendar_upsert_keeps_other_days() {
    use store::CalendarDay;
    let s = Store::in_memory().await.unwrap();
    let day = |d, workday| CalendarDay {
        date: mehr(d),
        workday,
    };
    s.upsert_calendar(&[day(1, true), day(2, false)])
        .await
        .unwrap();
    s.upsert_calendar(&[day(2, true), day(3, false)])
        .await
        .unwrap();
    assert_eq!(
        s.calendar(range(1, 30)).await.unwrap(),
        vec![day(1, true), day(2, true), day(3, false)]
    );
    assert_eq!(s.calendar(range(2, 2)).await.unwrap(), vec![day(2, true)]);
}

#[tokio::test]
async fn system_days_replace_their_range() {
    use store::SystemDay;
    let s = Store::in_memory().await.unwrap();
    let day = |d, deficit| SystemDay {
        date: mehr(d),
        presence: Minutes::hm(8, 0),
        leave: Minutes::ZERO,
        mission: Minutes::ZERO,
        overtime: Minutes::ZERO,
        deficit: Minutes(deficit),
    };
    s.replace_system_days(range(1, 30), &[day(1, 60), day(2, 0), day(5, 30)])
        .await
        .unwrap();
    s.replace_system_days(range(2, 3), &[day(3, 15)])
        .await
        .unwrap();
    assert_eq!(
        s.system_days(range(1, 30)).await.unwrap(),
        vec![day(1, 60), day(3, 15), day(5, 30)]
    );
}

#[tokio::test]
async fn leave_balance_round_trip() {
    use store::LeaveBalance;
    let s = Store::in_memory().await.unwrap();
    assert_eq!(s.leave_balance().await.unwrap(), None);
    let b = LeaveBalance {
        to_end_of_last_period: Minutes::hm(118, 17),
        to_end_of_year: Minutes::hm(-2, 16),
    };
    s.set_leave_balance(b).await.unwrap();
    assert_eq!(s.leave_balance().await.unwrap(), Some(b));
}

#[tokio::test]
async fn profile_round_trip() {
    let s = Store::in_memory().await.unwrap();
    assert_eq!(s.profile().await.unwrap(), None);
    let p = store::Profile {
        full_name: Some("کاربر نمونه".into()),
        personnel_no: Some("999".into()),
        birth_date: Some(Date::from_jalali(1370, 8, 5).unwrap()),
        part: None,
        work_group: Some("عمومی".into()),
        job_title: Some("کارشناس".into()),
        org_chart: Some("فناوری اطلاعات".into()),
        phone: None,
        email: Some("user@example.com".into()),
        birthdays: vec!["همکار نمونه".into()],
        birthdays_on: Some(mehr(29)),
        occasions: vec!["روز نمونه".into()],
    };
    s.set_profile(&p).await.unwrap();
    assert_eq!(s.profile().await.unwrap(), Some(p));
}

#[test]
fn a_profile_cached_before_the_new_fields_still_loads() {
    // As an earlier version wrote it to `sync_state`: no job position, phone, e-mail or occasions.
    let old = r#"{"full_name":"کاربر نمونه","personnel_no":"999","birth_date":null,"part":null,"work_group":"عمومی","birthdays":[],"birthdays_on":null}"#;
    let p: store::Profile = serde_json::from_str(old).unwrap();
    assert_eq!(p.work_group.as_deref(), Some("عمومی"));
    assert_eq!((p.job_title, p.email), (None, None));
    assert!(p.occasions.is_empty());
}

#[tokio::test]
async fn clear_forgets_everything() {
    use store::{CalendarDay, LeaveBalance};
    let s = Store::in_memory().await.unwrap();
    s.replace_range(
        range(1, 30),
        &[punch(1, PunchKind::In, 8)],
        &[leave("L1", 2, LeaveKind::Daily)],
    )
    .await
    .unwrap();
    s.set_last_sync(1_700_000_000).await.unwrap();
    s.upsert_calendar(&[CalendarDay {
        date: mehr(1),
        workday: true,
    }])
    .await
    .unwrap();
    s.set_leave_balance(LeaveBalance {
        to_end_of_last_period: Minutes(60),
        to_end_of_year: Minutes(120),
    })
    .await
    .unwrap();
    s.set_noted(mehr(3), &[(Minutes::hm(8, 0), PunchKind::In)])
        .await
        .unwrap();
    s.replace_overtime(
        range(1, 30),
        &[store::OvertimePermit {
            id: "1".into(),
            date: mehr(4),
            start: Minutes::hm(17, 0),
            end: Minutes::hm(19, 0),
            status: ApprovalStatus::Pending,
        }],
    )
    .await
    .unwrap();
    s.set_profile(&store::Profile::default()).await.unwrap();
    s.set_leave_types(&[("daily".into(), "روزانه".into())])
        .await
        .unwrap();

    s.clear().await.unwrap();
    assert!(s.punches(range(1, 30)).await.unwrap().is_empty());
    assert!(s.leaves(range(1, 30)).await.unwrap().is_empty());
    assert_eq!(s.last_sync().await.unwrap(), None);
    assert!(s.calendar(range(1, 30)).await.unwrap().is_empty());
    assert_eq!(s.leave_balance().await.unwrap(), None);
    assert!(s.noted(range(1, 30)).await.unwrap().is_empty());
    assert!(s.overtime(range(1, 30)).await.unwrap().is_empty());
    assert_eq!(s.profile().await.unwrap(), None);
    assert_eq!(s.leave_types().await.unwrap(), None);
}

#[tokio::test]
async fn leave_types_round_trip_in_order_and_an_empty_list_is_an_answer() {
    let s = Store::in_memory().await.unwrap();
    assert_eq!(s.leave_types().await.unwrap(), None);
    let types = vec![
        ("hourly".to_string(), "ساعتی".to_string()),
        ("daily".to_string(), "استحقاقی روزانه".to_string()),
    ];
    s.set_leave_types(&types).await.unwrap();
    assert_eq!(s.leave_types().await.unwrap(), Some(types));
    // The system listing none is kept as that, not as "never listed".
    s.set_leave_types(&[]).await.unwrap();
    assert_eq!(s.leave_types().await.unwrap(), Some(Vec::new()));
}

#[tokio::test]
async fn overtime_permits_replace_their_range() {
    use store::OvertimePermit;
    let s = Store::in_memory().await.unwrap();
    let permit = |id: &str, day, status| OvertimePermit {
        id: id.into(),
        date: mehr(day),
        start: Minutes::hm(17, 0),
        end: Minutes::hm(19, 30),
        status,
    };
    s.replace_overtime(
        range(1, 30),
        &[
            permit("a", 3, ApprovalStatus::Pending),
            permit("b", 9, ApprovalStatus::Approved),
        ],
    )
    .await
    .unwrap();
    s.replace_overtime(range(1, 5), &[permit("a", 3, ApprovalStatus::Rejected)])
        .await
        .unwrap();
    assert_eq!(
        s.overtime(range(1, 30)).await.unwrap(),
        vec![
            permit("a", 3, ApprovalStatus::Rejected),
            permit("b", 9, ApprovalStatus::Approved)
        ]
    );
}

#[tokio::test]
async fn noted_times_replace_their_day() {
    let s = Store::in_memory().await.unwrap();
    let noted = |day, kind, h| Punch {
        status: ApprovalStatus::Pending,
        source: PunchSource::Manual,
        ..punch(day, kind, h)
    };
    s.set_noted(mehr(2), &[(Minutes::hm(8, 0), PunchKind::In)])
        .await
        .unwrap();
    s.set_noted(
        mehr(4),
        &[
            (Minutes::hm(17, 0), PunchKind::Out),
            (Minutes::hm(9, 0), PunchKind::In),
        ],
    )
    .await
    .unwrap();
    s.set_noted(mehr(2), &[(Minutes::hm(7, 0), PunchKind::In)])
        .await
        .unwrap();
    assert_eq!(
        s.noted(range(1, 30)).await.unwrap(),
        vec![
            noted(2, PunchKind::In, 7),
            noted(4, PunchKind::In, 9),
            noted(4, PunchKind::Out, 17),
        ]
    );
    s.set_noted(mehr(4), &[]).await.unwrap();
    assert_eq!(s.noted(range(3, 30)).await.unwrap(), vec![]);
    // The server's cache is separate: replacing a range keeps the noted times.
    s.replace_range(range(1, 30), &[], &[]).await.unwrap();
    assert_eq!(s.noted(range(1, 30)).await.unwrap().len(), 1);
}

/// The user's own notes on days, and the days left out of the balance: kept by day, gone on
/// sign-out.
#[tokio::test]
async fn day_notes_and_skipped_days() {
    let s = Store::in_memory().await.unwrap();
    s.set_day_note(mehr(22), Some("جلسه")).await.unwrap();
    s.set_day_note(mehr(22), Some("جلسه‌ی فصل")).await.unwrap();
    s.set_day_note(mehr(14), Some("x")).await.unwrap();
    assert_eq!(
        s.day_note(mehr(22)).await.unwrap().as_deref(),
        Some("جلسه‌ی فصل")
    );
    assert_eq!(
        s.day_note_dates(range(1, 30)).await.unwrap(),
        vec![mehr(14), mehr(22)]
    );
    s.set_day_note(mehr(14), None).await.unwrap();
    assert_eq!(
        s.day_note_dates(range(1, 30)).await.unwrap(),
        vec![mehr(22)]
    );

    s.set_skipped(&[mehr(11), mehr(18)], true).await.unwrap();
    s.set_skipped(&[mehr(11)], true).await.unwrap();
    assert_eq!(
        s.skipped_days(range(1, 30)).await.unwrap(),
        vec![mehr(11), mehr(18)]
    );
    s.set_skipped(&[mehr(11)], false).await.unwrap();
    assert_eq!(s.skipped_days(range(1, 30)).await.unwrap(), vec![mehr(18)]);

    s.clear().await.unwrap();
    assert_eq!(s.day_note(mehr(22)).await.unwrap(), None);
    assert_eq!(s.skipped_days(range(1, 30)).await.unwrap(), vec![]);
}

/// The notifications' list: newest first, read one by one or all at once, never without end.
#[tokio::test]
async fn notices_are_kept_newest_first() {
    let s = Store::in_memory().await.unwrap();
    let n = |i: i32| store::NewNotice {
        day: mehr(19),
        minute: Minutes(i),
        kind: "approved".into(),
        title: format!("t{i}"),
        text: String::new(),
        about: (i == 1).then(|| mehr(11)),
    };
    s.add_notice(&n(1)).await.unwrap();
    s.add_notice(&n(2)).await.unwrap();
    s.add_notice(&n(3)).await.unwrap();
    let all = s.notices().await.unwrap();
    assert_eq!(
        all.iter().map(|x| x.is.minute.0).collect::<Vec<_>>(),
        [3, 2, 1]
    );
    assert_eq!(all[2].is, n(1));
    s.read_notices(Some(all[1].id)).await.unwrap();
    let read = |v: &[store::Notice]| v.iter().map(|x| x.read).collect::<Vec<_>>();
    assert_eq!(read(&s.notices().await.unwrap()), [false, true, false]);
    s.read_notices(None).await.unwrap();
    assert_eq!(read(&s.notices().await.unwrap()), [true; 3]);
    // Said again, it comes once: on top, and new.
    s.add_notice(&n(1)).await.unwrap();
    s.add_notice(&n(2)).await.unwrap();
    let all = s.notices().await.unwrap();
    assert_eq!(
        all.iter().map(|x| x.is.minute.0).collect::<Vec<_>>(),
        [2, 1, 3]
    );
    assert_eq!(read(&all), [false, false, true]);
    for i in 4..100 {
        s.add_notice(&n(i)).await.unwrap();
    }
    let all = s.notices().await.unwrap();
    assert_eq!((all.len(), all[0].is.minute.0), (60, 99));
    s.clear().await.unwrap();
    assert!(s.notices().await.unwrap().is_empty());
}
