//! `rules` against the attendance system's own daily results, on 19 months of data captured
//! at the office (`fixtures/elmosanat-html/`): the punch report (punches and leaves) and
//! «کارکرد روزانه» (the system's presence, overtime and deficit per day). The repo's pages have
//! their times moved and the figures recomputed to match (CLAUDE.md); set
//! `SHENAVAR_REAL_FIXTURES` to a folder holding the real `elmosanat-html/` to check those.
//!
//! The system reports deficit and overtime gross; `rules` nets them, so a day matches when
//! `system.deficit − system.overtime == ours` (positive = deficit). 1405 is gated by a floor
//! that only goes up as rules are fixed; 1404 used another rule set (an open decision) and is
//! only reported. Run with `--nocapture` to see the table.
//!
//! The 07:30–20:00 window (decided by the user 1405/08/20, for all days) wasn't applied by the
//! system's day results through 1405/07/20: a day it changes is `OutsideWindow`, and must still
//! match the system when computed without the window, so the rest of the rules stay checked.

use std::collections::{BTreeMap, HashMap, HashSet};

use domain::{ApprovalStatus, Date, HourlyLeave, Minutes, Punch, PunchSource};
use provider_elmosanat::pages::{self, ReportKind};
use rules::{DayOutcome, Policy};

