//! Seeded personas for Mehr 1405. Deterministic: the same data on every run.
//! Names are descriptive placeholders, not real people.

use domain::{
    ApprovalStatus, Date, DateRange, Leave, LeaveKind, Minutes, Punch, PunchKind, PunchSource,
    Weekday,
};
use provider::MockData;
use provider_elmosanat::pages::{Home, Profile};

const YEAR: i32 = 1405;
const MONTH: u8 = 7;

fn mehr(day: u8) -> Date {
    Date::from_jalali(YEAR, MONTH, day).expect("valid Mehr date")
}

fn is_workday(d: Date) -> bool {
    !matches!(d.weekday(), Weekday::Thursday | Weekday::Friday)
}

fn is_telework(d: Date) -> bool {
    d.weekday() == Weekday::Tuesday
}

struct Builder {
    data: MockData,
    rng: fastrand::Rng,
    next_leave: u32,
}

impl Builder {
    fn new(username: &str, full_name: &str, seed: u64) -> Self {
        Builder {
            data: MockData {
                username: username.into(),
                full_name: full_name.into(),
                punches: Vec::new(),
                leaves: Vec::new(),
            },
            rng: fastrand::Rng::with_seed(seed),
            next_leave: 1,
        }
    }

    /// A clock time uniformly in `from..=to` (both `(h, m)`).
    fn time(&mut self, from: (i32, i32), to: (i32, i32)) -> Minutes {
        let (a, b) = (Minutes::hm(from.0, from.1).0, Minutes::hm(to.0, to.1).0);
        Minutes(self.rng.i32(a..=b))
    }

    fn punch(&mut self, date: Date, kind: PunchKind, at: Minutes) -> &mut Self {
        self.punch_with(
            date,
            kind,
            at,
            ApprovalStatus::Approved,
            PunchSource::Device,
        )
    }

    fn punch_with(
        &mut self,
        date: Date,
        kind: PunchKind,
        at: Minutes,
        status: ApprovalStatus,
        source: PunchSource,
    ) -> &mut Self {
        self.data.punches.push(Punch {
            date,
            at,
            kind,
            status,
            source,
        });
        self
    }

    fn pair(&mut self, date: Date, inn: Minutes, out: Minutes) -> &mut Self {
        if is_telework(date) {
            let ok = ApprovalStatus::Approved;
            self.punch_with(date, PunchKind::In, inn, ok, PunchSource::Manual);
            self.punch_with(date, PunchKind::Out, out, ok, PunchSource::Manual)
        } else {
            self.punch(date, PunchKind::In, inn)
                .punch(date, PunchKind::Out, out)
        }
    }

    fn leave(&mut self, date: Date, kind: LeaveKind, status: ApprovalStatus) -> &mut Self {
        let id = format!("L-{}-{}", self.data.username, self.next_leave);
        self.next_leave += 1;
        self.data.leaves.push(Leave {
            id,
            date,
            kind,
            status,
        });
        self
    }

    fn workdays(&self) -> Vec<Date> {
        let range = DateRange::jalali_month(YEAR, MONTH).expect("Mehr 1405");
        range.days().filter(|d| is_workday(*d)).collect()
    }

    fn build(self) -> MockData {
        self.data
    }
}

fn hourly(start: (i32, i32), end: (i32, i32)) -> LeaveKind {
    LeaveKind::Hourly {
        start: Minutes::hm(start.0, start.1),
        end: Minutes::hm(end.0, end.1),
    }
}

/// Arrives 07:50–08:20 and stays a full nine hours. 19 Mehr matches the Today design (in at 08:20).
fn punctual() -> MockData {
    let mut b = Builder::new("punctual", "کاربر وقت‌شناس", 1);
    for d in b.workdays() {
        let inn = if d == mehr(19) {
            Minutes::hm(8, 20)
        } else {
            b.time((7, 50), (8, 20))
        };
        let out = inn + Minutes::hm(9, 0) + Minutes(b.rng.i32(0..=20));
        b.pair(d, inn, out);
    }
    b.build()
}

/// Arrives inside core hours on most days, so lateness counts double.
fn late() -> MockData {
    let mut b = Builder::new("late", "کاربر دیرکرد", 2);
    for d in b.workdays() {
        let inn = if d == mehr(11) {
            Minutes::hm(10, 20)
        } else {
            b.time((9, 20), (10, 40))
        };
        let out = if d == mehr(11) {
            Minutes::hm(17, 0)
        } else {
            b.time((17, 0), (18, 30))
        };
        b.pair(d, inn, out);
    }
    b.build()
}

/// Leaves before the end of core hours on some days.
fn early() -> MockData {
    let mut b = Builder::new("early", "کاربر زودرو", 3);
    for d in b.workdays() {
        let inn = b.time((7, 45), (8, 30));
        let out = b.time((15, 0), (16, 40));
        b.pair(d, inn, out);
    }
    b.build()
}

/// Mostly punctual, with an exit missing on 8 Mehr, nothing on 15 Mehr and a lone exit on 18 Mehr.
fn missing() -> MockData {
    let mut b = Builder::new("missing", "کاربر تردد ناقص", 4);
    for d in b.workdays() {
        let inn = b.time((7, 55), (8, 15));
        let out = inn + Minutes::hm(9, 5);
        match d {
            d if d == mehr(8) => {
                b.punch(d, PunchKind::In, inn);
            }
            d if d == mehr(15) => {}
            d if d == mehr(18) => {
                b.punch(d, PunchKind::Out, out);
            }
            d => {
                b.pair(d, inn, out);
            }
        }
    }
    b.build()
}

