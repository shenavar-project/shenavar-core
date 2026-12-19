# Configuration files

Shenavar keeps two TOML files next to each other in its config directory
(`~/.config/shenavar/` on Linux, `%APPDATA%\Shenavar\Shenavar\config\` on Windows,
`~/Library/Application Support/ir.Shenavar.Shenavar/` on macOS; debug builds use `target/dev-data/`).
The «درباره» screen shows where they are on this machine.

Neither file ever holds a password, cookie or token: the password lives in the OS keyring (or, on Linux without one,
an Argon2-encrypted file next to the database).

## `config.toml`: your settings

Written by the app whenever a setting changes (comments are not kept, so they live here instead). Every field is
optional: a missing one takes its default, so an old file keeps working.

| field | default | what it does | where in the app |
|---|---|---|---|
| `schema_version` | `1` | Format of this file. A newer number than the app knows is refused rather than misread. | — |
| `base_url` | real server (release), mock `http://127.0.0.1:8787` (debug) | The Elm-o-Sanat server. Changing it logs out. | Setup |
| `username` | none | Your personnel number, once logged in. Cleared by logout. | Setup |
| `poll_minutes` | `15` | Minutes between background syncs (5–120). | Settings → حساب و همگام‌سازی |
| `period_start_day` | `21` | Periods run from this day of a Jalali month to the day before it next month: `1` = the Jalali month, `21` = the system's pay period (1–29). Calendar, balance, issues, requests and Excel follow it. | Settings → محاسبه و دورکاری |
| `remote_weekdays` | none (= `telework_days` in `policy.toml`) | Your remote (telework) weekdays, e.g. `["tuesday"]`. Absent while it equals the policy's, so a policy change still applies. | Settings → محاسبه و دورکاری |
| `remote_dates` | `[]` | One-off remote days, Jalali `"1405/07/22"`. | Settings → محاسبه و دورکاری |
| `notify_remote` | `true` | When the system is reachable again, remind of remote days noted in Shenavar but not yet in the system. | Settings → محاسبه و دورکاری |
| `notifications` | `true` | "Time to leave" notification at the zero-deficit exit time. | Settings → اعلان و صدا |
| `do_not_disturb` | `false` | «مزاحم نشو»: no notification at all while on, and the profile's dot is red. Not carried by the QR sign-in. | the profile menu (the phone's profile sheet), Settings → اعلان و صدا |
| `notify_before_minutes` | `15` | A heads-up this many minutes before it (`0` = none, at most 120). | Settings → اعلان و صدا |
| `notify_sync_failure` | `false` | Notify once when background syncing starts failing (always fails away from the office). | Settings → اعلان و صدا |
| `notify_birthdays` | `true` | Notify of colleagues' birthdays (besides the user's own), once on the day, after a sync reads the home page that greets them; and `birthday_days_before` days ahead for colleagues it greeted before. The system lists only that day's, so Shenavar remembers each birthday it sees (in the cache, `sync_state`, forgotten on logout) and can remind ahead only from the next time. | Settings → اعلان و صدا |
| `birthdays_notified` | (none) | The Jalali `YYYY/MM/DD` whose birthdays were notified. | (the app) |
| `birthday_days_before` | `7` | Days ahead to remind of a remembered colleague's birthday; `0` = only on the day (at most 30; the app offers 0, 1, 2, 3, 7, 14). | Settings → اعلان و صدا («یادآوری زودتر») |
| `birthdays_ahead_notified` | `[]` | The colleagues' birthdays already reminded ahead, as `YYYY/MM/DD name`: each is reminded once, the first day within `birthday_days_before` that Shenavar runs; past ones are dropped. | (the app) |
| `birthday_popup` | `true` | On a colleague's birthday (one the system's home page greets), the card with a ready greeting to copy opens by itself, once that day. Today's birthday line opens it either way. | Settings → اعلان و صدا («کارت تولد همکاران») |
| `notify_own_birthday` | `true` | Notify on the user's own birthday (the profile page's birth date), once that day; the birthday celebration opens by itself that day too. | Settings → اعلان و صدا («تولد خودم») |
| `own_birthday_notified` | (none) | The Jalali `YYYY/MM/DD` the user's own birthday was notified. | (the app) |
| `quick_entry` | `480` (08:00) | «ثبت سریع»: the entry proposed for a day with no times, minutes since midnight. From 05:00 (or the window's `count_from`, if later) up to the core start, so it never costs the core-hour penalty. Re-clamped when the rules change. | Settings → محاسبه و دورکاری |
| `quick_exit` | `1020` (17:00) | «ثبت سریع»: the exit proposed, from the core end up to 22:00 (or `count_until`, if earlier). The fill moves exits later (to 20:00), then entries earlier (to 07:00), never past the window, until the period's balance is no deficit. | Settings → محاسبه و دورکاری |
| `request_reason` | `ثبت دستی تردد` | The «علت درخواست» put on every manual punch request. The new system refuses a request with an empty reason (the server said so, 1405/08/27), so it is never sent empty: an empty value here means the default. Up to 100 characters, one line. The old system ignores it. | Settings → محاسبه و دورکاری («علت درخواست») |
| `remote_as_mission` | `false` | Where the send dialog's switch «ارسال دورکاری به‌صورت ماموریت» starts: on, every remote day whose entry and exit are both new goes as one telework mission («دورکاری», `RegisterMission/AddMission`) instead of two manual punch requests. Only the new system files missions; the old one ignores it. Nothing is sent from the setting: the dialog's switch decides each batch (1405/09/07). | Settings → محاسبه و دورکاری → دورکاری («ثبت روز دورکاری») |
| `update_notified` | (none) | The newest version a notification already announced; the updater says each new version once, and only while the window is out of view. | (the app) |
| `tour_seen` | (none) | The app version whose slides were last closed: the welcome after a first login, or a version's «تازه‌ها» after an update. A different version than the one running shows its news once. | (the app; «تغییرات» and Help show them again) |
| `close_other_session` | `true` | The new system allows one session per user. When Shenavar signs in, or has to sign in again because its session was ended from somewhere else (the browser, say), and another session is open, end that one and carry on instead of failing with «another session is open». Off: Setup asks first, and a background sign-in stops. The old system has no such limit. | Settings → حساب («بستن نشست دیگر») |
| `women_day` | `false` | The women's day off («استعلاجی خانم ها», the leave form's type 4) applies: offered on the Requests page, counted per period, reminded of. Off by default, since the profile's gender is never read. | Settings → محاسبه و دورکاری |
| `notify_women_day` | `true` | While `women_day` is on, remind once when the period nears its end without one. | Settings → اعلان و صدا |
| `women_day_remind_days` | `3` | …from this many days before the period's last day (0–15; the app offers 0, 1, 2, 3, 5, 7). | Settings → اعلان و صدا |
| `women_day_notified` | (none) | The period (`YYYY/MM`, by the month it ends in) already reminded of. | (the app) |
| `women_day_closed` | (none) | The period whose lotus popup (the in-app reminder) was closed; it shows again next period. | (the app) |
| `utc_offset_minutes` | none | The clock's offset from UTC, for a computer whose time zone is wrong (Iran is `210`, +03:30, all year since 1401). None = the computer's zone. −720 to +840. Today, the tray and every reminder follow it. | Settings → ظاهر و شروع («منطقه زمانی») |
| `[policy]` | (empty) | The rules changed in Settings («قوانین»), over `policy.toml`: `required`, `work_days`, `float_start`, `core_start`, `core_end`, `float_end`, `count_from`, `count_until`, `evening_leave_enabled`, `core_double`, `fixed_shortage_double`, `daily_leave`, `no_punches_deficit`, `women_days_per_period`, `sick_days_per_year`, `gap_free`, `hourly_leave_max`, `late_entry_absent`, `gap_needs_leave`. Times and durations in minutes. Only the rules that differ are written (none = no table), so a later `policy.toml` change still reaches the rest; going back to a default removes it. Remote weekdays stay `remote_weekdays`. | Settings → قوانین |
| `notify_sound` | `true` | Notifications play the punch-clock sound. | Settings → اعلان و صدا |
| `sound_volume` | `100` | Its loudness, percent of the recorded level (1–100; the app offers 40, 70, 100). | Settings → اعلان و صدا |
| `sound` | `"punch"` | Which sound notifications play: `punch` (the punch clock), `coin`, `alert`, `secret`, `powerup`, `lotus` (all generated, `scripts/make-retro-sounds.py`), or `custom`. An unknown name plays the punch clock. | the secret room (↑ ↑ ↓ ↓ ← → ← →), then Settings → اعلان و صدا |
| `custom_sound` | (none) | The user's own sound, converted to a 16-bit WAV (at most 10 s), under this name in `<data dir>/sounds/`. The name is the content's hash, so a new pick never plays an old copy. | the secret room |
| `custom_sound_name` | (none) | The name of the file it was made from, shown. | the secret room |
| `start_hidden` | `false` | When started at login, stay in the tray instead of opening the window (needs a tray). Starting at login itself is the OS's autostart entry, which the app manages. | Settings → ظاهر و شروع |
| `close_to_tray` | `true` | Closing the window hides it to the tray; the tray's «خروج از برنامه» quits (needs a tray, else closing quits). | Settings → ظاهر و شروع |
| `close_hint_shown` | `false` | The one-time notification that closing left Shenavar in the tray was shown. | (the app) |
| `holidays` | `[]` | Extra holidays, Jalali `"1405/07/22"`, besides the system's work calendar (rarely needed). | file only |
| `annual_leave_quota_hours` | none | Reserved; not used yet. | file only |
| `theme` | `"system"` | Reserved; the theme is remembered per window instead. | Settings → ظاهر و شروع |
| `diagnostics_email` | the build's `SHENAVAR_REPORT_EMAIL`, else empty | Where «گزارش مشکل» addresses its e-mail (empty: the mail app opens with no recipient). | file only |
| `system` | `"auto"` | Which system the address is: `auto`, `elmo` or `es`. Nothing in the UI sets it: with `auto` the app finds out by itself. An address named `es.…` or `eslic.…` is the new JSON system; any other (the old site, an IP, a mock) is asked: the new system's app serves `config.json`, the old site doesn't. A yes (and a login that worked) is kept here, so later starts don't ask; another address resets it to `auto`. Set `elmo` or `es` by hand only to force one. | (none) |
| `old_site_at` | none | The address that last answered as the old site at startup: the startup check skips it, so the window doesn't wait on it (a login still asks). Written by the app. | (none) |
| `accept_invalid_certs` | `false` | Accept the server's TLS certificate without checking it (expired, unknown issuer, wrong host). While on, anyone on the network path could pose as the server and read the password; every screen shows a warning. | Settings → حساب و همگام‌سازی, and Setup when «تست اتصال» finds a certificate problem |

