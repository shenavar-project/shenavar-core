# Decisions

The dated log of what the user asked for and decided, and what Claude proposed, moved word for word out of `CLAUDE.md`
(1405/10/01). `CLAUDE.md` holds the rules in effect; this says why, and what was asked. Read the entries on a
screen or a feature before changing it (search for its Persian name, its config key or its module). A later entry wins
over an earlier one; "not yet confirmed" proposals may be changed freely. New decisions are added here, at the end of
the decided ones, and any rule they set goes into `CLAUDE.md` too. Paths under `app/` and `ui/` are the desktop repo's;
`lib/` and `android/`, the phone's.

Decided by the user (1405/08/06):

- A past work day with no punches costs 9:00, as the system charges it (a tester's Mehr: 6 empty days, system
  −41:50, Shenavar +12:10 while they were left out). See the rule above.
- Closing the window hides Shenavar to the tray (Settings «با بستن پنجره», config `close_to_tray`, on by default);
  the tray's «خروج از برنامه» quits. Running it again shows the window, for desktops that hide tray icons.

Decided by the user (1405/08/13):

- Excel import (Reports screen, `io::table`) turns rows into **noted times**, never anything else: only where they
  could be noted by hand (today, or a remote day up to today, within the synced range, with no system punch for it).
  A row marked دورکاری on an office weekday adds its date to `remote_dates`. Every other row is shown with the reason
  and skipped (`dto::ImportCheck`). Nothing is sent; remote days go to the system from the Day panel as before.
- Day details open beside a compact calendar (the artboard's split view), not as a separate page.

Decided by the user (1405/08/16):

- The Excel import can also **send** its rows, as manual punch requests (bulk entry and exit), besides noting them.
  Each time goes only where the system has no approved or pending punch of that kind that day (fill what is
  missing, never double one), on work days up to today (today's times may be still to come, 1405/09/18) within the synced range (`app_core::build::import_rows`,
  `ImportRowDto::send`). They leave only through the confirm dialog, like every request. Never over an approved
  punch (a request can't change it) or the device's own; the same request already waiting isn't sent again; one
  waiting at another time is replaced as an edit (the new request, then the old one withdrawn once it is in; since
  1405/08/19). The description is sent only when the user ticks «فرستادن توضیح به سامانه» (off by default).
- Editing and withdrawing pending requests: built on the row-click pages captured 1405/08/16
  (`ElmoProvider::withdraw`: find it among the open requests, click its row, press «حذف برگه» only if the
  selected row and details panel show that request, never resend it, then re-read the archive). An edit
  files the new request first and withdraws the old one only once the new one is in (`send::Batch::after`).
  Withdrawals go only through the confirm dialog, like every request. The delete's answer page is still
  uncaptured (the adapter keeps it in `<data dir>/answers/`); overtime permits can't be withdrawn yet.
- Every day off is gray in the calendar, a holiday too (its dot and name tell it apart).

Decided by the user (1405/08/19):

- A blue "quick input" button in Problems and the calendar: Shenavar fills a period's missing in/out times and
  prepares them as requests. The period's balance must not end in deficit, and no proposed day may cost the
  core-hour penalty (no entry after the core start, no exit before the core end); the default entry and exit are
  configurable (config `quick_entry`/`quick_exit`, Settings → محاسبه و دورکاری). Built as «ثبت سریع»:
  `app_core::build::quick_fill`, `QuickFillDto`; it proposes only what a day lacks (no punches → entry and exit, a
  lone entry → its exit, a lone exit → its entry, a remote day noted but not in the system → its noted times, with an
  exit if only its entry was noted). Not `rules` guessing a punch: the user sees, edits and sends every one.
- The submission page (the confirm dialog) can be edited before sending (e.g. a day made a full-day leave), and
  shows a day's entry and exit in one row. Built in `send.rs`: change a time, make the day a daily leave (when both
  times are new), leave it out; each change re-checked by `preview_requests` (`build::preview_requests`: each
  request's check, each day's result, each period's balance before/after). What goes is the flat list the rows make
  at «ارسال» (`send::Plan`); «ارسال دوباره» resends only what never reached the system, from that same plan.
  Batches whose waits the rows can't show stay one row, as given. The Excel import's sending opens the same dialog.
- The simulator screen is removed (archived): its hours and timeline are in Help («امتحان کن»,
  `pages::simulator::Playground`); `/simulator` redirects there.
- Colleagues' birthdays are reminded a week ahead, configurable (config `birthday_days_before`, 0–30), and the
  user's own birthday is reminded too (config `notify_own_birthday`).
- Day details: presence (white in dark mode before) is blue, leave is yellow. The calendar no longer shows «در انتظار
  تأیید» (pending days count like approved ones). Checkboxes use the artboards' element.

Decided by the user (1405/08/20):

- The Excel export asks where to save (the system's save dialog, in Downloads, with the name to change; closing it
  saves nothing) and no longer opens the folder afterwards. The Excel import opens the system's file dialog showing
  only Excel files (xlsx, xlsm, xls, xlsb, ods). Both are asked from Rust (`app::commands`, `tauri-plugin-dialog`).
- Settings' «شروع دوره» is three choices (ماه شمسی, دوره سامانه, روز دیگر with a day field), not a select.
- The sidebar's «اکسل» is «گزارشات و اکسل ها» (the screen's title too). It also saves the system's own report of a pay
  period, the print-out «کارکرد دوره‌ای» opens (`ElmoProvider::period_report`, PDF or Word, through the save dialog;
  `docs/elmosanat-real-api.md`). The system has it only for its pay periods (21 → 20), so the card names a system
  period by the month it ends in, not the user's `period_start_day`.
- The window: entries before 07:30 and exits after 20:00 don't count, even in the balance; the minutes outside are cut
  (the punch stays and the day stays complete), for every day, past ones included (rule above).
- The rules are configurable in Settings («قوانین», `RulesTab`): overrides in `config.toml [policy]` over `policy.toml`,
  only what differs, each with «بازگشت به پیش‌فرض»; checked on save (`app_core::policy::validate`: times in order,
  `count_from ≤ float_start ≤ core_start ≤ core_end ≤ float_end ≤ count_until`). Replaces "Settings don't edit the rules".
- The women's day off («استعلاجی خانم ها», the leave form's type 4, `LeaveKind::Women`, `Request::WomenLeave`): a
  whole-day leave like sick leave (result 0, no quota), one a period (`policy.women_days_per_period`), for users who turn
  it on (config `women_day`); reminded once near a period's end without one (`AppCore::women_day_reminder`). Its form
  after choosing type 4 and its archive row are uncaptured (`TODO.md`).
- Sick leave (استعلاجی) at most 3 work days a Jalali year (`policy.sick_days_per_year`). Both limits only warn
  (`ImportCheck::WomenDayTaken` / `SickDaysUsed` in the confirm dialog), never refuse: the system's approval decides.
  The year's leave archive is read once a day for the count (`Store::replace_leaves`).
- A manual time zone (config `utc_offset_minutes`, Settings → ظاهر و شروع): a fixed UTC offset, since Iran has no DST.
- Sending in the background: while the confirm dialog sends, «ادامه در پس‌زمینه» puts the sheet away (it stays
  mounted, so the sending goes on) and a pill at the foot of the window shows the progress, then the result; a native
  notification when the window isn't in view (`notify_send_done`, results only). Requests still go only from that dialog.
- The Excel import: a workbook with several sheets asks which (chips, nothing read before), the bytes stay in the app
  (`PickedFileDto::token`), the preview shows every row that acts and at most 300 others (`build::shown_import_rows`),
  and the table opens 200 rows at a time (a big sheet froze the window).
- Always add animations to UI changes (entrance, state change, loading).

