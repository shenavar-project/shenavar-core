# Real Elm-o-Sanat server: observed behaviour

Captured at the office on 1405/07/25 (2026-10-17) from `https://eos.example.com`.
Read-only exploration; nothing was submitted. No credentials, cookies or tokens are recorded here.

## Transport

- IIS 10 / ASP.NET **WebForms** (`.aspx` pages, `__VIEWSTATE` postbacks), not a JSON API.
  `wire.rs` (currently guessed JSON routes) does not match; the adapter must scrape HTML forms.
- HTML is `text/html; charset=utf-8`.
- TLS: the server presents a valid public cert (`CN=*.example.com`, Certum DV, expires 2026-11-20) but **omits the
  intermediate** `Certum DV TLS G2 R39 CA`. Browsers fetch it via AIA; curl and `reqwest` fail with "unable to get local
  issuer certificate". Fix: add `crates/provider-elmosanat/certs/certum-dv-tls-g2-r39-ca.pem` (from
  `http://certumdvtlsg2r39ca.repository.certum.pl/certumdvtlsg2r39ca.cer`, valid until 2039) to the client's
  trusted certs. Verified: `curl --cacert <system roots + that pem>` gets 200. Verification stays on by default; the user
  can switch it off in Settings («پذیرفتن گواهی بدون بررسی», config `accept_invalid_certs`) if the certificate
  expires or the chain changes, and every screen warns while it's off. When the leaf is renewed (Nov 2026) the
  intermediate may change; re-check then.
- `FGTServer` is a load-balancer cookie set by the office FortiGate; irrelevant to the client.
- Session cookie: `ASP.NET_SessionId` (set on first GET of the login page). It is the only session cookie; there is no
  `.ASPXAUTH`. Verified with `scripts/office-check.py` on 1405/07/25: after login the jar holds only
  `ASP.NET_SessionId` (+ `FGTServer`).

## Login (`/eosLogin.aspx`)

Form `form1`, `POST ./eosLogin.aspx`, fields:

| field | value |
|---|---|
| `__LASTFOCUS`, `__EVENTTARGET`, `__EVENTARGUMENT` | empty |
| `__VIEWSTATE`, `__VIEWSTATEGENERATOR`, `__VIEWSTATEENCRYPTED`, `__EVENTVALIDATION` | copied from the GET |
| `txtUserName` | username |
| `encryptedPass` | password encoded per *user* encryption type (below) |
| `encryptedNewPass` | password encoded per *system* encryption type |
| `submitClicked` | `true` |
| `btnSubmit` | `ورود` |

The plain password input (`txtPassword`) has no `name`, so the password itself is never posted.

### Encryption type lookup: `GET /Handlers/SecurityManager.ashx?methodName=...`

No auth needed. Responses are JSON.

- `Init` → `{"IsActvieSecurity":false,"PasswordParam":{"UserPassMinLength":10,...}}` (password policy, unused for login)
- `GetSystemEncryptionType` → `0` (bare number)
- `GetUserEncryptionType&userName=<u>&isChangingDb=false` → `{"Success":bool,"Result":0|1,"Message":"..."}`

`0` = OldEncoding, `1` = Sha256.

An unknown or empty `userName` answers `{"Success":false,"Message":null,"Result":0}`; a real one `Success:true`
(checked 1405/07/29). No password is involved, so Setup's «تست اتصال» (`ElmoProvider::probe`: the login page from a
fresh jar, then these lookups) tells whether the personnel number exists without risking a failed login.

### Encodings (from `/Scripts/Security/SecurityManager1.js`)

- **Sha256**: `hex(sha256(password)).to_uppercase()`. sjcl hashes the JS string as UTF-8.
- **OldEncoding** (`eosEncode`): for each char at index `i` (0-based), take its windows-1256 byte `b`,
  compute `c = b ^ (0x1F * (i + 1))`, and keep `char(c)` unless `c` is 10 or 13.
  For `i >= 8`, `0x1F * (i + 1)` exceeds 255, so `c` can be a code point above 0xFF. The form posts
  the resulting string as UTF-8 (page charset), so build it as a `String` of those code points and let
  form-urlencoding handle it.

A character with no windows-1256 byte (e.g. Persian digits `۱۲۳`) makes the site's JS throw, so such a password
cannot log in with OldEncoding at all; the Rust encoder should return an error, not substitute.
`scripts/office-check.py` implements both encodings; it was checked byte-for-byte against the site's own JS.

