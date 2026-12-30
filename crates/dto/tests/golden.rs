//! Golden JSON per DTO: a renamed or removed field changes the output and fails here.
//! After an intended *addition*, regenerate with `UPDATE_GOLDEN=1 cargo test -p dto`.

use std::path::PathBuf;

use domain::{Date, DateRange, Minutes, Weekday};
use dto::*;
use serde::Serialize;

fn date(y: i32, m: u8, d: u8) -> Date {
    Date::from_jalali(y, m, d).unwrap()
}

fn check<T: Serialize>(name: &str, value: &T) {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("tests/golden/{name}.json"));
    let json = serde_json::to_string_pretty(value).unwrap() + "\n";
    if std::env::var_os("UPDATE_GOLDEN").is_some() {
        std::fs::write(&path, &json).unwrap();
        return;
    }
    let want = std::fs::read_to_string(&path)
        .unwrap_or_else(|_| panic!("{name}.json missing; run with UPDATE_GOLDEN=1"));
    assert_eq!(json, want, "{name}.json changed; fields may only be added");
}

fn breakdown() -> Breakdown {
    Breakdown {
        presence: Minutes::hm(7, 0),
        leave: Minutes::hm(2, 0),
        late: Minutes::ZERO,
        early: Minutes::ZERO,
        worked: Minutes::hm(9, 0),
        result: Minutes::ZERO,
        outside: Minutes::ZERO,
        bridged: Minutes(4),
        doubled: Minutes::ZERO,
        deficit: Minutes::ZERO,
    }
}

fn day() -> DaySummary {
    let d = date(1405, 7, 19);
    DaySummary {
        date: d,
        jalali: d.jalali(),
        weekday: d.weekday(),
        kind: DayKind::Work,
        state: DayState::Complete {
            breakdown: breakdown(),
            counted: None,
        },
        is_today: false,
        provisional: true,
        issues: vec![IssueKind::PendingRequest],
        noted: false,
        first_in: Some(Minutes::hm(8, 5)),
        last_out: None,
        unpaired: Vec::new(),
        holiday: None,
        leave: None,
        late_absent: false,
        skipped: false,
        has_note: false,
        waiting: false,
        running: Some(Minutes(-30)),
    }
}

fn punch(h: i32, kind: PunchKind) -> PunchDto {
    PunchDto {
        at: Minutes::hm(h, 0),
        kind,
        status: Approval::Approved,
        source: PunchSource::Device,
    }
}

fn leave() -> LeaveDto {
    let d = date(1405, 7, 19);
    LeaveDto {
        id: "1234".into(),
        date: d,
        jalali: d.jalali(),
        kind: LeaveKind::Hourly {
            start: Minutes::hm(15, 0),
            end: Minutes::hm(17, 0),
        },
        status: Approval::Pending,
    }
}

fn range() -> DateRange {
    DateRange::jalali_month(1405, 7).unwrap()
}

fn totals() -> Totals {
    Totals {
        balance: Minutes::hm(3, 45),
        leave_used: Minutes::hm(5, 0),
        counted_days: 12,
        incomplete_days: 1,
        deficit_days: 4,
        overtime_days: 3,
        gross_deficit: Minutes::hm(5, 0),
        gross_overtime: Minutes::hm(1, 15),
        core_penalty: Minutes::hm(0, 20),
    }
}

fn policy() -> PolicyBounds {
    PolicyBounds {
        required: Minutes::hm(9, 0),
        float_start: Minutes::hm(8, 0),
        core_start: Minutes::hm(10, 0),
        core_end: Minutes::hm(16, 0),
        float_end: Minutes::hm(17, 0),
        evening_leave_enabled: true,
        daily_leave: Minutes::hm(9, 0),
        no_punches_deficit: true,
        count_from: Minutes::hm(7, 30),
        count_until: Minutes::hm(20, 0),
        women_days_per_period: 1,
        sick_days_per_year: 3,
        core_double: true,
        gap_free: Minutes(5),
        hourly_leave_max: Minutes::hm(4, 0),
        late_entry_absent: true,
        gap_needs_leave: true,
    }
}

