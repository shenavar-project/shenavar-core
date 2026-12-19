# Problem days in the balance, the entry after 10:00, the missing side named

Asked 1405/09/25, from a tester's problem report (desktop 1.0.1, the new system):

1. "If we come to the office after 10:00, we should take a day off no matter what, so if the entry is after
   10:00, show that it's a problem." Asked back: the day's figure stays as the rules compute it (the user
   didn't pick "count it as absent"); a morning hourly leave doesn't clear it ("no matter what"); the copy
   says «مرخصی», not «مرخصی روزانه» ("it seems we can't get an hourly day-off of more than 4 hours").
2. "In the balance, count the days that have problems too." Asked back: the days with a missing entry or
   exit, and the days whose hourly leave doesn't fit. Work on a day off stays out (still an open question).
3. "The exit exists, but you didn't show it in the table." The report's day had an approved device entry
   and an approved manual punch late in the afternoon, which the new system's «کارکرد» gives as an
   **entry** (`FinalRecordIOType` 1); the system's own figure for the day charges the whole day, so it
   didn't pair them either. Shenavar reads it right and shows only the first entry and the last exit, so
   the second entry was nowhere on screen. Shenavar doesn't turn it into an exit (never guess a punch);
   it shows it.
4. "Say «ورود ثبت نشده» or «خروج ثبت نشده» instead of «ورود یا خروج ثبت نشده»."

## Rules (`rules`)

### Which punches don't pair

`rules::unpaired(punches)`: the punches (rejected ones out) in `in_order`, each Out closing the latest
open In; an Out with nothing open and an In never closed are left without a pair. Missions are paired on
their own, as `pair_punches` does: with missions, only the punches outside them are looked at. Empty
exactly when `pair_punches` pairs the day (the same walk, the same condition). An In without a pair means
the exit is missing; an Out without a pair, the entry.

### What a problem day counts (`DayEval::counted`)

On a **past** work day (before today) that is `Incomplete(UnpairedPunch)` or `Incomplete(InvalidLeave)`,
the balance counts what the day does have (`rules::count_problem_day`), and the day stays a problem
(its issue, its state, its color):

- `UnpairedPunch`: only the pairs that close (`unpaired`'s walk; their union, as `pair_punches`), through
  the window and the gap rule as usual. The punch without a pair adds nothing. No core-hour penalty
  (`L`, `E`, `doubled` = 0): it depends on where the missing punch would be, which is never guessed. So
  `result = required − (presence + leave)`. With no pair at all the whole day is owed (`required`), as the
  system charges it.
- `InvalidLeave`: the day's own formula (penalties included, its pairs are whole) with only the hourly
  leaves that fit; a leave the rules can't place counts nothing.
- Each counts in `MonthSummary::balance` and its fitting leave minutes in `leave_used`. Today, the days
  ahead, `NoPunches` days the cache doesn't hold and work on a day off stay out, as before.

`DayEval::figure()` is the breakdown the balance counted: a complete day's, or a problem day's
`counted`. Every sum over days (totals, the Excel sheet, «ثبت سریع»'s target and its held day) uses it,
so the balance stays the sum of the days shown. «ثبت سریع» holds out the counted figure of every day it
skips (not only the last office day), so it doesn't stretch other days to make up a day whose punches
are only missing.

Proposed by Claude, not yet confirmed: no core-hour penalty on an unpaired day; `InvalidLeave` keeps
it. The system, on a day with a lone entry after a pair, counted only that pair (its presence and its
net match `required − presence` but for the 07:30 window, which it doesn't apply).

### Entry after the core start (`IssueKind::LateEntry`)

A work or remote day up to today (today too, so the leave can still be filed), not a whole-day leave,
whose first entry (the earliest non-rejected In, a mission's start included) is after
`policy.core_start` (10:00): `IssueKind::LateEntry`. A morning hourly leave doesn't clear it; a
whole-day leave does (the day is no longer a work day to enter). The figure is unchanged (the rules
already double the late arrival).

## DTO (added, nothing renamed)

- `IssueKind::LateEntry` (`late_entry`).
- `DayState::Incomplete { reason, counted: Option<Breakdown> }`: what the balance counts for it.
- `DaySummary::unpaired`, `IssueDto::unpaired`: `Vec<PunchDto>`, the punches without a pair (empty,
  and not serialized, on other days). `TodayDto::unpaired` likewise, while `exit` is `Incomplete` for an
  unpaired punch, so Today names the missing side too.
- `Totals::counted_days` now counts the problem days counted too (its doc says so); `incomplete_days`
  still counts every incomplete day.

## The apps

- The missing side, from `unpaired`: «ورود ثبت نشده», «خروج ثبت نشده», both «ورود و خروج ثبت نشده».
  Problems: «خروج … ثبت نشده», with the entry (or entries) left open named; a day with an entry on each
  side of a pair says which entry has no exit.
- The table (the desktop's sheet), the calendar cells and the day panel list an unpaired entry after the
  first one beside it («۷:۴۰ · ۱۶:۵۰»), so a second entry is never hidden; the missing side stays
  dashed.
- An incomplete day shows the figure counted for it, marked «تا کامل شود» (only its whole pairs).
- `LateEntry`: «ورود بعد از ۱۰:۰۰» with the entry; the day needs a leave («این روز مرخصی می‌خواهد.», asked later
  the same day: "just say that needs a day-off, and people choose that", so no word on the morning leave; whether
  a morning hourly leave should clear it is asked back); the fix is «درخواست مرخصی» (the leave form, on «مرخصی روزانه», its kind changeable there; requests
  leave only from the confirm sheet, as ever).
- Every «در تراز نمی‌آید» about an incomplete day goes (Help, the guide, the problems' text, the Excel
  note).

Not done: work on a day off in the balance (open, `core/CLAUDE.md`); a request to correct an approved
punch's direction (the system's own correction is an admin's).

## Round two (asked the same day, the user's answers to the four questions)

1. "If the day-off is the exact time that user enters, yes the problem goes away, but if it's before that, it has
   a problem. Also it seems the hourly day-off can't be more than 4 hours, so add this and make it configurable."
   - `LateEntry` is cleared by an hourly leave (not rejected; pending counts, as everywhere) that starts before the
     first entry and reaches it (`end >= first entry`). One that ends before the entry leaves the problem. Whether
     the leave is valid otherwise (a morning leave starts at `float_start`) is `InvalidLeave`'s business, as before.
   - `Policy::hourly_leave_max` (`policy.toml` `"4:00"`, Settings → قوانین «سقف مرخصی ساعتی», `"0:00"` = no cap). A
     longer hourly leave is warned of when sent (`ImportCheck::HourlyLeaveTooLong`), never refused, like the women's
     day and the sick days: the system's approval decides. The forms say so as it is typed.
   - The late entry's fix: when `float_start → first entry` fits under the cap, «درخواست مرخصی…» opens the hourly
     leave form filled with those times (so the leave reaches the entry); otherwise the whole-day form, and the card
     says the hourly leave can't be that long.
2. "For incomplete days, notify the user that [Shenavar] doesn't calculate incomplete days, so people can
   understand that." Read as: the no-penalty proposal stands, and the screens say plainly that an incomplete day
   isn't fully calculated (only its whole pairs, no lateness or early exit), so the balance isn't final until it
   is fixed: a notice on تراز while the period has such days, and the calendar's foot.
3. "Yes that's true, but it seems we should take a day off for that, make this configurable too (make this
   default)." `Policy::late_entry_absent` (on by default, Settings → قوانین «ورود بعد از ساعت ثابت، کل روز»): a
   past day with a `LateEntry` counts the whole `required` (`absent_day`, as a day with no punches) until a leave
   is filed: then the day is a whole-day leave (0, its quota), or the hourly leave reaching the entry clears the
   problem and the day counts its hours. Off: its hours, as computed. Today is never counted this way (it may still
   get its leave); Today says the day needs a leave (`TimeNote::NeedsLeave`).
   - `DayEval::counted` now also holds this; `figure()` is `counted`, else a complete day's own breakdown. The DTO's
     `DayState::Complete` gets `counted` too (added, skipped when `None`): the day's own formula stays in
     `breakdown`, so the day panel shows it and then what the balance took. The comparison with the system's own
     figure uses the day's own result (the system doesn't charge it absent).
4. "I think it's the system's own site, don't change anything, but warn the user about this." Shenavar still reads
   the direction the system gives. The screens warn when a day has more than one entry without an exit (or more
   than one exit without an entry): one of them was probably recorded with the wrong direction; it is corrected on
   the system's site, and a new exit from Shenavar won't complete the day.

## Round three (asked 1405/09/25, with round two's build)

The user, in two messages:

> "It seems even if we had more than 5 minute breaks (entry/exit and enter again), we should submit day-off. so
> maybe warn the user in here too (configurable as always, and make it default). Also add a disclaimer too, and
> call that this is the tool of help people, so always check your تردد in the company's website, and from this
> version, users should accept that, if they didn't, don't let them use shenavar."

> "Also update simulator base on this configuration too, and add simulator to the mobile too. and make it fully,
> add day-off, and other things too."

1. **A long break needs a leave.** `Policy::gap_needs_leave` (on by default, Settings → قوانین). On a work or remote
   day up to today, not a whole-day leave, a break between two stays that is longer than `gap_free` and is not
   covered by hourly leaves (not rejected) to within `gap_free` is `IssueKind::LongGap` (`rules::long_gaps`). Only
   the part of a break inside the floating hours (`float_start..float_end`) counts: evening overtime after a break
   isn't a break in the working day, and stays are clamped to the count window first. Being back in and still in
   counts (today). It is a **warning**: the day's figure doesn't change (the break was always deducted in full);
   `IssueDto::gaps` names the breaks, «درخواست مرخصی…» opens the hourly form over the first one, and Today gets
   `TimeNote::LongGap`.
2. **The disclaimer.** Four points (Shenavar is a helper; it can be wrong; the system is what counts, check it on
   its site; the decisions are yours), shown before anything else, the login included, until accepted at
   `dto::DISCLAIMER_REVISION` (config `disclaimer_accepted`, kept through logout; `AppCore::accept_disclaimer`,
   `StatusDto::disclaimer_accepted`). Until then nothing syncs or notifies: the desktop's poll loop and tray wait,
   the phone neither syncs nor schedules reminders. Declining says why it can't go on; the desktop and Android offer
   to close Shenavar, iOS stays on the screen. «درباره» repeats the text. A new revision asks again.
3. **The simulator, whole.** `simulate_day(SimDayDto)`: stays (breaks between them), hourly leaves, or a whole-day
   leave (daily, sick, women's, unpaid), evaluated by `evaluate_month` under the rules in effect as a work day that
   is over (so `LateEntry`, `LongGap`, `InvalidLeave` and `late_entry_absent`'s whole-day count all show), with the
   balance before and after, the quota used and the hourly cap. The desktop's Help «امتحان کن» is rebuilt on it;
   the phone gets the same as a page (Settings, the Guide). `simulate(arrival, departure)` stays, as one stay.
