//! Calendar dates. Stored as Gregorian (ISO) so they sort and serialize plainly;
//! the Persian (Jalali) view comes from `icu_calendar`.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::Weekday;

/// A Gregorian calendar date, serialized as `"YYYY-MM-DD"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Date {
    pub year: i32,
    pub month: u8,
    pub day: u8,
}

/// A Persian (Solar Hijri) calendar date.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct JalaliDate {
    pub year: i32,
    pub month: u8,
    pub day: u8,
}

/// An inclusive range of dates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DateRange {
    pub start: Date,
    pub end: Date,
}

type Iso = icu_calendar::Date<icu_calendar::Iso>;

impl Date {
    pub fn new(year: i32, month: u8, day: u8) -> Option<Date> {
        Iso::try_new_iso(year, month, day).ok()?;
        Some(Date { year, month, day })
    }

    pub fn from_jalali(year: i32, month: u8, day: u8) -> Option<Date> {
        let p = icu_calendar::Date::try_new_persian(year, month, day).ok()?;
        Some(Date::from_icu(&p.to_calendar(icu_calendar::Iso)))
    }

    pub fn jalali(self) -> JalaliDate {
        let p = self.to_icu().to_calendar(icu_calendar::cal::Persian);
        JalaliDate {
            year: p.year().extended_year(),
            month: p.month().ordinal,
            day: p.day_of_month().0,
        }
    }

    pub fn weekday(self) -> Weekday {
        use icu_calendar::types::Weekday as W;
        match self.to_icu().weekday() {
            W::Saturday => Weekday::Saturday,
            W::Sunday => Weekday::Sunday,
            W::Monday => Weekday::Monday,
            W::Tuesday => Weekday::Tuesday,
            W::Wednesday => Weekday::Wednesday,
            W::Thursday => Weekday::Thursday,
            W::Friday => Weekday::Friday,
        }
    }

    /// The period `self` falls in, named by the Jalali month it ends in (see `DateRange::period`).
    pub fn period(self, start_day: u8) -> (i32, u8) {
        let j = self.jalali();
        if start_day <= 1 || j.day < start_day {
            (j.year, j.month)
        } else if j.month == 12 {
            (j.year + 1, 1)
        } else {
            (j.year, j.month + 1)
        }
    }

    pub fn add_days(self, days: i32) -> Date {
        let rd = self.to_icu().to_rata_die();
        let rd = icu_calendar::types::RataDie::new(rd.to_i64_date() + i64::from(days));
        Date::from_icu(&icu_calendar::Date::from_rata_die(rd, icu_calendar::Iso))
    }

    fn to_icu(self) -> Iso {
        Iso::try_new_iso(self.year, self.month, self.day)
            .expect("Date is validated on construction")
    }

    fn from_icu(d: &Iso) -> Date {
        Date {
            year: d.year().extended_year(),
            month: d.month().ordinal,
            day: d.day_of_month().0,
        }
    }
}

/// The latest day a period may start on: Esfand has 29 days in a common year.
pub const MAX_PERIOD_START: u8 = 29;

/// Number of days in a Jalali month (0 for an invalid month).
pub fn jalali_month_len(year: i32, month: u8) -> u8 {
    icu_calendar::Date::try_new_persian(year, month, 1).map_or(0, |d| d.days_in_month())
}

impl DateRange {
    pub fn jalali_month(year: i32, month: u8) -> Option<DateRange> {
        Some(DateRange {
            start: Date::from_jalali(year, month, 1)?,
            end: Date::from_jalali(year, month, jalali_month_len(year, month))?,
        })
    }

    /// Period `month` of `year`: with `start_day` 1 the Jalali month itself; otherwise from day
    /// `start_day` of the month before to day `start_day - 1` of `month` (the system's pay period,
    /// 21 → 20: period 7 = 06/21–07/20). `start_day` is 1..=29, the days every month has.
    pub fn period(year: i32, month: u8, start_day: u8) -> Option<DateRange> {
        if !(1..=MAX_PERIOD_START).contains(&start_day) {
            return None;
        }
        let this = DateRange::jalali_month(year, month)?;
        if start_day == 1 {
            return Some(this);
        }
        let (py, pm) = if month == 1 {
            (year - 1, 12)
        } else {
            (year, month - 1)
        };
        Some(DateRange {
            start: Date::from_jalali(py, pm, start_day)?,
            end: Date::from_jalali(year, month, start_day - 1)?,
        })
    }

    pub fn contains(&self, d: Date) -> bool {
        self.start <= d && d <= self.end
    }

    pub fn days(&self) -> impl Iterator<Item = Date> + use<> {
        let end = self.end;
        std::iter::successors(Some(self.start), |d| Some(d.add_days(1)))
            .take_while(move |d| *d <= end)
    }
}

impl fmt::Display for Date {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }
}

