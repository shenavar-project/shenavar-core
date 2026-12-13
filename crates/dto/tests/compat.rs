//! An older UI must keep reading DTOs from a newer app.

use dto::*;

#[test]
fn unknown_fields_are_ignored() {
    let e: ErrorDto =
        serde_json::from_str(r#"{"version":1,"code":"network","message":"x","added_later":[1,2]}"#)
            .unwrap();
    assert_eq!(e.code, ErrorCode::Network);
}

#[test]
fn a_profile_from_an_older_core_has_no_new_fields() {
    let p: ProfileDto = serde_json::from_str(
        r#"{"version":1,"loaded":true,"full_name":"x","personnel_no":null,"birth_date":null,"part":null,"work_group":null,"days_to_birthday":null,"turns":null,"birthdays_today":[]}"#,
    )
    .unwrap();
    assert_eq!((p.job_title, p.phone, p.email), (None, None, None));
    assert!(p.occasions_today.is_empty() && p.upcoming_birthdays.is_empty());
}

#[test]
fn missing_version_defaults_to_current() {
    let e: ErrorDto = serde_json::from_str(r#"{"code":"server","message":"x"}"#).unwrap();
    assert_eq!(e.version, DTO_VERSION);
}

#[test]
fn unknown_unit_variants_fall_back() {
    let a: Approval = serde_json::from_str(r#""suspended""#).unwrap();
    assert_eq!(a, Approval::Unknown);
    let k: IssueKind = serde_json::from_str(r#""waived_day""#).unwrap();
    assert_eq!(k, IssueKind::Unknown);
    let c: ErrorCode = serde_json::from_str(r#""rate_limited""#).unwrap();
    assert_eq!(c, ErrorCode::Unknown);
}

#[test]
fn unknown_tagged_variants_fall_back() {
    let s: DayState = serde_json::from_str(r#"{"state":"waived","note":"HR"}"#).unwrap();
    assert_eq!(s, DayState::Unknown);
    let x: ExitState = serde_json::from_str(r#"{"state":"manual_first_in","at":500}"#).unwrap();
    assert_eq!(x, ExitState::Unknown);
    let l: LeaveKind = serde_json::from_str(r#"{"type":"maternity"}"#).unwrap();
    assert_eq!(l, LeaveKind::Unknown);
    let l: LeaveKind = serde_json::from_str(r#"{"type":"sick"}"#).unwrap();
    assert_eq!(l, LeaveKind::Sick);
    let r: RequestDto =
        serde_json::from_str(r#"{"type":"shift_swap","date":"2026-10-11"}"#).unwrap();
    assert_eq!(r, RequestDto::Unknown);
}