fn fixture(name: &str) -> String {
    let dir = match std::env::var("SHENAVAR_REAL_FIXTURES") {
        Ok(real) => format!("{real}/elmosanat-html"),
        Err(_) => format!(
            "{}/../../fixtures/elmosanat-html",
            env!("CARGO_MANIFEST_DIR")
        ),
    };
    let path = format!("{dir}/{name}");
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

fn j(y: i32, m: u8, d: u8) -> Date {
    Date::from_jalali(y, m, d).unwrap()
}

/// 1405 days the system charged nothing at all, whatever the times (CLAUDE.md, open question).
fn waived() -> HashSet<Date> {
    [
        (4, 21),
        (4, 24),
        (4, 31),
        (5, 3),
        (5, 7),
        (5, 17),
        (5, 18),
        (5, 19),
        (6, 22),
        (6, 23),
        (6, 25),
        (6, 28),
        (6, 30),
        (7, 19),
    ]
    .into_iter()
    .map(|(m, d)| j(1405, m, d))
    .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Category {
    Match,
    /// Matches only without the 07:30–20:00 window, which the system didn't apply then.
    OutsideWindow,
    Mismatch,
    /// Not a work day (calendar for 1405, policy days for 1404): the system counts overtime.
    DayOff,
    DailyLeave,
    Waived,
    Incomplete,
}

struct Day {
    date: Date,
    category: Category,
    ours: Option<rules::DayBreakdown>,
    system_net: Minutes,
    note: String,
}

fn hm(m: Minutes) -> String {
    let sign = if m.0 < 0 { "-" } else { "" };
    format!("{sign}{}:{:02}", m.0.abs() / 60, m.0.abs() % 60)
}

fn evaluate() -> Vec<Day> {
    let policy = Policy::default();
    let (count_from, count_until) = rules::NO_WINDOW;
    let unlimited = Policy {
        count_from,
        count_until,
        ..policy.clone()
    };
    let report = pages::punch_report(&fixture("mergeIOInDates.1404-1405.post.html")).unwrap();
    let system = pages::day_work(&fixture("eosDayWork.1404-1405.post.html")).unwrap();
    let calendar: HashMap<Date, bool> =
        pages::work_calendar(&fixture("addVacation.work-calendar.post.html"))
            .unwrap()
            .into_iter()
            .map(|c| (c.date, c.workday))
            .collect();

    let mut punches: HashMap<Date, Vec<Punch>> = HashMap::new();
    let mut hourly: HashMap<Date, Vec<HourlyLeave>> = HashMap::new();
    let mut daily: HashSet<Date> = HashSet::new();
    for row in &report {
        match &row.kind {
            ReportKind::In | ReportKind::Out => {
                let (kind, at) = row.punch().unwrap();
                punches.entry(row.date).or_default().push(Punch {
                    date: row.date,
                    at,
                    kind,
                    status: ApprovalStatus::Approved,
                    source: PunchSource::Device,
                });
            }
            ReportKind::HourlyLeave => {
                if let (Some(start), Some(end)) = (row.start, row.end) {
                    hourly.entry(row.date).or_default().push(HourlyLeave {
                        start,
                        end,
                        status: ApprovalStatus::Approved,
                    });
                }
            }
            ReportKind::DailyLeave => {
                let last = row.end_date.unwrap_or(row.date);
                let mut d = row.date;
                while d <= last {
                    daily.insert(d);
                    d = d.add_days(1);
                }
            }
            ReportKind::Other(_) => {}
        }
    }

    let waived = waived();
    let none: Vec<Punch> = Vec::new();
    let no_leave: Vec<HourlyLeave> = Vec::new();
    system
        .iter()
        .map(|s| {
            let date = s.date;
            let system_net = s.deficit - s.overtime;
            let workday = match calendar.get(&date) {
                Some(&w) => w,
                None => policy.work_days.contains(&date.weekday()),
            };
            let p = punches.get(&date).unwrap_or(&none);
            let l = hourly.get(&date).unwrap_or(&no_leave);
            let times = |p: &[Punch]| {
                let mut t: Vec<_> = p.iter().map(|x| (x.at, x.kind)).collect();
                t.sort_by_key(|(at, _)| *at);
                t.iter()
                    .map(|(at, k)| format!("{:?} {}", k, hm(*at)))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            let leaves = l
                .iter()
                .map(|x| format!("leave {}–{}", hm(x.start), hm(x.end)))
                .collect::<Vec<_>>()
                .join(", ");
            let note = [times(p), leaves]
                .into_iter()
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join("; ");
            let (category, ours) = if !workday {
                (Category::DayOff, None)
            } else if daily.contains(&date) {
                (Category::DailyLeave, None)
            } else if waived.contains(&date) {
                (Category::Waived, None)
            } else {
                match rules::compute_day(&policy, p, l) {
                    DayOutcome::Incomplete(_) => (Category::Incomplete, None),
                    DayOutcome::Complete(b) if b.result == system_net => (Category::Match, Some(b)),
                    DayOutcome::Complete(b) => match rules::compute_day(&unlimited, p, l) {
                        DayOutcome::Complete(u)
                            if b.outside > Minutes::ZERO && u.result == system_net =>
                        {
                            (Category::OutsideWindow, Some(b))
                        }
                        _ => (Category::Mismatch, Some(b)),
                    },
                }
            };
            Day {
                date,
                category,
                ours,
                system_net,
                note,
            }
        })
        .collect()
}

#[test]
fn rules_agree_with_the_system() {
    let days = evaluate();
    let mut counts: BTreeMap<(i32, Category), usize> = BTreeMap::new();
    for d in &days {
        *counts
            .entry((d.date.jalali().year, d.category))
            .or_default() += 1;
    }
    eprintln!("year category      days");
    for ((y, c), n) in &counts {
        eprintln!("{y} {c:<13?} {n}");
    }
    eprintln!("\nNot matching (ours vs the system's deficit − overtime; positive = deficit):");
    for d in days
        .iter()
        .filter(|d| matches!(d.category, Category::Mismatch | Category::Incomplete))
    {
        let j = d.date.jalali();
        let ours = d.ours.map_or("—".into(), |b| hm(b.result));
        eprintln!(
            "{}/{:02}/{:02} {:<10?} ours {:>6} system {:>6}  {}",
            j.year,
            j.month,
            j.day,
            d.category,
            ours,
            hm(d.system_net),
            d.note
        );
    }

    // The gap rule (`Policy::gap_free`, 1405/08/26) is only tested by days that have a short
    // gap; say how many there are, and show them.
    let bridged: Vec<&Day> = days
        .iter()
        .filter(|d| d.ours.is_some_and(|b| b.bridged > Minutes::ZERO))
        .collect();
    eprintln!(
        "\nDays with a gap of {} or less between pairs: {}",
        hm(Policy::default().gap_free),
        bridged.len()
    );
    for d in &bridged {
        let j = d.date.jalali();
        eprintln!(
            "{}/{:02}/{:02} {:<10?} bridged {} ours {} system {}  {}",
            j.year,
            j.month,
            j.day,
            d.category,
            hm(d.ours.map_or(Minutes::ZERO, |b| b.bridged)),
            d.ours.map_or("—".into(), |b| hm(b.result)),
            hm(d.system_net),
            d.note
        );
    }

    let n = |y: i32, c: Category| counts.get(&(y, c)).copied().unwrap_or(0);
    assert_eq!(
        days.len(),
        571,
        "every day the system reported is classified"
    );
    let agree_1405 = n(1405, Category::Match) + n(1405, Category::OutsideWindow);
    let compared_1405 = agree_1405 + n(1405, Category::Mismatch);
    eprintln!(
        "\n1405: {agree_1405} of {compared_1405} compared days match ({} only without the window)",
        n(1405, Category::OutsideWindow)
    );
    // The floor only goes up. 109 = every 1405 work day with punches that isn't a daily
    // leave or one of the waived days.
    assert!(agree_1405 >= 109, "1405 matches fell below 109");
    assert_eq!(n(1405, Category::Mismatch), 0, "a 1405 day disagrees");
    assert_eq!(
        n(1405, Category::Incomplete),
        0,
        "a 1405 day can't be computed"
    );
}
