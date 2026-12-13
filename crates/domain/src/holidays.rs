//! Iran's official holidays, with their names. The server's work calendar («تقویم کاری») says
//! which days are off but not why, and covers only the year it was read for; this names them,
//! and stands in where no calendar was read (next year, or before the first sync).
//!
//! The solar holidays fall on the same Jalali day every year. The lunar ones move about 11 days
//! a year and are fixed by moon sighting, so they are listed per year from the published
//! calendar: 1404 and 1405 as observed (1405 matches the server's calendar, see
//! `provider-elmosanat/tests/pages.rs`), 1406 as predicted, which can be a day off.

use crate::{Date, DateRange};

/// `(month, day, name)`, every year.
const SOLAR: [(u8, u8, &str); 10] = [
    (1, 1, "نوروز"),
    (1, 2, "نوروز"),
    (1, 3, "نوروز"),
    (1, 4, "نوروز"),
    (1, 12, "روز جمهوری اسلامی"),
    (1, 13, "روز طبیعت"),
    (3, 14, "رحلت امام خمینی"),
    (3, 15, "قیام ۱۵ خرداد"),
    (11, 22, "پیروزی انقلاب اسلامی"),
    (12, 29, "ملی شدن صنعت نفت"),
];

const ALI_MARTYR: &str = "شهادت امام علی";
const FITR: &str = "عید فطر";
const FITR_2: &str = "تعطیل عید فطر";
const SADIQ: &str = "شهادت امام جعفر صادق";
const QURBAN: &str = "عید قربان";
const GHADIR: &str = "عید غدیر";
const TASUA: &str = "تاسوعا";
const ASHURA: &str = "عاشورا";
const ARBAEEN: &str = "اربعین";
const PROPHET_DEATH: &str = "رحلت پیامبر و شهادت امام حسن";
const REZA: &str = "شهادت امام رضا";
const ASKARI: &str = "شهادت امام حسن عسکری";
const PROPHET_BIRTH: &str = "میلاد پیامبر و امام جعفر صادق";
const FATIMA: &str = "شهادت حضرت فاطمه";
const ALI_BIRTH: &str = "ولادت امام علی";
const MABATH: &str = "مبعث";
const SHABAN: &str = "نیمه شعبان";

/// `(year, month, day, name)`, the lunar holidays of each year known.
const LUNAR: &[(i32, u8, u8, &str)] = &[
    (1404, 1, 2, ALI_MARTYR),
    (1404, 1, 11, FITR),
    (1404, 1, 12, FITR_2),
    (1404, 2, 4, SADIQ),
    (1404, 3, 16, QURBAN),
    (1404, 3, 24, GHADIR),
    (1404, 4, 14, TASUA),
    (1404, 4, 15, ASHURA),
    (1404, 5, 23, ARBAEEN),
    (1404, 5, 31, PROPHET_DEATH),
    (1404, 6, 2, REZA),
    (1404, 6, 10, ASKARI),
    (1404, 6, 19, PROPHET_BIRTH),
    (1404, 9, 3, FATIMA),
    (1404, 10, 13, ALI_BIRTH),
    (1404, 10, 27, MABATH),
    (1404, 11, 15, SHABAN),
    (1404, 12, 20, ALI_MARTYR),
    (1405, 1, 1, FITR),
    (1405, 1, 2, FITR_2),
    (1405, 1, 25, SADIQ),
    (1405, 3, 6, QURBAN),
    (1405, 3, 14, GHADIR),
    (1405, 4, 3, TASUA),
    (1405, 4, 4, ASHURA),
    (1405, 5, 13, ARBAEEN),
    (1405, 5, 21, PROPHET_DEATH),
    (1405, 5, 22, REZA),
    (1405, 5, 30, ASKARI),
    (1405, 6, 8, PROPHET_BIRTH),
    (1405, 8, 22, FATIMA),
    (1405, 10, 2, ALI_BIRTH),
    (1405, 10, 16, MABATH),
    (1405, 11, 4, SHABAN),
    (1405, 12, 9, ALI_MARTYR),
    (1405, 12, 19, FITR),
    (1405, 12, 20, FITR_2),
    // Predicted (sources differ by a day on Tasua, Ashura and Imam Ali's martyrdom).
    (1406, 1, 14, SADIQ),
    (1406, 2, 27, QURBAN),
    (1406, 3, 4, GHADIR),
    (1406, 3, 25, TASUA),
    (1406, 3, 26, ASHURA),
    (1406, 5, 3, ARBAEEN),
    (1406, 5, 11, PROPHET_DEATH),
    (1406, 5, 12, REZA),
    (1406, 5, 20, ASKARI),
    (1406, 5, 29, PROPHET_BIRTH),
    (1406, 8, 12, FATIMA),
    (1406, 9, 21, ALI_BIRTH),
    (1406, 10, 5, MABATH),
    (1406, 10, 23, SHABAN),
    (1406, 11, 29, ALI_MARTYR),
    (1406, 12, 8, FITR),
    (1406, 12, 9, FITR_2),
];

/// The Jalali years whose lunar holidays are listed: outside them only the solar ones are known.
pub const YEARS: std::ops::RangeInclusive<i32> = 1404..=1406;

/// What `date` is a holiday for, or `None` on an ordinary day. Two occasions on one day are
/// joined: «نوروز، عید فطر».
pub fn name(date: Date) -> Option<String> {
    let j = date.jalali();
    let lunar = LUNAR
        .iter()
        .filter(|&&(y, m, d, _)| (y, m, d) == (j.year, j.month, j.day))
        .map(|l| l.3);
    let solar = SOLAR
        .iter()
        .filter(|&&(m, d, _)| (m, d) == (j.month, j.day))
        .map(|s| s.2);
    let mut names: Vec<&str> = solar.chain(lunar).collect();
    names.dedup();
    (!names.is_empty()).then(|| names.join("، "))
}

/// The holidays in `range`, in order.
pub fn in_range(range: DateRange) -> Vec<(Date, String)> {
    range
        .days()
        .filter_map(|d| name(d).map(|n| (d, n)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(y: i32, m: u8, day: u8) -> Date {
        Date::from_jalali(y, m, day).unwrap()
    }

    #[test]
    fn names_the_day() {
        assert_eq!(name(d(1405, 1, 1)).unwrap(), "نوروز، عید فطر");
        assert_eq!(name(d(1405, 4, 4)).unwrap(), "عاشورا");
        assert_eq!(name(d(1407, 11, 22)).unwrap(), "پیروزی انقلاب اسلامی");
        assert_eq!(name(d(1405, 7, 19)), None);
    }

    #[test]
    fn lists_each_years_holidays() {
        let year = |y| DateRange {
            start: d(y, 1, 1),
            end: d(y, 12, crate::jalali_month_len(y, 12)),
        };
        // As the published calendars count them (each date once).
        assert_eq!(in_range(year(1404)).len(), 26);
        assert_eq!(in_range(year(1405)).len(), 26);
        assert_eq!(in_range(year(1406)).len(), 27);
    }

    #[test]
    fn every_listed_date_exists_and_is_in_order() {
        for w in LUNAR.windows(2) {
            assert!((w[0].0, w[0].1, w[0].2) < (w[1].0, w[1].1, w[1].2), "{w:?}");
        }
        for &(y, m, day, _) in LUNAR {
            assert!(YEARS.contains(&y));
            assert!(Date::from_jalali(y, m, day).is_some());
        }
    }
}