/// Telework Tuesdays entered by hand: approved, rejected and pending.
fn telework() -> MockData {
    let mut b = Builder::new("telework", "کاربر دورکار", 5);
    for d in b.workdays() {
        let inn = b.time((7, 55), (8, 30));
        let out = inn + Minutes::hm(9, 0) + Minutes(b.rng.i32(0..=30));
        if !is_telework(d) {
            b.pair(d, inn, out);
            continue;
        }
        let status = match d {
            d if d == mehr(14) => ApprovalStatus::Rejected,
            d if d >= mehr(21) => ApprovalStatus::Pending,
            _ => ApprovalStatus::Approved,
        };
        b.punch_with(d, PunchKind::In, inn, status, PunchSource::Manual);
        b.punch_with(d, PunchKind::Out, out, status, PunchSource::Manual);
    }
    b.build()
}

/// Steps out at lunch every day: two pairs, 08:00–12:00 and 13:00–17:30 give a 0:30 deficit.
fn multi() -> MockData {
    let mut b = Builder::new("multi", "کاربر چندترددی", 6);
    for d in b.workdays() {
        let out1 = b.time((11, 50), (12, 10));
        let in2 = b.time((12, 50), (13, 10));
        b.pair(d, Minutes::hm(8, 0), out1);
        b.pair(d, in2, Minutes::hm(17, 30));
    }
    b.build()
}

/// Hourly leaves morning and evening, a daily leave, a pending and a rejected request.
fn leaves() -> MockData {
    let mut b = Builder::new("leaves", "کاربر مرخصی", 7);
    let ok = ApprovalStatus::Approved;
    for d in b.workdays() {
        match d {
            d if d == mehr(4) => {
                b.pair(d, Minutes::hm(11, 0), Minutes::hm(17, 0));
                b.leave(d, hourly((8, 0), (11, 0)), ok);
            }
            d if d == mehr(5) => {
                b.pair(d, Minutes::hm(8, 0), Minutes::hm(15, 0));
                b.leave(d, hourly((15, 0), (17, 0)), ok);
            }
            d if d == mehr(11) => {
                b.leave(d, LeaveKind::Daily, ApprovalStatus::Rejected);
            }
            d if d == mehr(12) => {
                b.leave(d, LeaveKind::Daily, ok);
            }
            d if d == mehr(18) => {
                b.pair(d, Minutes::hm(9, 30), Minutes::hm(17, 0));
                b.leave(d, hourly((8, 0), (9, 30)), ApprovalStatus::Pending);
            }
            d => {
                let inn = b.time((7, 50), (8, 20));
                b.pair(d, inn, inn + Minutes::hm(9, 0));
            }
        }
    }
    b.build()
}

/// Every persona, in a fixed order.
pub fn all() -> Vec<MockData> {
    vec![
        punctual(),
        late(),
        early(),
        missing(),
        telework(),
        multi(),
        leaves(),
    ]
}

/// `(username, birth date, «قسمت», «گروه کاری»)`.
type ProfileRow = (&'static str, (i32, u8, u8), &'static str, &'static str);

/// Made-up profile details per persona. `punctual` and `multi` share a birthday on the fake
/// clock's default day (19 Mehr).
const PROFILES: [ProfileRow; 7] = [
    ("punctual", (1370, 7, 19), "Other", "عمومي"),
    ("late", (1368, 2, 11), "Other", "عمومي"),
    ("early", (1372, 11, 3), "پشتیبانی", "عمومي"),
    ("missing", (1365, 5, 27), "Other", "عمومي"),
    ("telework", (1374, 9, 30), "توسعه", "دورکار"),
    ("multi", (1369, 7, 19), "توسعه", "عمومي"),
    ("leaves", (1371, 1, 1), "Other", "عمومي"),
];

/// `HOME` for `user`: its profile, and the personas whose birthday is `today`.
pub fn home(users: &[&MockData], user: &str, today: Date) -> Home {
    let profile = |name: &str| PROFILES.iter().position(|p| p.0 == name);
    let birth = |i: usize| {
        let (y, m, d) = PROFILES[i].1;
        Date::from_jalali(y, m, d).expect("valid birth date")
    };
    let full_name = users
        .iter()
        .find(|u| u.username == user)
        .map(|u| u.full_name.clone());
    let t = today.jalali();
    let mut birthdays: Vec<String> = users
        .iter()
        .filter(|u| {
            profile(&u.username).is_some_and(|i| {
                let b = birth(i).jalali();
                (b.month, b.day) == (t.month, t.day)
            })
        })
        .map(|u| u.full_name.clone())
        .collect();
    birthdays.sort();
    Home {
        profile: match profile(user) {
            Some(i) => Profile {
                full_name,
                personnel_no: Some((101 + i).to_string()),
                birth_date: Some(birth(i)),
                part: Some(PROFILES[i].2.into()),
                work_group: Some(PROFILES[i].3.into()),
                ..Profile::default()
            },
            None => Profile {
                full_name,
                ..Profile::default()
            },
        },
        birthdays,
        occasions: Vec::new(),
    }
}