#[test]
fn month() {
    check(
        "month",
        &MonthDto {
            version: DTO_VERSION,
            range: range(),
            month: date(1405, 7, 1).jalali(),
            today: date(1405, 7, 19),
            days: vec![day()],
            totals: totals(),
            catch_up: Some(CatchUp {
                days_left: 9,
                per_day: Minutes(25),
                reachable: true,
            }),
            days_left: 9,
            last_work_day: Some(date(1405, 7, 29)),
        },
    );
}

#[test]
fn day_detail() {
    check(
        "day_detail",
        &DayDetailDto {
            version: DTO_VERSION,
            day: day(),
            punches: vec![punch(8, PunchKind::In), punch(15, PunchKind::Out)],
            leaves: vec![leave()],
            policy: policy(),
            system: Some(SystemDay {
                presence: Minutes::hm(7, 0),
                leave: Minutes::hm(2, 0),
                mission: Minutes::ZERO,
                overtime: Minutes::ZERO,
                deficit: Minutes::ZERO,
            }),
            noted: vec![],
            can_note: true,
            note_readonly: false,
            note: None,
            note_late: false,
            left_out: None,
        },
    );
}

#[test]
fn notices() {
    let d = date(1405, 7, 19);
    check(
        "notices",
        &NoticesDto {
            version: DTO_VERSION,
            today: d,
            items: vec![NoticeDto {
                id: 7,
                kind: NoticeKind::Rejected,
                title: "درخواست رد شد".into(),
                text: "مرخصی روزانه".into(),
                date: d,
                jalali: d.jalali(),
                at: Minutes::hm(10, 30),
                about: Some(date(1405, 7, 11)),
                read: false,
            }],
        },
    );
}

#[test]
fn today() {
    let d = date(1405, 7, 19);
    check(
        "today",
        &TodayDto {
            version: DTO_VERSION,
            date: d,
            jalali: d.jalali(),
            weekday: Weekday::Saturday,
            kind: DayKind::Work,
            now: Minutes::hm(14, 12),
            first_in: Some(Minutes::hm(8, 10)),
            punches: vec![punch(8, PunchKind::In)],
            leaves: vec![],
            exit: ExitState::LeaveAt {
                at: Minutes::hm(17, 10),
                in_minutes: Minutes::hm(2, 58),
            },
            if_out_now: Some(breakdown()),
            balance_exit: Some(BalanceExit::LeaveAt {
                at: Minutes::hm(16, 20),
                in_minutes: Minutes::hm(2, 8),
            }),
            month_balance: Minutes::hm(-1, 0),
            provisional: false,
            assumed_in: Some(Minutes::hm(8, 47)),
            assumed_out: None,
            notes: vec![
                TimeNote::BeforeFloat {
                    at: Minutes::hm(7, 40),
                    float_start: Minutes::hm(8, 0),
                },
                TimeNote::LateInCore {
                    late: Minutes::hm(0, 20),
                    core_start: Minutes::hm(10, 0),
                },
                TimeNote::EarlyInCore {
                    early: Minutes::hm(0, 30),
                    core_end: Minutes::hm(16, 0),
                },
                TimeNote::Overtime {
                    overtime: Minutes::hm(1, 5),
                },
                TimeNote::LongGap {
                    start: Minutes::hm(12, 0),
                    end: Minutes::hm(13, 0),
                },
            ],
            unpaired: vec![],
        },
    );
}

#[test]
fn exit_states() {
    check(
        "exit_states",
        &vec![
            ExitState::DayOff,
            ExitState::DailyLeave,
            ExitState::NoPunchYet,
            ExitState::EveningLeaveBooked,
            ExitState::OutOfReach {
                until: Minutes::hm(20, 0),
                left: Minutes::hm(0, 25),
            },
            ExitState::Done {
                breakdown: breakdown(),
            },
            ExitState::Incomplete {
                reason: IncompleteReason::UnpairedPunch,
            },
        ],
    );
}

#[test]
fn day_states() {
    check(
        "day_states",
        &vec![
            DayState::Future,
            DayState::InProgress,
            DayState::Off,
            DayState::DailyLeave,
            DayState::Incomplete {
                reason: IncompleteReason::NoPunches,
                counted: None,
            },
            DayState::Incomplete {
                reason: IncompleteReason::UnpairedPunch,
                counted: Some(breakdown()),
            },
            // Entered after the core start: its own figure, and the whole day in the balance.
            DayState::Complete {
                breakdown: breakdown(),
                counted: Some(breakdown()),
            },
        ],
    );
}

