//! What the user keeps about a day, as it goes between the phone and the desktop
//! (`docs/superpowers/specs/2026-12-29-lan-sync-design.md`).

use domain::{Date, DateRange, Minutes, PunchKind};
use store::{Kept, KeptDay, Store, Ties};

fn mehr(day: u8) -> Date {
    Date::from_jalali(1405, 7, day).unwrap()
}

fn all() -> DateRange {
    DateRange {
        start: mehr(1),
        end: mehr(30),
    }
}

async fn note(s: &Store, day: u8) -> Option<String> {
    s.day_note(mehr(day)).await.unwrap()
}

/// One exchange: the phone sends, the desktop takes and answers, the phone takes the answer.
async fn exchange(phone: &Store, desktop: &Store) {
    let sent = phone.kept().await.unwrap();
    desktop.take(&sent, Ties::Mine).await.unwrap();
    let answer = desktop.kept().await.unwrap();
    phone.take(&answer, Ties::Theirs).await.unwrap();
    assert_eq!(
        phone.kept().await.unwrap(),
        desktop.kept().await.unwrap(),
        "both hold the same after an exchange"
    );
}

async fn two() -> (Store, Store) {
    (
        Store::in_memory().await.unwrap(),
        Store::in_memory().await.unwrap(),
    )
}

fn at(day: u8, at: i64, is: Kept) -> KeptDay {
    KeptDay {
        date: mehr(day),
        at,
        is,
    }
}

/// What a version before the stamps left behind.
fn old(day: u8, is: Kept) -> KeptDay {
    at(day, 0, is)
}

#[tokio::test]
async fn changes_go_both_ways() {
    let (phone, desktop) = two().await;
    phone.set_day_note(mehr(3), Some("نوبت")).await.unwrap();
    desktop.set_day_note(mehr(4), Some("جلسه")).await.unwrap();
    desktop
        .set_skipped(&[mehr(5), mehr(6)], true)
        .await
        .unwrap();
    let times = [
        (Minutes::hm(8, 5), PunchKind::In),
        (Minutes::hm(17, 0), PunchKind::Out),
    ];
    phone.set_noted(mehr(7), &times).await.unwrap();
    exchange(&phone, &desktop).await;
    for s in [&phone, &desktop] {
        assert_eq!(note(s, 3).await.as_deref(), Some("نوبت"));
        assert_eq!(note(s, 4).await.as_deref(), Some("جلسه"));
        assert_eq!(s.skipped_days(all()).await.unwrap(), [mehr(5), mehr(6)]);
        let noted = s.noted(all()).await.unwrap();
        assert_eq!(
            noted.iter().map(|p| (p.at, p.kind)).collect::<Vec<_>>(),
            times
        );
    }
}

/// The day's noted arrival and departure, in minutes.
async fn times(s: &Store, day: u8) -> (Option<i32>, Option<i32>) {
    let day = DateRange {
        start: mehr(day),
        end: mehr(day),
    };
    let noted = s.noted(day).await.unwrap();
    let side = |k| noted.iter().find(|p| p.kind == k).map(|p| p.at.0);
    (side(PunchKind::In), side(PunchKind::Out))
}

fn noted(arrival: i32, departure: Option<i32>) -> Vec<(Minutes, PunchKind)> {
    let departure = departure.map(|d| (Minutes(d), PunchKind::Out));
    std::iter::once((Minutes(arrival), PunchKind::In))
        .chain(departure)
        .collect()
}

#[tokio::test]
async fn the_arrival_of_one_and_the_departure_of_the_other_make_one_day() {
    let (phone, desktop) = two().await;
    phone.set_noted(mehr(7), &noted(480, None)).await.unwrap();
    exchange(&phone, &desktop).await;
    // Apart from each other: the arrival put right on the phone, the departure noted on the desktop.
    phone.set_noted(mehr(7), &noted(485, None)).await.unwrap();
    desktop
        .set_noted(mehr(7), &noted(480, Some(1020)))
        .await
        .unwrap();
    exchange(&phone, &desktop).await;
    for s in [&phone, &desktop] {
        assert_eq!(times(s, 7).await, (Some(485), Some(1020)));
    }
}

#[tokio::test]
async fn times_that_make_no_day_together_are_the_last_ones_whole() {
    // The arrival moved past the departure the other one noted, then the arrival forgotten.
    for (one, left) in [
        (noted(900, None), (Some(900), None)),
        (vec![], (None, None)),
    ] {
        for last_on_phone in [true, false] {
            let (phone, desktop) = two().await;
            phone.set_noted(mehr(7), &noted(480, None)).await.unwrap();
            exchange(&phone, &desktop).await;
            let (first, last) = if last_on_phone {
                (&desktop, &phone)
            } else {
                (&phone, &desktop)
            };
            first
                .set_noted(mehr(7), &noted(480, Some(720)))
                .await
                .unwrap();
            tokio::time::sleep(std::time::Duration::from_millis(3)).await;
            last.set_noted(mehr(7), &one).await.unwrap();
            exchange(&phone, &desktop).await;
            for s in [&phone, &desktop] {
                assert_eq!(
                    times(s, 7).await,
                    left,
                    "last on the phone: {last_on_phone}"
                );
            }
            // And it stays so.
            exchange(&phone, &desktop).await;
            assert_eq!(times(&phone, 7).await, left);
        }
    }
}

