//! `config.toml`: user settings. Never holds passwords, cookies or tokens.

use std::path::Path;

use domain::Weekday;
use serde::{Deserialize, Serialize};

pub const CONFIG_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("config: {0}")]
    Io(#[from] std::io::Error),
    #[error("config.toml is invalid: {0}")]
    Parse(String),
    #[error("config.toml was written by a newer Shenavar (schema {0})")]
    TooNew(u32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
}

/// Which Elm-o-Sanat system the address belongs to: the old WebForms site or the new JSON one
/// (`es.…`, 1405/08/26). `Auto` decides by the address.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SystemKind {
    #[default]
    Auto,
    Elmo,
    Es,
}

impl SystemKind {
    /// What the address's name says: `es.` or `eslic.` is the new system. `None` for any other
    /// name (the old site, an IP, a mock): then the address has to be asked.
    pub fn named(base_url: &str) -> Option<SystemKind> {
        let host = base_url
            .split("://")
            .nth(1)
            .unwrap_or(base_url)
            .split(['/', ':'])
            .next()
            .unwrap_or("");
        (host.starts_with("es.") || host.starts_with("eslic.")).then_some(SystemKind::Es)
    }

    /// The system `base_url` is, without asking it: the choice, or for `Auto` what its name
    /// says (the old system when it says nothing).
    pub fn resolve(self, base_url: &str) -> SystemKind {
        match self {
            SystemKind::Auto => SystemKind::named(base_url).unwrap_or(SystemKind::Elmo),
            kind => kind,
        }
    }
}

/// Who draws the desktop window's title bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TitleBar {
    /// The operating system's own bar (the default).
    #[default]
    System,
    /// Shenavar's bar, in the app's colors, with the window's buttons.
    Shenavar,
}

/// What goes in a request's «علت درخواست» until the user chooses their own: the new system
/// refuses a request with an empty reason (1405/08/27), and this is true of any manual punch.
pub const DEFAULT_REQUEST_REASON: &str = text::settings::request::REASON_DEFAULT;