#[test]
fn issues() {
    let d = date(1405, 7, 12);
    check(
        "issues",
        &IssuesDto {
            version: DTO_VERSION,
            range: range(),
            policy: Some(policy()),
            issues: vec![
                IssueDto {
                    date: d,
                    jalali: d.jalali(),
                    kind: IssueKind::UnpairedPunch,
                    first_in: Some(Minutes::hm(8, 10)),
                    last_out: None,
                    leave_start: None,
                    leave_end: None,
                    unpaired: vec![PunchDto {
                        at: Minutes::hm(8, 10),
                        kind: PunchKind::In,
                        status: Approval::Approved,
                        source: PunchSource::Device,
                    }],
                    gaps: Vec::new(),
                    noted: Vec::new(),
                    again: None,
                    critical: true,
                },
                IssueDto {
                    date: d,
                    jalali: d.jalali(),
                    kind: IssueKind::LateEntry,
                    first_in: Some(Minutes::hm(10, 25)),
                    last_out: Some(Minutes::hm(17, 0)),
                    leave_start: None,
                    leave_end: None,
                    unpaired: Vec::new(),
                    gaps: Vec::new(),
                    noted: Vec::new(),
                    again: None,
                    critical: true,
                },
                IssueDto {
                    date: d,
                    jalali: d.jalali(),
                    kind: IssueKind::LongGap,
                    first_in: Some(Minutes::hm(8, 0)),
                    last_out: Some(Minutes::hm(17, 30)),
                    leave_start: None,
                    leave_end: None,
                    unpaired: Vec::new(),
                    gaps: vec![dto::SpanDto {
                        start: Minutes::hm(12, 0),
                        end: Minutes::hm(13, 0),
                    }],
                    noted: Vec::new(),
                    again: None,
                    critical: false,
                },
                IssueDto {
                    date: d,
                    jalali: d.jalali(),
                    kind: IssueKind::RemoteNotEntered,
                    first_in: Some(Minutes::hm(8, 30)),
                    last_out: Some(Minutes::hm(18, 15)),
                    leave_start: Some(Minutes::hm(15, 0)),
                    leave_end: Some(Minutes::hm(17, 0)),
                    unpaired: Vec::new(),
                    gaps: Vec::new(),
                    noted: Vec::new(),
                    again: None,
                    critical: true,
                },
                IssueDto {
                    date: d,
                    jalali: d.jalali(),
                    kind: IssueKind::NotedNotEntered,
                    first_in: Some(Minutes::hm(8, 0)),
                    last_out: Some(Minutes::hm(17, 10)),
                    leave_start: None,
                    leave_end: None,
                    unpaired: Vec::new(),
                    gaps: Vec::new(),
                    noted: vec![PunchDto {
                        at: Minutes::hm(17, 10),
                        kind: PunchKind::Out,
                        status: Approval::Pending,
                        source: PunchSource::Manual,
                    }],
                    again: None,
                    critical: false,
                },
            ],
        },
    );
}

#[test]
fn leaves() {
    check(
        "leaves",
        &LeavesDto {
            version: DTO_VERSION,
            range: range(),
            leaves: vec![leave()],
            used: Minutes::hm(2, 0),
            used_pending: Minutes::ZERO,
            balance: Some(LeaveBalance {
                to_end_of_last_period: Minutes::hm(118, 17),
                to_end_of_year: Minutes::hm(204, 57),
            }),
            overtime: vec![OvertimeDto {
                id: "412".into(),
                date: date(1405, 7, 22),
                jalali: date(1405, 7, 22).jalali(),
                start: Minutes::hm(17, 0),
                end: Minutes::hm(20, 0),
                status: Approval::Pending,
            }],
            punch_requests: vec![PunchRequestDto {
                date: date(1405, 7, 14),
                jalali: date(1405, 7, 14).jalali(),
                at: Minutes::hm(8, 30),
                kind: PunchKind::In,
                status: Approval::Approved,
                unlisted: false,
            }],
            missions: vec![MissionDto {
                date: date(1405, 7, 14),
                jalali: date(1405, 7, 14).jalali(),
                start: Minutes::hm(8, 0),
                end: Minutes::hm(17, 0),
                status: Approval::Pending,
            }],
            daily_leave: Minutes::hm(9, 0),
            limits: Some(LeaveLimitsDto {
                period: range(),
                women_used: 0,
                women_allowed: 1,
                year: DateRange {
                    start: date(1405, 1, 1),
                    end: date(1405, 12, 29),
                },
                sick_used: 1,
                sick_allowed: 3,
                year_known: true,
            }),
        },
    );
}

