//! A phone's core and a desktop's core holding the same notes, over loopback
//! (`docs/superpowers/specs/2026-12-29-lan-sync-design.md`).

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;

use app_core::{AppCore, Clock, Parts};
use domain::{Date, Minutes, PunchKind};
use dto::LinkProblem;
use mock_elmosanat::{SimConfig, sim_router};
use rules::Policy;
use secrets::{MemoryStore, SecretStore};
use store::{Config, Paths, Store};

async fn spawn_mock() -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, sim_router(SimConfig::default()))
            .await
            .unwrap()
    });
    format!("http://{addr}")
}

struct Device {
    app: Arc<AppCore>,
    secrets: Arc<MemoryStore>,
    dir: tempfile::TempDir,
}

impl Device {
    async fn new(base_url: &str) -> Device {
        let dir = tempfile::tempdir().unwrap();
        let secrets = Arc::new(MemoryStore::default());
        let app = AppCore::from_parts(Parts {
            paths: Paths::in_dir(dir.path()),
            config: Config {
                base_url: base_url.into(),
                ..Config::default()
            },
            policy: Policy::default(),
            store: Store::in_memory().await.unwrap(),
            secrets: secrets.clone(),
            clock: Clock::Fixed(Date::from_jalali(1405, 7, 19).unwrap(), Minutes::hm(14, 12)),
        });
        Device {
            app: Arc::new(app),
            secrets,
            dir,
        }
    }

    async fn signed_in(base_url: &str, user: &str) -> Device {
        let d = Device::new(base_url).await;
        d.app.login(user, "demo").await.unwrap();
        d
    }

    async fn note(&self, day: u8) -> Option<String> {
        self.app.store().day_note(mehr(day)).await.unwrap()
    }
}

fn mehr(day: u8) -> Date {
    Date::from_jalali(1405, 7, day).unwrap()
}

/// A phone and a desktop of the same user, linked. The desktop listens on this machine.
async fn linked() -> (Device, Device) {
    let url = spawn_mock().await;
    let desktop = Device::signed_in(&url, "punctual").await;
    let phone = Device::signed_in(&url, "punctual").await;
    join(&phone, &desktop).await;
    (phone, desktop)
}

async fn join(phone: &Device, desktop: &Device) {
    desktop.app.links_open(true).await;
    phone.app.links_open(false).await;
    let key = pair::link::new_key();
    desktop
        .app
        .link_add(key, Some("Pixel 9"), vec![])
        .await
        .unwrap();
    let at = SocketAddr::new(Ipv4Addr::LOCALHOST.into(), desktop.app.link_port().unwrap());
    phone
        .app
        .link_add(key, Some("office-pc"), vec![at])
        .await
        .unwrap();
}