**Verified end to end** (`scripts/office-check.py`, run at the office 1405/07/25): user encryption `0` (OldEncoding),
login `POST` → `302 Location: /eosWinkartWeb/default.aspx`, then the eosDayWork postback returned 20 rows.
`GET /eosLogin.aspx` (the logout link) **ends the session**: the next page request gets the 302 to login. So the client
must never GET the login page while it holds a session it wants to keep; log in again from a fresh cookie jar.
**Failed login** (captured 1405/07/27, `eosLogin.post-failed.html`): a wrong password answers `200` with the login
page again, `span#lblError` «اسم کاربری یا رمز ورود صحیح نمی باشد», and now a **captcha**
(`img#imgCaptcha` → `eosWinkartClass/CaptchaHandler.ashx`, input `txtCaptcha`, «به حروف کوچک و بزرگ حساس نیست»).
The captcha belongs to that session only: a fresh `GET /eosLogin.aspx` without the cookie has none, and a correct login
from a fresh cookie jar right after the failure succeeded (`302` to `default.aspx`). The client always logs in from a
fresh jar, so it never meets the captcha; it reports the failed page as `InvalidCredentials`, and a stored password
that is rejected is forgotten so the poll loop stops trying it (whether repeated failures lock the account is unknown).

**Rust client verified** (contract suite, 1405/07/27): login with the bundled intermediate, Mehr punches
(31) and leaves (2), a one-day range, 20 daily results, the 365-day work calendar, leave balance (`118:17` / `204:57`,
same as 07/25), the overtime archive (still empty, 0 rows) and dead-session detection all pass. The server still sends
no intermediate; the leaf is unchanged (Certum DV TLS G2 R39, expires 2026-11-20).

If `GetUserEncryptionType` fails, the page still submits with `encryptedPass` empty and lets the server
report the error.

## After login

Login redirects to `/eosWinkartWeb/default.aspx` (profile page). All app pages live under
`/eosWinkartWeb/`. Logout is a plain link to `../eosLogin.aspx`.

There is no JSON API. Every page is a WebForms page with an UpdatePanel (`Sys.WebForms.PageRequestManager`),
and most also use Telerik RadAjax and RadGrid. Data grids are **empty on GET** (`tr.rgNoRecords`,
"اطلاعاتی برای نمایش موجود نیست"). Rows only appear after a postback on the page's View/Search button.
The server keeps the last query **per session**: after a View, a later plain GET of the same page shows those rows
again (`fixtures/elmosanat-html/eosDayWork.get.html` is such a page). Always post back with explicit inputs; never
trust what a GET shows.
Form field names are prefixed `ctl00$ContentPlaceHolder1$`; grid ids are prefixed `ctl00_ContentPlaceHolder1_`.
Buttons are `type=button` with `onclick="__doPostBack('ctl00$ContentPlaceHolder1$btnX','')"`, so a postback
is `__EVENTTARGET=<button name>` plus the hidden fields from the GET.

**Verified recipe** (replayed with `fetch` on `eosDayWork.aspx`, `mergeIOInDates.aspx`, `eosIOInfo.aspx`):

1. `GET page.aspx` and parse `form1`.
2. Copy every named element except buttons and unchecked radios/checkboxes, including `__VIEWSTATE`,
   `__VIEWSTATEGENERATOR`, `__VIEWSTATEENCRYPTED`, `__EVENTVALIDATION`, the `*_ClientState` fields
   and `ctl00_SiteMenu1_siteMenu_ClientState`.
3. Overwrite the inputs (e.g. `ctl00$ContentPlaceHolder1$txtbeginDate=1405/07/01`).
4. Set `__EVENTTARGET=ctl00$ContentPlaceHolder1$btnSubmit`, `__EVENTARGUMENT=` (empty).
5. `POST page.aspx`, `application/x-www-form-urlencoded`, **no** `X-MicrosoftAjax` header.
   The response is a full HTML page (200, ~110 KB) with the filled grid. Not the async delta format.

**Expired or missing session**: any page answers `302 Location: /eosLogin.aspx?ReturnUrl=%2feosWinkartWeb%2f<page>`.
Treat that redirect as `401`.

Date fields are Jalali `YYYY/MM/DD` text inputs with a MaskedEditExtender (`txtbeginDate`, `txtEndDate`),
defaulting to today (`1405/07/25`) on report pages and to the whole year (`1405/01/01`–`1405/12/29`) on archives.

### Read-only pages (what the adapter needs)