#[test]
fn requests() {
    let d = date(1405, 7, 26);
    check(
        "requests",
        &vec![
            RequestDto::ManualPunch {
                date: d,
                at: Minutes::hm(8, 30),
                kind: PunchKind::In,
                note: "دورکاری".into(),
            },
            RequestDto::HourlyLeave {
                date: d,
                start: Minutes::hm(15, 0),
                end: Minutes::hm(17, 0),
                note: String::new(),
            },
            RequestDto::DailyLeave {
                date: d,
                until: Some(date(1405, 7, 27)),
                note: String::new(),
            },
            RequestDto::SickLeave {
                date: d,
                until: None,
                note: String::new(),
            },
            RequestDto::WomenLeave {
                date: d,
                until: None,
                note: String::new(),
            },
            RequestDto::OvertimePermit {
                date: d,
                start: Minutes::hm(17, 0),
                end: Minutes::hm(20, 0),
                note: String::new(),
            },
            RequestDto::Mission {
                date: d,
                start: Minutes::hm(8, 0),
                end: Minutes::hm(17, 0),
                note: String::new(),
            },
        ],
    );
    check(
        "submit",
        &SubmitDto {
            version: DTO_VERSION,
            id: "90001".into(),
        },
    );
}

/// The fields left out while they are empty, filled in: the phone's `test/golden_test.dart` checks
/// that every key it reads is in one of these files, so an optional one has to be somewhere.
#[test]
fn optional_fields() {
    let d = date(1405, 7, 18);
    check(
        "days_optional",
        &[
            DaySummary {
                state: DayState::Incomplete {
                    reason: IncompleteReason::UnpairedPunch,
                    counted: Some(breakdown()),
                },
                issues: vec![IssueKind::UnpairedPunch],
                last_out: Some(Minutes::hm(16, 50)),
                unpaired: vec![punch(8, PunchKind::In)],
                ..day()
            },
            DaySummary {
                state: DayState::DailyLeave,
                issues: vec![],
                first_in: None,
                holiday: Some("عاشورا".into()),
                leave: Some(LeaveKind::Sick),
                ..day()
            },
        ],
    );
    check(
        "today_unpaired",
        &TodayDto {
            version: DTO_VERSION,
            date: d,
            jalali: d.jalali(),
            weekday: d.weekday(),
            kind: DayKind::Work,
            now: Minutes::hm(14, 12),
            first_in: Some(Minutes::hm(8, 0)),
            punches: vec![punch(8, PunchKind::In), punch(12, PunchKind::In)],
            leaves: vec![leave()],
            exit: ExitState::Incomplete {
                reason: IncompleteReason::UnpairedPunch,
            },
            if_out_now: None,
            balance_exit: None,
            month_balance: Minutes::hm(1, 15),
            provisional: true,
            assumed_in: None,
            assumed_out: Some(Minutes::hm(17, 5)),
            notes: vec![],
            unpaired: vec![punch(12, PunchKind::In)],
        },
    );
}

/// The requests `requests.json` doesn't have: unpaid leave, the withdrawals and an edit.
#[test]
fn requests_on_a_pending_one() {
    let d = date(1405, 7, 26);
    let until = Some(date(1405, 7, 27));
    check(
        "requests_pending",
        &[
            RequestDto::UnpaidLeave {
                date: d,
                until,
                note: String::new(),
                sick: true,
            },
            RequestDto::WithdrawPunch {
                date: d,
                at: Minutes::hm(8, 30),
                kind: PunchKind::Out,
            },
            RequestDto::WithdrawLeave {
                id: "1234".into(),
                date: d,
                until,
            },
            RequestDto::WithdrawMission {
                date: d,
                start: Minutes::hm(8, 0),
                end: Minutes::hm(17, 0),
            },
            RequestDto::Edit {
                old: WithdrawalDto::Leave {
                    id: "1234".into(),
                    date: d,
                },
                new: Box::new(RequestDto::HourlyLeave {
                    date: d,
                    start: Minutes::hm(15, 0),
                    end: Minutes::hm(16, 30),
                    note: String::new(),
                }),
            },
            RequestDto::Edit {
                old: WithdrawalDto::Mission {
                    date: d,
                    start: Minutes::hm(8, 0),
                    end: Minutes::hm(17, 0),
                },
                new: Box::new(RequestDto::Mission {
                    date: d,
                    start: Minutes::hm(9, 0),
                    end: Minutes::hm(17, 0),
                    note: String::new(),
                }),
            },
        ],
    );
}