async fn sync(phone: &Device) -> dto::LinksDto {
    phone.app.link_sync("Pixel 9").await.unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn notes_cross_both_ways_and_each_side_knows_of_it() {
    let (phone, desktop) = linked().await;
    phone.app.set_day_note(mehr(3), "نوبت دکتر").await.unwrap();
    desktop.app.set_day_note(mehr(4), "جلسه").await.unwrap();
    desktop.app.set_skipped(&[mehr(5)], true).await.unwrap();
    let before = desktop.app.links().links[0].last;
    let r = sync(&phone).await;
    assert_eq!(r.changed, [mehr(4), mehr(5)], "what is new on the phone");
    assert_eq!(r.links[0].problem, None);
    assert!(r.links[0].last.is_some() && before.is_none());
    assert!(desktop.app.links().links[0].last.is_some());
    // The desktop's window is told.
    tokio::time::timeout(
        std::time::Duration::from_secs(1),
        desktop.app.link_changed(),
    )
    .await
    .expect("a change was announced");
    for d in [&phone, &desktop] {
        assert_eq!(d.note(3).await.as_deref(), Some("نوبت دکتر"));
        assert_eq!(d.note(4).await.as_deref(), Some("جلسه"));
        assert!(d.app.day(mehr(5)).await.unwrap().day.skipped);
    }
    // Again: nothing is new.
    assert!(sync(&phone).await.changed.is_empty());
    phone.app.set_day_note(mehr(4), "").await.unwrap();
    sync(&phone).await;
    assert_eq!(desktop.note(4).await, None);
}

/// Clock notes (asked 1405/10/08: "I want to clock notes sync between mobile and desktop"): noted from the
/// tray or by hand, on either one, apart from each other, and forgotten.
#[tokio::test(flavor = "multi_thread")]
async fn noted_clock_times_cross_both_ways() {
    let (phone, desktop) = linked().await;
    let today = mehr(19);
    let hm = |h, m| Some(Minutes::hm(h, m));
    let on = async |d: &Device, date: Date| {
        let day = d.app.day(date).await.unwrap();
        let side = |k| day.noted.iter().find(|p| p.kind == k).map(|p| p.at);
        (side(dto::PunchKind::In), side(dto::PunchKind::Out))
    };
    let r = phone.app.note(today, hm(8, 5), None).await.unwrap();
    assert_eq!(r.noted.len(), 1);
    sync(&phone).await;
    assert_eq!(on(&desktop, today).await, (hm(8, 5), None));
    // The departure from the desktop's tray, while the phone puts the arrival right.
    desktop.app.note_now(PunchKind::Out).await.unwrap();
    phone.app.note(today, hm(8, 10), None).await.unwrap();
    assert_eq!(sync(&phone).await.changed, [today]);
    for d in [&phone, &desktop] {
        assert_eq!(on(d, today).await, (hm(8, 10), hm(14, 12)));
    }
    desktop.app.note(today, None, None).await.unwrap();
    sync(&phone).await;
    assert_eq!(on(&phone, today).await, (None, None));
}

/// A time picker left open on the phone while the desktop's departure comes in: saving the arrival changes the
/// arrival only. The screen's old "no departure" used to be written with it, and took it from the desktop too.
#[tokio::test(flavor = "multi_thread")]
async fn a_time_noted_on_one_never_forgets_the_others_side() {
    let (phone, desktop) = linked().await;
    let today = mehr(19);
    let hm = |h, m| Some(Minutes::hm(h, m));
    let on = async |d: &Device| {
        let day = d.app.day(today).await.unwrap();
        let side = |k| day.noted.iter().find(|p| p.kind == k).map(|p| p.at);
        (side(dto::PunchKind::In), side(dto::PunchKind::Out))
    };
    let note = async |d: &Device, kind, at| d.app.note_side(today, kind, at).await.unwrap();
    note(&phone, PunchKind::In, hm(8, 5)).await;
    sync(&phone).await;
    note(&desktop, PunchKind::Out, hm(14, 0)).await;
    sync(&phone).await;
    note(&phone, PunchKind::In, hm(8, 10)).await;
    sync(&phone).await;
    for d in [&phone, &desktop] {
        assert_eq!(on(d).await, (hm(8, 10), hm(14, 0)));
    }
    // The other way: the desktop forgets the departure, and the phone's new arrival stays.
    note(&phone, PunchKind::In, hm(8, 20)).await;
    sync(&phone).await;
    note(&desktop, PunchKind::Out, None).await;
    sync(&phone).await;
    for d in [&phone, &desktop] {
        assert_eq!(on(d).await, (hm(8, 20), None));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_day_marked_remote_or_at_the_office_crosses_in_the_config() {
    let (phone, desktop) = linked().await;
    // A Saturday made remote here, a remote Tuesday spent at the office there.
    desktop.app.set_remote_day(mehr(11), true).await.unwrap();
    phone.app.set_remote_day(mehr(14), false).await.unwrap();
    sync(&phone).await;
    for d in [&phone, &desktop] {
        let c = d.app.config().await;
        assert_eq!(c.remote_dates, ["1405/07/11"]);
        assert_eq!(c.office_dates, ["1405/07/14"]);
        let saved = Config::load_or_default(&Paths::in_dir(d.dir.path()).config).unwrap();
        assert_eq!(saved.remote_dates, ["1405/07/11"], "also on the disk");
    }
    // Taken back on the other device.
    phone.app.set_remote_day(mehr(11), false).await.unwrap();
    sync(&phone).await;
    assert!(desktop.app.config().await.remote_dates.is_empty());
    assert_eq!(desktop.app.config().await.office_dates, ["1405/07/14"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn signing_out_ends_the_link_and_takes_nothing_from_the_other() {
    let (phone, desktop) = linked().await;
    desktop.app.set_day_note(mehr(4), "جلسه").await.unwrap();
    sync(&phone).await;
    phone.app.logout().await.unwrap();
    assert!(phone.app.links().links.is_empty());
    assert_eq!(phone.secrets.get("linked devices").unwrap(), None);
    assert!(
        sync(&phone).await.changed.is_empty(),
        "signed out: nothing is asked"
    );
    assert_eq!(desktop.note(4).await.as_deref(), Some("جلسه"));
    // Signed in and linked again, by the same name: one link, and the notes are back.
    phone.app.login("punctual", "demo").await.unwrap();
    join(&phone, &desktop).await;
    assert_eq!(desktop.app.links().links.len(), 1);
    sync(&phone).await;
    assert_eq!(phone.note(4).await.as_deref(), Some("جلسه"));
    // The desktop signs out: it stops listening, and the phone keeps its notes.
    desktop.app.logout().await.unwrap();
    assert_eq!(desktop.app.link_port(), None);
    let r = sync(&phone).await;
    assert!(r.links[0].problem.is_some());
    assert_eq!(phone.note(4).await.as_deref(), Some("جلسه"));
}

#[tokio::test(flavor = "multi_thread")]
async fn someone_elses_desktop_gives_and_takes_nothing() {
    let url = spawn_mock().await;
    let desktop = Device::signed_in(&url, "leaves").await;
    let phone = Device::signed_in(&url, "punctual").await;
    join(&phone, &desktop).await;
    phone.app.set_day_note(mehr(3), "از گوشی").await.unwrap();
    desktop
        .app
        .set_day_note(mehr(4), "از رایانه")
        .await
        .unwrap();
    let r = sync(&phone).await;
    assert_eq!(r.links[0].problem, Some(LinkProblem::OtherAccount));
    assert_eq!(r.links[0].last, None);
    assert_eq!((phone.note(4).await, desktop.note(3).await), (None, None));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unlinked_phone_is_told_and_gets_nothing() {
    let (phone, desktop) = linked().await;
    let other = Device::signed_in(&desktop.app.config().await.base_url, "punctual").await;
    other.app.links_open(false).await;
    let at = SocketAddr::new(Ipv4Addr::LOCALHOST.into(), desktop.app.link_port().unwrap());
    // A second phone keeps the desktop listening.
    let key = pair::link::new_key();
    desktop
        .app
        .link_add(key, Some("Galaxy"), vec![])
        .await
        .unwrap();
    other.app.link_add(key, None, vec![at]).await.unwrap();
    let id = desktop.app.links().links[0].id.clone();
    let left = desktop.app.unlink(&id).await.unwrap();
    assert_eq!(left.links.len(), 1);
    desktop.app.set_day_note(mehr(4), "جلسه").await.unwrap();
    let r = sync(&phone).await;
    assert_eq!(r.links[0].problem, Some(LinkProblem::Unlinked));
    assert_eq!(phone.note(4).await, None);
    assert_eq!(
        other.app.link_sync("Galaxy").await.unwrap().changed,
        [mehr(4)]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_link_outlives_a_restart_and_its_key_is_only_with_the_secrets() {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths::in_dir(dir.path());
    let secrets = Arc::new(MemoryStore::default());
    let url = spawn_mock().await;
    let open = || async {
        let app = Arc::new(
            AppCore::open_with_secrets(paths.clone(), Clock::System, secrets.clone())
                .await
                .unwrap(),
        );
        app.links_open(true).await;
        app
    };
    let desktop = open().await;
    assert_eq!(desktop.link_port(), None, "no phone yet: nothing listens");
    desktop.set_base_url(&url).await.unwrap();
    desktop.login("punctual", "demo").await.unwrap();
    let key = pair::link::new_key();
    desktop
        .link_add(key, Some("Pixel 9"), vec![])
        .await
        .unwrap();
    let kept = secrets.get("linked devices").unwrap().unwrap();
    drop(desktop);
    let again = open().await;
    assert!(again.link_port().is_some());
    assert_eq!(again.links().links[0].name.as_deref(), Some("Pixel 9"));
    let ids: std::collections::BTreeMap<String, String> = serde_json::from_str(&kept).unwrap();
    let text = ids.values().next().unwrap().as_bytes();
    for f in walk(dir.path()) {
        let bytes = std::fs::read(&f).unwrap();
        assert!(!bytes.windows(text.len()).any(|w| w == text), "{f:?}");
    }
}

fn walk(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    std::fs::read_dir(dir)
        .unwrap()
        .flat_map(|e| {
            let p = e.unwrap().path();
            if p.is_dir() { walk(&p) } else { vec![p] }
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_same_code_signs_a_phone_in_and_links_one_that_is_signed_in() {
    let url = spawn_mock().await;
    let desktop = Device::signed_in(&url, "punctual").await;
    desktop.app.links_open(true).await;
    desktop.app.set_day_note(mehr(4), "جلسه").await.unwrap();
    let Ok(offer) = desktop.app.pair_start().await else {
        // A machine with no network at all has no code to show.
        return;
    };
    assert!(
        desktop.app.link_port().is_some(),
        "it listens while a code is shown"
    );
    let phone = Device::new("https://es.example.com").await;
    phone.app.links_open(false).await;
    phone.app.pair_join(&offer.url, "Pixel 9").await.unwrap();
    assert_eq!(
        phone.note(4).await.as_deref(),
        Some("جلسه"),
        "the notes came along"
    );
    assert_eq!(
        desktop.app.links().links[0].name.as_deref(),
        Some("Pixel 9")
    );

    // A phone that signed in with its password, before this.
    let old = Device::signed_in(&url, "punctual").await;
    old.app.links_open(false).await;
    old.app.set_day_note(mehr(6), "از قبل").await.unwrap();
    let offer = desktop.app.pair_start().await.unwrap();
    let r = old.app.link_join(&offer.url, "Galaxy").await.unwrap();
    assert_eq!(r.links.len(), 1);
    assert_eq!(old.note(4).await.as_deref(), Some("جلسه"));
    assert_eq!(desktop.note(6).await.as_deref(), Some("از قبل"));
    assert_eq!(desktop.app.links().links.len(), 2);

    // Someone else's phone gets no link, and leaves none.
    let other = Device::signed_in(&url, "leaves").await;
    other.app.links_open(false).await;
    let offer = desktop.app.pair_start().await.unwrap();
    assert!(other.app.link_join(&offer.url, "iPhone").await.is_err());
    assert!(other.app.links().links.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_code_nobody_took_leaves_nothing_listening() {
    let url = spawn_mock().await;
    let desktop = Device::signed_in(&url, "punctual").await;
    desktop.app.links_open(true).await;
    if desktop.app.pair_start().await.is_err() {
        return;
    }
    assert!(desktop.app.link_port().is_some());
    desktop.app.pair_stop();
    assert_eq!(desktop.app.link_port(), None);
    assert!(desktop.app.links().links.is_empty());
}

/// Settings open on the phone while the desktop's remote day comes in: a weekday, or another date, saved there
/// says nothing of that day. The screen's old list of dates used to go with it.
#[tokio::test(flavor = "multi_thread")]
async fn saving_the_weekdays_or_a_date_keeps_the_others_dates() {
    use domain::Weekday;
    let (phone, desktop) = linked().await;
    let dates = async |d: &Device| d.app.status().await.unwrap().remote_dates;
    desktop.app.set_remote_date(mehr(14), true).await.unwrap();
    sync(&phone).await;
    phone
        .app
        .set_remote(vec![Weekday::Wednesday], None, true)
        .await
        .unwrap();
    phone.app.set_remote_date(mehr(12), true).await.unwrap();
    sync(&phone).await;
    for d in [&phone, &desktop] {
        assert_eq!(dates(d).await, [mehr(12), mehr(14)]);
    }
    phone.app.set_remote_date(mehr(14), false).await.unwrap();
    sync(&phone).await;
    for d in [&phone, &desktop] {
        assert_eq!(dates(d).await, [mehr(12)]);
    }
}