#[tokio::test]
async fn a_strange_pair_of_times_is_not_taken() {
    let (_, desktop) = two().await;
    desktop.set_noted(mehr(7), &noted(480, None)).await.unwrap();
    let far = i64::MAX / 2;
    let sent = [
        at(7, far, Kept::Arrived(None)),
        at(7, far, Kept::Left(Some(Minutes(600)))),
    ];
    desktop.take(&sent, Ties::Mine).await.unwrap();
    assert_eq!(times(&desktop, 7).await, (Some(480), None));
}

#[tokio::test]
async fn a_deletion_goes_over_too() {
    let (phone, desktop) = two().await;
    desktop.set_day_note(mehr(4), Some("جلسه")).await.unwrap();
    desktop.set_skipped(&[mehr(5)], true).await.unwrap();
    phone
        .set_noted(mehr(7), &[(Minutes::hm(8, 5), PunchKind::In)])
        .await
        .unwrap();
    exchange(&phone, &desktop).await;
    phone.set_day_note(mehr(4), None).await.unwrap();
    phone.set_skipped(&[mehr(5)], false).await.unwrap();
    desktop.set_noted(mehr(7), &[]).await.unwrap();
    exchange(&phone, &desktop).await;
    for s in [&phone, &desktop] {
        assert_eq!(note(s, 4).await, None);
        assert!(s.skipped_days(all()).await.unwrap().is_empty());
        assert!(s.noted(all()).await.unwrap().is_empty());
    }
}

#[tokio::test]
async fn the_newer_of_two_changes_wins_whichever_side_it_is_on() {
    for newer_on_phone in [true, false] {
        let (phone, desktop) = two().await;
        let (p, d) = if newer_on_phone {
            (2_000, 1_000)
        } else {
            (1_000, 2_000)
        };
        let one = |t: i64, text: &str| [at(4, t, Kept::Note(Some(text.into())))];
        phone.take(&one(p, "گوشی"), Ties::Mine).await.unwrap();
        desktop.take(&one(d, "رایانه"), Ties::Mine).await.unwrap();
        exchange(&phone, &desktop).await;
        let want = if newer_on_phone {
            "گوشی"
        } else {
            "رایانه"
        };
        assert_eq!(note(&desktop, 4).await.as_deref(), Some(want));
        assert_eq!(note(&phone, 4).await.as_deref(), Some(want));
    }
}

#[tokio::test]
async fn a_change_after_an_exchange_is_newer_even_when_the_other_clock_is_ahead() {
    let (phone, desktop) = two().await;
    let far = 9_000_000_000_000;
    phone
        .take(&[at(4, far, Kept::Note(Some("الف".into())))], Ties::Mine)
        .await
        .unwrap();
    exchange(&phone, &desktop).await;
    desktop.set_day_note(mehr(4), Some("ب")).await.unwrap();
    exchange(&phone, &desktop).await;
    assert_eq!(note(&phone, 4).await.as_deref(), Some("ب"));
}

#[tokio::test]
async fn the_same_thing_twice_changes_nothing() {
    let (phone, desktop) = two().await;
    phone.set_day_note(mehr(3), Some("نوبت")).await.unwrap();
    let sent = phone.kept().await.unwrap();
    assert_eq!(
        desktop.take(&sent, Ties::Mine).await.unwrap(),
        [mehr(3)],
        "the days that changed"
    );
    let before = desktop.kept().await.unwrap();
    assert!(desktop.take(&sent, Ties::Mine).await.unwrap().is_empty());
    assert!(desktop.take(&sent, Ties::Theirs).await.unwrap().is_empty());
    assert_eq!(desktop.kept().await.unwrap(), before);
    // An old message sent again after a newer change.
    desktop
        .set_day_note(mehr(3), Some("نوبت ۱۰"))
        .await
        .unwrap();
    desktop.take(&sent, Ties::Mine).await.unwrap();
    assert_eq!(note(&desktop, 3).await.as_deref(), Some("نوبت ۱۰"));
}

