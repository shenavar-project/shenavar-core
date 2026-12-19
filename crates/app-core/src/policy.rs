//! Loading `policy.toml`. `rules` never reads files, so this lives here.

use std::path::Path;

use domain::{Minutes, Weekday};
use rules::Policy;
use store::PolicyOverrides;

/// The repo's `policy.toml`, built in: used when no override file exists.
pub const DEFAULT_POLICY: &str = include_str!("../../../policy.toml");

#[derive(Debug, thiserror::Error)]
pub enum PolicyError {
    #[error("policy: {0}")]
    Io(#[from] std::io::Error),
    #[error("policy.toml is invalid: {0}")]
    Parse(#[from] toml::de::Error),
}

pub fn parse(text: &str) -> Result<Policy, PolicyError> {
    Ok(toml::from_str(text)?)
}

/// `path` if it exists, else the built-in policy.
pub fn load(path: &Path) -> Result<Policy, PolicyError> {
    match std::fs::read_to_string(path) {
        Ok(text) => parse(&text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => parse(DEFAULT_POLICY),
        Err(e) => Err(e.into()),
    }
}

/// `policy` with the rules changed in Settings in their place.
pub fn apply(policy: &Policy, o: &PolicyOverrides) -> Policy {
    let m = |v: Option<i32>, d: Minutes| v.map_or(d, Minutes);
    Policy {
        required: m(o.required, policy.required),
        work_days: o
            .work_days
            .clone()
            .unwrap_or_else(|| policy.work_days.clone()),
        float_start: m(o.float_start, policy.float_start),
        core_start: m(o.core_start, policy.core_start),
        core_end: m(o.core_end, policy.core_end),
        float_end: m(o.float_end, policy.float_end),
        count_from: m(o.count_from, policy.count_from),
        count_until: m(o.count_until, policy.count_until),
        evening_leave_enabled: o
            .evening_leave_enabled
            .unwrap_or(policy.evening_leave_enabled),
        core_double: o.core_double.unwrap_or(policy.core_double),
        fixed_shortage_double: o
            .fixed_shortage_double
            .unwrap_or(policy.fixed_shortage_double),
        daily_leave: m(o.daily_leave, policy.daily_leave),
        no_punches_deficit: o.no_punches_deficit.unwrap_or(policy.no_punches_deficit),
        women_days_per_period: o
            .women_days_per_period
            .unwrap_or(policy.women_days_per_period),
        sick_days_per_year: o.sick_days_per_year.unwrap_or(policy.sick_days_per_year),
        gap_free: m(o.gap_free, policy.gap_free),
        hourly_leave_max: m(o.hourly_leave_max, policy.hourly_leave_max),
        late_entry_absent: o.late_entry_absent.unwrap_or(policy.late_entry_absent),
        gap_needs_leave: o.gap_needs_leave.unwrap_or(policy.gap_needs_leave),
        ..policy.clone()
    }
}

/// What to store so that `apply(base, …)` gives `wanted`: only the rules that differ from
/// `base`, so a later change to `policy.toml` still reaches every rule left alone.
pub fn overrides(base: &Policy, wanted: &Policy) -> PolicyOverrides {
    fn differs<T: PartialEq + Clone>(base: &T, wanted: &T) -> Option<T> {
        (base != wanted).then(|| wanted.clone())
    }
    let mins = |b: Minutes, w: Minutes| differs(&b, &w).map(|m| m.0);
    PolicyOverrides {
        required: mins(base.required, wanted.required),
        work_days: differs(&sorted(&base.work_days), &sorted(&wanted.work_days)),
        float_start: mins(base.float_start, wanted.float_start),
        core_start: mins(base.core_start, wanted.core_start),
        core_end: mins(base.core_end, wanted.core_end),
        float_end: mins(base.float_end, wanted.float_end),
        count_from: mins(base.count_from, wanted.count_from),
        count_until: mins(base.count_until, wanted.count_until),
        evening_leave_enabled: differs(&base.evening_leave_enabled, &wanted.evening_leave_enabled),
        core_double: differs(&base.core_double, &wanted.core_double),
        fixed_shortage_double: differs(&base.fixed_shortage_double, &wanted.fixed_shortage_double),
        daily_leave: mins(base.daily_leave, wanted.daily_leave),
        no_punches_deficit: differs(&base.no_punches_deficit, &wanted.no_punches_deficit),
        women_days_per_period: differs(&base.women_days_per_period, &wanted.women_days_per_period),
        sick_days_per_year: differs(&base.sick_days_per_year, &wanted.sick_days_per_year),
        gap_free: mins(base.gap_free, wanted.gap_free),
        hourly_leave_max: mins(base.hourly_leave_max, wanted.hourly_leave_max),
        late_entry_absent: differs(&base.late_entry_absent, &wanted.late_entry_absent),
        gap_needs_leave: differs(&base.gap_needs_leave, &wanted.gap_needs_leave),
    }
}

/// Weekdays in the week's order (Saturday first), without repeats.
fn sorted(days: &[Weekday]) -> Vec<Weekday> {
    use Weekday::*;
    [
        Saturday, Sunday, Monday, Tuesday, Wednesday, Thursday, Friday,
    ]
    .into_iter()
    .filter(|d| days.contains(d))
    .collect()
}

/// Whether `p` can be computed with: its clock times in order and its amounts in range. The
/// message is Persian, shown as is in Settings.
pub fn validate(p: &Policy) -> Result<(), String> {
    let hm = Minutes::hm;
    if !(hm(1, 0)..=hm(16, 0)).contains(&p.required) {
        return Err("کارکرد لازم باید بین ۱ تا ۱۶ ساعت باشد".into());
    }
    if p.work_days.is_empty() {
        return Err("دست‌کم یک روز کاری لازم است".into());
    }
    let order = [
        p.count_from,
        p.float_start,
        p.core_start,
        p.core_end,
        p.float_end,
        p.count_until,
    ];
    if order.windows(2).any(|w| w[0] > w[1])
        || !(Minutes::ZERO..=hm(24, 0)).contains(&p.count_until)
    {
        return Err("ساعت‌ها باید به این ترتیب باشند: شروع حساب، شروع شناور، شروع ساعت ثابت، پایان ساعت ثابت، پایان شناور، پایان حساب".into());
    }
    if p.core_start >= p.core_end {
        return Err("ساعت ثابت باید پیش از پایانش شروع شود".into());
    }
    if !(Minutes::ZERO..=hm(24, 0)).contains(&p.daily_leave) {
        return Err("هزینه مرخصی روزانه باید بین ۰ تا ۲۴ ساعت باشد".into());
    }
    if !(Minutes::ZERO..=hm(1, 0)).contains(&p.gap_free) {
        return Err("فاصله بخشوده‌شده باید بین ۰ تا ۶۰ دقیقه باشد".into());
    }
    if !(Minutes::ZERO..=hm(24, 0)).contains(&p.hourly_leave_max) {
        return Err("سقف مرخصی ساعتی باید بین ۰ تا ۲۴ ساعت باشد".into());
    }
    if p.women_days_per_period > 31 {
        return Err("استعلاجی خانم‌ها در هر دوره حداکثر ۳۱ روز است".into());
    }
    if p.sick_days_per_year > 366 {
        return Err("استعلاجی در سال حداکثر ۳۶۶ روز است".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overrides_hold_only_what_changed_and_apply_back() {
        let base = Policy::default();
        assert!(overrides(&base, &base).is_empty());
        let wanted = Policy {
            count_until: Minutes::hm(19, 0),
            work_days: vec![Weekday::Sunday, Weekday::Saturday],
            sick_days_per_year: 5,
            core_double: false,
            gap_free: Minutes(10),
            hourly_leave_max: Minutes::hm(3, 0),
            late_entry_absent: false,
            gap_needs_leave: false,
            ..base.clone()
        };
        let o = overrides(&base, &wanted);
        assert_eq!(o.gap_free, Some(10));
        assert_eq!(o.hourly_leave_max, Some(180));
        assert_eq!(o.late_entry_absent, Some(false));
        assert_eq!(o.gap_needs_leave, Some(false));
        assert!(!apply(&base, &o).gap_needs_leave);
        assert_eq!(
            overrides(&base, &base).gap_free,
            None,
            "the default stays out"
        );
        assert_eq!(o.count_until, Some(19 * 60));
        assert_eq!(o.core_double, Some(false));
        assert_eq!(o.work_days, Some(vec![Weekday::Saturday, Weekday::Sunday]));
        assert_eq!(o.core_start, None);
        let back = apply(&base, &o);
        assert_eq!(back.count_until, Minutes::hm(19, 0));
        assert_eq!(back.sick_days_per_year, 5);
        assert!(!back.core_double);
        assert_eq!(
            back,
            Policy {
                work_days: vec![Weekday::Saturday, Weekday::Sunday],
                ..wanted.clone()
            },
            "every field applied back (weekdays in the week's order)"
        );
        assert_eq!(back.core_start, base.core_start);
        // The same days in another order are no change.
        let same = Policy {
            work_days: base.work_days.iter().rev().copied().collect(),
            ..base.clone()
        };
        assert!(overrides(&base, &same).is_empty());
    }

    #[test]
    fn validation_keeps_the_times_in_order() {
        assert_eq!(validate(&Policy::default()), Ok(()));
        let bad = |p: Policy| validate(&p).is_err();
        let d = Policy::default;
        assert!(bad(Policy {
            count_from: Minutes::hm(8, 30),
            ..d()
        }));
        assert!(bad(Policy {
            count_until: Minutes::hm(16, 30),
            ..d()
        }));
        assert!(bad(Policy {
            core_start: Minutes::hm(16, 0),
            ..d()
        }));
        assert!(bad(Policy {
            work_days: vec![],
            ..d()
        }));
        assert!(bad(Policy {
            required: Minutes::ZERO,
            ..d()
        }));
        assert!(bad(Policy {
            gap_free: Minutes::hm(2, 0),
            ..d()
        }));
        assert!(bad(Policy {
            gap_free: Minutes(-1),
            ..d()
        }));
        assert_eq!(
            validate(&Policy {
                gap_free: Minutes::ZERO,
                ..d()
            }),
            Ok(()),
            "0 turns the rule off"
        );
        assert!(bad(Policy {
            hourly_leave_max: Minutes(-1),
            ..d()
        }));
        assert!(bad(Policy {
            hourly_leave_max: Minutes::hm(25, 0),
            ..d()
        }));
        assert_eq!(
            validate(&Policy {
                hourly_leave_max: Minutes::ZERO,
                ..d()
            }),
            Ok(()),
            "0 = no cap"
        );
        let (count_from, count_until) = rules::NO_WINDOW;
        assert_eq!(
            validate(&Policy {
                count_from,
                count_until,
                ..d()
            }),
            Ok(())
        );
    }

    #[test]
    fn built_in_policy_parses_to_defaults() {
        assert_eq!(parse(DEFAULT_POLICY).unwrap(), Policy::default());
    }

    #[test]
    fn missing_file_falls_back() {
        let p = load(Path::new("/nonexistent/shenavar/policy.toml")).unwrap();
        assert_eq!(p, Policy::default());
    }
}