impl std::str::FromStr for Date {
    type Err = String;
    fn from_str(s: &str) -> Result<Date, String> {
        let bad = || format!("expected YYYY-MM-DD, got {s:?}");
        let mut it = s.splitn(3, '-');
        let (y, m, d) = (it.next(), it.next(), it.next());
        let (Some(y), Some(m), Some(d)) = (y, m, d) else {
            return Err(bad());
        };
        if y.len() != 4 || m.len() != 2 || d.len() != 2 {
            return Err(bad());
        }
        Date::new(
            y.parse().map_err(|_| bad())?,
            m.parse().map_err(|_| bad())?,
            d.parse().map_err(|_| bad())?,
        )
        .ok_or_else(bad)
    }
}

impl Serialize for Date {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Date {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Date, D::Error> {
        let s = String::deserialize(d)?;
        s.parse().map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_of_mehr_1405_is_wednesday_23_september_2026() {
        let d = Date::from_jalali(1405, 7, 1).unwrap();
        assert_eq!(d, Date::new(2026, 9, 23).unwrap());
        assert_eq!(d.weekday(), Weekday::Wednesday);
        assert_eq!(
            d.jalali(),
            JalaliDate {
                year: 1405,
                month: 7,
                day: 1
            }
        );
    }

    #[test]
    fn today_in_the_design_is_sunday_19_mehr() {
        let d = Date::new(2026, 10, 11).unwrap();
        assert_eq!(
            d.jalali(),
            JalaliDate {
                year: 1405,
                month: 7,
                day: 19
            }
        );
        assert_eq!(d.weekday(), Weekday::Sunday);
    }

    #[test]
    fn month_lengths() {
        assert_eq!(jalali_month_len(1405, 1), 31);
        assert_eq!(jalali_month_len(1405, 7), 30);
        assert_eq!(jalali_month_len(1403, 12), 30, "1403 is a leap year");
        assert_eq!(jalali_month_len(1404, 12), 29);
    }

    #[test]
    fn invalid_dates_are_rejected() {
        assert_eq!(Date::from_jalali(1404, 12, 30), None);
        assert_eq!(Date::from_jalali(1405, 13, 1), None);
        assert_eq!(Date::new(2026, 2, 29), None);
    }

    #[test]
    fn add_days_crosses_months_and_years() {
        let d = Date::new(2026, 12, 31).unwrap();
        assert_eq!(d.add_days(1), Date::new(2027, 1, 1).unwrap());
        assert_eq!(d.add_days(-365), Date::new(2025, 12, 31).unwrap());
    }

    #[test]
    fn jalali_month_range_covers_every_day() {
        let r = DateRange::jalali_month(1405, 7).unwrap();
        assert_eq!(r.start, Date::from_jalali(1405, 7, 1).unwrap());
        assert_eq!(r.end, Date::from_jalali(1405, 7, 30).unwrap());
        let days: Vec<Date> = r.days().collect();
        assert_eq!(days.len(), 30);
        assert!(r.contains(Date::new(2026, 10, 11).unwrap()));
        assert!(!r.contains(Date::from_jalali(1405, 8, 1).unwrap()));
    }

    #[test]
    fn periods_run_from_start_day_to_the_day_before() {
        let j = |y, m, d| Date::from_jalali(y, m, d).unwrap();
        assert_eq!(
            DateRange::period(1405, 7, 1),
            DateRange::jalali_month(1405, 7)
        );
        let p7 = DateRange::period(1405, 7, 21).unwrap();
        assert_eq!((p7.start, p7.end), (j(1405, 6, 21), j(1405, 7, 20)));
        // Across the new year.
        let p1 = DateRange::period(1405, 1, 21).unwrap();
        assert_eq!((p1.start, p1.end), (j(1404, 12, 21), j(1405, 1, 20)));
        assert_eq!(DateRange::period(1405, 7, 0), None);
        assert_eq!(DateRange::period(1405, 7, 30), None);
        assert!(
            DateRange::period(1404, 1, 29).is_some(),
            "Esfand 1403 has 29"
        );

        assert_eq!(j(1405, 7, 20).period(21), (1405, 7));
        assert_eq!(j(1405, 7, 21).period(21), (1405, 8));
        assert_eq!(j(1404, 12, 25).period(21), (1405, 1));
        assert_eq!(j(1405, 7, 25).period(1), (1405, 7));
        // Every day lands in the period whose range holds it.
        for start in [1, 2, 15, 21, 29] {
            for d in DateRange::period(1405, 1, 21)
                .unwrap()
                .days()
                .chain(DateRange::jalali_month(1404, 12).unwrap().days())
            {
                let (y, m) = d.period(start);
                assert!(
                    DateRange::period(y, m, start).unwrap().contains(d),
                    "{d} {start}"
                );
            }
        }
    }

    #[test]
    fn serializes_as_iso_string() {
        let d = Date::new(2026, 9, 3).unwrap();
        assert_eq!(serde_json::to_string(&d).unwrap(), "\"2026-09-03\"");
        assert_eq!(serde_json::from_str::<Date>("\"2026-09-03\"").unwrap(), d);
        assert!(serde_json::from_str::<Date>("\"2026-02-30\"").is_err());
        assert_eq!(d.to_string(), "2026-09-03");
    }
}