#[tokio::test]
async fn saving_the_same_value_is_no_change() {
    let s = Store::in_memory().await.unwrap();
    let times = [(Minutes::hm(8, 5), PunchKind::In)];
    s.set_day_note(mehr(3), Some("نوبت")).await.unwrap();
    s.set_skipped(&[mehr(3)], true).await.unwrap();
    s.set_noted(mehr(3), &times).await.unwrap();
    let before = s.kept().await.unwrap();
    s.set_day_note(mehr(3), Some("نوبت")).await.unwrap();
    s.set_skipped(&[mehr(3)], true).await.unwrap();
    s.set_noted_days(&[(mehr(3), times.to_vec())])
        .await
        .unwrap();
    // Nothing was there, and nothing is.
    s.set_day_note(mehr(9), None).await.unwrap();
    s.set_noted(mehr(9), &[]).await.unwrap();
    assert_eq!(s.kept().await.unwrap(), before);
}

#[tokio::test]
async fn what_was_there_before_the_stamps_is_kept_from_both() {
    let (phone, desktop) = two().await;
    let note_of = |t: &str| Kept::Note(Some(t.into()));
    phone
        .take(
            &[
                old(4, note_of("گوشی")),
                old(5, Kept::Skipped(true)),
                old(6, note_of("جلسه ساعت ۱۰")),
            ],
            Ties::Mine,
        )
        .await
        .unwrap();
    desktop
        .take(
            &[old(4, note_of("رایانه")), old(6, note_of("جلسه"))],
            Ties::Mine,
        )
        .await
        .unwrap();
    exchange(&phone, &desktop).await;
    for s in [&phone, &desktop] {
        assert_eq!(note(s, 4).await.as_deref(), Some("رایانه\nگوشی"));
        // One says all the other does.
        assert_eq!(note(s, 6).await.as_deref(), Some("جلسه ساعت ۱۰"));
        assert_eq!(s.skipped_days(all()).await.unwrap(), [mehr(5)]);
    }
    exchange(&phone, &desktop).await;
    assert_eq!(note(&phone, 4).await.as_deref(), Some("رایانه\nگوشی"));
}

#[tokio::test]
async fn signing_out_empties_neither() {
    let (phone, desktop) = two().await;
    desktop.set_day_note(mehr(4), Some("جلسه")).await.unwrap();
    desktop.set_skipped(&[mehr(5)], true).await.unwrap();
    exchange(&phone, &desktop).await;
    phone.clear().await.unwrap();
    assert!(phone.kept().await.unwrap().is_empty(), "nothing to send");
    exchange(&phone, &desktop).await;
    assert_eq!(note(&desktop, 4).await.as_deref(), Some("جلسه"));
    assert_eq!(note(&phone, 4).await.as_deref(), Some("جلسه"));
}

#[tokio::test]
async fn remote_days_are_stamped_here_and_kept_in_the_config() {
    let (phone, desktop) = two().await;
    desktop.touch_remote(&[mehr(8)]).await.unwrap();
    let of = |s: &[(Date, i64)]| s.iter().map(|x| x.0).collect::<Vec<_>>();
    let marks = desktop.remote_stamps().await.unwrap();
    assert_eq!(of(&marks), [mehr(8)]);
    // The store leaves them to whoever holds the config.
    let theirs = [at(8, marks[0].1, Kept::Remote(Some(true)))];
    assert!(phone.take(&theirs, Ties::Theirs).await.unwrap().is_empty());
    assert!(phone.remote_stamps().await.unwrap().is_empty());
    phone.stamp_remote(&marks).await.unwrap();
    assert_eq!(phone.remote_stamps().await.unwrap(), marks);
}

#[tokio::test(flavor = "multi_thread")]
async fn changes_at_once_wait_for_each_other() {
    let dir = tempfile::tempdir().unwrap();
    let s = Store::open(&dir.path().join("db.sqlite")).await.unwrap();
    let sent = [at(9, 5, Kept::Note(Some("از گوشی".into())))];
    let mut jobs = tokio::task::JoinSet::new();
    for n in 0..24u8 {
        let (s, sent) = (s.clone(), sent.clone());
        jobs.spawn(async move {
            if n % 3 == 0 {
                s.take(&sent, Ties::Mine).await.map(|_| ())
            } else {
                s.set_day_note(mehr(1 + n), Some("یادداشت")).await
            }
        });
    }
    while let Some(r) = jobs.join_next().await {
        r.unwrap().unwrap();
    }
    assert_eq!(note(&s, 9).await.as_deref(), Some("یادداشت"));
}

#[test]
fn a_kind_of_a_later_version_is_passed_over() {
    let json = serde_json::json!([
        {"date": "2026-10-01", "at": 5, "k": "note", "v": "x"},
        {"date": "2026-10-01", "at": 5, "k": "mood", "v": 3},
        {"date": "2026-10-02", "at": 6, "k": "arrived", "v": 485},
        {"date": "2026-10-03", "at": 7, "k": "remote", "v": null},
    ]);
    let days = store::kept_from_json(json);
    assert_eq!(days.len(), 3);
    assert_eq!(days[0].is, Kept::Note(Some("x".into())));
    assert_eq!(days[1].is, Kept::Arrived(Some(Minutes(485))));
    assert_eq!(days[2].is, Kept::Remote(None));
}