## `policy.toml`: the attendance rules

The rules every figure is computed with. The app has a built-in copy (the repo's `policy.toml`); a `policy.toml`
placed next to `config.toml` replaces it, and the rules changed in Settings («قوانین», `config.toml [policy]`) go over
either. Times are `"HH:MM"`; `required` and `daily_leave` are durations.

| field | 1405 value | meaning |
|---|---|---|
| `version` | `1` | Format of this file. |
| `required` | `"9:00"` | Work required per day. |
| `work_days` | Saturday–Wednesday | Days that count; others are weekends. Holidays come from the system's work calendar. |
| `telework_days` | `["tuesday"]` | Default remote weekdays (Settings can choose others). Same formula; times can be noted locally. |
| `float_start` | `"08:00"` | Floating entry opens. A morning hourly leave runs from here to the arrival. |
| `core_start` | `"10:00"` | Core hours start: lateness after it (`L`) counts twice (while `core_double`). |
| `core_end` | `"16:00"` | Core hours end: leaving before it (`E`) counts twice (while `core_double`). |
| `float_end` | `"17:00"` | Floating exit closes. An evening hourly leave runs from the departure to here. |
| `core_double` | `true` | Core-hour lateness and early leaving count double: `L` and `E` come off the worked time besides the time not present (the system's 1405 rules). `false` = they are 0 and only the time not present is missed (in 10:20 out 17:00 is 2:20 short, not 2:40). Optional (default `true`). |
| `fixed_shortage_double` | `true` | Passing the fixed hours doubles the fixed day's shortage: an entry after `core_start` or an exit before `core_end` makes the shortage count twice (in 10:03 out 17:00 = 4:06 short, not 2:06), and evening overtime only makes up a minute per minute (in 10:05 out 19:05 = 2:05). With it on, `L`/`E` aren't applied on top; a leave covering the lateness (a morning hourly leave) keeps the day inside core hours, so it doesn't double. Optional (on by default since 1405/09/11; the system's own 1405 day results don't apply it, so `app-core/tests/system_results.rs` compares with it off). |
| `evening_leave_enabled` | `true` | Whether an evening hourly leave counts as presence (confirmed in the system). |
| `daily_leave` | `"9:00"` | Quota cost of a full-day leave (confirmed). Sick leave costs none. |
| `no_punches_deficit` | `true` | A past work day with no punches and no leave costs `required`, as the system charges it (Mehr 1405). Only days already fetched from the system and covered by its work calendar; `false` leaves such days out of the balance as `Incomplete`. Optional (default `true`). |
| `count_from` | `"07:30"` | Presence counts only from here: an earlier entry counts from this time (decided by the user 1405/08/20, for every day; the system's own day results through 1405/07/20 didn't apply it). `"00:00"` with `count_until = "24:00"` = no limit. Optional. |
| `count_until` | `"20:00"` | …and only up to here: a later exit counts until this time. Optional. |
| `women_days_per_period` | `1` | Women's days off («استعلاجی خانم ها») a period allows. Past it a request is only warned of. Optional. |
| `sick_days_per_year` | `3` | Sick-leave («استعلاجی») work days a Jalali year allows. Past it a request is only warned of. Optional. |
| `gap_free` | `"0:05"` | Leaving the office and coming back is punched (decided by the user 1405/08/26, both systems). A gap between two pairs of this length or less counts as presence (`DayBreakdown::bridged`); a longer one is deducted in full, like any mid-day gap, with no doubling. `"0:00"` = every gap is deducted. At most `"1:00"`. Optional (default `0:05`). No real day in the captured data has a gap this short, so the rule rests on the user's word, not on a system result. |
| `hourly_leave_max` | `"4:00"` | The longest hourly leave (asked 1405/09/25). A longer request is warned of when sent (`ImportCheck::HourlyLeaveTooLong`), never refused: the system's approval decides. An entry later than `float_start` plus this can't be covered by a morning leave, so Problems offers a whole-day leave. `"0:00"` = no cap. Optional. |
| `late_entry_absent` | `true` | A past work day whose first entry is after `core_start`, with no hourly leave reaching it (`LateEntry`), counts the whole `required` until a leave is filed (asked 1405/09/25). `false` = it counts its hours, as computed, and is only flagged. Optional (default `true`). |
| `gap_needs_leave` | `true` | A break longer than `gap_free` within the floating hours (`float_start`–`float_end`), with no hourly leave (not rejected) over it, is a problem that needs a leave (`IssueKind::LongGap`, asked 1405/09/25). Only a warning: the gap is deducted in full either way. `false` = no warning. Optional (default `true`). |

How a day is computed from these is in CLAUDE.md ("Attendance rules") and, for users, on the «راهنما» screen.