Decided by the user (1405/08/23; Claude's proposals of 1405/08/20, confirmed):

- The women's day is counted per the user's period (`period_start_day`), and a sick or women's day only on work days.
- «ثبت سریع» stays inside the window: entries from 07:30 (was 07:00).

Decided by the user (1405/08/26):

- The new Elm-o-Sanat is supported **beside** the old one (`provider-es`; the old adapter stays). First slice read-only:
  filing, editing and withdrawing requests wait until the user files a real request there and its archive row and the
  answer are captured (the archives were empty on every capture). Specs: `docs/superpowers/specs/2026-11-17-…`.
  The user filed one entry request there on 1405/08/27 while it was recorded (`docs/elmosanat-es-api.md`, Write paths;
  `fixtures/elmosanat-es-json/write/`): filing is now specified and can be built; editing and withdrawing still wait for
  their own capture.
- Approved punches and leaves are read from «کارکرد» (the daily results), not from the request archives: an admin may
  change or remove an invalid request. A request the archive calls approved that «کارکرد» lacks should show with a
  warning, only for days the system has calculated (it calculates late: 4 of period 8's 30 days three days after it
  ended). Not built: it needs archive rows, which don't exist yet.
- Gap rule, both systems: a gap between two pairs of `policy.gap_free` (0:05) or less counts as presence
  (`DayBreakdown::bridged`), a longer one is deducted in full. Leaving the office and coming back is punched.
- «تراز» left the sidebar: every screen's toolbar has Excel and Balance as icons beside report and sync (the calendar's
  and Balance's own Balance icon opens the period shown, `/balance/:y/:m`), and Balance shows «میانگین ورود» and
  «میانگین خروج»; the login page has an animated backdrop. (An earlier line here kept the leave-type buttons and native
  selects "as they were"; the user reversed it later the same day, see the next block.)
- Skins («سبک» in Settings → ظاهر, `data-skin`, `app::set_skin`): پیش‌فرض, «غروب نئونی» (a GTA VI-style neon sunset) and
  «ویندوز ۹۸» (silver bevels, teal desktop, navy title bar). Colors and shapes only: status colors never change, and no
  asset, logo or font of the game or Microsoft is used.

Decided by the user (1405/08/26, later that day; supersedes the line above about leave-type buttons and native selects):

- Every drop-down is one component, `ui::fields::Select` (a pop-up button: the choice and a chevron, a list that opens
  with a spring, a drawn check on the chosen row, an optional hint under each label; arrows, Home/End, type-ahead, Esc,
  Tab; flips above near the window's foot). It replaced the five native selects (Settings' four reminders, the Excel
  import's column picker). The `.seg` choices (e.g. «شروع دوره») stay segs.
- The whole-day leaves are **one** chip, «مرخصی روزانه», on Requests (and one link in the Day panel), with a «نوع مرخصی»
  drop-down: استحقاقی (the system's type 2), استعلاجی (3), استعلاجی خانم‌ها (4, only while the women's day is on or
  when editing one). Hourly leave and overtime keep their own chips (they ask for times). `leaves::Kind` still has six
  variants; only the rendering folds. `?kind=daily|sick|women` still works. "One-day off" was read as the whole-day kinds;
  if hourly was meant too, it is one more option in the same drop-down.
- An «i» button in every toolbar (and on the login page) opens a short note on the screen (`ui::info`, F1 too); a dot
  on it says the note hasn't been read. The note's text is written from this file's rules; change a rule, change its note.
- A design and copy review (apple-design, ux-writing) was asked for with "surprise me"; its findings are fixed in
  `docs/superpowers/specs/2026-11-17-dropdowns-leave-merge-info-copy-design.md`.

Decided by the user (1405/08/27):

- The winter skin's snow moves, and the fall skin gets leaves that move too (asked as "movable snow" and "movable
  leaves"). Built as `season::SeasonFx`, `.sfx` in `ui/style.css`.
- A button to turn the animations off in the fall and winter skins, and an Xmas skin («it would be lovely»).
- A default reason on manual punch requests, configurable in Settings (asked after the new system refused a request with an
  empty «علت درخواست», 1405/08/27).
- When the new system says the user is signed in elsewhere (it allows one session per user), whether at login or when the
  session ended and Shenavar logs in again by itself, **close that other session and carry on, no matter what, no asking**
  (asked after a request failed that way). Reverses «ask before ending it». It is `config.close_other_session`, on by
  default, with a switch in Settings → همگام‌سازی («بستن نشست دیگر»); off brings the question back at login and stops a
  background sign-in. Consequence: the browser's session ends whenever Shenavar signs in, so the two fight if both are used.

Decided by the user (1405/08/23):

- For whom the women's day applies (Settings' switch; the profile's gender is never read): a lotus popup
  (`ui::lotus`) that blooms when the women's day is turned on, and reminds near a period's end while it is still to
  take (`AppCore::women_day_due`: the reminder's conditions, nothing marked), with a button to the leave form. It
  offers the app's colors (pink or purple, asked).
- The app's color can be changed (pink, purple; `data-accent`, `app::set_accent`, localStorage like the theme). It
  changes the accent (buttons, links, today, selection); status colors never change. This replaces "today accent
  blue" with "today in the accent" (blue unless another is picked).
- Core-hour doubling can be turned off in «قوانین» (policy `core_double`, default on).
- The Excel import must not break the window with a big file (checked again: a sheet repeating each synced day sent
  every row back; capped, and a stray far column is no longer read).
- An easter egg: ↑ ↑ ↓ ↓ ← → ← → opens a secret room (`ui::secret`) to change the colors and the notification sound
  (built-in ones or the user's own file; config `sound`, `custom_sound`).
- Requests' manual entries and exits: rows striped, searchable, a better design (`leaves::PunchList`).

Decided by the user (1405/08/30):

- Shenavar's own right-click menu inside the window, in place of the webview's (asked "add other options into right click
  instead of the current implementation"; asked back, the window was meant, not the tray), with all four groups offered:
  screen shortcuts, a calendar day's actions, noting today's time, copy and paste. Built as `ui::ctxmenu`.
- "What's new" slides after an update, and a welcome on a first install, like Telegram's first screens: hand-picked
  highlights (3–5 a version) with a small live "try it" each, not generated from the changelog. Spec:
  `docs/superpowers/specs/2026-11-21-whats-new-tour-design.md`. Built as `ui::tour` (config `tour_seen`).
- On the user's birthday a celebration ("a very cool animation" saying happy birthday); on a colleague's birthday a card
  with a ready greeting signed with the user's name and «کپی پیام», to paste wherever they chat (Shenavar can't message
  colleagues: the system has no messaging and their chat accounts are unknown). Spec:
  `docs/superpowers/specs/2026-11-21-birthday-celebration-design.md`; built as `ui::party`.
- A Settings switch for the colleagues' birthday pop-up (asked): «کارت تولد همکاران» (config `birthday_popup`, on by default,
  Settings → اعلان و صدا → تولد). Off, the card doesn't open by itself; Today's birthday line still opens it.

Decided by the user (1405/09/07):

- The leave menus follow the connected system ("the type of the days-off is different in the new and old system … we have
  different types of requests in new system. So fix all of them"): the new system's own six kinds (استحقاقی ساعتی, استحقاقی
  روزانه, استعلاجی با حقوق, بانوان, استعلاجی بدون حقوق, بدون حقوق), read from its leave form's list
  (`AttendanceSystem::leave_types`, `StatusDto::leave_types`), the old system's four as before. Each sync's list is kept
  in the store (`Store::leave_types`, cleared at logout) and offered until a sync answers again: a restart away from the
  system (an update, off the office network) once offered no leave at all, since the new system's empty list means "none
  set up" (report 1405/09/24). Before the system ever listed them, the old system's four, not `leave_types_listed`.
- **Leaves are filed on the new system** (asked back, "build leave filing"), from the «+» → مرخصی form's body as the site's
  code builds it (`provider_es::map::add_vacation_body`), never watched being sent: the user's first real leave is its test,
  as with `AddIo`. Found again in the leave archive by its ids; pending leaves from that archive count (its row shape is
  still unseen, read leniently: `json::LeaveRow`). Spec: `docs/superpowers/specs/2026-11-28-es-leave-types-and-filing-design.md`.
- Fixed the same day: Help's logo is the app's icon (as About's); a drop-down inside the calendar's day panel was cut off by
  the panel (now every `fields::Select` list floats in the top layer); the snow and leaves stopped after a skin change.

Decided by the user (1405/09/07, later that day):

- A remote day can go to the new system as a **mission** («ماموریت», its kind «دورکاری») instead of its entry and exit
  requests ("in the new system we have two options for remote work … submit in/out request, … submit mission"): configurable
  in Settings (config `remote_as_mission`, «ثبت روز دورکاری»: ورود و خروج / ماموریت), and a switch before sending
  («ارسال دورکاری به‌صورت ماموریت» in the send dialog). `Request::Mission`, filed by `provider_es` (`RegisterMission/AddMission`,
  the form's body from the site's code, never watched being sent: the first real one is its test), found again in the
  mission archive; `Capabilities::mission`, `StatusDto::can_mission` (the old system has no mission form). Spec:
  `docs/superpowers/specs/2026-11-28-es-telework-mission-design.md`.
- Icons: Settings is a gear (it was a sun-like dial), the background-send pill shows an eye instead of «دیدن».

Decided by the user (1405/09/08; asked while they were at home, away from the new system):

- Unpaid leave owes nothing: the day's result is 0, no quota, no cap (Claude's proposal of 1405/09/07, confirmed).
- A mission's hours are presence, with the same formula as punches: core-hour lateness doubled, the 07:30–20:00 window
  (Claude's proposal of 1405/09/07, confirmed). Whether the system counts it the same is still to see on an approved one.
- "Click on the day-off, the drop-down doesn't work" was the Day panel's «مرخصی» list, fixed 1405/09/07.
- What could be done from home of the 1405/09/07 list was built (spec
  `docs/superpowers/specs/2026-11-29-es-overtime-profile-occasion-design.md`): the new system's overtime archive on
  Requests, the profile's details, and today's occasion on Today. The rest waits for the office (`TODO.md`).

Decided by the user (1405/09/11):

- Color and theme are one row in Settings → ظاهر (رنگ و تم), and the app's color is picked nowhere else: the secret
  room keeps only the sound, the lotus popup only its reminder. Skins grew «پینک اسپارکل» (`data-skin="sparkle"`,
  the sparkle layer in pink; a moving skin, so the motion switch covers it) and «کروم هارتز»
  (`data-skin="chromehearts"`: brushed steel by day, black by night, chrome hearts drawn from the sparkles' layer
  plus a sheen sliding over `.win::before`; moving too, so the switch covers it). Shapes only: the heart is our own
  mask, no logo, wordmark or font of the brand.
- Rules: `policy.toml`'s `fixed_shortage_double` (Settings → قوانین, **on by default**, asked 1405/09/11; off gives the system's own 1405 scoring) doubles the fixed
  day's shortage when the day passes the fixed hours (in 10:03, out 17:00 = 4:06, not 2:06); `L`/`E` are not taken off
  on top, and `DayBreakdown::doubled` is that `deficit` (`required - worked + doubled`). What doubles is the fixed day,
  so leaving later makes up only a minute per minute: out at 17:05 owes 4:05 and out at 19:05 still 2:05 (asked
  1405/09/11). The request form drops the day's timeline for whole-day kinds (a daily leave has no hours to see on it).
- The new system can file one leave twice when a submission hiccups: `compute_day` counts identical hourly leaves
  once, and `evaluate_month` raises `IssueKind::DuplicateLeave`, so Problems warns and one request can be withdrawn
  (asked 1405/09/11).
- Requests is two screens: «درخواست تازه» (`/requests`: the form and the queue) and «درخواست‌های من»
  (`/requests/list`: the period's requests, moved off the form), each with a toolbar icon for the other. The form's
  second button «افزودن به صف» keeps a request in `Ctx::queue` (window memory, not the disk) so day offs, manual
  punches and the rest go together with «ارسال صف»; the queue empties when that batch starts sending, not when its
  dialog opens, so a canceled send keeps it. An edit can't be queued (it stands in for a pending request).
- Editing a request on the new system uses the system's own edit for leaves and missions (`RequestDto::Edit`,
  `StatusDto::can_modify`): one request changed where it is. Filing a second one for the same days is what the system
  refuses while the first waits, which is why the edit appeared not to work. Punches still go as a new request and
  then the old one withdrawn.
- The color is no setting of its own: Settings → ظاهر has no color row (the row is «تم» alone: خودکار/روشن/تیره),
  and a skin brings its accent. `app::ACCENTS`, `set_accent`, `apply_saved_accent`, `data-accent`, `Ctx::accent`,
  `look::AccentSwatches` and the swatch CSS are gone (a saved accent from before no longer applies). Three simple
  color skins joined the list: «نیلوفری» (`data-skin="lotus"`), «بنفش» (`"violet"`) and «سبز ساده» (`"green"`):
  the default glass with that accent and a tint of page and glass, light and dark, nothing else.

Decided by the user (1405/09/14):

- Times can be noted for any day up to today, not only today and remote days: the device's punches arrive late and a
  past day's missing punch is written down from its Day panel. A system punch of the same kind wins; a note fills only
  the missing side (`note_readonly` means the system already has both in and out). On today, a note doesn't mix with
  system punches. The Excel import keeps its narrower rule (today or a remote day only).
- «پینک اسپارکل»'s sparkles were invisible (pale pink dots on a pale page): each is now a hot-pink four-point star with
  a white core and a soft halo, bigger and brighter. «کروم هارتز» got bigger, brighter chrome hearts and crosses, a
  sharper chrome gradient, brushed steel by day and black leather by night, and a black leather sidebar by day. The
  sparkle layer holds 24 pieces now; Xmas keeps its nine.

Decided by the user (1405/09/16):

- Settings has a sixth tab, «آزمایشی» (`pages::settings::Tab::Experimental`, `ui::exp`): experiments, all off by
  default, kept in this browser only (localStorage, like the skin and the motion switch) and applied at once
  (`Ctx::exp`, so the sidebar and the calendar react without a restart). Each one is a row with a switch and a line
  saying what it changes; what they hide is moved, never changed in the data.
  - «درخواست‌ها داخل تقویم» (`exp::REQUESTS`): the sidebar's «درخواست‌ها» goes; a day's panel carries the form itself
    (`leaves::RequestForm` with `compact`: no headline, no queue list, no «محور تردد» since the panel draws the day's
    timeline above it), and a calendar toolbar icon brings the period's list beside the calendar
    (`leaves::RequestsPanel`). The right-click menu's day items then open `/day/…?kind=…`
    (`ctxmenu::Target::exp_requests`) and the panel's form starts on that kind. «افزودن به صف» stays in the compact
    form; a pill at the window's foot (`send::QueuePill`, hidden on `/requests`, which lists the queue itself) opens the
    confirm dialog for the queue.
  - «مشکلات داخل تقویم» (`exp::ISSUES`): the sidebar's «مشکلات» goes; a calendar toolbar icon brings
    `issues::IssuesPanel` (the screen's own list and filter) beside the calendar.
  - «اکسل پنهان در نوار کنار» (`exp::EXCEL`): the sidebar's «گزارش‌ها و اکسل» goes; the calendar's Excel icon stays.
  - The title bar was an experiment here until 1405/09/22; it is a setting now (below).
  The `/requests`, `/requests/list` and `/issues` screens stay reachable; only the sidebar hides them.
- The calendar has a second layout, a sheet like a spreadsheet (`month::sheet`: a row per day, searched and filtered by
  status or kind), switched from its toolbar and kept in localStorage `cal_rows`.
- The day panel's sections fold (`<details>`, each remembered in localStorage `day_sec_*`), and a manual punch or a
  single-day leave still waiting can be edited or withdrawn there (a multi-day leave and a mission only from
  «درخواست‌های من», which withdraw them whole).
- A desktop widget (`ui::widget`, a second always-on-top window, `reminder::toggle_widget`): today's leave time, the
  day's progress and the period's balance; opened from the tray's «ویجت امروز», Today's toolbar or our title bar.
  Reads only.
- Copy, asked with these: informal, conversational «تو» throughout, never literary.

Decided by the user (1405/09/17; asked with the phone app's round: "a login with QR code, add a QR code feature login
with desktop app too, when I scan it with my phone, it login automatically, and make QR code look like the shenavar logo"):

- The phone signs in by scanning a QR code the desktop shows, with no typing: Settings → the account card's «گوشی» row,
  «ورود در گوشی با کد QR» (`ui::pair`, `commands::pair_start/pair_status/pair_stop`, `app_core::pairing`, `crates/pair`;
  the phone's `pair_join`, `pair_peek` are `mobile-ffi`-only methods). The code looks like the mark.
- Asked later that day ("when you press add to queue, show a notification number to of that icon that have in queue
  request too"): the requests waiting in `Ctx::queue` (`send::queued`) are a count in the accent on the sidebar's
  «درخواست‌ها» (`NavLink`'s `accent` badge) and on «درخواست‌های من»'s «درخواست تازه» icon (`.tbb-count`); under
  «درخواست‌ها داخل تقویم» the queue pill already counts. The phone does the same on its own icons.
- The phone app is versioned apart from the desktop ("the versioning is diffrent of desktop version"): its own
  pubspec version, with this repo's version shown as the core's. A report from the phone names the phone app first
  (`diagnostics::Extra::client`, `App: …` above `Core: Shenavar …`); the desktop's own reports are unchanged.

The title bar, a setting (asked 1405/09/22: "add two options, one is the default that OS handles it, the other one is
the shenavar provides, fix that too"; spec `docs/superpowers/specs/2026-12-13-public-core-titlebar-design.md`):

- Settings → the window rows → «نوار عنوان»: «سیستم» (the default) or «شناور». Config `title_bar` (`system`/`shenavar`),
  `StartupDto::own_title_bar`, `commands::set_title_bar`; a switch left on in the old experiment is moved over once
  (`titlebar::follow`). The window is created decorated (no per-OS `tauri.*.conf.json` any more) and `main` applies the
  choice before it is first shown (`commands::apply_title_bar`): undecorated on Windows and Linux for ours, macOS
  `Overlay` for ours and `Visible` for the system's (the system writes the title there). Switching applies at once.
- Ours is drawn on every screen, the login too (`/setup` is outside `Shell`; it had no bar or close button there). Its
  buttons sit on the right (`direction: ltr` on the bar), close outermost; dragging is only Tauri's
  `data-tauri-drag-region` (double-click maximizes), not a second `startDragging`.
- Hyprland (a tiling compositor) draws no title bar for «سیستم», only its border: that is the system's choice there.
  Checked on a headless Hyprland output: the login with each bar. Dragging and the buttons weren't clicked there.

Fixed 1405/09/18, from two testers' problem reports on the new system (and asked the same day):

- «کارکرد» has a leave's minutes, never its kind or its hours, so two kinds of approved leave were wrong. A whole-day
  leave there now takes its kind from the approved archive row covering the day (`map::name_whole_day_leaves`: a
  women's day showed as «روزانه» and used 9:00 of quota), and an approved hourly leave is read from the archive with its
  times (`map::approved_hourly_leaves_of`: one filed on the system's own site counted nowhere; in at 11:45 after a leave
  from 08:00 was charged 6:53). «کارکرد» still decides whether a leave stands: a day it calculated with no leave keeps
  none (an admin may have removed it), a day it hasn't calculated takes it. This refines the 1405/08/26 rule above.
- A day carries its whole-day leave's kind (`DaySummary::leave`), and the screens name it (`status::whole_day_name`:
  روزانه, استعلاجی, بانوان on the new system / استعلاجی خانم‌ها on the old, بدون حقوق), the phone too.
- A whole-day leave is Shenavar's 0 in the day panel's comparison with the system (and in a report's mismatches), not
  «شناور حساب نکرده»; a day with a pending request that differs reads «در انتظار تأیید», since the system counts it only
  once approved.
- The period defaults to the system's pay period (`period_start_day` 21, asked); a saved config keeps its own.
- A request may name a time today that hasn't come yet ("I want to put entry exit 8:00 and 17:00, the time now is 16:00,
  it doesn't allow me"): manual punches, missions and the Excel import's sending no longer refuse it (`LaterThanNow` is
  only noting's now: a noted time is one that happened). A day still to come is still `Future`. Such a pending exit counts
  like any pending punch, so Today shows the day as done once it is filed. Whether each system accepts a request ahead of
  its time is unseen; its refusal would show in the send dialog.
- Seen in the same reports, not acted on: the new system bridged no gap of 1–3 minutes (one tester's 08/30, 09/02,
  09/04), against the 5-minute `gap_free` rule above, which rested on the user's word; and it doesn't apply the
  07:30 window either. Both are the user's decisions to revisit.

Asked 1405/09/18 ("I created a private repository too: `git@github.com:shenavar-project/shenavar-releases.git` create an
updater too"; then "Create a release updater for android too, but the iphone doesn't will work"):

Decided by the user (1405/09/22, making the repos public; asked to remove every organization's name but one: "just
elm-o-sanat", then to name only their GitHub in the app's info, no personal contact, and "can we seperate the core
and use with git submodule?"):

- Three public repos: `shenavar-desktop`, `shenavar-mobile` and this one, each from one fresh commit (the old history
  kept in a local archive, never pushed). The only organization named anywhere is Elm-o-Sanat; no employer, server
  address, colleague or personal contact. The fixtures have names, ids, emails and hosts replaced; examples use `es.example.com`,
  `10.0.0.x`. The attendance times aren't real either (asked 1405/09/22, "fake them"): every time of a day moved by
  the same few minutes, the same day alike in both systems' answers, never across a rule's edge (07:30, 10:00, 16:00,
  20:00), a leave's 08:00/17:00 end kept; the systems' day figures, period totals and charts recomputed from the
  moved times by the systems' own formulas. So the parity tests hold on them. The real pages are kept off every repo;
  `SHENAVAR_REAL_FIXTURES=<folder with elmosanat-html/>` runs `system_results` on them.
- No server in the source. A build carries what it needs from the environment: `SHENAVAR_DEFAULT_SERVER` (the address
  a first run starts with; desktop `option_env!`, phone `--dart-define`) and `SHENAVAR_REPORT_EMAIL` (where a problem
  report goes). The release workflows pass them from **secrets** (a public repo's logs show variables). Without them
  the setup asks for the address and a report offers GitHub's issues and the share sheet.
- «درباره» names the developer's GitHub (`diagnostics::AUTHOR_URL`), no e-mail; «گزارش مشکل» sends by e-mail or
  «ثبت در GitHub» (`ReportVia::GitHub`, the repo's new-issue page, warned that issues are public), nothing else.
- An address the name doesn't place (the old site, an IP) is still asked at startup, but one that answered as the old
  site is noted (`old_site_at`) and not asked again there, so the window never waits on it.
- Each README is in English and Persian (`README.fa.md`), with screenshots and the Elm-o-Sanat versions Shenavar was
  built against (the new system 3.0, the old site 1400.0.1.3).

- Since the repos are public (asked 1405/09/22: "when the app going to public, there's no need to shenavar-releases
  right? revise the updater too"), each app reads its manifest from its **own repo's latest published release**, with no
  token: `releases/latest/download/latest.json` (desktop, Tauri's format) and `…/android.json` (the phone). The release
  workflow puts it into the draft (`scripts/update-manifest.py` in each app: the CHANGELOG section as the notes, a
  universal macOS build for both chips; the APK's URL, SHA-256 and size), so publishing the draft stays the gate. Only
  release builds check; a 404 (nothing published yet) is "nothing newer", not an error. The private `shenavar-releases`,
  `publish.yml` and the tokens `UPDATE_TOKEN` / `RELEASES_TOKEN` are gone. Setup and each release: the desktop repo's
  `docs/updates.md` (the 1405/09/18 design, with the private repo: `docs/superpowers/specs/2026-12-09-updater-design.md`).
- Desktop (`app/src/update.rs`, `tauri-plugin-updater`, `ui::update`): checks 30 s after start and every 6 hours; a pill at
  the window's foot opens a sheet with the version's changelog and «به‌روزرسانی و شروع دوباره» (download with a bar, the
  signature checked against `plugins.updater.pubkey` in `tauri.conf.json`, install, restart). Settings → «حساب و همگام‌سازی»
  → «به‌روزرسانی», under the version row (asked: "a button in the settings for check the update and download it") and «درباره» share
  `update::UpdateRows`: «بررسی به‌روزرسانی», then «دانلود و نصب» with the bar in place and «تازه‌ها» for the sheet; the tab
  wears a dot while a version waits. A version found while the window is out of view is one notification (config `update_notified`). Nothing
  installs without the user's press. The portable zip and unstamped builds only say a version is out; a `.deb`/`.rpm`
  install asks for the computer's password (pkexec).
- Android (shenavar-mobile): the same check against `android.json`; the APK is downloaded, its SHA-256 checked, and handed
  to Android's installer (which also checks it is signed with our key). iPhone: none (TestFlight / App Store).

Decided by the user (1405/09/25, from a tester's problem report; spec
`docs/superpowers/specs/2026-12-16-problem-days-late-entry-design.md`):

- "If we come to the office after 10:00, we should take a day off no matter what": an entry after `core_start` is a
  problem (`IssueKind::LateEntry`, rule above), fixed with «درخواست مرخصی». Asked back: the day's figure stays as the
  rules compute it and a morning hourly leave doesn't clear it (both refined in round two, below), and the copy says «مرخصی», not «مرخصی روزانه» ("it seems
  we can't get an hourly day-off of more than 4 hours"). Later that day: the copy doesn't mention the morning leave
  ("just say that needs a day-off, and people choose that"): «این روز مرخصی می‌خواهد.», nothing more.
- Answered later that day (round two of the spec):
  - "If the day-off is the exact time that user enters, the problem goes away, but if it's before that, it has a
    problem": an hourly leave reaching the entry clears `LateEntry`; one ending before it doesn't. "The hourly
    day-off can't be more than 4 hours, make it configurable": `hourly_leave_max`, warned of, never refused. The
    fix offered is the hourly leave from `float_start` to the entry when that fits the cap, else a whole-day leave.
  - "We should take a day off for that, make this configurable too (make this default)": `late_entry_absent`, on.
  - "For incomplete days, notify the user that [Shenavar] doesn't calculate incomplete days": the no-penalty
    proposal stands, and تراز and the calendar say an incomplete day counts only its whole pairs, so the balance
    isn't final until it is fixed.
  - The report's entry that was an exit: "it's the system's own site, don't change anything, but warn the user":
    a day with more than one entry without an exit (or more than one exit without an entry) says one was likely
    recorded with the wrong direction, to be corrected on the system's site.
- "In the balance, count the days that have problems too": the days with a missing entry or exit, and the days whose
  hourly leave doesn't fit (rule above). Work on a day off stays out (still the open question below).
- The screens name the missing side, «ورود ثبت نشده» or «خروج ثبت نشده», never «ورود یا خروج» (`DaySummary::unpaired`,
  `IssueDto::unpaired`: the punches without a pair, `rules::unpaired`), and list an entry left open after the first
  beside it («۷:۴۰ · ۱۶:۵۰»). The report's day had a late-afternoon punch the new system recorded as an **entry**
  (`FinalRecordIOType` 1, and its own figure charged the whole day): Shenavar read it right and showed only the first
  entry, so it was nowhere on screen. It is shown, never turned into an exit; the system's record is corrected there.
- No core-hour penalty on an unpaired day (the system, on a day with a lone entry after a pair, counted only that
  pair); `InvalidLeave` keeps it. Proposed by Claude, kept by the user's round-two answer.

Decided by the user (1405/09/25, round three of the same spec; "even if we had more than 5 minute breaks … we should
submit day-off … warn the user (configurable as always, and make it default). Also add a disclaimer … users should
accept that, if they didn't, don't let them use shenavar", then "update simulator base on this configuration too,
and add simulator to the mobile too. and make it fully, add day-off, and other things too"):

- A break longer than `gap_free` needs an hourly leave: `IssueKind::LongGap` while `gap_needs_leave` (rule above;
  Settings → قوانین), with its times (`IssueDto::gaps`), «درخواست مرخصی…» opening the hourly form over it, and
  Today's `TimeNote::LongGap`.
- **The disclaimer is a gate.** Before anything else, the login included, both apps show five points (independent
  and unofficial, it can be wrong, the official system is the final reference, the decisions are the user's, report a mistake)
  and go no further until they are accepted (config `disclaimer_accepted` ≥ `dto::DISCLAIMER_REVISION`, kept
  through logout; `accept_disclaimer`, `StatusDto::disclaimer_accepted`; the phone keeps it in its prefs too, since
  the demo's core is made fresh each time). Until then nothing syncs, notes or notifies: the desktop's poll loop
  and tray wait, and its `sync`, `note_now` and `toggle_widget` commands do nothing (our title bar, drawn on the
  gate, has the widget's button; the right-click menu there has only its edit rows); the phone neither syncs nor
  schedules reminders, its quick actions don't note, and its home-screen widgets show the signed-out face. «درباره» repeats the text (`ui::disclaimer::POINTS`, the phone's
  `lib/ui/disclaimer.dart`). A new revision of the text asks again.
- **Reachable and «مزاحم نشو»** (asked 1405/09/28, the profile icon's dot in both apps): `StatusDto::reachable` is
  whether the system answered the last call that went to it (`AppCore::contacted`: sign-in, sync, submit, withdraw,
  `ping`): false only for `ProviderError::Network`, true for any answer (a refusal too), unchanged by a local error,
  `None` before the first try and after logout. `ping` is the connection test of the saved address (no sign-in).
  `do_not_disturb` (config, per install: the QR sign-in doesn't carry it; `set_do_not_disturb`) silences the apps'
  own notifications; the core only keeps it.
- The simulator is whole and on both apps: `simulate_day(SimDayDto)` (stays, hourly leaves, or a whole-day leave)
  under the rules in effect, saying what Problems would raise and what the balance would take. The desktop's Help
  «امتحان کن» (`pages::simulator::Playground`), the phone's «امتحان کن» page (`lib/ui/simulator.dart`).

Proposed by Claude (1405/09/25, building round three), not yet confirmed by the user (change freely if they say
otherwise):

- Only the part of a break inside the floating hours (`float_start..float_end`) counts: a break before staying late
  isn't a break in the working day. A break leaves the warning once the uncovered rest is `gap_free` or less, so a
  leave a few minutes short still clears it. Being back and still in counts (today).
- A long break is a warning, not a cost: the break was already deducted in full, and charging the day whole (as a
  late entry does) wasn't asked.
- The simulator judges the day as over and past (so a late entry's whole-day count and an incomplete day's count
  show), on any weekday (its policy treats every day as a work day and none as remote). Up to 8 stays and 4 leaves.
- A status error doesn't lock the desktop out (the gate shows only when the status says it isn't accepted).
  Declining quits the desktop and Android after the user presses «بستن شناور»; iOS apps don't quit themselves, so
  the phone stays on the declined screen there.

Decided by the user (1405/09/25, after round three): the problems' count is red when one of them is critical and
yellow when none is, wherever it shows, with Problems in the calendar (the desktop's experiment) or not, on both
apps ("if it is the critical issue, show it with red color notification, and if it doesn't show it with yellow, do
the same if it doesn't enabled too"). The desktop's problem report saves the zip where the user chooses and says
where it is, for them to send; it no longer opens the mail client ("instead of sending email, just say, where to save
… so people send that").

Decided by the user (1405/09/25, the disclaimer again): «می‌پذیرم» opens after 10 seconds ("add a timer too when
they accept disclaimer, for 10 seconds"), and the text merges a co-worker's draft with ours: Shenavar was built
voluntarily, is unofficial and only an aid to calculation; the system and HR are the only official record; a problem
is reported with the flag button ("برای بند آخر می‌تونی بگی اون آیکون پرچم رو بزنن"). Its wording says Shenavar "helps with your
calculations" («در محاسباتت کمکت می‌کند», asked: "don't say چند حسابی"), and «محاسبات» throughout, not «حساب». `DISCLAIMER_REVISION` is 2
for it. Proposed by Claude: the seconds count only while the gate is on screen (not hidden in the tray, not in the
phone's background), going to «نمی‌پذیرم» and back doesn't start them over, the phone's last point says to shake the
phone or use Settings' «گزارش مشکل» (it has no flag), and the copy keeps «تو» and «سامانه» for the attendance system.

Decided by the user (1405/09/28, the disclaimer's text): the apps show the user's own text word for word, titled
«پیش از استفاده از اطلاعات و محاسبات», in five points (independent and unofficial; it may be wrong; the official system
is the final reference; checking and deciding are the user's; report a mistake), in its formal register («کنید», not
«تو»): "for disclaimer use this text instead". The line under the old title is gone. Only the phone's last point
differs (shake the phone or Settings' «گزارش مشکل», where the desktop's names the flag). `DISCLAIMER_REVISION` is 3.

Decided by the user (1405/09/30; "for all texts, I want to use i18n, for both mobile and desktop version, and
readable from a toml file", then "I want to read all texts and change them for better ux writing, and ui design";
spec `docs/superpowers/specs/2026-12-21-text-catalog-design.md`):

- Every text either app shows lives in one catalog, `text/*.toml` (a file per screen, `common.toml` for the shared
  words), in Persian only: asked back, the goal is one place to read and reword, not a second language and not
  editing at run time. `crates/text` is it as Rust; the phone's `make text` writes it as Dart (`lib/core/text.g.dart`).
  What one app says alone, or differently, is in that table's `[desktop]` or `[phone]`. A text with two or more
  placeholders takes them by name, so a rewrite that moves them can't swap two values.
- Texts move in byte for byte (`scripts/text-moved.py` checks a move against the commit before it); rewording comes
  after, in its own commits with their CHANGELOG lines. Moved first: the shared words (`ui/src/status.rs`, part of
  `lib/ui/words.dart`) and Today in both apps; then a screen at a time. A moved file keeps no Persian literal
  (`ui/tests/no_persian.rs`, the phone's `test/text_test.dart`).
- Not in the catalog: the servers' own wording (the adapters, the mock), logs and internal errors, tests, Persian
  digits and the calendar's names (formatting), and the platforms' app names and permission texts.

Proposed by Claude (1405/09/25, after round three), not yet confirmed by the user (change freely if they say
otherwise):

- Critical (`IssueKind::critical`, `IssueDto::critical` for the phone): a figure stays wrong until the user acts,
  Shenavar's or the system's. UnpairedPunch, NoPunches, LateEntry, InvalidLeave, RejectedRequest and
  RemoteNotEntered (the system has no punches for that day). Not critical: LongGap (deducted anyway, a warning),
  DuplicateLeave (counted once), WorkOnDayOff, PendingRequest (never counted in the badge), Unknown. The count is all
  open problems; the color says whether one of them is critical.
- Where the count goes: the desktop's sidebar «مشکلات»; with Problems in the calendar, the sidebar's calendar item and
  the calendar toolbar's problems button. The phone's Problems tab; with «مشکلات داخل امروز», the Today tab (the
  phone has no problems in its calendar).
- The report is made beside the logs and moved to the chosen path (`diagnostics::save`), so a file of the made name
  already in that folder is never overwritten on the way. GitHub stays; `ReportVia::Email` stays for older windows.
  The phone keeps its share sheet, which already lets the user save or send.

Proposed by Claude (1405/09/17), not yet confirmed by the user (change freely if they say otherwise):

- The code holds the addresses, the port, a one-time key, the system's address and the username, never the password: the
  phone proves it read the code with a sealed hello, and the desktop answers with the password and the settings that
  change the figures or the sign-in (`pairing::SHARED`), sealed (ChaCha20-Poly1305). A device's preferences (reminders,
  sound, look) don't cross. One phone per code, 120 s, then the listener closes (also after `pair::MAX_ATTEMPTS` bad
  hellos). Same network only: no relay, no server of ours. Never log the code, the link, its key or the password.
- On the new system (one session per user), the phone's sign-in ends the desktop's session while «بستن نشست دیگر» is on,
  and the desktop's next sync signs in again and ends the phone's: they take turns. Said in the sheet, not worked around.
- The mark's look: rounded modules, the eyes as the clock's rim (a square ring, corners rounded half a module, since a
  rounder ring stops strict decoders) and its round hub, the icon in the middle (error correction H). Read by ML Kit at
  every size and from a degraded camera-like frame.
- The phone picks its notification sound from the desktop's six (`set_sound`, `set_notify_sound` in `mobile-ffi`, the
  Tauri commands' names and arguments).
- The phone's «گزارش مشکل» (shake the phone, or its Settings) is this repo's zip: `mobile-ffi`'s `report` (phone-only)
  calls `app_core::diagnostics::prepare` into the phone's own folder, and the phone hands the zip to its share sheet.
  Asked 1405/09/17 ("follow any standards all mobile phone apps do … shake phone for report").
- «خروجم: الان» in the minute of the noted arrival is refused in Persian (`reminder::cannot_note`, and the phone's copy
  in `mobile-ffi`) rather than with `note`'s English error.

Proposed by Claude (1405/09/08), not yet confirmed by the user (change freely if they say otherwise):

- The overtime archive's row was never seen filled, so it is read by the grid's column names, every field optional
  (`json::ExtraWorkRow`), with the status from `AcceptanceState`, else its text. Only hourly permits of one day are listed. A
  daily permit (a duration with no times) is left out and counted in the log: drawing it needs a duration field down to
  the DTO and a store column, and a real row first. `Capabilities::overtime` now means "files overtime" and stays false.
- The profile's new rows are in the sidebar's account card (`ui::profile::card`): پست سازمانی with گروه کاری, قسمت and the
  birth date; شماره تماس and پست الکترونیکی in a group of their own, left to right. A row shows only with a value (the captured
  account has only the e-mail and the work group). گروه کاری on the new system is «کارکرد»'s `WorkgroupNameInText`, from the
  newest day up to today in today's period. چارت سازمانی isn't shown: only `Auth/GetUserInfo` has it, and that is never called.
- Today's occasion is `NavbarNotification/GetCalendarDayDescription` (the site's navbar, today only), read with the profile,
  kept with the day it was read (`store::Profile::birthdays_on`) and shown only that day, above the birthday line, in the
  accent's tint (an occasion isn't a holiday, so not purple), labelled «مناسبت امروز، طبق سامانه». Its answer was `[""]` on
  every capture; if a filled one is a date or a code, not a name, drop the line.

Proposed by Claude (1405/09/07, with the mission), confirmed in part by the user 1405/09/08 (a mission's hours are presence;
the rest: change freely if they say otherwise):

- A mission is presence: read from the mission archive (every state; «کارکرد» lists it only as a flag) into `punches()` as an
  In at its start and an Out at its end, `PunchSource::Mission`. `rules` pairs missions on their own and joins them with the
  day's punches; when the other punches don't pair, those inside a mission (its ends included) are left out, so a lone entry
  under a mission (the real 1405/08/26: a pending 08:00 entry and a 08:00–17:00 mission) is covered, not `UnpairedPunch`. So a
  mission day is "in the system": noted times stop counting, «ثبت سریع» and the Excel import propose nothing for it, and a
  mission's times are never "replaced" (`send_time` treats them like a device punch). Whether the system counts it the same
  (core-hour lateness, the window) is unseen: no approved mission yet. Daily missions (the trip abroad) are left out.
- The switch applies only to remote days (`remote_weekdays`/`remote_dates`) whose entry and exit are both new in the batch
  (as for «مرخصی روزانه», which wins over it); one switch for the dialog, not per row (such a row's first choice then reads
  «ماموریت» and its fields «شروع/پایان ماموریت»). Default off (in/out as before). Settings shows the choice only while the
  system files missions, in the «دورکاری» section.
- The mission kind is the hourly one named «دورکاری», else the system's default hourly one. Its reason is the note, else the
  kind's name («دورکاری»), as for leaves: Settings' «ثبت دستی تردد» is a punch's reason. A pending mission with the same day and
  times is returned unsent; one that overlaps those hours (not refused) stops it.
- Requests lists the period's missions («ماموریت‌های دورکاری», `LeavesDto::missions`), read-only (no edit or withdraw on the
  new system); a decided mission is one notification line (`Decided::Mission`), not an entry and an exit.
- The «ادامه در پس‌زمینه» button's icon is a chevron down (it looked like a download); only these three icons changed.

Proposed by Claude (1405/09/07), not yet confirmed by the user except the first (unpaid leave, confirmed 1405/09/08):

- Unpaid leave (both new-system unpaid kinds, `LeaveKind::Unpaid`, `Request::UnpaidLeave`) is a whole-day leave like sick
  leave: the day's result is 0, no quota, no cap (the 3-day cap is the paid sick leave's).
- The menus list the kinds in one order whatever the system (hourly, entitled daily, sick, women's, unpaid sick, unpaid),
  only those the system offers, in Shenavar's words per system (the new system's own names repeat «مرخصی» and one has a
  typo). A type the classifier can't place (e.g. a marriage leave) is left out, never folded into another.
- Overtime permits are hidden on the new system (its type list is empty for this account and filing isn't built). (Missions
  were left out here too; the user asked for them later that day, see above.)
- A leave's reason on the new system (it refuses an empty one) is the note, else the type's own name; Settings' reason
  («ثبت دستی تردد») stays for manual punches only.
- "Move to another session" (Hyprland) wasn't reproduced alone: a window hidden on another workspace and brought back kept
  animating (WebKitGTK 2.52, native Wayland). What stopped the snow was a skin shown a second time (WebKit doesn't recreate a
  piece's animation when its layer comes back from `display: none`); `season::SeasonFx` restarts stalled pieces a frame after
  each skin change and whenever the window gets focus or becomes visible, which also covers a stop the workspace switch might
  cause elsewhere.

Proposed by Claude (1405/08/30), not yet confirmed by the user (change freely if they say otherwise):

- Shift + right-click keeps the webview's own menu (input methods, Inspect Element in a dev build).
- A day's rows only on calendar cells (not the Day panel, which has its own buttons, or Problems' tiles); on a work day the
  same forms as the Day panel: manual punch, daily leave, hourly leave, overtime permit.
- «ورودم/خروجم: الان» on every right-click outside a field; when it can't note, the toast says why (the tray's reasons).
- A field gets only its edit rows; a password's text can't be cut or copied; behind a dialog only the edit rows.
- The clipboard through `arboard` with text only, not tauri-plugin-clipboard-manager (which pulls in image decoders).
- The slides' copy and choice: welcome = leave time (a slider over `simulate`), calendar colors, «ثبت سریع» (a sample that
  calls nothing), skins; news = right-click menu, skins, the «i» note, the one daily-leave chip, the new system. A skin chosen
  on a slide is applied for real. Not over another dialog (each of the tour and the lotus waits for the other). News are
  keyed to `tour::NEWS_FOR`: a version without its own news is marked seen silently, never shown old news.
- The birthday celebration: once a day each by itself (localStorage `party`, a convenience: losing it only shows it again),
  the user's own only while «تولد خودم» (`notify_own_birthday`) is on and the colleagues' card only while «کارت تولد
  همکاران» (`birthday_popup`) is, independent of the colleagues' notification (`notify_birthdays`); Today's line opens either
  (which counts as that day's showing, so turning a switch on afterwards doesn't pop it up again), after the slides when they are due, the user's own first; candles are the age's digits; blowing them out plays «پاورآپ» when notification sounds are on; the
  greeting's wording («تولدت مبارک ‹name› عزیز! 🎂 / سالی پر از سلامتی، شادی و موفقیت برایت آرزو می‌کنم. / ‹user›»). Each of
  the tour, the lotus and the celebration waits for the others.

Proposed by Claude (1405/08/27), not yet confirmed by the user (change freely if they say otherwise):

- "Movable" was read as animated (the snow falls and the leaves drift down on their own), not draggable, and not
  reacting to the pointer. If dragging or pointer push was meant, `season::SeasonFx` is the place to build it.
- About 30 flakes and 15 leaves (two leaf shapes, five colors), small and slow: a backdrop behind the content, no
  pointer events, transforms and opacity only; hidden (`display: none`) under every other skin; reduced motion leaves
  the pieces resting. It also shows on the login page. The winter skin's old static dots are gone.
- The "button" is a switch, «پس‌زمینه‌ی متحرک» (`fields::Switch`, like every on/off setting), in Settings → ظاهر under the
  skin, shown only while a skin with motion is chosen (`season::MOVING_SKINS`: fall, winter, Xmas). One switch for all of
  them, kept in localStorage `motion` like the skin (`app::set_motion`, `data-motion="off"` on the root). Off means the
  pieces stop where they are (the Xmas lights stay lit), not that they vanish: the same resting state reduced motion gives.
- The Xmas skin («کریسمس», `data-skin="xmas"`): cream by day and pine-green night, crimson accent (coral by night), falling
  snow, a string of twinkling colored lights in swags across the top, and gold sparkles. Colors and shapes only, no
  character or brand. Its accent is red, near the status reds; the status colors themselves are untouched.
- The request reason: the user said "description", the server's refusal named the reason field («علت درخواست»), so the setting
  is that: `config.request_reason` (Settings → محاسبه و دورکاری → «درخواست‌ها»), default «ثبت دستی تردد» (neutral, true of any
  manual punch; «دورکاری» was the user's own wording for that one), one line up to 100 characters, empty = the default. One
  reason for every request, not chosen per request or by remote/office day; the description (`note`) is unchanged and still
  only sent when ticked. The old system ignores it.
- Not checked in the real app's screens yet (the screen was locked): scrolling flicker under winter (WebKitGTK flashes
  composited layers, see `ui/CLAUDE.md`; the pieces use `will-change`) and idle CPU with the glass over moving layers.
  Checked offscreen in WebKitGTK with the real `ui/style.css` (all four skin and mode pairs, transforms advancing).

Proposed by Claude (1405/08/23), not yet confirmed by the user (change freely if they say otherwise):

- No game's sound is bundled (Mario, Zelda, Metal Gear were the examples): six original ones are generated
  (`scripts/make-retro-sounds.py`: کارت‌زنی, سکه, هشدار!, کشف راز, پاورآپ, نیلوفر), and the user's own file (MP3, WAV, OGG,
  FLAC, M4A, AIFF; up to 20 MB, the first 10 s kept) covers any real one. Converted once to 16-bit mono WAV
  (`sound::import`), so playing needs nothing new on any OS.
- The code is the eight arrows the user gave (no B A); ignored while typing in a field, never swallowed. From the
  fifth key a row of arrows shows the progress. Once found (localStorage), Settings shows «صداهای دیگر…» and every
  color.
- The colors and their names: آبی (default), نیلوفری, بنفش, and in the secret room also زمردی and گرافیتی. Each also
  tints the page and glass a little. Pink and purple are offered (the lotus, Settings), never switched on by themselves.
- Settings shows the colors only to whom the women's day applies (blue, pink, purple) or who found the room (all).
- Closing the lotus popup, however, holds for the period (`women_day_closed`); the native notification still comes
  once, as before. It waits while another dialog is open.
- The changelog only hints at the secret («یک راز در شناور پنهان است»), so «تغییرات» doesn't give the keys away.
- The import shows every row that acts, 300 that only say something about the system's punches, and 300 skipped;
  the rest are counted (by what noting and what sending would say). Columns past 100 from the first are not read.

Decided by the user (1405/10/05): "revise the full farsi texts and check the full grammar" (the catalog, both apps, and the
redesign's boards). The spelling and the words every new text follows:

- The ezafe after a silent ه is written «ه‌ی», always («همه‌ی روزها», «دوره‌ی قبل»), never bare or «هٔ». Not where the ه is
  pronounced («گروه کاری», «ماه شمسی»). «مأموریت», «تأیید», «همه‌چیز», «هرچه», «بین X و Y».
- One name for one thing: سرپرست (not مدیر), شبکه‌ی اداره (not دفتر), توسعه‌دهنده (not سازنده), تأخیر و تعجیل,
  «بررسی و ارسال», دانلود (an update), «شروع ساعت ثابت» for the hour a late entry is measured from.
- Both apps say (asked the same day: "don't use ابزارک, keep the ویجت, and for the woman's day, change to استعلاجی بانوان,
  and keep حذف for both of them"): ویجت; استعلاجی بانوان, on either system; حذف for withdrawing a request.
- Shenavar is the one that acts, or nobody: no «من» or «ما» in a message.
- Left as they were: the disclaimer's points (rewording them asks everyone to accept again), the workbook's texts (its
  headers are read back by the import), and what is sent to the server («دورکاری», «ثبت دستی تردد»).

Decided by the user (1405/10/07): the redesign is built on the desktop ("start implementation new design for desktop do this
fully and match everything with design, don't forget to add animations"); the phone waits for their word. What it changes in
the core, and so on the phone too once it takes this commit:

- No hourly leave is suggested for a late entry or a long break: Problems and the rules' texts say «نیاز به اقدام» with
  «نمایش روز». (Before, since 1405/09/25, «درخواست مرخصی…» opened the hourly form.) The rule of the day itself is as it was.
- An office day with no punches waits for the device («در راه», `Inputs::waiting`, `DaySummary::waiting`): until two more work
  days have gone by it costs nothing and is no problem. After that it costs the whole day, as before.
- A day can be left out of the balance («در تراز محاسبه نشود», `MonthSummary::skip`): Shenavar's own figure on every screen, the
  widget and Excel; the system's stays. A text note per day (`note`, at most 500 characters), kept on this device: never in
  a request, the log or the problem report.
- What Shenavar told the user is kept (`notices`, the newest 60), under «مزاحم نشو» too, for the desktop's bell.
- Status colors: a deficit is red like every problem (was orange), remote work sky blue (was teal); orange is only a warning.

Decided by the user (1405/10/07, on the desktop, after the first screens were built; their words win over the boards):

- «تنظیم تقویم» leaves the calendar: "don't put تنظیمات تقویم in the calendar page, move it under the settings, as always".
- No «تراز» screen: "remove the تراز page, and show bars as a option in the calendars page, like the table view and calendar
  view and bars view, And show اثر در تراز and day-off and sum under the calendar page section".
- One leave button on a day: "merge all of them into one and for the button, add drop-down to which day-off type want to use".
- "for the noted clock in the day, make the cell hatched blue, and for incompleted, use hatched".
- An update says "which items and menus removed or changed or moved where": the changelog's group «جابه‌جا شد», its lines
  «کجا بود ← کجاست», and the first slide after an update.
- "add a transparent theme if u can, with customizable radius": the skin «شفاف» (`AppConfig::clear_window`, read before the window
  is built) with how much shows through, and a corner radius for every skin.
- "make it also less more web-base vibe, more native vibe": the browser's keys do the app's work or nothing, words on buttons
  can't be marked, the window opens as it was left.
- The layout that was three experiments is the default. 1.1.1 stored nothing for a switch turned off, so it starts on for
  everyone, and Settings → «چیدمان» puts each back on the side bar.

Decided by the user (1405/10/08, on the desktop, after trying it):

- "Remove that نمودار under the calendar page, just say روزی 0:53 بیشتر تا تراز ۰ and nothing else."
- "add a feature that they can measure and set how much they want liquid glass": «میزان شیشه», one slider with the usual look in
  its middle; «شیشه‌ی سبک» is its low end.
- "the today page right now is too much bar, bring back the old one": Today keeps its first redesigned layout.
- Claude's own review of the screens, then "Can you fix this too?": the bars show each day's difference from its required hours;
  the calendar runs under the glass; the leaving time is said once; Problems and Requests, as screens, have the chosen day
  beside the list; one color for worked hours; most entrances are gone.
- "stronger glass in light mode" (Claude's three points, then "Do this too"): a brighter edge and a deeper shadow; more of
  the page through the toolbar's soft edge; a trace of the accent in the glass alone, the page itself neutral gray. Cards stay solid.
- "The liquid glass on the menu section why have seems something under it, please fix it": the critique's other point, the page carried on
  under the side bar (its cards and colors, on the calendar its days), was built and taken out the same day. The bar is one even pane and
  the calendar a whole card beside it.
- "don't forgot to add liquid glass animations too. research about it": from Apple's own session, what glass does when it is pressed,
  opened, held, scrolled under and left (`ui/CLAUDE.md`, Motion). Nothing moves on its own.
- "Don't keep your focus on the mobile right now, because we will change it": the phone's screens wait; its core goes on being kept the same.
- "I want to clock notes sync between mobile and desktop": a noted arrival and a noted departure are kept in step each on its own, so one noted
  on the phone and one on the desktop make a day.
- "I want to sync data like notes between mobile and desktop, if they are in the same network … this should work in the office
  network too, u can see mineparty95 project": built on both apps (`docs/superpowers/specs/2026-12-29-lan-sync-design.md`). Chosen by
  Claude, change freely: what crosses is the day's note, days left out of the balance, noted times and single remote or office
  days; the newer change wins, a tie is the desktop's, two different notes from before the sync are both kept; the QR
  code links the two; the phone asks when it opens, after a change and on a pull to refresh. Tested between two cores on one
  computer; the office network, Windows' firewall question and an iPhone are still to try. The texts that said "only on
  this computer" now say it doesn't go to «سامانه».
- Found while checking the sync (1405/10/08): saving an arrival also wrote the departure the screen had last read, so a departure
  the other device had just brought was forgotten, on both. Each app now saves one time alone (`note_side`); both together
  are only cleared. The remote days had the same fault (the whole list of dates went with a change of weekday) and the same cure.
- «ورود بعد از شروع ساعت ثابت، کل روز»: "make this by default disable" (`late_entry_absent`); such a day counts its hours and
  stays in Problems. "If my leaving is on the notes, just show it in the problems with warning that u noted this but
  didn't submit it or the device doesn't punched yet": `IssueKind::NotedNotEntered`, yellow, its button only shows the day
  (the device's punch may still come). A noted arrival the system lacks on a past day is listed the same way (proposed).
- "in the table view in the calendars page, the order should be from start to end", and after seeing it: "Sorry, bring back the
  old table view, the previous one was better". So newest first, days to come in their own card.
- "تو اکسپورت اکسل دوره هم دوتا ماه رو دوتا صفحه جدا میکنه … check the export and import excel fully": a period is one sheet, whatever day
  it starts on; the export says why each day is short and lists missions and overtime; the import reads more files and says what
  it couldn't read. A list with one row for each punch is still not read.
- "Fix these too", on a review of the whole app. Its points and what was done: one set of four times and two curves; folds no longer
  lay the page out on every frame; screens and tabs move a short way; a day's words are asked for as the pointer goes down; the
  three blues apart; waiting is a shape, yellow only leave; two reds; fewer marks in a cell and a legend of what is there;
  no text under 12px; an arrow at the page's title; four looks at once, the rest folded (none dropped). "I'd leave the glass
  alone": untouched. (Point 2, the table's order, was taken back as above.)
- "The ram usage of 500MB seems too much, the previous version eats 40MB at last": WebKit alone takes more than 40 MB for an empty page,
  1.1.1 too. What the redesign did add was graphics memory that was never given back; `ui/CLAUDE.md`, Traps.
- "can you move اثر در تراز and مرخصی و میانگین under the calendar section, I think it's so annoying when next to the calendar", "redesign good the
  calendar page again … the تراز section repeated third times in there", "Don't move under there just like this, add a little box row just like
  we had in the today page for the on this week section": «خلاصه‌ی دوره», seven boxes in one row under all three layouts. The balance is
  said once, as the page's title in its color; under it «روزی … بیشتر تا صفر» and why it isn't final, which opens the problems.
- "the bar timeline is black or white is misunderstading", then, before seeing the blue one: "Sorry, bring the timeline bar the newest design, I think
  The new one is better". So the neutral bar stays; the line under a day's bar now names presence and the core hours.
- "The transistion between when I click on the day in the calendar page and change calendar and move from next or previous month is not smooth …
  also please check everything and add more animations, the animiations is better": the calendar's changes redone (no blank, a slower start, a
  shorter way), pages arrive part by part again, filtered lists glide (`ui/CLAUDE.md`, Motion).
- "For the changes of this version for moved icons and menus and features, use screenshots from previous versions to current version": a pair of
  pictures for each, on «تغییرات» and in the first slide. Checking them against 1.1.1 also took out a line and a slide that announced
  the day's one leave button, which 1.1.1 had.

Proposed by Claude (1405/08/19), not yet confirmed by the user (change freely if they say otherwise):

- The button's Persian name «ثبت سریع» (the user said "quick input").
- Leave yellow everywhere (calendar, Balance's chart, timelines), not only in the day panel, so a color means one
  thing on every screen (the hard rule below follows); pending stays yellow, so an unapproved entry on a timeline is
  striped instead.
- «ثبت سریع» leaves out today (except a noted remote day) and the last office day (its device punches may still come;
  its result is held out of the deficit target), and days with both kinds unpaired, an invalid leave, or not synced.
  It moves its own exits later (earliest first, five minutes at a time, up to 20:00), then its entries earlier (down
  to 07:00), and reports what deficit is left; it never shortens the default day. Proptest in
  `app-core/tests/build.rs`.
- Checks: the Excel import and «ثبت سریع» batches are strict (`send::Batch::strict`: nothing goes until every
  request passes, so an edit can't double a punch, land on a day still to come, or put an exit before the day's entry); other
  batches (the Requests page, which may file a day's second pair) only warn.
- The week-ahead reminder can only use birthdays seen before: the home page names only the day's, so each one seen
  is remembered (`Store::seen_birthdays`, in `sync_state`, cleared by logout) and reminded once within the lead window
  the next time (`birthdays_ahead_notified`). The first year, a colleague's birthday comes only on the day. "Bring back
  my birthday reminder" was read as a notification on the user's own birthday (there was only Today's line before).
- The calendar cells follow the artboard but keep the entry–exit line the user asked for earlier.