| page | menu label | inputs | View button | grid id | columns (RTL order as rendered) |
|---|---|---|---|---|---|
| `eosIOInfo.aspx` | ورود و خروج در بازه | `txtbeginDate`, `txtEndDate` | `btnSubmit` (submit) | `grdIOInfo_ctl00` | تاریخ ورود، روز هفته، ساعت ورود، ساعت خروج، تاریخ خروج، میزان حضور |
| `eosIOInfoCurrent.aspx` | ورود و خروج در دوره | `ddlPeriod` 0–12, default = current period (8 on 1405/07/25) | `btnSubmit` | `grdIOInfo_ctl00` | as `eosIOInfo` + 4 flag columns |
| `mergeIOInDates.aspx` | گزارش کامل ترددها در بازه | `txtbeginDate`, `txtEndDate` | `btnSubmit` | `grdIOInfo_ctl00` | روز، تاریخ، ساعت ورود، ساعت خروج، تاریخ خروج، نوع، وضعیت، مرحله |
| `mergeIO.aspx` | گزارش کامل ترددها در دوره | `ddlPeriod` | `btnSubmit` | (not yet seen) | |
| `eosDayWork.aspx` | مشاهده کارکرد روزانه | `txtbeginDate`, `txtEndDate` | `btnSubmit` | `grdWorkDetail_ctl00` | تاریخ، روز هفته، کل کسر کار، کل اضافه کار، مرخصی، ماموریت، میزان حضور |
| `eosPeriodWork.aspx` | مشاهده کارکرد دوره ای | `ddlPeriod`, `ddlYears` 1401–1406 | `btnShowPeriodWork` | (not yet seen) | |
| `eosMoghayerat.aspx` | گزارش مغایرت | `txtbeginDate`, `txtEndDate` | `btnSubmit` | `grdIOInfo_ctl00` | تاریخ ورود، روز هفته، ساعت ورود کارت زنی، ساعت ورود، ساعت خروج کارت زنی، ساعت خروج، تاریخ خروج کارت زنی، تاریخ خروج |
| `vacationList.aspx` | آرشیو برگه های مرخصی | dates + `ddlSerachKind` | `btnSearchRequest` | `grdVacationList_ctl00` | نوع مرخصی، شماره برگه، نوع دیتابیس، سال، تاریخ شروع، ساعت شروع، تاریخ پایان، ساعت پایان، تاریخ درخواست، وضعیت، توضیحات |
| `ioList.aspx` | آرشیو برگه های ورود و خروج | dates + `ddlSerachKind` | `btnSearchRequest` | `grdIOrequest_ctl00` | تاریخ، ساعت، ورود/خروج، نوع برگه، ساعت ثبت، تاریخ ثبت، وضعیت، سال، نوع پایگاه داده |
| `missionList.aspx` | آرشیو برگه های ماموریت | dates + `ddlSerachKind` | `btnSearchRequest` | `grdMamoriatList_ctl00` | نوع ماموریت، نوع دیتابیس، شماره برگه، تاریخ/ساعت شروع، تاریخ/ساعت پایان، تاریخ درخواست، وضعیت، سال |
| `extraWorkReqList.aspx` | آرشیو مجوز های اضافه کار | dates + `ddlSerachKind` | `btnSearchRequest` | `grdExtraWorks_ctl00` | شماره برگه، تاریخ/ساعت شروع، تاریخ/ساعت پایان، تاریخ درخواست، وضعیت، سال |
| `Inbox.aspx` | پیامهای دریافتی | – | – | `grdInbox_ctl00` | عنوان، تاریخ ارسال، تاریخ مشاهده |

`ddlSerachKind` (sic) on archive pages: `1` new / in progress (default), `2` approved, `3` rejected,
`4` returned, `5` all, `7` suspended. This maps onto `ApprovalStatus`; "returned" and "suspended" are new states.

**Periods** (`ddlPeriod`, from the user): period N runs from the **21st of Jalali month N−1 to the 20th of month N**.
Period 7 = 1405/06/21–1405/07/20; period 1 starts 21 Esfand of the previous year. On 1405/07/25 the current period is
`8` (07/21–08/20), which is why it is the default. The system's monthly totals (`eosPeriodWork`, leave balance "to end of
previous period") are per period, **not per Jalali month**. CLAUDE.md's "monthly balance" should follow periods;
flag this before changing `rules::evaluate_month`.

### Request forms (write paths; never submitted during exploration)

