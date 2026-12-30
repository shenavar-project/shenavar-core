# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

# The core of Shenavar (شناور)

Shenavar is an attendance companion for Elm-o-Sanat: when can I leave today, what is my balance this
period, what needs fixing. This repo is the part both apps run: the attendance rules, the two adapters
(the old WebForms site and the new JSON system), the mock server, the cache, the QR sign-in and
`AppCore`, the one service the apps talk to. Split off the desktop repo 1405/09/22 (asked: "can we
separate the core and use with git submodule?").

- **The desktop app** (`shenavar-project/shenavar-desktop`: Tauri, the Leptos UI) has this repo as its `core/`
  submodule and calls `AppCore` from its Tauri commands (`app/src/commands.rs` there).
- **The phone app** (`shenavar-project/shenavar-mobile`: Flutter) has it as its `core/` submodule too and loads
  `crates/mobile-ffi`, `AppCore` behind one C function, `shenavar_call(method, json)`, whose methods are the
  desktop's Tauri commands' names and arguments and answer the same DTO JSON.
- This file is the source of truth for **every attendance rule** and the product rules in effect, of both apps;
  `docs/decisions.md` is the dated log of every decision behind them. Each app's own CLAUDE.md adds only what is
  particular to it (its UI, its platform). Where a design doc or an artboard disagrees, this file wins for code;
  flag the conflict.
- Design doc (Persian, Claude Docs): https://claude.ai/artifact/6a6Rtq8TFudzewtPpNEKMn. The mockups'
  numbers are illustrative; `rules` is the source of truth.

Paths under `app/` and `ui/` are the desktop repo's; `lib/` and `android/`, the phone's.

A change here reaches both apps when they move their submodule. So: keep `mobile-ffi`'s methods in step
with the desktop's commands, add DTO fields rather than renaming them (the hard rule below), and run
`make ci` here before committing. Both apps' `make ci` run it too.

## Stack

Dependencies are in `Cargo.toml`. Conventions: `thiserror` in libraries, `anyhow` only in binaries; table tests
+ `proptest` for rules.

## Layout

```
crates/
  domain/      plain types: Punch, HourlyLeave, ApprovalStatus, Weekday, Minutes. No I/O.
  rules/       policy + calculation. Pure functions only. Reads Policy struct, never files.
  provider/    trait AttendanceProvider + MockProvider (JSON fixtures)
  provider-elmosanat/  real HTTP adapter (reqwest) for the WebForms site. Talks only to `base_url`, so it works
                       unchanged against the mock server or the real one. Modules: wire (names), html (forms,
                       grids), pages (readers), login (password encodings), render (pages for the mock).
  provider-es/         adapter for the new system (`es.…`, JSON), beside provider-elmosanat: reads (login, punches
                       and leaves from «کارکرد», missions from their archive, day results, calendar, balance, profile,
                       leave types) and files manual punches, leaves and telework missions. Modules:
                       wire (routes), json (the fields read), map (pure mapping, tested on the real fixtures).
                       Also the overtime archive (hourly permits) and today's occasion from the navbar (1405/09/08)
  mock-elmosanat/      local fake Elm-o-Sanat server (axum) for development away from the office; `--mode es-replay`
                       serves the new system's captured JSON answers
  store/       SQLite cache, migrations, config.toml (schema_version field)
  secrets/     keyring wrapper; Linux fallback = file encrypted with Argon2-derived key. The keyring is
               desktop only (not built for iOS or Android, where keyring's Apple store doesn't compile):
               the phone uses the encrypted file, keyed from its own keystore
  io/          Excel import/export with hidden `_meta` sheet holding format_version
  sync/        polling, diff against last sync, emits change events
  pair/        the phone's QR sign-in: the offer (LAN addresses, port, a one-time key; the `shenavar://pair?…` link),
               the listener and the join over TCP (one JSON line each way, ChaCha20-Poly1305), and the QR drawn as
               the mark (`qr.rs`: rounded modules, the clock's rim and hub as the eyes, the icon in the middle);
               `link.rs`: the two finding each other again (TCP and a UDP broadcast on port 48732) to keep the same notes
  app-core/    AppCore: sync, cache, the figures and the DTOs both apps show; diagnostics (problem reports)
  dto/         versioned IPC types shared by the apps (golden files in tests/golden)
  mobile-ffi/  the core on the phone: `AppCore` behind `shenavar_call(method, json)`; the demo runs
               `mock-elmosanat` in-process on loopback. Built with `--profile mobile`
  dev-api/     AppCore over HTTP, for inspecting DTOs with curl (dev only)
  text/        every text the apps show, as code made from the catalog `text/*.toml` at build time
  text-gen/    reads and checks the catalog, writes it as Rust (`text`'s build script) or Dart (`text-gen dart`,
               the phone's `make text`)
text/          the text catalog: every text both apps show, a file per screen and `common.toml`, Persian
fixtures/      sanitized sample responses (no real names, no cookies, no passwords)
  mehr-1405/         persona data generated from the mock
  elmosanat-html/    pages captured at the office + index.json (attendance times moved, see below)
  elmosanat-es-json/ the new system's JSON answers (86, scrubbed, captured 1405/08/23) + index.json
docs/elmosanat-real-api.md   everything known about the real server; read it before touching the adapter
docs/elmosanat-es-api.md     the new system (`es.…`, JSON API at `eslic.…`, seen 1405/08/20) that replaces
                             it; `provider-es` speaks it. Office network only, like the old one (its names
                             aren't in public DNS). Route catalog: docs/elmosanat-es-routes.json; answer fields:
                             docs/elmosanat-es-schema.md (generated by scripts/es-schema.py from the fixtures)
docs/decisions.md   the dated log of the user's decisions and Claude's proposals; read a feature's entries before changing it
docs/config.md   every config.toml and policy.toml field (config.toml is rewritten by the app, so no comments there)
scripts/office-check.py      office-only login smoke test (prompts for the password, stores nothing)
scripts/with-mock.sh         runs a command against a freshly started mock (the contract suite)
policy.toml    default rules, versioned
```

Builds that carry a value from the environment (`option_env!`, never in the source, so the public repo names
no server or contact): `SHENAVAR_REPORT_EMAIL` (where a problem report goes by default, `store::config`).
Without it a report offers GitHub's issues and the share sheet.

Dependency direction: `app-core → {sync, rules, io} → {provider, store, secrets} → domain`.
`rules` depends only on `domain`. Neither app's UI calls HTTP.

## Attendance rules (source of truth for `rules` crate)

All values come from `policy.toml`, with the user's changes from Settings («قوانین», `config.toml [policy]`, only
what differs; `app_core::policy::apply`) over them; these are the defaults.

- Required per day: 540 minutes (9h). Work days: Saturday–Wednesday. Tuesday is telework (the user can pick
  other remote weekdays and one-off remote dates: config `remote_weekdays`, `remote_dates`).
- Floating entry 08:00–10:00, floating exit 16:00–17:00, core 10:00–16:00.
- `L = max(0, first_in - 10:00)`, `E = max(0, 16:00 - last_out)`
- `worked = sum(each in/out pair) - L - E`  (core-hour lateness and early exit count double; policy `core_double`,
  on by default, turns it off: then `L = E = 0`)
- `day_result = 540 - worked`; positive = deficit, negative = overtime. Work before 08:00 and after 17:00 counts, but
  only within the window `count_from`–`count_until` (07:30–20:00): presence intervals are clamped to it after
  pairing, an interval wholly outside drops out (it doesn't set `first_in`), and the cut time is `DayBreakdown::outside`
  (shown as «حساب نشد»). A day whose presence is all outside owes the whole 540, still a complete day. 00:00–24:00 = no
  window. Decided by the user 1405/08/20 for every day, though the system's day results through 1405/07/20 didn't
  apply it (34 of the 109 comparable 1405 days; `system_results` keeps them as `OutsideWindow`).
- The «کسری» the day screen shows is `DayBreakdown::deficit`: `required` minus the presence inside
  `float_start..float_end` (08:00–17:00), never negative. Evening overtime doesn't cover a late arrival, as the
  system reports both (asked 1405/09/11: in 10:05, out 19:05 = 9:00 worked, 2:05 کسری; the captured
  `system_days` match this on every day: deficit = 540 − presence up to 17:00, overtime = presence after it).
  `day_result` stays the net of the two, so the balance is unchanged — while `fixed_shortage_double` doubles this
  fixed day's shortage itself, not the net one (below).
- Multiple pairs per day are allowed. A mid-day gap is simply unworked time: no doubling. Leaving
  the office and coming back is punched (fingerprint, each time, lunch too), and a gap of `gap_free` (5 minutes) or
  less counts as presence (`DayBreakdown::bridged`); a longer one is deducted in full (decided 1405/08/26, both
  systems; no real day in the captured data has a gap that short, so it rests on the user's word). A longer one in
  the floating hours also needs an hourly leave (1405/09/25): while `gap_needs_leave` (policy, on by default), one
  not covered by leaves to within `gap_free` is `IssueKind::LongGap` (`rules::long_gaps`), a warning only; the
  day's figure doesn't change.
- Overlapping pairs count once: presence is the union of the intervals (wherever more Ins than Outs have
  happened), as the system does (1405/05/20). An Out with nothing open, or an In left open, is still unpaired.
- Out and back in the same minute (out 10:18, in 10:18) is one stay, still open: within a minute the Outs that
  close what is open go first, then the Ins, whatever order the punches are listed in (`rules::in_order`; every
  "still at work?" asks `rules::open_entry`). Fixed 1405/09/18: Today called such a day incomplete.
- A leave wholly between first_in and last_out (mid-day) counts only for the gap(s) between pairs it covers;
  the part over worked time is ignored, as the system clips it (1404/02/15).
- Morning hourly leave: only from 08:00 to first_in. It counts as presence, so `L` becomes 0.
- Evening hourly leave (enabled by default, flag in policy): from last_out to 17:00. It counts as presence, so `E` becomes 0.
- Hourly leave minutes are deducted from the annual leave quota.
- Monthly balance = signed sum of day results. Overtime offsets deficit within the month.
  The system's own totals are per **pay period** (21st of month N−1 to the 20th of month N; period 7 =
  06/21–07/20), not per Jalali month. The user picks (config `period_start_day`, Settings → دوره: 1 = Jalali
  month; 21 = pay period, the default since 1405/09/18, asked; a saved config keeps its own); `DateRange::period` / `Date::period` name a period by the month it ends in.
- Telework days: punches are entered manually, same formula. Away from the office the system is unreachable, so
  the user notes in/out in Shenavar (`noted_punches`, local only), then sends them from the Day screen as manual
  punch requests once the system is reachable (only through the confirm dialog).
- No lunch or prayer deduction.
- A day with an unpaired punch is `Incomplete`, surfaced as an issue. Never guess the missing punch. A past one
  (before today) still counts in the balance: only its pairs that close (`rules::count_problem_day`; no pair at
  all owes the whole 540), with no core-hour penalty, since `L`/`E` depend on where the missing punch would be.
  A day whose hourly leave doesn't fit counts too, with its own formula and without that leave. Both stay
  `Incomplete` (`DayState::Incomplete::counted`, `DayEval::figure`) and in Problems until fixed (1405/09/25).
- A first entry after `core_start` (10:00) on a work or remote day up to today, not a whole-day leave, with no
  hourly leave (not rejected) that starts before the entry and reaches it, is `IssueKind::LateEntry`: the day
  needs a leave. A leave ending before the entry doesn't clear it. While `late_entry_absent` (policy, off by
  default since 1405/10/08) a past such day counts the whole 540 until a leave is filed (`DayEval::counted`, the DTO's
  `DayState::Complete::counted`; the day keeps its own figure beside it); off, it counts its hours. Today is never
  counted so; it gets `TimeNote::NeedsLeave` (1405/09/25).
- An hourly leave is at most `hourly_leave_max` (4:00; `0:00` = no cap). A longer request is only warned of
  (`ImportCheck::HourlyLeaveTooLong`); the system's approval decides (1405/09/25).
- A past work day with no punches and no leave costs the whole 540 (policy `no_punches_deficit`), and is still a
  `NoPunches` issue. Only on days the cache holds (their range was synced and the work calendar covers them:
  `evaluate_month`'s `known`); elsewhere, and today, it stays `Incomplete(NoPunches)` / `Future`.
  **Not at once** (1405/10/07, the redesign): an empty office day waits for the device («در راه»,
  `Inputs::waiting`, `DaySummary::waiting`) until two more work days have gone by; it costs nothing and is no problem.
- A day the user leaves out of the balance («در تراز محاسبه نشود», `MonthSummary::skip`) counts neither its work nor
  its required time; its state, its problems and its leave stay. Shenavar's own figure only (1405/10/07).
- Earliest exit with zero deficit = `first_in + 540 + L` only when there are no mid-day gaps, `first_in` is inside
  the window and the result is ≥ 16:00. Otherwise the window or `E` applies: in at 06:00 → counts from 07:30, exit
  16:30; with no window, in at 06:00 → 15:30 (not 15:00, `E`). Nothing after `count_until` counts, so past an entry
  of 10:30 zero can't be reached today (`ExitState::OutOfReach`, with what leaving at 20:00 leaves). Solve for the
  exit time in `rules` rather than hard-coding the shortcut.
- Sign: `rules` uses positive = deficit. The UI shows deficit as negative (e.g. Mehr balance `−۳:۴۵`);
  flip the sign only at the UI edge.

### Required test cases (rules crate must pass these)

With `fixed_shortage_double` off (`tests/day.rs::plain`, the system's own scoring). On — the default — a
row that passes the fixed hours costs double its fixed-day shortage: 10:20–17:00 → 4:40, 08:30–15:30 → 4:00,
10:20–19:40 → 2:00, 06:00–15:30 → 2:30, 05:00–06:00+11:00–17:00 → 6:00 (and no exit clears a late arrival).

| in | out | leave | result |
|---|---|---|---|
| 08:00 | 17:00 | – | 0 |
| 09:30 | 17:00 | – | deficit 1:30 |
| 10:20 | 17:00 | – | deficit 2:40 |
| 08:30 | 15:30 | – | deficit 2:30 |
| 10:20 | 19:40 | – | 0 |
| 08:00 | 18:00 | – | overtime 1:00 |
| 11:00 | 17:00 | 08:00–11:00 | 0, 3:00 leave used |
| 08:00 | 15:00 | 15:00–17:00 | 0, 2:00 leave used |
| 08:00–12:00 and 13:00–17:30 | | – | deficit 0:30 |
| 08:00 | (missing) | – | Incomplete (a past day counts its whole pairs: none, so deficit 9:00) |
| 06:00 | 15:30 | – | deficit 1:30 (counts from 07:30; 0 with no window) |
| 07:00 | 17:00 | – | overtime 0:30 (counts from 07:30) |
| 08:00 | 21:00 | – | overtime 3:00 (counts until 20:00) |
| 05:00–06:00 and 11:00–17:00 | | – | deficit 4:00 (the first pair drops out: `first_in` 11:00, L 1:00) |
| 08:00–12:00 and 12:05–17:00 | | – | 0 (the 5 min gap counts as presence) |
| 08:00–12:00 and 12:06–17:00 | | – | deficit 0:06 (a longer gap is deducted in full) |

### Open questions (do not guess; make each a `policy.toml` field or an explicit `todo!`)

- Work on Thursday, Friday or a holiday: overtime, or ignored? Currently flagged `WorkOnDayOff` and excluded
  from the balance (`evaluate_month`; still out when the problem days came in, 1405/09/25); `compute_day` itself assumes a work day. The system counts it all as
  overtime (1405/04/13–16, holidays, nine hours each → 9:00 overtime each). Follow it? Needs a decision.
- `earliest_exit` with an evening leave already booked returns `None`; decide what Today shows then.
- Was the 07:30–20:00 window ever applied by the system (its day results through 1405/07/20 didn't), and since when?
- Partial morning leave: the DayDetail mockup shows a 09:50–10:20 leave. That contradicts the
  "08:00 to first_in only" rule above, and the rule wins: a leave that starts before first_in but not at
  08:00 is `InvalidLeave`. (Mid-day leaves, wholly inside the day, are clipped to their gap; see above.)
- Policy per year: 1404 credited any arrival before 10:00 as 08:00 and charged an early exit only `17:00 − out`;
  1405 matches the rules above. `policy.toml` probably needs a rule set per year.
- 14 "waived" days in 1405 (04/21, 04/24, 04/31, 05/03, 05/07, 05/17–19, 06/22, 06/23, 06/25, 06/28, 06/30, 07/19):
  the system charged no deficit whatever the times. Not in the work calendar. Ask HR; don't model until known.
- The system reports deficit and overtime **gross** per day (never netted); `rules` nets them. Deficit − overtime
  equals our result on every comparable 1405 day (109 of 109: work days with punches, not a daily leave or a
  waived day); `app-core/tests/system_results.rs` fails if one stops matching. 1404 doesn't (other rule set).
  Whether payroll nets them across a period is unknown.
- Core-hour doubling (`L`, `E`) has no 1405 example in the real data to check against.

Answered by the office capture (1405/07/25, details in `docs/elmosanat-real-api.md`):

- Full-day leave costs **9:00** of quota (`daily_leave = 9:00` is right).
- Holidays come from the server's work calendar («تقویم کاری», `ElmoProvider::work_calendar`), one row per day,
  not from a user-edited list. But HR enters them as the year goes (read in Mehr 1405, none marked after
  Shahrivar), so the built-in list (`domain::holidays`: solar ones every year, lunar ones for 1404–1406, 1406
  predicted) names them and fills in after the last holiday the calendar has (`app_core::build::holidays`). The
  calendar also has closures no list has (1405/04/13–16); `provider-elmosanat/tests/pages.rs` checks the two agree.
- Evening hourly leave exists in the system (1404/05/13: leave 14:40–17:00, no deficit).
- Overlapping punch pairs are merged (union of intervals), not summed (1405/05/20). Implemented in `rules`.
- Sick leave (استعلاجی) is whole days, like a daily leave (result 0), that use no quota: `LeaveKind::Sick`.

Decided by the user (1405/07/29):

- Pending (unapproved) punches and leaves count everywhere, exactly like approved ones: totals, charts, Today.
  Only a supervisor's approval is missing, so the UI marks them (a half-filled disc on the desktop, yellow on the
  phone) but never calls them provisional or excluded. `Rejected` (and «برگشت خورده», mapped to it) stays out.

## Product rules in effect

The rules the dated decisions left behind. Each one's reason, and everything about a single screen, is in
**`docs/decisions.md`**: read the entries on a feature there before changing it, and add new decisions there.

Counting:
- Whole-day leaves (daily, sick, women's, unpaid) make the day's result 0. Only the daily one uses quota (9:00). The caps
  (`women_days_per_period`, per the user's period; `sick_days_per_year`; `hourly_leave_max`) only warn, never refuse.
- A telework mission's hours are presence, with the same formula as punches. Its times cover a lone punch inside it.
- `fixed_shortage_double` (on by default; off is the system's own 1405 scoring): a day that passes the fixed hours owes
  its fixed-day shortage twice (`required - worked + doubled`), with `L`/`E` not taken off on top. In 10:03, out 17:00 = 4:06.
- Two identical hourly leaves count once and raise `DuplicateLeave`.
- «کارکرد» decides whether an approved punch or leave stands on a day the system has calculated; the archives give a
  leave its kind and hours.
- The rules are edited in Settings and stored as the difference from `policy.toml`, checked by `app_core::policy::validate`.

Excel:
- The export has one sheet for each of the user's periods (`period_start_day`), named after it, never one for each Jalali month;
  a range no longer than a period is one sheet whatever it touches, named by its days when it crosses two. An exported file reads back, older ones too (`io/tests/excel.rs`).
- The import finds its header under a title and over two rows, skips totals, and shows what it couldn't read as it is in
  the file (`ImportRowDto::unread`).

Requests and noted times:
- Everything goes through the confirm dialog, «ثبت سریع» and the Excel import included; they fill only what is missing, never
  double a punch or touch an approved one or the device's own. Never send a write twice.
- An edit is the system's own where it has one (`can_modify`: leaves and missions on the new system). Else the new request
  goes first and the old one is withdrawn only once the new one is in.
- A time can be noted for any day up to today, not later than now; the Excel import notes only today and remote days. A
  request may name a time later today; a day still to come is refused where the batch is strict.
- The new system allows one session per user. `close_other_session` (on by default) ends the other one without asking.

Apps:
- The disclaimer is a gate: until it is accepted nothing syncs, notes, notifies or sends. Its text is the user's own, word for
  word; bump `DISCLAIMER_REVISION` only when its wording changes.
- «مزاحم نشو» holds back the apps' own notifications. The answer to the user's own action still shows.
- The problems' count is red while one is `IssueKind::critical`, else yellow. Screens name the missing side («ورود ثبت نشده» /
  «خروج ثبت نشده»); a punch the system recorded the wrong way is shown, never flipped.
- The QR sign-in: the code never holds the password; one phone per code, for 120 s, on the same network. Never log the code,
  its link or its key.
- The linked phone and desktop keep the same notes over the LAN (`app-core`'s `links`; `docs/superpowers/specs/2026-12-29-lan-sync-design.md`):
  the day's note, days left out of the balance, noted times, single remote or office days; nothing the system has. The desktop listens only
  while a phone is linked. Whatever writes one of these stamps it (`store::kept`; `touch_remote` for the config's dates), or
  the other device's older value wins. A link's key is with the password, never in a log, the config or the database.
- Nothing installs an update without the user's press.
- Skins never touch the status colors and use no brand's logo, font, character or asset; no game's sound is bundled.
- Every UI change gets animations. Copy is informal «تو» (the disclaimer aside), never literary.

Public repos:
- No employer, server address, colleague or personal contact anywhere; the only organization named is Elm-o-Sanat. Addresses
  come from the build's secrets, and examples use `es.example.com` and `10.0.0.x`. The fixtures' names, ids and times are made up;
  the real pages are kept off every repo (`SHENAVAR_REAL_FIXTURES`).

## Provider strategy

Two systems, one trait. `provider::AttendanceSystem` (punches, leaves, requests, plus the day results, work calendar,
leave balance, profile, overtime archive, withdraw and period report) is implemented by `ElmoProvider` (the WebForms
site) and `provider_es::EsProvider` (the new JSON one); `app-core` holds an `Arc<dyn AttendanceSystem>` and never names
an adapter. Config `system = "auto" | "elmo" | "es"` (default `auto`, and nothing in the UI sets it: the user asked
1405/08/26 that the app find the system itself). A name settles it (`es.`/`eslic.` is the new one); any other
address (the old site's too) is asked once (the new system's app serves `config.json`; only a yes is kept), at login and at startup
(`app_core::settle_system`). `Capabilities` says what a system can't do, and the UI says so: the new system files manual
punches, leaves and telework missions (no overtime permits, editing or withdrawing yet; its leave kinds are its own, `StatusDto::leave_types`,
and the overtime chip hides while `StatusDto::can_overtime` is false), and since it can't withdraw
(`StatusDto::can_withdraw` false) the send dialog refuses any batch that withdraws, so nothing can *replace* a request
(an edit files the new one and then withdraws the old: with no withdrawing both would stay). `provider-es` finds a
filed request by diffing the archive's ids (the answer has none), never sends a write twice, and reads the archive's open
requests into `punches()`. The sections below describe
the old system unless they say otherwise; the new one is in `docs/elmosanat-es-api.md`.

The real server (its address is in no file here: a build takes `SHENAVAR_DEFAULT_SERVER`) is only reachable from the office. It is an ASP.NET
**WebForms** site, not a JSON API: every read is "GET the page, post its form back with the View/Search button
as `__EVENTTARGET`", and the answer is HTML with Persian digits. Login asks
`Handlers/SecurityManager.ashx` for the encoding, then posts the password XOR-encoded or SHA-256-hashed.
Requests that get no answer are sent again (`ElmoProvider::with_retries`, 2 more by default, 1 s then 2 s): reads
on a network error or a 502–504, the Submit post only when the connection never opened, so nothing is filed twice.
The session is the `ASP.NET_SessionId` cookie; a 302 to `/eosLogin.aspx` means it expired, and a GET of
`/eosLogin.aspx` ends it (never request the login page with a session you want to keep). The server omits its
TLS intermediate; the client bundles it in `provider-elmosanat/certs/`. On Android both providers check against
Mozilla's roots built in (`webpki-root-certs`, plus that intermediate; `client_with`'s `bundled_roots`): the system's
verifier there needs a JNI setup the phone app doesn't do, and panicked at the first handshake without it (the phone's
login, 1405/09/21). Verification stays on unless the user turns
on Settings' «پذیرفتن گواهی بدون بررسی» (config `accept_invalid_certs`, off by default; every screen warns while on).
Never turn it on in code, tests or defaults.
Device punches show up with a delay, not the same day. Meanwhile the user notes today's in/out (Today, or the
tray), and a past day's (from its Day panel): stored in `noted_punches`, local only, never sent, cleared by
logout. A day counts a noted time if it is up to today and the system has no (non-rejected) punch of that kind:
a system punch wins, a note fills only the missing side (`app_core::build::Inputs::counted`); on today a note
doesn't mix with system punches. Remote days noted
but missing in the system are a `RemoteNotEntered` issue, and a notification once the system is reachable.
Any other work day's noted time the system has no (non-rejected) punch of that kind for is a `NotedNotEntered` issue, a
warning only (yellow): a past day's, or today's once the departure is noted.
The server remembers the last query per session, so always post explicit inputs; never trust what a GET shows.

Two layers of fakes:

- `MockProvider` (in-process, loads `fixtures/*.json`): fast unit tests for `sync`, `store`, `rules` wiring.
- `mock-elmosanat` (real HTTP on `127.0.0.1:8787`): the app and `provider-elmosanat`
  run against it exactly as they will against production. Point `base_url` at it in dev.

### mock-elmosanat

Run: `cargo run -p mock-elmosanat -- --mode sim` (or `--mode replay --fixtures fixtures/elmosanat-html`).

- **sim mode** (stateful), pages rendered by `provider_elmosanat::render` in the real layout:
  - login page, `SecurityManager.ashx` and the encoded-password check (`late` and `multi` use SHA-256,
    the rest XOR); the session cookie expires after a configurable time; GET of the login page ends it
  - seeded personas for one month (Mehr 1405): punctual, late-comer, early-leaver,
    missing punch, telework Tuesdays, multiple pairs per day, hourly leaves morning and evening
  - leave and manual-punch requests start `Pending` and move to `Approved` or `Rejected`
  - the punch report, both archives (per status filter), daily results (the system's 1405 scoring),
    work calendar and leave balance
  - admin endpoints, dev only: `POST /__admin/approve/{id}`, `POST /__admin/reject/{id}`,
    `POST /__admin/clock` (fake "now"), `POST /__admin/reset`, `POST /__admin/expire-sessions`
  - fault injection via flags: `--latency-ms`, `--fail-rate`, expired session (302 to login),
    500s, malformed page (no grid), and (admin only) `unavailable_next`: the next N pages answer 503. The app must
    handle each without crashing or losing cached data.
- **replay mode**: serves the real pages in `fixtures/elmosanat-html/` via `index.json`, matched by
  path + method + `__EVENTTARGET` (+ inputs). Any login succeeds; app pages need the replay session.
- All page paths, form fields, grid ids, cell positions and labels live in one module:
  `crates/provider-elmosanat/src/wire.rs`. The mock imports it and renders with `render.rs`, so client and fake
  can't drift (and the client doesn't depend on axum). `render` round-trip tests keep the readers and the
  renderer in step; `tests/pages.rs` keeps the readers on the real captured pages. When the server changes,
  capture the page, add it to `fixtures/elmosanat-html/`, and fix `wire`/`pages` against it.
- Personas (`punctual late early missing telework multi leaves`, password `demo`) live in
  `mock-elmosanat/src/personas.rs`; `fixtures/mehr-1405/*.json` are generated from them with
  `cargo run -p mock-elmosanat -- --dump-fixtures fixtures/mehr-1405` (a test fails if they drift).
- Fake "now" defaults to 19 Mehr 1405 14:12 (`--now`, or `POST /__admin/clock`); punches after it are hidden.
- Faults can also be switched at runtime: `POST /__admin/faults {"mode":"malformed","latency_ms":0,"fail_rate":0}`.

### Contract tests

One read-only suite in `provider-elmosanat/tests/contract.rs` runs against whatever
`ELMO_BASE_URL` points to. `make ci` and the release workflow run it against the mock server (sim, and replay
with the fixtures). At the office, run it manually against the real server to catch drift. It only presses View/Search and the grids' pager: it never submits
requests to the real server and never tries a wrong password. Never hit the real server from CI.
It passed against the real server on 1405/08/11 (all 7 tests; paging read 130 approved and 23 open requests in a year).
The server's answer to a submit carries no request id (`docs/elmosanat-real-api.md`), so `submit`
judges success by finding the new request in the archive, which is paged at 20 rows (every page is read). It never files a request twice (an identical pending one
is returned instead), and when the request can't be found after sending it is `Unconfirmed` (look in the system
before retrying), never "refused". Each answer page is kept sanitized in `<data dir>/answers/` (outside the logs,
so reports never carry it). The overtime archive was captured empty, so
its cells are found by header label; the contract suite reads it.

Beyond the `AttendanceProvider` trait (`crates/provider`), `ElmoProvider` also reads `day_work` (the system's own daily result, for cross-checking
`rules`), `work_calendar` (holidays), `leave_balance` and `home` (the profile page: name, personnel number, birth
date, «قسمت», «گروه کاری», and the colleagues it greets on their birthday that day). The profile is cached in
`sync_state` (cleared by logout); birthdays count only on the day they were read, and each colleague's is remembered
there (`seen_birthdays`) to remind ahead the next time. The identity fields on that
page (national code, …) are never read.

## Hard rules

- Every user-visible change gets a line in the app's `CHANGELOG.md` (Persian, under «نسخه بعد»; each app
  shows it on its «تغییرات» screen): a change here that either app shows goes into that app's.

- A text the apps show goes into the catalog (`text/*.toml`), never into code as a literal
  (`crates/text-gen/tests/no_persian.rs` checks). A word the import looks for in a file's headers stays in `io/src/table.rs`.
- Persian spelling and the one word for each thing (1405/10/05, in `docs/decisions.md`): «ه‌ی» for the ezafe after a silent ه,
  سرپرست, شبکه‌ی اداره, توسعه‌دهنده, «بررسی و ارسال», ویجت, استعلاجی بانوان, حذف (a request); no «من»/«ما» in a message
- Never store passwords, cookies or tokens in SQLite, config files, logs or fixtures.
- Never auto-register punches. The app reads data and submits only requests the system itself offers (manual
  in/out, hourly/daily/sick leave, overtime permit, and on the new system a telework mission), and only from each
  app's confirm dialog (the desktop's `ui/src/send.rs`, the phone's `lib/ui/send.dart`),
  which lists each request and the server it goes to. Never from the poll loop, the tray, a widget or a notification.
- IPC DTOs are versioned: add fields, never rename or remove outside a major version.
- Migrations are forward-only; back up the DB file before running them.
- All time math in integer minutes (`Minutes(i32)`), never floats. Display in Persian digits only at the UI edge.
- Every number shown in the UI must be traceable to its inputs (the day breakdown view shows the formula terms).
- Status colors are shared by every screen (use semantic names, not hex): approved green, pending a
  half-filled disc without a hue (the desktop, 1405/10/08: yellow is leave's; the phone still yellow), rejected red,
  missing = dashed gray, leave yellow (since 1405/08/19; pending on a timeline is striped),
  holiday gray, telework sky blue, deficit and core-hour deficit red (orange only for a warning), today in the accent (blue unless the user
  picks another, 1405/08/23), timeline presence blue.
  Font: Vazirmatn.

## Commands

- `make help` (all tasks), `make ci` (fmt, clippy, tests, contract vs mock). There is no CI on push: run it
  before committing; each app's `make ci` and release workflow run it too
- `make mock` / `cargo run -p mock-elmosanat -- --mode sim` (dev server on 127.0.0.1:8787)
- `make mock-replay` / `cargo run -p mock-elmosanat -- --mode replay --fixtures fixtures/elmosanat-html`
- `make mock-es` / `cargo run -p mock-elmosanat -- --mode es-replay --fixtures fixtures/elmosanat-es-json` (the new
  system; the app finds it by itself from the address, any user and password log in, `wrong` is refused and
  `taken` says another session is open)
- `ELMO_BASE_URL=http://127.0.0.1:8787 cargo test -p provider-elmosanat --test contract`
- At the office (fish; the password is read hidden, never typed on the command line):
  `read -s -x -P 'Password: ' ELMO_PASS; env ELMO_BASE_URL=<the old system's address> ELMO_USER=<personnel no> cargo test -p provider-elmosanat --test contract -- --nocapture --test-threads=1; set -e ELMO_PASS`
- `python3 -I scripts/office-check.py` (office-only login smoke test)
- The repo uses git's SHA-256 object format, like both apps (a SHA-256 superproject can't record a SHA-1
  submodule). Its version (`[workspace.package]`) is what the apps' «درباره» call the core's version.
