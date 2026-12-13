//! What "now" is. The real clock in production; a fixed one in dev, to match the mock
//! server's fake clock (default 19 Mehr 1405 14:12).

use domain::{Date, Minutes};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Clock {
    /// The OS clock in the local time zone.
    System,
    Fixed(Date, Minutes),
}

/// The mock server's default fake clock.
pub const MOCK_NOW: &str = "1405/07/19 14:12";

impl Clock {
    /// `system`, a fixed Jalali time like `"1405/07/19 14:12"`, or `auto`: the mock's clock when
    /// `base_url` is a local server, else the system clock.
    pub fn choose(spec: &str, base_url: &str) -> Option<Clock> {
        match spec {
            "system" => Some(Clock::System),
            "auto" if is_local(base_url) => Clock::parse_fixed(MOCK_NOW),
            "auto" => Some(Clock::System),
            fixed => Clock::parse_fixed(fixed),
        }
    }

    pub fn now(&self) -> (Date, Minutes) {
        self.now_at(None)
    }

    /// `now`, with the system clock read at `utc_offset` minutes from UTC instead of the
    /// computer's time zone (Settings, for a computer whose zone is wrong). A fixed clock is
    /// already local.
    pub fn now_at(&self, utc_offset: Option<i32>) -> (Date, Minutes) {
        match *self {
            Clock::Fixed(d, m) => (d, m),
            Clock::System => {
                let offset = utc_offset.and_then(|m| chrono::FixedOffset::east_opt(m * 60));
                match offset {
                    Some(z) => local(chrono::Utc::now().with_timezone(&z)),
                    None => local(chrono::Local::now()),
                }
            }
        }
    }

    /// `"1405/07/19 14:12"` (Jalali date, 24-hour time).
    pub fn parse_fixed(s: &str) -> Option<Clock> {
        let (date, time) = s.trim().split_once(' ')?;
        let mut d = date.split('/').map(str::parse::<i32>);
        let (y, m, day) = (d.next()?.ok()?, d.next()?.ok()?, d.next()?.ok()?);
        if d.next().is_some() {
            return None;
        }
        let (h, min) = time.split_once(':')?;
        let (h, min): (i32, i32) = (h.parse().ok()?, min.parse().ok()?);
        if !(0..24).contains(&h) || !(0..60).contains(&min) {
            return None;
        }
        let date = Date::from_jalali(y, u8::try_from(m).ok()?, u8::try_from(day).ok()?)?;
        Some(Clock::Fixed(date, Minutes::hm(h, min)))
    }
}

fn local<Z: chrono::TimeZone>(t: chrono::DateTime<Z>) -> (Date, Minutes) {
    use chrono::{Datelike, Timelike};
    let d = Date::new(t.year(), t.month() as u8, t.day() as u8)
        .expect("the OS clock gives a valid date");
    (d, Minutes::hm(t.hour() as i32, t.minute() as i32))
}

/// The UTC offsets Settings accepts, in minutes: −12:00 to +14:00.
pub const UTC_OFFSETS: std::ops::RangeInclusive<i32> = -12 * 60..=14 * 60;

/// A server on this machine: the mock, in dev.
pub fn is_local(url: &str) -> bool {
    url::Url::parse(url)
        .is_ok_and(|u| matches!(u.host_str(), Some("127.0.0.1" | "localhost" | "[::1]")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_fixed_clock() {
        assert_eq!(
            Clock::parse_fixed("1405/07/19 14:12"),
            Some(Clock::Fixed(
                Date::new(2026, 10, 11).unwrap(),
                Minutes::hm(14, 12)
            ))
        );
        for bad in [
            "1405/07/19",
            "1405/13/01 10:00",
            "1405/07/19 24:00",
            "x 10:00",
        ] {
            assert_eq!(Clock::parse_fixed(bad), None, "{bad}");
        }
    }

    #[test]
    fn an_offset_moves_the_system_clock_only() {
        let fixed = Clock::Fixed(Date::new(2026, 10, 11).unwrap(), Minutes::hm(14, 12));
        assert_eq!(fixed.now_at(Some(0)), fixed.now());
        // Two offsets 3:30 apart give clock times 3:30 apart (mod a day), read the same instant.
        let utc = Clock::System.now_at(Some(0));
        let tehran = Clock::System.now_at(Some(210));
        let diff = (tehran.1.0 - utc.1.0).rem_euclid(24 * 60);
        assert!(
            diff == 210 || diff == 211,
            "{utc:?} vs {tehran:?} (a minute may tick between)"
        );
    }

    #[test]
    fn auto_follows_the_server() {
        let mock = Clock::parse_fixed(MOCK_NOW);
        assert_eq!(Clock::choose("auto", "http://127.0.0.1:8787"), mock);
        assert_eq!(Clock::choose("auto", "http://localhost:8787"), mock);
        assert_eq!(
            Clock::choose("auto", "https://eos.example.com"),
            Some(Clock::System)
        );
        assert_eq!(
            Clock::choose("system", "http://127.0.0.1:8787"),
            Some(Clock::System)
        );
        assert_eq!(
            Clock::choose("1405/07/01 09:00", "x"),
            Clock::parse_fixed("1405/07/01 09:00")
        );
        assert_eq!(Clock::choose("tomorrow", "x"), None);
    }
}