| page | fields | submit button |
|---|---|---|
| `addVacation.aspx` | `ddlVacationList` (`2` استحقاقی روزانه, `1` استحقاقی ساعتی, `3` استعلاجی, `4` استعلاجی خانم ها), `txtbeginDate`, `txtEndDate`, `txtDescrption` (sic). Choosing `1` posts back (`__EVENTTARGET=…$ddlVacationList`) and adds `txtBeginTime`, `txtEndTime` (mask `99:99`; dates `9999/99/99`). Fixture: `addVacation.hourly.post.html`. `4` (the women's day off) is sent like `3`, but its page after choosing it was never captured, so the submit checks `txtbeginDate`/`txtEndDate` are there before filling them; its archive name is assumed to be the list's «استعلاجي خانم ها». | `btnSubmit` «ثبت مرخصی» via `WebForm_DoPostBackWithOptions(…, validation=true)` |
| `addIoInfo.aspx` | `txtbeginDate`, `txtBeginTime`, `rdbIO` (`1` = ورود in, default; `2` = خروج out), `txtDescript` | `btnSubmit` «ثبت» |
| `addMission.aspx` | `ddlMissionList` (`2` daily, `1` hourly), `ddlCity`, dates, `txtPlace`, `txtDescrption` | `btnRegisterMission` |
| `addExtraWorkRequest.aspx` | `txtbeginDate`, `txtEndDate`, `txtBeginTime`, `txtEndTime`, `txtDescript` | `btnSubmit` «ثبت» |

**Leave balance** is on a plain `GET addVacation.aspx`: `span#ctl00_ContentPlaceHolder1_lblremainUptoPeriod`
(مانده مرخصی تا پایان دوره قبل, e.g. `118:17`) and `span#ctl00_ContentPlaceHolder1_lblremainUptoYearbyPeriod`
(مانده مرخصی تا پایان سال, e.g. `204:57`). Hours can exceed 99.

A submit answers with the form again, the message in `span#…_lblError` (then a red `*`, the form's validator mark):
`درخواست مورد نظر با موفقیت ثبت شد` (no request id), or `درخواست تکراری است` when the same date, time and direction was filed
before (seen 1405/08/11, for requests still open).

Each request page also has `btnWorkCalendar` «تقویم کاری» (work calendar). See "Work calendar" below.

## Data observed (Mehr 1405, one employee)

All numbers and dates in the HTML use **Persian digits** (`۱۴۰۵/۰۷/۲۲`, `۰۹:۰۲`). Weekday names mix Arabic
and Persian letters (`يکشنبه` with U+064A), so never match on them; derive the weekday from the date.
Status strings also use Arabic `ي` (`تائيد نهايي`). Normalise `ي→ی`, `ك→ک` before comparing.

### `mergeIOInDates.aspx`: best punch source (one row per event)

Grid `grdIOInfo_ctl00`; header is a separate table `grdIOInfo_ctl00_Header`. Cell order in the DOM:
`[0] مرحله (stage), [1] وضعیت (status), [2] نوع (kind), [3] تاریخ خروج, [4] ساعت خروج, [5] ساعت ورود, [6] تاریخ, [7] روز`.

- kind `ورود` = in (time in cell 5), `خروج` = out (time in cell 4), `مرخصي ساعتي` = hourly leave
  (from = cell 5, to = cell 4, stage e.g. `تائید نهایی`), `مرخصي روزانه` = daily leave (no times; cell 6 = first day,
  cell 3 = last day when it spans several days, e.g. `1404/02/13`..`1404/02/14`).
- 1404/01/01–1405/07/25 in **one** postback: 753 rows, ~1 MB, no pager. Long ranges are fine.
- 19 months, 374 days with events: never an unpaired punch in processed data. Two days with two in/out pairs:
  `1404/02/15` (07:11–11:59, hourly leave 08:00–12:41, 12:42–17:11) and `1405/05/20` (08:11–17:11 *and* 09:41–17:44,
  overlapping). Earliest in 05:55, latest out 22:04. No overnight punches.
- status `انتقال داده شده` = transferred (processed); `تخليه قبل از انتقال` = read from the device but not processed yet.
  On 1405/07/25 at ~09:20 the newest data was 07/22, so **today's punches are not visible the same day**.
  "When can I leave today" therefore needs a manual first-in, or must tolerate missing data.
- Row background alternates `#C9DAE6` / `#FFFFFF` per day (cosmetic).
- Days with no events (Thu/Fri) simply have no rows. 07/21 (Tuesday, telework) had no rows either; whether that is "no punches" or "not processed yet" is unknown.

### `eosIOInfo.aspx`: paired view

Cells: `[0] میزان حضور, [1] تاریخ خروج, [2] ساعت خروج, [3] ساعت ورود, [4] روز هفته, [5] تاریخ ورود`.
In/out paired on one row; unprocessed punches appear unpaired on separate rows with presence `00:00`.
Hourly leave is not shown here (07/20 shows only 10:07–16:37, presence `06:30`).

### `eosIOInfoCurrent.aspx` (period view)

Same grid plus 4 flag-image columns (`پرچم روشن: برگه اضافه کار / ورود و خروج / ماموریت / مرخصی`).
Unapproved rows are styled `background-color:Green` ("سطرهای سبز رنگ ورود و خروج های تائید نشده شما می باشند").
With the default period `8` (07/21–08/20) it showed only the unprocessed 07/22 punches, the only data in that period so far.

### `ioList.aspx`: manual punch requests (source = manual)

Cells: `[0] (blank), [1] نوع پایگاه داده = 1, [2] = 10 (hidden code), [3] = 1 in / 2 out (hidden code), [4] وضعیت,
[5] تاریخ ثبت, [6] ساعت ثبت, [7] نوع برگه (blank), [8] ورود/خروج, [9] ساعت, [10] تاریخ, [11] request id (e.g. 111415)`.
Most Mehr punches were manual requests filed together on 07/18, so `PunchSource::Manual` has to come from
joining this list with the punch report (same date + time + direction). The punch report itself has no source column.

### `vacationList.aspx`: leaves

Cells: `[0] توضیحات, [1] وضعیت, [2] تاریخ درخواست (MM/DD, no year), [3] ساعت پایان, [4] تاریخ پایان, [5] ساعت شروع,
[6] تاریخ شروع, [7] سال, [8] نوع دیتابیس, [9] شماره برگه (request id), [10] نوع مرخصی`.
Kinds seen: `استحقاقي ساعتي` (hourly, has times), `استحقاقي روزانه` (daily, no times), `استعلاجي` (sick, multi-day range).
Status seen: `تائيد نهايي`. No pager with 11 rows: a grid that fits on one page has none.

### Editing and withdrawing a request (not captured)

The archives carry a «حذف» button (`ctl00$ContentPlaceHolder1$btnDelete`) on all of `ioList`, `vacationList`,
`extraWorkReqList` and `missionList`, and «ویرایش» (`btnEdit`) on `vacationList`. They are not in the grid: the RadAjax
settings name them as updating the details panel (`pnlIoDetail`, `pnlvacationDetail`, `pnlMissionDetail`), which a
row click fills (`EnablePostBackOnRowClick: true`; probably `__EVENTTARGET = <grid UniqueID>`,
`__EVENTARGUMENT = RowClick;<row index>`, the index from the row's `…_ctl00__N` id). Neither the answer to the row
click nor to «حذف» was ever captured, so Shenavar doesn't edit or withdraw requests yet (decided 1405/08/16:
capture first). `python3 -I scripts/office-check.py --capture-requests` saves both, the delete only for an id you
type (a throwaway request), as `fixtures/elmosanat-html/{ioList,vacationList}.{open,select-row,delete}.post.html`.
Check those for names and notes before committing them.

### Paged archives

The archive grids show **20 rows a page**, newest day first; the punch report and `eosDayWork` never page. `ioList.post.html`
is page 1 of 7 (`صفحه 1 از 7, مورد 1 تا 20 از 130`), and only that page was captured. Reading just the answer to Search
silently loses everything older: with more than 20 open requests, 1405/07/21 never reached Shenavar, and `submit` filed it
again. So `archive` follows the pager: `input.rgPageNext` is posted back as `__EVENTTARGET` (read its `name` from
the page, its `ctl` number depends on the links shown) until `div.rgInfoPart` says the last page. Whether Search goes back to
page 1 by itself is unknown, so the next filter starts from a fresh GET. Checked on the real server 1405/08/11: a year from
1405/01/01 read 130 approved and 23 open requests (the first page alone gave 20 of each).

### `eosDayWork.aspx`: the system's own daily result

Cells: `[0] میزان حضور, [1] ماموریت, [2] مرخصی, [3] کل اضافه کار, [4] کل کسر کار, [5] روز هفته, [6] تاریخ`. One row per calendar
day including Thu/Fri (all `00:00`). Ends at the last processed day (07/20 on 07/25).

Checked against `rules`:

| date | punches | system | `rules` | |
|---|---|---|---|---|
| 07/01 | 07:13–17:45 | presence 09:00, overtime 01:32 | overtime 1:32 | match (presence capped at 9:00, surplus shown as overtime) |
| 07/04…07/18 | nine hours, e.g. 07:31–16:31 | presence 08:31, overtime 00:29, deficit 00:29 | 0 | match (net) |
| 07/20 | leave 08:00–10:07, 10:07–16:37 | presence 06:30, leave 02:07, deficit 00:23 | deficit 0:23, 2:07 leave | match |
| 07/19 | leave 08:00–11:26, 11:26–16:26 | presence **05:34**, leave 03:26, deficit **00:00** | deficit 1:00 | **mismatch, open question** |

07/19 shows presence 5:34 for a 5-hour stay (presence + leave = 9:00); it is one of the "waived" days below.

#### How the system computes a day (from 571 days, 1404/01/01–1405/07/25; fixture `eosDayWork.1404-1405.post.html`)

The system reports **gross** deficit and overtime for each day, never netted:

- presence = time inside 08:00–17:00 (union of intervals, so overlapping pairs are not double-counted), max 9:00
- deficit (`کل کسر کار`) = 9:00 − presence − leave
- overtime (`کل اضافه کار`) = time before 08:00 + time after 17:00
- e.g. `1405/01/24` 09:01–19:11 → deficit 1:01, overtime 2:11; `1405/02/26` 09:52–17:55 → deficit 1:52, overtime 0:55

For 1405, **overtime − deficit equals our `rules` result on every regular day**: of 134 days with events, 7 were daily
leave; of the other 127, 109 match exactly and the 18 below do not (including the hourly-leave days 05/25, 07/20). So
the CLAUDE.md formula matches the system's *net* figure, but the UI must not show the system's gross numbers as if they
were ours, and the period summary reports them separately (`اضافه کار مجاز`, `کسر کار`). Whether payroll nets them
across the period, as CLAUDE.md assumes, is not visible here.

The 18 mismatches in 1405:

- **Work on a holiday** (`1405/04/13`–`04/16`, holidays in the work calendar): nine hours (e.g. 07:50–16:50) → presence 0, overtime 9:00.
  Also `1404/08/29` (Thursday) 11:27–17:42 → overtime 6:15. So work on a day off counts in full as overtime.
- **"Waived" days**: `1405/04/21, 04/24, 04/31, 05/03, 05/07, 05/17, 05/18, 05/19, 06/22, 06/23, 06/25, 06/28, 06/30, 07/19`.
  Presence is pinned at 9:00 (5:34 + 3:26 leave on 07/19), deficit is 0 whatever the times (e.g. 09:15–16:19), and only
  before-08:00/after-17:00 counts as overtime. Other days in the same weeks *do* get deficits (05/24, 05/26, 06/07…),
  so these are specific dates, most likely announced short or off days. They are not marked in the work calendar. Ask HR.
- The only 1405 days with in after 10:00 or out before 16:00 are 05/25, 07/19 and 07/20, and each has a morning leave
  that makes `L` = 0, so the
  **doubling of `L`/`E` is untested against the system**.

1404 used a different rule: arrivals between 08:00 and 10:00 were credited from 08:00 (`1404/01/16` 08:53–17:49 →
presence 9:00, overtime 0:49, no deficit), and an early leave cost only `17:00 − out` (`1404/02/24` 09:15–15:26 →
deficit 1:34). So the policy changed between 1404 and 1405, and `policy.toml` needs a version per year.

Other answers from the same data:

- **Full-day leave = 9:00** in the leave column (`1404/02/13`, `1404/03/13`, …), so `daily_leave = 9:00` is right.
- **Mid-day hourly leave** is clipped to the gap: `1404/02/15` leave 08:00–12:41 with a gap 11:59–12:42 → leave 0:42.
- **Evening hourly leave** works: `1404/05/13` 09:25–14:40 + leave 14:40–17:00 → leave 2:20, no deficit (1404 rule).

### `eosPeriodWork.aspx`: monthly summary

`ddlPeriod` offers 1–7, 10–12 (8 and 9 missing) and `ddlYears`; period 7 / 1405 = 06/21–07/20 (leave 5:33 = 3:26 + 2:07).
Values are in spans: `lblRozKarKard` روز کارکرد 23, `lblSaatKarkard` ساعت کارکرد 196:41, `lblEzafekariMozaj`
اضافه کار مجاز 11:53, `lblKasreKar` کسر کار 04:46, `lblMorakhasiEstehghaghi` مرخصی استفاده شده 05:33,
`lblMorakhasiBedoneHoghogh` مرخصی بدون حقوق 00:00, `lblMamoriat` ماموریت 00:00.
Each is the sum of the period's days in `eosDayWork` (23 working days). The 11:53 overtime includes 06/21–06/31 (e.g. 06/22 1:32,
06/25 1:28, 06/28 0:42, 06/30 0:46).
Not yet summed exactly against the daily rows.

### `eosPeriodWorkDetail.aspx` and its print-out: the period report (seen 1405/08/20)

`eosPeriodWorkDetail.aspx?Period=<b64>&perno=<b64>&year=<b64>` (each value base64: `1`, the personnel number padded
with spaces, `1405`) is «جزئیات کارکرد دوره ای دوره ۱ سال ۱۴۰۵»: a grid of the period's days (تاریخ ورود، روز هفته،
ساعت ورود، ساعت خروج، تاریخ خروج، میزان حضور) under tabs «ورود و خروج ها / مرخصی ها / ماموریت ها / جزئیات کارکرد /
جزئیات مرخصی», then blocks of label/value spans: «جزئیات کارکرد» (کارکرد, روز کارکرد, روز حضور, روز با حقوق…),
«جزئیات کسر کار», «جزئیات اضافه کار» (the many kinds), «جزئیات مرخصی» (با حقوق, سهمیه, مانده…), «جزئیات ماموریت», and the
holiday figures. Shenavar does not read it. It holds `a#ctl00_ContentPlaceHolder1_hlPrint` (`target="_blank"`), the
print-out:

`GET /eosWinkartWeb/reports/rpPersonelPeriodWorkDetail.aspx?Y=1405&POM=P&P=1` is a **Stimulsoft Reports.Web 2018.2.2**
viewer (`StiWebViewer`, `StiJsViewer`), «گزارش کارکرد دوره ای» of a few pages (the days in a table). No personnel number
in the URL: the session says whose it is. `Y` is the year, `POM=P` a pay period, `P` the period (named by the month it
ends in, like `ddlPeriod`: 1 = 12/21–01/20). Period 1 and 7 of 1405 answered; `POM=M`, `P=13`, `Y=1500` and no query
at all answer **500**. It is not known whether every period 1–12 exists (the monthly summary's dropdown lacked 8 and 9 on
1405/07/25).

The viewer's Save menu exports it (many formats: Pdf, Word2007, Excel2007, Html, Rtf, Odt, Csv, images…). Saving posts
a form built by `StiJsViewer.postExport` → `createPostParameters` to the **same URL** (query included):

- `stiweb_component=Viewer`, `stiweb_action=ExportReport`, and
- `stiweb_parameters` = base64 (UTF-8) of a JSON object: `viewerId` (`StiWebViewer`), `formValues` `{}`, `clientGuid`,
  `drillDownGuid` null, `cacheMode` `ObjectCache`, `cacheTimeout` 30, `cacheItemPriority` `Default`, `pageNumber` 0,
  `zoom` 100, `viewMode` `SinglePage`, `showBookmarks` true, `openLinksWindow` `_blank`, `chartRenderType`
  `AnimatedVector`, `reportDisplayMode` `Table`, `drillDownParameters` `[]`, `editableParameters` null,
  `useRelativeUrls` true, `passQueryParametersForResources` true, `passQueryParametersToReport` false, `version`
  `2018.2.2`, `reportDesignerMode` false, `exportFormat` and `exportSettings` (the viewer's defaults for the format:
  Pdf has 30-odd keys, `UseUnicode` true and `EmbeddedFonts` true keep Persian readable; Word2007 has six).

