use domain::{ApprovalStatus, Date, DateRange, LeaveKind, Minutes, Punch, PunchKind, PunchSource};
use provider::{AttendanceProvider, Credentials, MockData, MockProvider, ProviderError, Request};

fn mehr(day: u8) -> Date {
    Date::from_jalali(1405, 7, day).unwrap()
}

fn data() -> MockData {
    let p = |date, kind, h| Punch {
        date,
        at: Minutes::hm(h, 0),
        kind,
        status: ApprovalStatus::Approved,
        source: PunchSource::Device,
    };
    MockData {
        username: "punctual".into(),
        full_name: "کاربر نمونه".into(),
        punches: vec![
            p(mehr(1), PunchKind::In, 8),
            p(mehr(1), PunchKind::Out, 17),
            p(mehr(4), PunchKind::In, 8),
            p(mehr(4), PunchKind::Out, 17),
        ],
        leaves: vec![],
    }
}

fn creds(password: &str) -> Credentials {
    Credentials::new("punctual", password)
}

#[tokio::test]
async fn login_checks_username_and_password() {
    let m = MockProvider::new(data()).with_password("demo");
    assert!(m.login(&creds("demo")).await.is_ok());
    assert_eq!(
        m.login(&creds("nope")).await.unwrap_err(),
        ProviderError::InvalidCredentials
    );
    let other = Credentials::new("someone", "demo");
    assert_eq!(
        m.login(&other).await.unwrap_err(),
        ProviderError::InvalidCredentials
    );
}

#[tokio::test]
async fn punches_are_filtered_by_range() {
    let m = MockProvider::new(data());
    let s = m.login(&creds("x")).await.unwrap();
    let range = DateRange {
        start: mehr(2),
        end: mehr(30),
    };
    let got = m.punches(&s, range).await.unwrap();
    assert_eq!(got.len(), 2);
    assert!(got.iter().all(|p| p.date == mehr(4)));
}

#[tokio::test]
async fn submitted_requests_show_up_pending_and_can_be_approved() {
    let m = MockProvider::new(data());
    let s = m.login(&creds("x")).await.unwrap();
    let id = m
        .submit(
            &s,
            Request::HourlyLeave {
                date: mehr(5),
                start: Minutes::hm(8, 0),
                end: Minutes::hm(9, 0),
                note: String::new(),
            },
        )
        .await
        .unwrap();
    let month = DateRange::jalali_month(1405, 7).unwrap();
    let leaves = m.leaves(&s, month).await.unwrap();
    assert_eq!(leaves.len(), 1);
    assert_eq!(leaves[0].status, ApprovalStatus::Pending);
    assert_eq!(
        leaves[0].kind,
        LeaveKind::Hourly {
            start: Minutes::hm(8, 0),
            end: Minutes::hm(9, 0)
        }
    );

    m.set_status(&id, ApprovalStatus::Approved);
    assert_eq!(
        m.leaves(&s, month).await.unwrap()[0].status,
        ApprovalStatus::Approved
    );
}

#[tokio::test]
async fn manual_punch_request_is_a_pending_manual_punch() {
    let m = MockProvider::new(data());
    let s = m.login(&creds("x")).await.unwrap();
    m.submit(
        &s,
        Request::ManualPunch {
            date: mehr(7),
            at: Minutes::hm(8, 30),
            kind: PunchKind::In,
            note: "دورکاری".into(),
            reason: String::new(),
        },
    )
    .await
    .unwrap();
    let range = DateRange {
        start: mehr(7),
        end: mehr(7),
    };
    let got = m.punches(&s, range).await.unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!(
        (got[0].status, got[0].source),
        (ApprovalStatus::Pending, PunchSource::Manual)
    );
}

#[tokio::test]
async fn expired_session_is_refused() {
    let m = MockProvider::new(data());
    let s = m.login(&creds("x")).await.unwrap();
    m.expire_sessions();
    let range = DateRange::jalali_month(1405, 7).unwrap();
    assert_eq!(
        m.punches(&s, range).await.unwrap_err(),
        ProviderError::SessionExpired
    );
    let s2 = m.login(&creds("x")).await.unwrap();
    assert!(m.punches(&s2, range).await.is_ok());
}

#[tokio::test]
async fn injected_failure_hits_the_next_call_only() {
    let m = MockProvider::new(data());
    let s = m.login(&creds("x")).await.unwrap();
    let range = DateRange::jalali_month(1405, 7).unwrap();
    m.fail_next(ProviderError::Server(500));
    assert_eq!(
        m.punches(&s, range).await.unwrap_err(),
        ProviderError::Server(500)
    );
    assert!(m.punches(&s, range).await.is_ok());
}

#[test]
fn secrets_are_not_in_debug_output() {
    let c = creds("hunter2");
    assert!(!format!("{c:?}").contains("hunter2"));
}

#[test]
fn mock_data_round_trips_through_json() {
    let json = serde_json::to_string(&data()).unwrap();
    assert!(!json.contains("password"));
    let back: MockData = serde_json::from_str(&json).unwrap();
    assert_eq!(back, data());
}

#[tokio::test]
async fn loads_every_fixture_persona() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/mehr-1405");
    let month = DateRange::jalali_month(1405, 7).unwrap();
    for name in [
        "punctual", "late", "early", "missing", "telework", "multi", "leaves",
    ] {
        let m = MockProvider::from_file(&dir.join(format!("{name}.json"))).unwrap();
        let s = m.login(&Credentials::new(name, "any")).await.unwrap();
        assert!(!m.punches(&s, month).await.unwrap().is_empty(), "{name}");
    }
}