/// The longest reason kept: a short phrase, not a message.
pub const MAX_REQUEST_REASON: usize = 100;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub schema_version: u32,
    /// Elm-o-Sanat server. Defaults to the local mock server.
    pub base_url: String,
    pub username: Option<String>,
    pub poll_minutes: u32,
    /// Official holidays as Jalali `YYYY/MM/DD`. Edited by the user until a source is known.
    pub holidays: Vec<String>,
    /// Annual leave quota in hours, if known.
    pub annual_leave_quota_hours: Option<u32>,
    pub theme: Theme,
    /// Notify when it's time to leave (the zero-deficit exit time).
    pub notifications: bool,
    /// «مزاحم نشو» (asked 1405/09/28): while on, Shenavar shows no notification at all, and the
    /// profile's dot is red. This install's only: the QR sign-in doesn't carry it.
    pub do_not_disturb: bool,
    /// Also a heads-up this many minutes before it; 0 = none.
    pub notify_before_minutes: u32,
    /// Notify when the system approves or rejects a request (manual punch, leave, overtime).
    pub notify_decisions: bool,
    /// Notifications sound like an old punch clock taking a card.
    pub notify_sound: bool,
    /// Its loudness, percent of the recorded level (1..=100).
    pub sound_volume: u8,
    /// Which sound notifications play (chosen in the secret room, 1405/08/23): a built-in one's
    /// name (`sound::Preset::id`: punch, coin, alert, secret, powerup, lotus) or `custom`.
    pub sound: String,
    /// The user's own sound, converted to WAV, under this name in `<data dir>/sounds/`.
    pub custom_sound: Option<String>,
    /// …and the name of the file it was made from, to show.
    pub custom_sound_name: Option<String>,
    /// Notify when a sync starts failing (once, until one succeeds again). Off by default:
    /// away from the office every sync fails.
    pub notify_sync_failure: bool,
    /// Notify of colleagues' birthdays, the day the system's home page greets them, and
    /// `birthday_days_before` days ahead for the ones it greeted before (Shenavar remembers
    /// each birthday it sees; the page names only the day's).
    pub notify_birthdays: bool,
    /// The Jalali `YYYY/MM/DD` whose birthdays were notified, so each day's are notified once.
    pub birthdays_notified: Option<String>,
    /// Days ahead to remind of a colleague's remembered birthday; 0 = only on the day.
    pub birthday_days_before: u32,
    /// The colleagues' birthdays already reminded ahead, as `YYYY/MM/DD name` (the birthday's
    /// Jalali date): each is reminded once, the first day within `birthday_days_before` that
    /// Shenavar runs. Past ones are dropped.
    pub birthdays_ahead_notified: Vec<String>,
    /// Notify on the user's own birthday (the profile's birth date).
    pub notify_own_birthday: bool,
    /// On a colleague's birthday, the card with a greeting to copy opens by itself (once a day).
    pub birthday_popup: bool,
    /// The Jalali `YYYY/MM/DD` the user's own birthday was notified.
    pub own_birthday_notified: Option<String>,
    /// «ثبت سریع»: entry and exit proposed for a day with no times, minutes since midnight.
    /// The entry is at most the policy's core start and the exit at least its core end.
    pub quick_entry: i32,
    pub quick_exit: i32,
    /// The «علت درخواست» put on a manual punch request (`request_reason()` reads it). The new
    /// system refuses an empty reason, so this is never sent empty.
    pub request_reason: String,
    /// A remote day goes to the new system as one mission («دورکاری») instead of an entry and an
    /// exit request: where the send dialog's switch starts (Settings → محاسبه و دورکاری, 1405/09/07).
    /// Off by default: in/out requests, as before.
    pub remote_as_mission: bool,
    /// The new system allows one session per user. When Shenavar signs in (or has to again, after
    /// its session was ended from somewhere else) and another session is open, end that one and
    /// carry on, instead of stopping to ask. On by default: the user's choice, 1405/08/27.
    pub close_other_session: bool,
    /// When started at login (the OS autostart entry, which the app manages), stay in the tray
    /// instead of opening the window.
    pub start_hidden: bool,
    /// Closing the window keeps Shenavar running in the tray (for its reminders and syncs);
    /// the tray's «خروج از برنامه» quits. Only while there is a tray.
    pub close_to_tray: bool,
    /// Who draws the window's title bar (Settings → «نوار عنوان»): the system, or Shenavar.
    /// The desktop applies it before the window is first shown.
    pub title_bar: TitleBar,
    /// The look «شفاف» was picked: the desktop makes its window see-through, which a window can only be
    /// from its start (asked 1405/10/07).
    pub clear_window: bool,
    /// The one-time notice that closing left Shenavar in the tray was shown.
    pub close_hint_shown: bool,
    /// The app version whose slides (the welcome, or that version's news) were last closed; `None`
    /// before the first. A different version than the running one shows its news once.
    pub tour_seen: Option<String>,
    /// The revision of the disclaimer the user accepted (`dto::DISCLAIMER_REVISION`; asked
    /// 1405/09/25: "users should accept that, if they didn't, don't let them use shenavar"); 0
    /// before any. Neither app is usable, nor syncs or notifies, until it is the current one.
    /// Kept through logout: it is the app's, not the account's.
    pub disclaimer_accepted: u32,
    /// The newest version a native notification already announced (the updater's, once per
    /// version, only while the window is out of view); `None` before the first.
    pub update_notified: Option<String>,
    /// Periods (month view, balance, Excel) run from this day of a Jalali month to the day
    /// before it in the next: 1 = the Jalali month, 21 = the system's pay period (the default
    /// since 1405/09/18, asked; a saved config keeps its own). 1..=29.
    pub period_start_day: u8,
    /// Remote (telework) weekdays. `None` = the policy's `telework_days`.
    pub remote_weekdays: Option<Vec<Weekday>>,
    /// One-off remote days as Jalali `YYYY/MM/DD`, besides the weekdays.
    pub remote_dates: Vec<String>,
    /// Dates on a remote weekday worked at the office, the same way written.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub office_dates: Vec<String>,
    /// When the server is reachable again, remind to enter in the system the remote days noted
    /// here but missing there.
    pub notify_remote: bool,
    /// Where «Send logs» addresses the diagnostics report: the build's `SHENAVAR_REPORT_EMAIL`,
    /// else none (the mail client asks).
    pub diagnostics_email: String,
    /// Accept the server's TLS certificate without checking it (expired, wrong host, unknown
    /// issuer). Off by default: while on, anyone on the network path could pose as the server
    /// and read the password, which is only XOR-encoded.
    pub accept_invalid_certs: bool,
    /// Which system `base_url` is (`Auto`: by its name).
    pub system: SystemKind,
    /// The address that last answered as the old site (no `config.json`): the startup check skips
    /// it, so the window doesn't wait on an address its name doesn't place; a login still asks.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub old_site_at: Option<String>,
    /// The clock's offset from UTC in minutes, when the computer's own time zone is wrong
    /// (Iran is +210 all year since 1401). `None` = the computer's time zone.
    pub utc_offset_minutes: Option<i32>,
    /// The women's day off («استعلاجی خانم ها») applies: offered as a leave, counted per period,
    /// and reminded of near the period's end. Off by default (the profile's gender is never read).
    pub women_day: bool,
    /// Remind, while `women_day` is on, when a period nears its end without one.
    pub notify_women_day: bool,
    /// …this many days before the period's last day (0 = on the last day).
    pub women_day_remind_days: u32,
    /// The period (`YYYY/MM`, by the month it ends in) already reminded of.
    pub women_day_notified: Option<String>,
    /// The period whose lotus popup was closed (the in-app reminder, 1405/08/23).
    pub women_day_closed: Option<String>,
    /// The rules the user changed in Settings («قوانین»), over `policy.toml`. Kept last: TOML
    /// writes tables after plain values.
    #[serde(skip_serializing_if = "PolicyOverrides::is_empty")]
    pub policy: PolicyOverrides,
}

