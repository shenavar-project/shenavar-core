use std::sync::Arc;
use std::time::Duration;

use domain::{ApprovalStatus, Date, DateRange, Minutes, PunchKind};
use provider::{AttendanceProvider, Credentials, MockData, MockProvider, ProviderError, Request};
use secrets::{MemoryStore, SecretStore};
use store::Store;
use sync::{ChangeEvent, SyncError, Syncer};

fn fixture() -> MockData {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/mehr-1405/punctual.json"
    );
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn mehr() -> DateRange {
    DateRange::jalali_month(1405, 7).unwrap()
}

struct Env {
    provider: Arc<MockProvider>,
    store: Store,
    secrets: Arc<MemoryStore>,
    syncer: Syncer,
}

async fn env() -> Env {
    let provider = Arc::new(MockProvider::new(fixture()).with_password("demo"));
    let store = Store::in_memory().await.unwrap();
    let secrets = Arc::new(MemoryStore::default());
    let syncer = Syncer::new(provider.clone(), store.clone(), secrets.clone(), "punctual");
    Env {
        provider,
        store,
        secrets,
        syncer,
    }
}

#[tokio::test]
async fn sync_without_login_needs_credentials() {
    let e = env().await;
    assert!(matches!(
        e.syncer.sync(mehr()).await,
        Err(SyncError::NotLoggedIn)
    ));
}

#[tokio::test]
async fn login_keeps_the_password_only_in_secrets() {
    let e = env().await;
    e.syncer.login("demo").await.unwrap();
    assert_eq!(
        e.secrets.get("elmo:punctual").unwrap().as_deref(),
        Some("demo")
    );
}

#[tokio::test]
async fn wrong_password_is_not_stored() {
    let e = env().await;
    let err = e.syncer.login("nope").await.unwrap_err();
    assert!(matches!(
        err,
        SyncError::Provider(ProviderError::InvalidCredentials)
    ));
    assert_eq!(e.secrets.get("elmo:punctual").unwrap(), None);
}

#[tokio::test]
async fn first_sync_adds_everything_second_sync_nothing() {
    let e = env().await;
    e.syncer.login("demo").await.unwrap();
    let first = e.syncer.sync(mehr()).await.unwrap();
    let n = fixture().punches.len();
    assert_eq!(
        first
            .iter()
            .filter(|c| matches!(c, ChangeEvent::PunchAdded(_)))
            .count(),
        n
    );
    assert_eq!(e.store.punches(mehr()).await.unwrap().len(), n);
    assert!(e.store.last_sync().await.unwrap().is_some());

    let second = e.syncer.sync(mehr()).await.unwrap();
    assert!(second.is_empty(), "{second:?}");
}

#[tokio::test]
async fn approval_shows_up_as_a_status_change() {
    let e = env().await;
    e.syncer.login("demo").await.unwrap();
    let date = Date::from_jalali(1405, 7, 20).unwrap();
    let id = e
        .syncer
        .submit(Request::DailyLeave {
            date,
            until: None,
            note: String::new(),
        })
        .await
        .unwrap();
    let after_submit = e.syncer.sync(mehr()).await.unwrap();
    assert!(
        after_submit.iter().any(
            |c| matches!(c, ChangeEvent::LeaveAdded(l) if l.status == ApprovalStatus::Pending)
        )
    );

    e.provider.set_status(&id, ApprovalStatus::Approved);
    let changes = e.syncer.sync(mehr()).await.unwrap();
    assert_eq!(changes.len(), 1, "{changes:?}");
    let ChangeEvent::LeaveStatusChanged { leave, from } = &changes[0] else {
        panic!("{changes:?}")
    };
    assert_eq!(
        (*from, leave.status),
        (ApprovalStatus::Pending, ApprovalStatus::Approved)
    );
}

#[tokio::test]
async fn expired_session_logs_in_again_once() {
    let e = env().await;
    e.syncer.login("demo").await.unwrap();
    e.provider.expire_sessions();
    assert!(e.syncer.sync(mehr()).await.is_ok());
}

#[tokio::test]
async fn a_rejected_stored_password_is_forgotten() {
    // The password changed in the system: the poll loop must not keep trying the old one (each
    // try is a failed login there), so it is dropped and syncing waits for a new login.
    let e = env().await;
    e.syncer.login("demo").await.unwrap();
    e.secrets.set("elmo:punctual", "old").unwrap();
    e.provider.expire_sessions();
    assert!(matches!(
        e.syncer.sync(mehr()).await,
        Err(SyncError::Provider(ProviderError::InvalidCredentials))
    ));
    assert_eq!(e.secrets.get("elmo:punctual").unwrap(), None);
    assert!(matches!(
        e.syncer.sync(mehr()).await,
        Err(SyncError::NotLoggedIn)
    ));
}

#[tokio::test]
async fn sync_after_restart_uses_the_stored_password() {
    let e = env().await;
    e.syncer.login("demo").await.unwrap();
    let fresh = Syncer::new(
        e.provider.clone(),
        e.store.clone(),
        e.secrets.clone(),
        "punctual",
    );
    assert!(fresh.sync(mehr()).await.is_ok());
}

#[tokio::test]
async fn provider_error_leaves_the_cache_untouched() {
    let e = env().await;
    e.syncer.login("demo").await.unwrap();
    e.syncer.sync(mehr()).await.unwrap();
    let before = e.store.punches(mehr()).await.unwrap();
    let last = e.store.last_sync().await.unwrap();

    e.provider
        .fail_next(ProviderError::Malformed("truncated".into()));
    assert!(matches!(
        e.syncer.sync(mehr()).await,
        Err(SyncError::Provider(ProviderError::Malformed(_)))
    ));
    assert_eq!(e.store.punches(mehr()).await.unwrap(), before);
    assert_eq!(e.store.last_sync().await.unwrap(), last);
}

#[tokio::test]
async fn removed_punch_is_reported() {
    let e = env().await;
    e.syncer.login("demo").await.unwrap();
    // Seed a punch the server does not know about, as if it was deleted upstream.
    let date = Date::from_jalali(1405, 7, 2).unwrap();
    let ghost = domain::Punch {
        date,
        at: Minutes::hm(9, 0),
        kind: PunchKind::In,
        status: ApprovalStatus::Approved,
        source: domain::PunchSource::Device,
    };
    e.store
        .replace_range(
            DateRange {
                start: date,
                end: date,
            },
            &[ghost],
            &[],
        )
        .await
        .unwrap();
    let changes = e.syncer.sync(mehr()).await.unwrap();
    assert!(changes.contains(&ChangeEvent::PunchRemoved(ghost)));
}

#[tokio::test]
async fn polling_reports_each_round() {
    let e = env().await;
    e.syncer.login("demo").await.unwrap();
    let syncer = Arc::new(e.syncer);
    let mut rx = sync::spawn_polling(syncer, Duration::from_millis(50), mehr);
    let wait = Duration::from_secs(5);
    let first = tokio::time::timeout(wait, rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(!first.unwrap().is_empty());
    let second = tokio::time::timeout(wait, rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(second.unwrap().len(), 0);
}

#[allow(dead_code)]
async fn provider_is_object_safe(p: Arc<dyn AttendanceProvider>) {
    let _ = p.login(&Credentials::new("a", "b")).await;
}