`clientGuid` is the viewer's id for the report it caches: the page carries it in its inline script,
`"clientGuid":"<32 hex>"`. A fresh GET's guid is enough: **no "load the report" step is needed first** (the viewer's
own first request, `GetReport`, is skipped). The answer is the file: `200`, `Content-Type: application/pdf` (86 KB for
period 1) or `application/vnd.openxmlformats-officedocument.wordprocessingml.document` (9 KB), `Content-Disposition:
attachment; filename="Report.pdf"` (`Report.docx`). An expired session redirects to the login page, as on every page.
**The report's page needs the detail page first.** The app's first version went straight to it and got a bare
500 «Runtime Error» (3420 bytes, custom errors on) on a fresh login, three times, for period 8 of 1405, while the same
URL gave the page to a browser session that had opened `eosPeriodWorkDetail.aspx` (1405/08/20). Sending a browser's
`User-Agent`/`Accept`/`Accept-Language` did not change it, nor do the `Referer` or the `/eosWinkartWeb/reports`
`FGTServer` cookie matter (tried in the browser). So the client now takes the browser's route: `GET eosPeriodWork.aspx`
→ `ddlPeriod`/`ddlYears` (a year change posts back to `ddlYears`) → `btnShowPeriodWork` → `btnMahWorkDetail`, which
redirects to `eosPeriodWorkDetail.aspx?Period=&perno=&year=` (built by the server: base64, the personnel number
right-aligned in ten characters) → `GET` that page → its `hlPrint` href → the report. That the detail page is what the
report needs is inferred, not seen in the server's code, but taking this route fixed it in the app the same day
(1405/08/20, period 8 of 1405 as PDF). If it ever fails again, compare with a browser session that went straight to the
report.