#[test]
fn profile() {
    check(
        "profile",
        &ProfileDto {
            version: DTO_VERSION,
            loaded: true,
            full_name: Some("کاربر نمونه".into()),
            personnel_no: Some("999".into()),
            birth_date: Some(date(1370, 8, 5).jalali()),
            part: Some("Other".into()),
            work_group: Some("عمومی".into()),
            days_to_birthday: Some(6),
            turns: Some(35),
            birthdays_today: vec!["همکار نمونه".into()],
            upcoming_birthdays: vec![UpcomingBirthdayDto {
                name: "همکار دیگر".into(),
                date: date(1405, 7, 26),
                jalali: date(1405, 7, 26).jalali(),
                days: 7,
            }],
            job_title: Some("کارشناس".into()),
            org_chart: Some("فناوری اطلاعات".into()),
            phone: None,
            email: Some("user@example.com".into()),
            occasions_today: vec!["روز نمونه".into()],
        },
    );
}

#[test]
fn status() {
    check(
        "status",
        &StatusDto {
            version: DTO_VERSION,
            app_version: "0.1.0".into(),
            base_url: "http://127.0.0.1:8787".into(),
            username: Some("punctual".into()),
            full_name: Some("کاربر نمونه".into()),
            logged_in: true,
            last_sync: Some(1_760_000_000),
            last_error: None,
            today: date(1405, 7, 19),
            now: Minutes::hm(14, 12),
            notifications: true,
            notify_before_minutes: 15,
            notify_sync_failure: false,
            notify_birthdays: true,
            notify_sound: true,
            notify_decisions: true,
            sound_volume: 70,
            sound: "coin".into(),
            custom_sound_name: None,
            poll_minutes: 15,
            period_start_day: 21,
            period: Some(date(1405, 7, 19).period(21)).map(|(year, month)| domain::JalaliDate {
                year,
                month,
                day: 1,
            }),
            remote_weekdays: vec![Weekday::Tuesday],
            remote_dates: vec![date(1405, 7, 18)],
            office_dates: Vec::new(),
            notify_remote: true,
            accept_invalid_certs: false,
            system: "elmo".into(),
            can_submit: true,
            can_withdraw: true,
            can_modify: true,
            leave_types: vec![
                dto::LeaveTypeDto {
                    kind: "hourly".into(),
                    name: "ساعتی".into(),
                },
                dto::LeaveTypeDto {
                    kind: "daily".into(),
                    name: "استحقاقی روزانه".into(),
                },
            ],
            leave_types_listed: true,
            can_overtime: true,
            request_reason: "ثبت دستی تردد".into(),
            close_other_session: true,
            quick_entry: Minutes::hm(8, 0),
            quick_exit: Minutes::hm(17, 0),
            birthday_days_before: 7,
            notify_own_birthday: true,
            policy: Some(policy()),
            women_day: true,
            notify_women_day: true,
            disclaimer_accepted: true,
            women_day_remind_days: 3,
            utc_offset_minutes: Some(210),
            tour_seen: Some("0.4.0".into()),
            birthday_popup: true,
            can_mission: true,
            remote_as_mission: false,
            reachable: Some(true),
            do_not_disturb: false,
        },
    );
}

#[test]
fn quick_fill() {
    let d = date(1405, 7, 12);
    check(
        "quick_fill",
        &QuickFillDto {
            version: DTO_VERSION,
            range: range(),
            balance_before: Minutes::hm(9, 0),
            balance_after: Minutes::ZERO,
            shortfall: Minutes::ZERO,
            earliest_entry: Minutes::hm(7, 0),
            latest_exit: Minutes::hm(20, 0),
            requests: vec![RequestDto::ManualPunch {
                date: d,
                at: Minutes::hm(17, 0),
                kind: PunchKind::Out,
                note: String::new(),
            }],
            days: vec![QuickDayDto {
                date: d,
                jalali: d.jalali(),
                why: QuickWhy::NoExit,
                arrival: None,
                departure: Some(Minutes::hm(17, 0)),
                kept_in: Some(Minutes::hm(8, 0)),
                kept_out: None,
            }],
            skipped: vec![QuickSkipDto {
                date: date(1405, 7, 18),
                jalali: date(1405, 7, 18).jalali(),
                why: QuickSkip::MayArrive,
            }],
        },
    );
}