/// The rules changed in Settings, each `None` while it is `policy.toml`'s. Times and durations
/// in minutes (since midnight, for clock times). Remote weekdays have their own setting
/// (`Config::remote_weekdays`), so `telework_days` isn't here.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PolicyOverrides {
    pub required: Option<i32>,
    pub work_days: Option<Vec<Weekday>>,
    pub float_start: Option<i32>,
    pub core_start: Option<i32>,
    pub core_end: Option<i32>,
    pub float_end: Option<i32>,
    pub count_from: Option<i32>,
    pub count_until: Option<i32>,
    pub evening_leave_enabled: Option<bool>,
    pub core_double: Option<bool>,
    pub fixed_shortage_double: Option<bool>,
    pub daily_leave: Option<i32>,
    pub no_punches_deficit: Option<bool>,
    pub women_days_per_period: Option<u32>,
    pub sick_days_per_year: Option<u32>,
    pub gap_free: Option<i32>,
    pub hourly_leave_max: Option<i32>,
    pub late_entry_absent: Option<bool>,
    pub gap_needs_leave: Option<bool>,
}

impl PolicyOverrides {
    pub fn is_empty(&self) -> bool {
        *self == PolicyOverrides::default()
    }
}

impl Default for Config {
    fn default() -> Self {
        Config {
            schema_version: CONFIG_SCHEMA_VERSION,
            base_url: "http://127.0.0.1:8787".into(),
            username: None,
            poll_minutes: 15,
            holidays: Vec::new(),
            annual_leave_quota_hours: None,
            theme: Theme::System,
            notifications: true,
            do_not_disturb: false,
            notify_before_minutes: 15,
            notify_decisions: true,
            notify_sound: true,
            sound_volume: 100,
            sound: "punch".into(),
            custom_sound: None,
            custom_sound_name: None,
            notify_sync_failure: false,
            notify_birthdays: true,
            birthdays_notified: None,
            birthday_days_before: 7,
            birthdays_ahead_notified: Vec::new(),
            notify_own_birthday: true,
            birthday_popup: true,
            own_birthday_notified: None,
            quick_entry: 8 * 60,
            quick_exit: 17 * 60,
            request_reason: DEFAULT_REQUEST_REASON.to_string(),
            remote_as_mission: false,
            close_other_session: true,
            start_hidden: false,
            close_to_tray: true,
            title_bar: TitleBar::System,
            clear_window: false,
            close_hint_shown: false,
            tour_seen: None,
            disclaimer_accepted: 0,
            update_notified: None,
            period_start_day: 21,
            remote_weekdays: None,
            remote_dates: Vec::new(),
            office_dates: Vec::new(),
            notify_remote: true,
            diagnostics_email: option_env!("SHENAVAR_REPORT_EMAIL")
                .unwrap_or_default()
                .into(),
            accept_invalid_certs: false,
            system: SystemKind::Auto,
            old_site_at: None,
            utc_offset_minutes: None,
            women_day: false,
            notify_women_day: true,
            women_day_remind_days: 3,
            women_day_notified: None,
            women_day_closed: None,
            policy: PolicyOverrides::default(),
        }
    }
}

impl Config {
    /// The reason a request goes with: what the user set, trimmed, or the default if it is empty.
    pub fn request_reason(&self) -> String {
        let r = self.request_reason.trim();
        if r.is_empty() {
            DEFAULT_REQUEST_REASON.to_string()
        } else {
            r.to_string()
        }
    }

    pub fn load_or_default(path: &Path) -> Result<Config, ConfigError> {
        let text = match std::fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Config::default()),
            Err(e) => return Err(e.into()),
        };
        let config: Config =
            toml::from_str(&text).map_err(|e| ConfigError::Parse(e.to_string()))?;
        if config.schema_version > CONFIG_SCHEMA_VERSION {
            return Err(ConfigError::TooNew(config.schema_version));
        }
        // Forward migrations of older schemas go here.
        Ok(Config {
            schema_version: CONFIG_SCHEMA_VERSION,
            ..config
        })
    }

    /// Writes atomically (temp file + rename).
    pub fn save(&self, path: &Path) -> Result<(), ConfigError> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let text = toml::to_string_pretty(self).map_err(|e| ConfigError::Parse(e.to_string()))?;
        let tmp = path.with_extension("toml.tmp");
        std::fs::write(&tmp, text)?;
        std::fs::rename(tmp, path)?;
        Ok(())
    }
}