`ElmoProvider::period_report` does this (the route, GET the report, read the guid, POST), read-only and sent again like any read;
`provider-elmosanat/tests/contract.rs` (`period_report_exports`) checks it at the office. The mock and replay mode
generate their own tiny files (the real one has the user's name in it, so none is kept).

### `eosMoghayerat.aspx`: discrepancy report

Cells: `[0] تاریخ خروج, [1] تاریخ خروج کارت زنی, [2] ساعت خروج, [3] ساعت خروج کارت زنی, [4] ساعت ورود, [5] ساعت ورود کارت زنی, [6] روز هفته, [7] تاریخ ورود`.
Compares recorded vs card-reader times; all equal for Mehr. 07/19 is absent.

### Work calendar (holidays)

`POST addVacation.aspx` with `__EVENTTARGET=ctl00$ContentPlaceHolder1$btnWorkCalendar` (no other inputs; it only
displays, nothing is submitted) returns the page with grid `workCalendar_calendarGrid_ctl00`: **one row per day of
the Jalali year** (365 rows for 1405). Cells: `[0] وضعیت, [1] تاریخ, [2] روز هفته`.

- `روز کاری` (workday), row style `background-color:LightBlue`: 246 days
- `تعطیل رسمی` (official holiday), row style `background-color:OrangeRed`: 119 days = 104 Thu/Fri + 15 others

Non-weekend holidays in 1405: 01/01–01/04, 01/12, 01/25, 03/06, 04/03, 04/13–04/16, 05/13, 05/21, 06/08.
No Thursday or Friday is marked as a workday.
This answers "where does the holiday list come from": read it from here instead of a user-edited config list.

### `default.aspx`: profile and today's birthdays (seen 1405/07/29)

Where login lands. A plain GET (no postback) shows a «مشخصات فردی» table, laid out right to left: each value is a
`td` (`RightTD`, the date `RightTDltr`) followed by its label `td.LeftTD` ending in `:`. So the reader takes each
`td.LeftTD` and the cell before it, by label (`same_label`: the page writes Arabic ي, e.g. `عمومي`).

- Labels, in page order: `نام و نام خانوادگی`, `تاریخ تولد` (`YYYY/MM/DD`, Persian digits), `شماره پرسنلی`,
  `کد ملی`, `شماره شناسنامه`, `نام پدر`, `محل تولد`, `وضعیت تاهل`, `قسمت` (seen: `Other`), `گروه کاری`
  (seen: `عمومي`). Some label cells are only `&nbsp;`. National code, ID number, father, birthplace and marital
  status were empty for the one user seen; the app never reads them.
- `img#ctl00_ContentPlaceHolder1_imgPersonImage`: `../eosWinkartWebFiles/man.png`, a placeholder. Not fetched.
- Under the table, after an `<hr>`, one `td.RightTD colspan=6` per colleague with a birthday today:
  `سالروز تولد<name> مبارک باد <br>` (no space before the name), then empty `RightTD` rows.

`default.get.html` is built from this: the master page of `addIoInfo.get.html` around the profile table's real
markup, with every value made up (the real page names the user and a colleague).

## Captured fixtures

`fixtures/elmosanat-html/` holds the real pages from this session, one file per request, listed in `index.json`
(page, method, `__EVENTTARGET`, inputs). `*.get.html` is the empty form; `*.post.html` is the View/Search result
for 1405/07/01–07/25 (archives: kind `5` = all; period work: period 7 / 1405; `addVacation.work-calendar.post.html`
is the calendar). Sanitized: `__VIEWSTATE`, `__EVENTVALIDATION`, `__VIEWSTATEGENERATOR` = `SANITIZED`; name
(`#ctl00_lblName`) = `کاربر نمونه`; personnel number (`#ctl00_lblPerno`) = `۹۹۹`; resource query strings stripped.
The attendance data (times, dates, request ids) is real. `default.get.html` is the exception: layout only, all
values made up (see above).

These are the inputs for the HTML parser tests and for `mock-elmosanat --mode replay` (match on page + method +
`__EVENTTARGET`, since all inputs travel in the POST body, not the query string).

## Open questions from this capture

- The 14 "waived" days (list above): what were they, and how will the app know about the next one? They are not in the
  work calendar.
- Does payroll net overtime against deficit across a period, or treat them separately (the system reports both)?
- Core-hour doubling (`L`, `E`) has no 1405 example to check against.
- What a failed login and a successful request submit return.
- How often are device punches "transferred"? Today's punches were not visible at 09:20.
- Work calendar lists no non-weekend holiday after 06/08. Not entered yet, or does the calendar really have none?
  Re-read it every sync rather than caching it once a year.