#[test]
fn request_preview() {
    let d = date(1405, 7, 12);
    check(
        "request_preview",
        &RequestPreviewDto {
            version: DTO_VERSION,
            periods: vec![PreviewPeriodDto {
                month: domain::JalaliDate {
                    year: 1405,
                    month: 7,
                    day: 1,
                },
                range: range(),
                before: Minutes::hm(9, 0),
                after: -Minutes::hm(0, 30),
            }],
            days: vec![PreviewDayDto {
                date: d,
                state: DayState::Complete {
                    breakdown: breakdown(),
                    counted: None,
                },
            }],
            checks: vec![ImportCheck::Ok, ImportCheck::Approved],
        },
    );
}

#[test]
fn simulation() {
    check(
        "simulation",
        &SimulationDto {
            version: DTO_VERSION,
            arrival: Minutes::hm(10, 20),
            departure: Minutes::hm(17, 0),
            state: DayState::Complete {
                breakdown: breakdown(),
                counted: None,
            },
            earliest_exit: Some(Minutes::hm(19, 40)),
            balance_before: Minutes::hm(3, 45),
            balance_after: Some(Minutes::hm(6, 25)),
            catch_up_after: Some(CatchUp {
                days_left: 8,
                per_day: Minutes(49),
                reachable: true,
            }),
            policy: policy(),
            issues: vec![IssueKind::LateEntry, IssueKind::LongGap],
            gaps: vec![dto::SpanDto {
                start: Minutes::hm(12, 0),
                end: Minutes::hm(13, 0),
            }],
            leave_used: Minutes::hm(1, 0),
            leave_over_cap: false,
        },
    );
}

#[test]
fn help() {
    check(
        "help",
        &HelpDto {
            version: DTO_VERSION,
            policy: policy(),
            remote_weekdays: vec![Weekday::Tuesday],
            examples: vec![ExampleDto {
                punches: vec![punch(8, PunchKind::In), punch(15, PunchKind::Out)],
                leave: Some(LeaveKind::Hourly {
                    start: Minutes::hm(15, 0),
                    end: Minutes::hm(17, 0),
                }),
                state: DayState::Complete {
                    breakdown: breakdown(),
                    counted: None,
                },
            }],
        },
    );
}

#[test]
fn startup() {
    check(
        "startup",
        &StartupDto {
            version: DTO_VERSION,
            at_login: true,
            hidden: false,
            tray: true,
            close_to_tray: true,
            own_title_bar: false,
            clear_window: false,
            clear_now: false,
        },
    );
}

#[test]
fn error_and_diagnostics() {
    check(
        "error",
        &ErrorDto {
            version: DTO_VERSION,
            code: ErrorCode::NotLoggedIn,
            message: "not logged in".into(),
        },
    );
    check(
        "diagnostics",
        &DiagnosticsDto {
            version: DTO_VERSION,
            path: "/tmp/shenavar-diagnostics.zip".into(),
            to: "someone@example.com".into(),
            mail_opened: true,
            screenshot: true,
            via: ReportVia::GitHub,
            chat_opened: false,
            shown: false,
            cancelled: false,
        },
    );
    check(
        "connection_test",
        &ConnectionTestDto {
            version: DTO_VERSION,
            reachable: false,
            problem: Some(ConnectionProblem::Certificate),
            detail: Some("network error: invalid peer certificate: UnknownIssuer".into()),
            user_known: None,
            tls_unchecked: false,
        },
    );
    check(
        "export",
        &ExportDto {
            version: DTO_VERSION,
            path: "/home/u/Downloads/shenavar-1405-07.xlsx".into(),
            shown: true,
            cancelled: false,
        },
    );
    check(
        "export_cancelled",
        &ExportDto {
            version: DTO_VERSION,
            path: String::new(),
            shown: false,
            cancelled: true,
        },
    );
    check("report_format", &[ReportFormat::Pdf, ReportFormat::Word]);
    check(
        "picked_file",
        &PickedFileDto {
            version: DTO_VERSION,
            name: "times.xlsx".into(),
            bytes: vec![80, 75, 3, 4],
            token: Some(3),
            sheets: vec!["Sheet1".into(), "ترددها".into()],
        },
    );
    check(
        "export_sheets",
        &ExportSheets {
            days: true,
            punches: true,
            requests: false,
            chart: true,
        },
    );
    let row = |n, check| ImportRowDto {
        row: n,
        date: Some(date(1405, 7, 14)),
        jalali: Some(date(1405, 7, 14).jalali()),
        arrival: Some(Minutes::hm(8, 30)),
        departure: Some(Minutes::hm(18, 15)),
        unread: None,
        remote: true,
        adds_remote: false,
        check,
        send: ImportCheck::Ok,
        send_in: false,
        send_out: true,
        send_in_why: ImportCheck::PendingOther,
        send_out_why: ImportCheck::Ok,
        pending_in: Some(Minutes::hm(8, 0)),
        pending_out: None,
    };
    check(
        "import_preview",
        &ImportPreviewDto {
            version: DTO_VERSION,
            sheets: vec!["Sheet1".into()],
            sheet: "Sheet1".into(),
            columns: vec![
                "Date".into(),
                "Time In".into(),
                "Time Out".into(),
                "Kind".into(),
            ],
            mapping: ImportMapping {
                date: Some(0),
                arrival: Some(1),
                departure: Some(2),
                kind: Some(3),
            },
            rows: vec![row(2, ImportCheck::Ok), row(3, ImportCheck::Duplicate)],
            total_rows: 1202,
            hidden: vec![ImportHiddenDto {
                check: ImportCheck::NotSynced,
                send: ImportCheck::NotSynced,
                count: 1200,
            }],
            approved_times: 3,
        },
    );
    check(
        "women_day",
        &WomenDayDto {
            version: DTO_VERSION,
            end: date(1405, 8, 20),
            jalali: date(1405, 8, 20).jalali(),
            left: 3,
            key: "1405/08".into(),
        },
    );
    check(
        "import_result",
        &ImportResultDto {
            version: DTO_VERSION,
            noted: 4,
            remote_added: 1,
        },
    );
    check(
        "about",
        &AboutDto {
            version: DTO_VERSION,
            app_version: "0.1.0".into(),
            os: "linux".into(),
            contact_email: "someone@example.com".into(),
            contact_github: "https://github.com/someone".into(),
            config_file: "/home/u/.config/shenavar/config.toml".into(),
            data_file: "/home/u/.local/share/shenavar/shenavar.db".into(),
            log_dir: "/home/u/.local/share/shenavar/logs".into(),
        },
    );
    check(
        "screenshot",
        &ScreenshotDto {
            version: DTO_VERSION,
            data_url: "data:image/png;base64,iVBORw0KGgo=".into(),
        },
    );
    check(
        "noted_now",
        &NotedNowDto {
            version: DTO_VERSION,
            noted: true,
            text: "ورود ۰۸:۱۲ یادداشت شد. ساعت رفتن بدون کسری: ۱۷:۱۲".into(),
        },
    );
}

/// Red or yellow (1405/09/25): the kinds that leave a figure wrong until the user acts.
#[test]
fn which_issues_are_critical() {
    use IssueKind::*;
    for k in [
        UnpairedPunch,
        NoPunches,
        LateEntry,
        InvalidLeave,
        RejectedRequest,
        RemoteNotEntered,
    ] {
        assert!(k.critical(), "{k:?}");
    }
    for k in [
        LongGap,
        NotedNotEntered,
        DuplicateLeave,
        WorkOnDayOff,
        PendingRequest,
        Unknown,
    ] {
        assert!(!k.critical(), "{k:?}");
    }
}

#[test]
fn links() {
    check(
        "links",
        &LinksDto {
            version: DTO_VERSION,
            links: vec![
                LinkDto {
                    id: "AbCdEfGhIjk".into(),
                    name: Some("Pixel 9".into()),
                    last: Some(1_791_800_000),
                    problem: None,
                },
                LinkDto {
                    id: "LmNoPqRsTuv".into(),
                    name: None,
                    last: None,
                    problem: Some(LinkProblem::Unreachable),
                },
            ],
            changed: vec![date(1405, 7, 4)],
        },
    );
}
