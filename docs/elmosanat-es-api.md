# New Elm-o-Sanat (es.example.com): observed API

Captured 1405/08/20 (2026-11-11) from the user's logged-in browser session on `https://es.example.com/home`, plus
the app's public JS bundles (build `20260817100848`). Read-only: only GETs and the POST reads the app itself sends on
its own screens. Nothing was submitted, edited or withdrawn, and no login was tried. No credentials, tokens, ids or
names are recorded here; `{E}` stands for the employee's `BusinessPartnerId`.

Re-captured 1405/08/23 (2026-11-14) at the office, same build: every read below was called again and saved, so the
adapter can be built away from the office.

The full route list (1363 routes, 261 controllers, admin screens included) is in
[`elmosanat-es-routes.json`](elmosanat-es-routes.json). This file covers what an employee account can reach and what
Shenavar needs. Alongside it:

- [`fixtures/elmosanat-es-json/`](../fixtures/elmosanat-es-json/): 86 real answers (59 routes), scrubbed, with an
  `index.json` (route, method, query, body, status, file);
- [`elmosanat-es-schema.md`](elmosanat-es-schema.md): every field of every captured answer with its type and a sample,
  generated from those fixtures by `scripts/es-schema.py` (the source for the adapter's serde structs).

## What changed

The new system is a **JSON REST API** behind a React/MUI single-page app. It is not the WebForms site
(`eos.example.com`) that `provider-elmosanat` scrapes. None of `wire.rs`, `html.rs`, `pages.rs`, `login.rs` or
`render.rs` applies: there is no `__VIEWSTATE`, no HTML grid, no XOR/SHA password encoding, no session cookie. The
adapter and `mock-elmosanat` needed a new JSON implementation: `crates/provider-es` (read-only when built
1405/08/26 from the fixtures; it files manual punches since 1405/08/27, from the user's recorded request, see Write
paths) and `mock-elmosanat --mode es-replay` (which keeps its own archive and takes only the «+» form's body). The old
adapter stays. Nothing in development is sent to the real server: tests run on the mock, and the real system sees a
filing only when the user presses «ارسال» in the confirm dialog.

| | old (`eos.example.com`) | new (`es.example.com`) |
|---|---|---|
| shape | ASP.NET WebForms, HTML pages, postbacks | React SPA + ASP.NET Web API, JSON |
| API host | same host | `https://eslic.example.com/api/` |
| auth | `ASP.NET_SessionId` cookie | `Authorization: ETSBearer <JWT>`, 30 min, plus a refresh token |
| password | XOR (`eosEncode`) or SHA-256, by user | plain text in the JSON body (over TLS) |
| dates | Persian digits in HTML | ASCII Jalali strings (`"1405/08/20"`) and ISO local datetimes |
| periods | read from pages | numeric `periodId` (pay periods, 21st → 20th) |

## Transport

- The SPA is at `https://es.example.com` (paths `/home`, `/login`, `/offline`, `/updating`, `/Sso`, `/QRvsBarcode`).
  Screens open as tabs inside `/home`, not as routes.
- `GET /config.json` (no auth) gives the API base:
  `{"baseUrl": "https://eslic.example.com/", "baseUrl2": "http://localhost:44380/", "aiBaseUrl": "", "visitorBaseUrl": "http://localhost:5066/"}`.
  The app races `GET {baseUrl}Home/Test` against `GET {baseUrl2}Home/Test` and uses the first to answer, plus `api/`.
  `baseUrl2` and `visitorBaseUrl` are leftover dev values; a client should use `baseUrl` only.
- If `config.json`'s response has a non-zero `updating` header, the app shows `/updating` (maintenance mode).
- `Home/Test` answers 200 with an HTML page, no auth. A cheap reachability probe.
- TLS: `eslic.example.com` presents `CN=*.example.com` (Certum DV TLS G2 R39 CA) **with the full chain**
  (`openssl s_client`: verify OK with the system roots; the old host omitted the intermediate). `es.example.com`
  has the same leaf and curl verified it; its chain wasn't listed. The leaf
  **expires 2026-11-20**; re-check the chain after renewal.
- The API answers CORS and sends a strict CSP; irrelevant to a native client. The SPA (`es.example.com`) sends no CSP.
- **Office network only, most likely, like the old server.** On 1405/08/23 the office DNS answered `es.example.com` →
  `10.0.0.11` and `eslic.example.com` → `10.0.0.18` (private addresses, reached over the office LAN; `curl
  --noproxy '*'` works there, the proxy isn't needed), while public DNS (Cloudflare) answers NXDOMAIN for both: the
  names exist only inside. `eos.example.com` → `10.0.1.9` the same way. Whether a company VPN reaches them
  from home is untested.

### Headers

| header | needed | notes |
|---|---|---|
| `Authorization: ETSBearer <accessToken>` | **yes** | `Bearer` (standard) gets 401, as does no header |
| `culture` | no | `0` = Persian (the default when absent), `1` = English. **`1` also switches dates to Gregorian** (`GetCurrentPeriod` → `"2026/10/13"`), so never send `1` |
| `X-Correlation-Id` | no | the app sends a browser-fingerprint hash; any value or none works |
| `Content-Type: application/json` | for POST | |

Checked with plain `fetch` calls from the tab (1405/08/20): only the `Authorization` header is required.

## Auth

### Login: `POST api/Auth/Login`

```json
{"username": "<personnel no>", "password": "<plain>", "CaptchaText": null, "LoginType": 0, "IsForceToLogOut": false}
```

`IsForceToLogOut: true` is what the browser sends (server setting below); with one session allowed per user it
most likely ends the other session. Shenavar sends `false`, gets the 202 below if the user is logged in elsewhere, and
asks before retrying with `true`, **unless the user chose to close the other session always** (`config.close_other_session`,
on by default since 1405/08/27): then it sends `true` at login and also when it logs in again by itself after its session
was ended. Seen 1405/08/27: with the user's browser signed in, Shenavar's token refresh got a 401 and its login got the
202; a login from the browser ends Shenavar's session and the other way round, so using both at once makes them fight.

- The login page converts Persian/Arabic digits in both fields to ASCII and trims them; the password is otherwise sent
  as typed. No client-side hashing.
- `200` → `Data.AuthInfo {AccessToken, RefreshToken, ExpireDateTime, UserId}`, `Data.UserInfo {BusinessPartnerId,
  AccessLevelId, UserName, ForceChangePasswordAtNextLogon}`, `Data.IsShowRegion`. The app keeps all of these in
  `localStorage`.
- `202` → `Message`. With `IsForceToLogOut: false` the app then shows a dialog and retries; it reads as "this user
  already has a session" (inferred from the code). The server setting `IsForceToLogOut` is `true`, so the browser
  always sends `true`.
- `401` with `Data` → captcha required: `Data.CapchaImageBase64` (PNG); retry with `CaptchaText`. A new image is
  `POST Auth/GetCapchaImage`; `POST Auth/HasCapcha` → bool (not called).
- `402` → the app goes to `/Activation` (licence problem).
- Other errors: `Message` holds the reason (shown as is unless the status is 500).
- Variants, not used here: `Auth/LoginOTP {username, otp}` (`HasOTP` is false), `Auth/LoginByBiometric` (WebAuthn,
  `ActiveBiometricLogin` false), `Auth/CheckIsValidToBioLogin?username=`, `Auth/GenerateChallenge`,
  `Auth/RegistrationBiometric`.

**Single session.** `ApplicationSetting/GetSettings` reports `MaxIncomingSession: 1` and `IsForceToLogOut: true`.
So a Shenavar login will most likely end the user's browser session (and the browser's next login ends Shenavar's).
Not tested. The adapter should log in rarely, reuse its token and refresh it, and never "probe" by logging in.

Failed logins: `LoginTryCount: 5`, `LoginTryCountForCapcha: 2`, so the captcha appears after two failures and,
presumably, a lock after five (`Auth/GetUserInfo` has `LoginTryCount`, `LockEndDateTime`). Never retry a rejected
password.

### Token

- JWT, HS256, valid **30 minutes** (`exp − iat = 1800`). Claims: `ClitentId`, `UserId`, `RemoteAddress`, `IsForApi`,
  `RegionId`, `IsTemporary`, `nbf`, `exp`, `iat`. **`RemoteAddress` suggests the token is tied to the client's IP**;
  a token from the browser may not work from another address. Not tested.
- Refresh on 401: `POST {base}Api/Auth/ReloginWithToken` with `{"UserId": <AuthInfo.UserId>, "RefreshToken": "<..>"}`
  (current access token in `Authorization`, may be expired) → `Data {AccessToken, RefreshToken, ExpireDateTime}`.
  A failed refresh sends the app to `/login`. The refresh token rotates on each use (24 characters).
- Logout: `POST Auth/LogOut` (no body).
- Hard rule applies: the access token, refresh token and password never touch SQLite, config, logs or fixtures. Keep
  them in memory (the refresh token, if kept across restarts, only in the keyring like the password).

### Envelope and conventions

- Every answer is `{"Message": "<Persian text or empty>", "Data": <payload>}`. Errors keep the shape
  (`{"Message": "شما مجوز دسترسی به اجرای این برنامه را ندارید", "Data": null}` on 401, «شما مجوز عملیات مورد نظر را
  ندارید» on 403). A wrong method gets ASP.NET's `405 {"Message": "The requested resource does not support http
  method 'GET'."}`.
- Query hooks are GET when they have no body and POST when they do; every create/edit/delete is a POST (no PUT or
  DELETE anywhere).
- Dates: Jalali `yyyy/MM/dd` strings with ASCII digits (`"1405/08/20"`), both in query strings and bodies; date-times
  in bodies as `"1405/08/20 09:18"`. Server datetimes are ISO local (`"2026-11-11T09:18:00"`, Tehran time, no offset).
  Durations come as `"H:MM"` strings (`"9:00"`, `"138:40"`) and some as integer minutes.
- Entities are serialized with JSON.NET references (`$id`, `$ref`) and carry noise fields (`ChangeTracker`,
  `EntityDisplayName`, `PersistOn`, `PersistBy`, `RegionId`, `IsChecked`, `Error`).
- The employee's own id is implied by the token on most reads; some take `employeeId={E}` explicitly (the app fills
  it from `localStorage.businessPartnerId`).

## Developing away from the office

The server can't be reached from home, so work there starts from what was captured at the office:

| what | where |
|---|---|
| every route the app knows, with method and query | `docs/elmosanat-es-routes.json` |
| what an employee's screens call, request bodies, meanings | this file |
| real answers for every read Shenavar needs, scrubbed | `fixtures/elmosanat-es-json/` (`index.json` lists them) |
| each answer's fields, types and a sample | `docs/elmosanat-es-schema.md` (`python3 -I scripts/es-schema.py fixtures/elmosanat-es-json > docs/elmosanat-es-schema.md`) |

The fixtures are one employee's answers: ids equal to the employee's `BusinessPartnerId` are `100001`, `UserId`
`200001`, the personnel number and user name `1000`, the name «نام نمونه», IPs `10.0.0.1`, the card number `0000`,
coordinates `null`. Attendance times are moved by some minutes per day (the same as the old site's fixtures, with
the figures recomputed); periods and balances are real. The request archives are empty, because nothing
had been filed in the new system yet (see Open questions).

A way to build it without touching the server:

1. A `provider-es` crate (beside `provider-elmosanat`): serde structs from `elmosanat-es-schema.md`, deserialised from
   the fixtures in unit tests. Ignore the JSON.NET noise (`$id`, `$ref`, `ChangeTracker`, `Entity*DisplayName`) with
   `#[serde(default)]` structs that only name the fields Shenavar reads.
2. A JSON mode for the mock: replay `fixtures/elmosanat-es-json` by route + query, as `mock-elmosanat --mode replay`
   does for the HTML pages, then a sim mode (personas, requests going pending → approved) on the same shapes.
3. The adapter against the mock at home; read-only against the real server only at the office (a contract suite like
   `provider-elmosanat/tests/contract.rs`, run by hand there, never from CI).

The office step is where the user decides, because it needs Shenavar's own login (see Auth): with
`MaxIncomingSession 1`, a Shenavar login most likely ends the browser's session and vice versa, and whether a token
works from another IP is untested. Until then:

- Never send anything but reads while developing: no test requests, edits or withdrawals (the hard rules), and no
  retried or wrong-password logins (captcha after 2 failures, `LoginTryCount 5`).
- Never copy the browser's token into a shell, file or test. Reads from the browser stay in the tab (below).
- `GetCurrentPeriod` lags (Periods and years); period 8 was still not closed three days after its end. A test that
  expects "today's period" or a closed period's totals must use dates, not the system's idea of current.

## Mapping: what Shenavar needs → new endpoint

| Shenavar (today: `ElmoProvider`) | new endpoint(s) | status |
|---|---|---|
| `login`, session expiry | `POST Auth/Login`, refresh `POST Api/Auth/ReloginWithToken`, 401 = expired | read from code; login not tried |
| `probe` (does the user exist) | none without a password. `Home/Test` for reachability. `Auth/CheckIsValidToBioLogin?username=` exists but is a biometric check (not called) | open |
| `punches(range)` | `GET Shared/GetEmployeeIoInRange?fromDate=&toDate=` (any range, own punches) | seen |
| `leaves(range)` | approved: «کارکرد»; open ones: `GET EmployeePanelVacation/GetVacationRegisterationSheetsGridData?beginDate=&endDate=&requestState=` (read since 1405/09/07, every field optional: `json::LeaveRow`); day flags `VacationRequestFlagsWithId`, `HasConfirmedVacation`; `PeriodFunctionality/GetPeriodFunctionalityVacation` | endpoint seen, **row shape unknown** (no leaves in the new system yet) |
| `punch_requests` (archive) | `GET IoSheetsArchive/GetIoSheetsArchiveGridData?beginDate=&endDate=&requestState=` | endpoint seen, **row shape unknown** (empty) |
| `overtime_requests` (archive) | `POST DailyExtraWorkPermission/GetExtraWorkRegisterationSheets?beginDate=&endDate=&requestState=` body `{}` | endpoint seen, row shape unknown (empty). **Read since 1405/09/08** by the grid's column names, every field optional (`json::ExtraWorkRow`); hourly permits only, a daily one (no times) is left out |
| all requests at once | `POST EmployeeRequests/GetEmployeeRequests {employeeIds, fromDate, toDate, requestType, requestState, missionTypeId}` | read from code |
| `day_work` (system's daily result) | `GET DailyFunctionality/GetDailyFunctionalityData?periodId=&employeeId={E}&SelectedEmployeeOfManagerId={E}&IsReportHasExport=false` | seen |
| period summary | `GET PeriodFunctionality/GetPeriodFunctionalityFullDetail?periodId=&employeeId={E}` (and `…SimpleDetail`) | seen (all zero: period not closed) |
| periods | `GET ShareData/GetPeriodListByWorkingYear?workingYearId=` (pick the period by date), `GET Shared/GetCurrentPeriod` (lags: the open calculation period), `GET EmployeeSpecialWorkDeficitManagement/GetAllWorkingYearsForEmployee?employeeId={E}` | seen |
| `work_calendar` (holidays) | `IsHoliday` on every day of `Shared/GetEmployeeIoInRange` (a whole year in one call) | seen: official holidays and Fridays flagged |
| `leave_balance` | `GET Shared/GetRemainVacationForChart` | seen |
| `home` (profile) | `GET TADashboard/GetUserProfile` (name, personnel number, and since 1405/09/08 `JobPositionName`, `PhoneNumber`, `Email`); the work group from «کارکرد»'s `WorkgroupNameInText`; today's occasion `POST NavbarNotification/GetCalendarDayDescription {}` | seen (the description `[""]`) |
| today's birthdays | `POST NavbarNotification/GetAllTodayBirthDateEmployeeList` body `{}` | seen (empty today) |
| `submit` manual punch | `POST RegisterIo/AddIo` (the «+» form's body, see Write paths) | **seen**: the user filed one 1405/08/27 (200, pending); the answer has no id |
| `submit` leave | `POST EmployeePanelVacation/AddVacation` | **built 1405/09/07** from the «+» form's body as the code builds it (`map::add_vacation_body`), never watched being sent: the user's first real leave is the test; found again in the leave archive (row shape still unseen, read leniently) |
| missions (presence) | `GET MissionSheetsArchive/GetMissionSheetsArchiveGridData?beginDate=&endDate=&requestState=` (every state); «کارکرد» has only `MissionRequestFlagsWithId` and the minutes | **seen 1405/09/07** (the user's own «دورکاری» of 08/26); read into `punches()` as `PunchSource::Mission` |
| `submit` telework mission | `POST RegisterMission/AddMission` (the mission form's body, see Write paths) | **built 1405/09/07** from the form's code, never watched being sent: the user's first mission from Shenavar is the test; found again in the mission archive |
| `submit` overtime permit | `POST DailyExtraWorkPermission/AddExtraWork` | read from code, never called; the form's type list is empty for this account, so it can't file one now |
| a day's batch (system-proposed) | `GET RegisterSmartRequest/GetSmartRequest?selectedDate=`, `POST RegisterSmartRequest/DoRegisterSmartRequest` | proposal seen, send read from code |
| edit a pending request | `EmployeePanelVacation/ModifyVacation`, `DailyExtraWorkPermission/ModifyExtraWork`; for punches see the warning under write paths (`RegisterIo/ModifyIo` edits **any** punch) | read from code |
| `withdraw` | `POST EmployeePanelVacation/RemoveVacationRegisterationSheetGridData {ids:[VacationRegistraionId]}`, `POST DailyExtraWorkPermission/RemoveExtraWorkRegisterationSheet {ids:[id]}`; punches: `POST IoSheetsArchive/RemoveIoSheet {id}`, which takes **any** punch id (see write paths) | read from code |
| `period_report` (print-out) | no static report for this account (`Report/GetAllStaticReports` → 403). The account has the IO, daily and summed-daily reports and custom reports (report engine: `Report/GetReportInfo`, `POST Report/GetPdfReportDirection` → PDF blob, `POST Report/GetMvCReportInputs` → form post to `{base}ReportViewer/Index`) | open |

### Not requests: never use

- `RegisterIo/AddIoWithGps`, `RegisterIo/ModifyIoWithGps`, `CheckInRecord/AddCheckInRecordPermissionOnline`,
  `CheckInRecord/AddCheckInRecordPermissionOffline` **register presence directly** (the mobile/GPS check-in). They
  are the "auto-register punches" the hard rules forbid. Server settings show `SaveIo`, `RequestIo`, `Checkin` and
  `HasIORecordWithGPS` off for this company anyway.
- `Shared/ConfirmUnregisteredSheets`, `Shared/RefuseUnregisteredSheets`, `ConfirmedRequests/RefuseRequestCartable`,
  `RequestManagement/ConfirmRequest` are a manager's approve/refuse actions.

## Employee screens

The account's menu («پنل پرسنل»): میز کار, درخواست ها, کارتابل درخواست های پرسنل, تردد و کارکرد, مدیریت درخواست‌ها,
گزارش ها (کارکرد, سایر). `GET Auth/GetUserAccessLevel` returns the feature ids per module; this account has only
`RequestPanel` (47 ids: Functionality, DailyFunctionality, PeriodFunctionality, Io, PeriodicIo, RequestIo,
IoRecordArchive, Edit/DeleteIoRecordRequest, Vacation, RequestVacation, VacationRequestArchive,
Edit/DeleteVacationRequest, ShowRemainingVacation, Mission (+ request, archive, edit, delete), DailyPermission
(+ request, archive, edit, delete), IoReport, DailyFunctionalityReport, SumDailyFunctionalityReport,
PersonnelCustomReports, …). The names come from the app's enum (webpack module `51569`).

Opened live: میز کار, درخواست ها (leave and punch types), تردد و کارکرد (all three tabs, the period sections, and
the «عملیات» request forms below).
Not opened (another browser extension's overlay blocked the clicks): کارتابل درخواست های پرسنل, مدیریت درخواست‌ها
and the report screens; what's said about them comes from the bundle.

### میز کار (home), on load

`MessageBox/GetAllMessages`, `MessageBox/GetUnreadMessageCount`, `MessageBox/GetParameters`,
`NavbarNotification/{GetCalendarDayDescription, GetAllTodayBirthDateEmployeeList, GetCalculationFaults,
GetAllNavbarNotificationData, GetAnnouncements}`, `Auth/{GetUserInfo, GetUserAccessLevel, GetLockInfo}`,
`TADashboard/GetUserProfile`, `CartableManagment/GetRequestCartable?empId=null&hasCartable=true`,
`ShareData/GetUserImage`, `WebConfig/GetWebConfig`, `Temporary/GetTempory?key=<UserId>-NavigationShortCut&temporySection=2`,
`Evaluation/IsEvaluator`, `SmartAnnouncement/GetHappyBirthDayMessage`, `ApplicationSetting/{CheckServicesVersion,
GetSettings?languageType=0, GetVisitorWebUrl}`, `Subscription/Register`, and the weekly punches widget
`Shared/GetEmployeeIoInRange?fromDate=<today>&toDate=<today>` (week buttons move the range).

### Punches: `GET Shared/GetEmployeeIoInRange?fromDate=1405/08/16&toDate=1405/08/18`

```
Data: { MaxIoCount, UiIoWorkDays: [ {
  Day: "2026-11-07T00:00:00", DayInText: "1405/08/16", LocalizedDayInText, DayOfWeek: "شنبه", IsHoliday: false,
  UiIOTimes: [ { IorecordId, FinalDatetime: "2026-11-07T10:33:00", TimeInText: "10:33", RecordIOType: 1,
                 IsSuspicious: false, UiIoSourceType: 0, IoSourceId, IoSourceName, IsGPSSource: false,
                 IoPictureId, Latitude, Longitude, Description, RequestReason } ],
  IoRequestFlags[], IoRequestFlagsWithId[], VacationRequestFlags[], VacationRequestFlagsWithId[],
  MissionRequestFlags…, DailyExteraWorkPermissionRequestFlags…, StandbyPermissionRequestFlags…, UiInitialRequests[],
  HasConfirmedVacation, HasConfirmedMission, HasConfirmedExtraWorkRequest, HasConfirmedStandby,
  WorkgroupNameInText, ShiftNameInText, IsShiftWorker, HasAnyIoWithoutShift, HasShiftsConflictWithIo } ] }
```

- `RecordIOType` 1 = ورود (in), 2 = خروج (out). Each punch says which; no pairing needed by position.
- A whole year in one call works (`1405/01/01`–`1405/12/29`: 365 days).
- Data in the new system starts **1405/03/02** (53 days with punches up to 08/20, 54 days and 111 punches up to
  08/23, so earlier months are sparse). The device punches look bulk-imported (`PersistOn` 2026-10-31 and
  2026-11-09); today's entry was there within 8 minutes (09:18 punch, `PersistOn` 09:26), and on 08/23 the 07:51
  entry was there the same morning. Two devices appear in `IoSourceName`: «ساعت ساختمان مرکزی» and «ونک».
- `IoRequestFlags` and `UiInitialRequests` were empty on every day of 1405 (no requests yet).
- Same shape: `EmployeeIo/GetEmployeeIoInRage?employeeId={E}&fromDate=&toDate=` (sic, «Rage»).
- `PeriodicIo/GetPersonnelIoWorkDays?periodId=&showShifts=false` (the «ورود و خروج» tab) has the same per-day flags
  and `Io1`…`Io24` columns `{IoRecordId, ioType, UiIoSourceType, TimeInText, IsFromGps, IoSourceName}`.
- `Shared/WebGetIoRecordDictionary?dateInText=&endDateInText=&employeeId=` is the request forms' «سوابق ورود و
  خروج» tab: it returns the given range **widened by two days on each side** (08/12 → 08/10–08/14; 08/16–08/18 →
  08/14–08/20; 08/20–08/23 → from 08/18), as `{IoRecordDictionary: {"1405/08/18": {Date, DayOfWeek, Count,
  WebIoRecords [{Id, RecordIOType, TimeInText}]}, …}}` (keyed by date). Once it showed 08/20 empty though that day
  had a punch, so don't use it as the punch source.

### Daily results: `GET DailyFunctionality/GetDailyFunctionalityData?periodId=20&employeeId={E}&SelectedEmployeeOfManagerId={E}&IsReportHasExport=false`

Per day (`DailyFunctionalities[]`), the fields Shenavar's cross-check needs:

| field | meaning |
|---|---|
| `DayInText`, `LocalizedDayOfWeek`, `IsHoliday` | the day |
| `UiShiftCalculation` | 1 = calculated; **0 (absent) = not calculated yet**: all results empty even with punches |
| `Description` | `"غیبت"` (absent), `"ورود خروج ناقص"` (incomplete), `""` |
| `IsIncompleteIo`, `isAbsentOrIsIncompleteIo` | flags |
| `ConsideredWork` | 540 (required minutes) |
| `FFuncMin` | worked minutes inside the work interval |
| `PPresenceMinToHourAndMinute`, `TotalPresenceMinToHourAndMinute` | presence |
| `WdAmtWorkDeficitToHourAndMinute` | deficit (gross) |
| `WdAmtDelayToHourAndMinute`, `WdAmtHurryToHourAndMinute`, `WdAmtAbsInHourAndMinute`, `WdAmtAbs` | delay, early exit, absence |
| `EwAmtAlwExtraWorkToHourAndMinute`, `EwAmtNalwExtraWorkToHourAndMinute` | allowed / not-allowed overtime (gross) |
| `VacAmtTotalVacationToHourAndMinute`, `MisAmtTotalMissionToHourAndMinute` | leave, mission |
| `FirstEvent`, `LastEvent` (`"09:02"`), `IoRecords[]` | the day's punches as full entities |
| `Shifts` | `"روز عادی دفتر,"` |

`SummaryInfo` has the period sums (`WdAmtWorkDeficitSumInHourAndMinute`, `EwAmtAlwExtraWorkSumInHourAndMinute`, …).
`Shared/GetCalculationInfo?periodId=` gives the same per day as arrays (`workDeficit[]`, `extraWork[]`,
`presence[]`, `workDayDate[]`) for the chart.

An `IoRecords[]` entity (also what `ModifyIo` sends back): `Id`, `OrgDateTime`/`FinalDateTime`,
`OrgRecordIOType`/`FinalRecordIOType` (1/2), `IOSourceType` (0 = «ساعت», the device), `ActiveDeviceModules`
(1 = «اثر انگشت»), `AcceptanceState` (2 = «تایید شده»), `ConfirmSourceType`, `OrginalDateInText`,
`OrginalTimeInText`, `FinalDateInText`, `FinalTimeInText`, `RequestDate`, `RequestReason`, `Description`,
`Latitude`, `Longitude`, `IoPictureId`, `KeyId`, `OrginalKeyNumber` (the card number: personal, never store).
**`FinalTime`'s date part is always today** (`"2026-11-11T09:02:00"` for a 1405/07/22 punch): use
`FinalDateInText` + `FinalTimeInText` or `FinalDateTime`.

Observed in period 8 (1405/07/21–08/20):

- 07/22, in 09:02, out 17:40: presence 8:38, delay 1:02, deficit 1:02, allowed overtime 0:40. Gross per day as
  before; net 0:22 deficit, which is Shenavar's result (540 − 518).
- 07/21 and 08/19, no punches: «غیبت», deficit 9:00 (`no_punches_deficit` holds).
- 08/20 (today), one entry 09:18: incomplete, deficit 8:59 (delay 1:18 + early exit 7:41).
- 08/11, 08/13, 08/16, 08/18 have punches but `UiShiftCalculation` 0 and empty `Shifts`: **not calculated**. The
  system-results cross-check (`app-core/tests/system_results.rs` and the app's) must skip such days, not read them
  as zero.

Re-read 1405/08/23, every period of 1405 (`periodId` 13–21, one fixture each):

| period | days | calculated | with punches | with punches, not calculated |
|---|---|---|---|---|
| 1–2 (13, 14) | 20, 31 | 0 | 0 | |
| 3–7 (15–19) | 31 each | 22, 20, 22, 19, 23 | 7, 7, 15, 13, 5 | none |
| 8 (20, 07/21–08/20) | 30 | 4 | 6 | 08/11, 08/13, 08/16, 08/18 (still, three days after the period ended) |
| 9 (21, 08/21–09/20) | 30 | 0 | 1 | 08/23 (today) |

Calculated days without punches are «غیبت», 9:00 each (period 7: 18 absences, `WdAmtAbsInHourAndMinute` 162:00),
because most of the old system's punches were never brought over. Compared with the old punch report
(`fixtures/elmosanat-html/mergeIOInDates.1404-1405.post.html`) over periods 3–7 (1405/02/21–07/20): the old system
has punches on 102 days, the new one on 47, all of them among the 102; 44 of the 47 have identical times, and the
other 3 (05/20, 05/25, 07/19) lack only the old system's extra entries (its approved manual requests). So
the new system holds the device punches, not the old requests, and 55 days are missing. Its period totals for 1405
say little until that is fixed; compare per day, only on calculated days with punches.

### Period: `PeriodFunctionality/*`

- `GetPeriodFunctionalitySimpleDetail?periodId=&employeeId={E}&showPCntDayAndWdCntAbs=false` (the top cards),
  `GetPeriodFunctionalityFullDetail?periodId=&employeeId={E}` → `{periodCalculation {… delay, hurry, absence,
  deficit, overtime kinds, mission, accrued holiday, vacation, `GroupedByVacationIdVacationDetails`,
  `GroupedByMissionIdMissionDetails`, `MoreFunctionalityInHourAndMinutes`, `LessFunctionalityInHourAndMinutes`},
  vacationTypes[]}`. All zero for period 8 on 08/20, and still on 08/23: the period is calculated at its close,
  which hadn't happened three days after its end. Period 7 (closed) has its totals: presence 43:58, worked 39:28,
  overtime 4:30 (3:03 allowed, 1:27 not), delay 3:52, early exit 1:40, deficit 167:32.
- `ShowFunctionalityData?workingYearId=&periodId=&employeeId={E}&vacationTypeId=10002` →
  `{TotalVacationStockValue: 8320, TotalTakenVacationValue: 0, TotalVacationStockInHourAndMinute: "138:40", …}`.
- `GetPeriodFunctionalityVacation` / `GetPeriodFunctionalityMission ?periodId=&employeeId={E}&isReportHasExport=true`
  → `{data: {VacationRegistrations | MissionRegistrations: null}, isReportHasExport}`.

### Periods and years

- `GET Shared/GetCurrentPeriod` → `{Id: 20, localizeBeginDate: "1405/07/21", localizeEndDate: "1405/08/20"}`, **still
  on 08/23**, as is `GetAllWorkingYearsForEmployee`'s `CurrentPeriodId: 20`: "current" is the period still open for
  calculation, not the one today falls in. `Shared/GetRemainVacationInThreePeriods` labels period 9 «دوره  9 (دوره
  فعلی)» on the same day. Shenavar should find today's period by date in the period list.
- `GET ShareData/GetPeriodListByWorkingYear?workingYearId=1` → 12 × `{Id, Name, StartDateText, StopDateText}`;
  period 1 is `1405/01/01`–`1405/01/20`, then 21st → 20th, named by the month they end in («دوره 8» = 07/21–08/20),
  as `period_start_day = 21` assumes. `periodId` is a database id (period 1 = 13 … period 12 = 24), not the number.
  Names have two spaces from period 2 on (`"دوره  2"`); parse the number, don't match the text.
- `GET ShareData/GetWorkingYear` → `[{Id: 1, Name, CalendarType: 0}]`;
  `EmployeeSpecialWorkDeficitManagement/GetAllWorkingYearsForEmployee?employeeId={E}` →
  `{WorkingYears: [{Id: 1, Text: "1405 …"}], CurrentPeriodId: 20, CurrentWorkingYearId: 1}`.

### Holidays

`IsHoliday` on `Shared/GetEmployeeIoInRange` (and `PeriodicIo`, `DailyFunctionality`) covers the whole work
calendar: 75 days in 1405, every Friday plus the official ones (01/01–04, 01/12, 01/13, 01/25, 03/06, 03/14,
04/03, 04/04, 05/13, 05/21, 05/22, 06/08, 10/02, 10/16, 11/04, 11/22, 12/09, 12/19, 12/20, 12/29). Thursdays are
not holidays. No holiday names; `POST NavbarNotification/GetCalendarDayDescription {}` gives today's description
(`[""]`). Compare with `domain::holidays` when the adapter moves. The calendar admin endpoints (`WorkCalendar/*`,
`WorkDaysCalendar/*`) need other rights; `WorkCalendar/GetCalendarByEmpId?id={E}` only names the calendar.

### Leave balance: `GET Shared/GetRemainVacationForChart`

```
{FormattedCurrentRemaining: "34:40", FormattedCurrentYearRemainingToEndYear: "104:00",
 FormattedCurrentRemainingToEndYear: "104:00", FormattedRemainingFromPreviousYear: "0:00",
 FormattedVacationQuota: "17:20", FormattedTakenVacationDuringPeriod: "0:00",
 FormattedRemainingFromPreviousPeriod: "17:20", FormattedUnUseableValue: "0:00", FormattedBurnt: "0:00"}
```

Same answer: `EmployeePanelVacation/WebGetEmployeeRemainVacationTypeRepositoryByDateAndEmployeeId?vacationTypeId=10002&employeeId={E}`.
`Shared/GetRemainVacationInThreePeriods` → `{datelist: ["دوره 6", …], RemainVacation: [{VacationQuotaValue: 1040,
TakenVacationDuringPeriodToHourValue}]}` (the quota is 17:20 per period). These balances differ from the old
system's (`118:17`); presumably the new system keeps its own count. On 08/23 (period 9 started)
`FormattedCurrentYearRemainingToEndYear` and `…RemainingToEndYear` fell from 104:00 to 86:40, one period's quota;
`FormattedCurrentRemaining` stayed 34:40.

### Leave types: `GET EmployeePanelVacation/WebGetVacationListByEmployeeIdForVacationRegistration`

| Id | name | VacationKind | VacationTypeId (quota) |
|---|---|---|---|
| 10002 | مرخصی استحقاقی ساعتی | 0 hourly | 10002 |
| 10003 | مرخصی استحقاقی روزانه | 1 daily | 10002 |
| 10004 | مرخصی استعلاجی روزلنه با حقوق (sic) | 1 | 10004 |
| 10005 | مرخصی بانوان روزانه | 1 | 10005 |
| 10006 | مرخصی استعلاجی روزانه بدون حقوق | 1 | 10006 |
| 10007 | مرخصی بدون حقوق روزانه | 1 | 10007 |

Hourly and daily entitled leave share quota 10002. `ShareData/GetVacationKind`, `ShareData/GetAllVacationSpecies`
list the kinds.

Shenavar reads this list at each sync (`AttendanceSystem::leave_types`) and classifies each type
(`provider_es::map::leave_types_of`: kind 0 entitled = hourly; kind 1 «بدون حقوق» = unpaid, with «استعلاجی» unpaid sick;
«بانوان»/«خانم» = women's; «استعلاجی» = paid sick; entitled or sharing the hourly quota = daily); a type it can't place is
left out. The six above are also its built-in list until the system's own is read.

### Profile and birthdays

- `GET TADashboard/GetUserProfile` → `{BusinessPartnerId, EmployeeCode, JobPositionName, UserName, FirstName,
  LastName, PhoneNumber, Email, LoginInfo: [{UserIp, ActionType: 6, PersistOnText: "1405/08/20 12:59",
  LogActionTypeOnText: "ورود به سیستم"}]}`. Enough for Shenavar's name and personnel number, and (since 1405/09/08)
  the card's پست سازمانی, شماره تماس and پست الکترونیکی (`JobPositionName` and `PhoneNumber` were empty for this account).
  گروه کاری isn't in it: every «کارکرد» day has `WorkgroupNameInText` («عمومی»), which Shenavar reads instead. چارت
  سازمانی is only in `Auth/GetUserInfo` (below), so it isn't shown.
- `GET Auth/GetUserInfo` returns the whole user entity, including **`Password`** (a 3-character placeholder, not
  the password), `NationalCode`, `FatherName`, `BirthPlaceId`, `Email`, the access level with every permission,
  the org chart and job position. **Never log, cache or keep this response**; don't call it at all if
  `GetUserProfile` is enough. Its `PersianBirthDate` was empty for this account, so the user's own birthday may not
  be readable.
- `POST NavbarNotification/GetAllTodayBirthDateEmployeeList {}` → today's birthdays (empty on 08/20, so the row shape
  is unknown). `GET SmartAnnouncement/GetHappyBirthDayMessage` → `null` (the user's own, presumably).
  `WebConfig/GetWebConfig` → `{BirthdayNotification: true, EventNotification: true, RequestNotification: true}`.

### Request lists («درخواست ها»)

The screen picks the endpoint by type (date range defaults to the current period; `requestState` empty = all,
else a status key):

| type | endpoint |
|---|---|
| مرخصی | `GET EmployeePanelVacation/GetVacationRegisterationSheetsGridData?beginDate=&endDate=&requestState=` |
| ورود و خروج | `GET IoSheetsArchive/GetIoSheetsArchiveGridData?beginDate=&endDate=&requestState=` |
| مجوز اضافه کار | `POST DailyExtraWorkPermission/GetExtraWorkRegisterationSheets?beginDate=&endDate=&requestState=` body `{}` |
| ماموریت | `GET MissionSheetsArchive/GetMissionSheetsArchiveGridData?…` |
| جزئیات ماموریت | `GET MissionDetailArchive/GetMissionSheetsArchiveGridData?…` |

All were **empty for 1405/01/01–1405/12/29**, on 08/20 and again on 08/23 (as were `EmployeeRequests/GetEmployeeRequests`
and the cartable counts): no request had been filed in the new system yet. The first one (the user's, 1405/08/27)
gave the real ورود و خروج row, below the table. The screen's grid columns (chunk `1201`, `accessorKey`s) name the fields a row has at least:

| type | row fields the grid shows |
|---|---|
| مرخصی | `Id`, `Name`, `LocalizedBeginDateInText`, `LocalizedEndDateInText`, `DurationInText`, `LocalizedAcceptanceStateInText`, `AcceptanceState` |
| ورود و خروج | `Id`, `LocalizedFinalDateInText`, `FinalTimeInText`, `LocalizedFinalRecordIOTypeInText`, `LocalizedPersistOnDateInText`, `LocalizedAcceptanceStateInText` |
| مجوز اضافه کار | `Id`, `PermissionTypeInText`, `LocalizedExtraWorkDate`, `LocalizedDayOfWeekInText`, `ExtraWorkValue`, `LocalizedBeginDateTimeDateInText`, `LocalizedEndDateTimeDateInText`, `LocalizedRequestDateInText`, `LocalizedAcceptanceStateInText` |
| ماموریت | `Id`, `MissionRegisterationId`, `Name`, `LocalizedBeginDateInText`, `LocalizedEndDateInText`, `DurationInText`, `LocalizedAcceptanceStateInText`, `AcceptanceState` |

**A real ورود و خروج row** (1405/08/27, right after the user filed an entry; `fixtures/elmosanat-es-json/write/`): exactly
the grid's fields plus `AcceptanceState`, and no reason or description:
`{Id: <number>, LocalizedFinalDateInText: "1405/08/24", FinalTimeInText: "08:00", AcceptanceState: 0,
LocalizedFinalRecordIOTypeInText: "ورود", LocalizedPersistOnDateInText: "09:47 , 1405/08/27 ",
LocalizedAcceptanceStateInText: "ثبت اولیه"}` (the persist-on text is «HH:MM , date» with a trailing space: the time the
request was filed). State 0 «ثبت اولیه» is a **pending** request: the day's `Shared/GetEmployeeIoInRange` still showed no
punch and no request flags (`IoRequestFlags`, `UiInitialRequests` empty), so a pending punch request is visible only in this
archive (and, after the system refreshes it, probably in «کارکرد»). The row has no kind field beyond the localized
«ورود»/«خروج» text. Open: the row's own `Id` is what `RemoveIoSheet`/`ModifyIo` would take; unconfirmed until one is withdrawn.

**The «تردد و کارکرد» grid shows the same pending request** (found 1405/08/27 when the user opened the day's «رویدادهای …»
dialog from the grid; `fixtures/elmosanat-es-json/write/PeriodicIo.GetPersonnelIoWorkDays.day-0824-after-add.json`).
`GET PeriodicIo/GetPersonnelIoWorkDays?periodId=&showShifts=false` answers `{MaxIoCount, UiIoWorkDays: [30 days of the
period]}`; a day is `{LocalizedDayInText, LocalizedDayOfWeek, IsHoliday, Io1…Io24, <Kind>RequestFlags,
<Kind>RequestFlagsWithId, Has…, HasThereAnyRequestsNotCompleted, …}`. A filled punch cell is `{IoRecordId, ioType (1 in, 2
out), UiIoSourceType, TimeInText, IsFromGps, IoSourceName}`, an empty one `null`. The pending entry is
`IoRequestFlags: ["ورود - 08:00 - ثبت اولیه"]` and `IoRequestFlagsWithId: [{Id, Description: "ورود - 08:00 - ثبت اولیه",
AcceptanceState: 0}]` (Description = «kind - HH:MM - state text»; the `Id` is the same request's), and
`HasThereAnyRequestsNotCompleted: true`; `Io1…` stay null (it is not a punch yet). The dialog lists that Description with an
edit and a trash icon beside it. **`Shared/GetEmployeeIoInRange`, the route `provider-es` reads punches from, showed no
flag for that day at the same time** (`IoRequestFlags`, `UiInitialRequests` empty), so pending requests come from the
archive (rows with date, time, kind, state, `Id`) or from this grid, not from there. The current period was 1405/08/21–09/20 (30 days).

The leave edit dialog fills itself from the row's `VacationRegistraionId` (sic), `VacationId`, `VacationTypeId`,
`BeginDateInText`, `EndDateInText`, `BeginTime`, `EndTime`, `RequestReason`, `Description`, `GroupGuid`,
`HasAttachment`, `AttachedPictureId`, `Date`, so the leave row carries those too (or the dialog reads a detail call;
check on the first real row). The IO row fits the `IoRecord` entity above with `AcceptanceState` not 2. Details of one request:
`IoSheetsArchive/GetIoSheetDetails?id=`, `IoSheetsArchive/GetIoPaper?id=`,
`EmployeePanelVacation/GetVacationRegisterationDetail?id=`, `DailyExtraWorkPermission/GetExtraWorkSheetDetails/{id}`.
`CartableManagment/GetRequestCartable` gives the open counts per kind (`UiRequestCartableCount
{VacationRegistrationRequestsCount, IORecordRequestsCount, DailyExtraWorkPermissionRequestsCount, …}`).

### Enums

`GET General/GetRequestTypes?withTelework=false&withSpecialExtrawork=false`: 0 مرخصی, 1 ماموریت, 2 ورود و خروج,
3 جزئیات ماموریت, 4 مجوز اضافه کار, 5 تغییر شیفت, 6 جابجایی شیفت, 7 تغییر گروه کاری, 8 جزئیات کارکرد سفارشی,
10 OnSite/OffSite, 11 گزارش سفارشی, 12 اعلام حضور, 13 سند.

`GET Shared/GetRequestStatuses`: −1 همه موارد, 0 ثبت اولیه, 1 در حال بررسی جانشین مرخصی, 2 تایید شده, 3 رد شده,
4 در حال بررسی جابجا شونده, 5 در حال بررسی, 6 در حال بررسی تردد, 7 رد شده توسط جانشین مرخصی, 8 تعلیق در خواست.
Proposed for Shenavar (not observed on real requests): 2 → Approved; 3 and 7 → Rejected; 0, 1, 4, 5, 6 → Pending;
8 (suspended) → open question.
`AcceptanceState` on a punch uses the same numbers.

`ShareData/GetDailyExtraWorkPermissionTypes`: 0 روزانه (a duration on a date), 1 ساعتی (begin and end times).

## Write paths (read from the bundle; the manual punch is captured, 1405/08/27)

Every one goes through the app's mutation helper: `POST`, JSON body, answer `{Message, Data}`; the app shows
`Message` as the success text. Whether the answer carries the new request's id is **unknown**; find out from a
real request the user files themselves, never by test-submitting.

**Tried on 1405/08/27, with the user's agreement for exactly one request (an entry, 1405/08/24 08:00, no description):
`POST RegisterIo/AddIo` answered `417 {"Message": "بروز خطای کنترل نشده در سرور", "Data": null}` twice and filed nothing**
(`IoSheetsArchive/GetIoSheetsArchiveGridData` for the whole year: 0 rows before and after; the day still had no punches
or request flags). Sent through the app's own axios from the tab, behind a guard that let only that one body through.
Bodies: (1) as listed below with `IOsourceId: null` and empty `RequestReason`/`Description`; (2) shaped like the form's
untouched submit, found in the SPA's lazy chunk (`OrgRecordIOType` 1 = in): `{OrgDateTimeInText, FinalDateTimeInText,
OrgRecordIOType, FinalRecordIOType, RegionId: 0, BusinessPartnerId, EmployeeIds: null, RequestDate: null}`, where the form
**omits** `IOsourceId` when no device is picked (`undefined`, not `null`) and `RequestReason`/`Description` (free-text
fields the form doesn't mark `required`, though the server refuses an empty reason) when nothing was typed. Both got the same 417, so the encoding isn't the cause.
`RegisterIo/GetIoGroupPeriodRule?date=1405/08/24&SelectedEmployeeOfManagerId={E}` said `IsRequestable: true`, and
`ApplicationSetting/GetSettings?languageType=0` says `RequestIo: false` (also `SaveIo`, `Checkin`). I first read that as
"manual punch requests are switched off", which was wrong: later that day the user filed one from the other form and it
worked (next paragraph), flags still false. So the 417 is the «درخواست ها» dialog's body shape being refused (that dialog
probably checks `RequestIo`; not tested further). **Use the body below, not this one**
(`write/RegisterIo.AddIo.refused-417.json` keeps it for contrast).

**Manual punch as the «+» of «تردد و کارکرد» sends it: captured 1405/08/27, works** (the user filed it from the UI; a
logging-only XHR hook in the tab recorded it; `fixtures/elmosanat-es-json/write/RegisterIo.AddIo.json`). The user opened
the «تردد و کارکرد» tab, pressed «+», chose an entry at 08:00 on 1405/08/24, typed a reason and submitted. The page made
these calls, in order: `Shared/GetEmployeeListForSubmittingRequest?isForShowReport` (the manager's personnel picker: 0
entries for this account), `EmployeeSpecialWorkDeficitManagement/GetAllWorkingYearsForEmployee`,
`PeriodicIo/GetPersonnelIoWorkDays?periodId&showShifts`, `Auth/GetAdditionalUserInfo`,
`Shared/GetShiftSwapRequestAbleAndIsShiftWorking`, `ApplicationSetting/GetSettings`,
`RegisterIo/GetIoGroupPeriodRule?date&SelectedEmployeeOfManagerId`, `Auth/GetUserInfo`; then the one write; then a re-read of
`PeriodicIo/GetPersonnelIoWorkDays`:

```json
POST RegisterIo/AddIo
{"DateTime": "1405/08/24 08:00:00", "Type": 1, "PersistBy": "{E}", "PersistByMe": true, "useCurrentDateTime": false,
 "hasMobile": false, "RequestReason": "<required text>", "Description": "", "Employees": [{"key": "{E}", "value": "{E}", "text": "{E}"}]}
→ 200 {"Message": "عملیات مورد نظر با موفقیت انجام شد", "Data": null}
```

**`RequestReason` may not be empty**: Shenavar's first real filing (an exit at 17:00 on 1405/08/24, with no reason) was
refused with «خروج در تاریخ24/08/1405 05:00:00 ب.ظ، علت درخواست نمی تواند خالی باشد.» (the form doesn't mark the field
required; the server does; the status code wasn't seen, only that it wasn't a 401 or a 5xx), and nothing was filed. The
user's own had «دورکاری». `Description` may be empty. `Type` 1 = ورود, 2 = خروج. `DateTime` is `yyyy/mm/dd HH:MM:SS` in ASCII digits (Jalali date). `PersistBy`, and the three fields of the
one `Employees` entry, are the employee's `BusinessPartnerId` **as a string** (also `localStorage.businessPartnerId`;
`GetUserProfile` has it). `PersistByMe` true for one's own request; `Employees` is the manager's picker and holds the
employee alone otherwise. No coordinates (`hasMobile` false, no `Latitude`/`Longitude`). **The answer carries no request
id** (`Data: null`): `submit` must find the request in the archive, like the old adapter does. It made a pending request
(archive state 0), not a punch. `Description` is not in the archive row, so it can't be read back.

**Manual punch** `POST RegisterIo/AddIo`:

```json
{"OrgDateTimeInText": "1405/08/20 17:30", "FinalDateTimeInText": "1405/08/20 17:30",
 "OrgRecordIOType": 2, "FinalRecordIOType": 2, "RegionId": 0, "BusinessPartnerId": {E},
 "EmployeeIds": null, "IOsourceId": null, "RequestDate": null,
 "RequestReason": "<text>", "Description": "<text>"}
```

Check first: `GET RegisterIo/GetIoGroupPeriodRule?date=1405/08/20&SelectedEmployeeOfManagerId={E}` →
`{IsRequestable: true, IsCoordinateRequiredByMobile: false, SendEmail: false}`. `IOsourceId` is optional (the form's
device picker; −1 → omitted).

**Correct or delete a punch: careful.** `RegisterIo/ModifyIo` and `IoSheetsArchive/RemoveIoSheet` take an
`IoRecord` id. On the punches grid, double-clicking a device punch opens them for that punch (the `personalIo` path:
`Org*` = the punch as recorded, `Final*` = the correction), but only with the admin right `IoListEdit`/`IoListAdd`
(ids 200432/200431), which an employee doesn't have: for this account the double-click does nothing. An employee
reaches them from «درخواست ها» (ویرایش/حذف, rights `EditIoRecordRequest`/`DeleteIoRecordRequest`) on their own
request rows. So the adapter may pass only ids of its own pending requests: a device punch's id would at best be
refused and at worst change an approved punch, which the hard rules forbid. Whether a pending request is itself an
`IoRecord` (so its id goes here) stays unconfirmed until a real request appears in the archive.

**Edit a punch** `POST RegisterIo/ModifyIo`: the record's own fields back (`Id`, `OrgDateTimeInText` =
original date + time, `OrgRecordIOType`, `KeyId`, `ActiveDeviceModules`, `IOSourceType`, `IoPictureId`,
`SpecialCardsId`, `AcceptanceState`, `AcceptanceStateInText`, `ConfirmSourceType`, `OrginalKeyNumber`, `Latitude`,
`Longitude`, `IsNotified`) plus the new `FinalDateTimeInText`, `FinalRecordIOType`, `RequestReason`, `Description`,
`IOsourceId`, `RegionId: 0`, `BusinessPartnerId`, `EmployeeIds: null`, `RequestDate: null`, `DontConfirm`.

**Delete a punch** `POST IoSheetsArchive/RemoveIoSheet` `{"id": <Id>}` (several: `{"ids": [...]}`).

**Leave** `POST EmployeePanelVacation/AddVacation`. Two forms send it, with different bodies (the server takes
both):

- most likely the «+» → مرخصی form of «تردد و کارکرد» (chunk `5292`; inferred from its strings: it has the «جزئیات
  مانده مرخصی» and «سوابق ورود و خروج» tabs seen on that form on 08/20, but no body was watched being sent):

  ```json
  {"VacationId": 10002, "VacationKind": 0, "VacationTypeId": 10002, "VacationName": "<type name>",
   "BeginDate": "1405/08/21", "EndDate": "1405/08/21", "BeginTime": "08:00", "EndTime": "10:00",
   "RequestReason": "", "Description": "", "AlternateVacationJobPositionId": null,
   "PersistBy": "<UserId, a string from localStorage>", "PersistByMe": true, "Employees": [], "AttachedFiles": []}
  ```

  `Employees` is the manager's personnel picker (empty for one's own request), `AttachedFiles` the attachments (none
  needed: `IsAttachmentable` false). `BeginDate`/`EndDate` come from the range picker (`"1405/08/21-1405/08/21"`
  split at `-`). `BeginTime`/`EndTime` start `null`; a daily kind leaves them out of the form.
- the edit dialog of «درخواست ها» and the daily view (chunk `9682` and its copies):

  ```json
  {"EmployeeId": {E}, "Group": false, "EmployeeIds": null, "RegionId": 0, "RemoveAttechedPicture": true,
   "VacationRegistrationId": 0, "AttachedPictureContentType": "jpg", "VacationId": 10002, "VacationKind": 0,
   "VacationTypeId": 10002, "BeginDate": "1405/08/21", "EndDate": "1405/08/21", "BeginTime": "08:00",
   "EndTime": "10:00", "RequestDate": "1405/08/23", "RequestReason": "", "Description": ""}
  ```

  A daily kind (`VacationKind` 1) sends `"00:00"` for both times; `RequestDate` is today (Jalali, ASCII digits).
  `AttachedPictureBase64`/`AttachedPictureTitle` are sent only with an attachment (undefined, so left out, otherwise).

Edit: `EmployeePanelVacation/ModifyVacation`, again two bodies: from the first form, its body plus
`VacationRegistrationId` (the request's id); from the second, its body plus `Id` (the row's `VacationRegistraionId`),
`GroupGuid` and `DontConfirmReq` (true only from the daily view). Withdraw:
`EmployeePanelVacation/RemoveVacationRegisterationSheetGridData` `{"ids": [<VacationRegistraionId>]}` (several selected:
the same with more ids). A third body for `AddVacation`, built by the AI assistant from a sentence
(`VacationRequest,…`), and the offline/GPS sync's `RegisterIo/AddIo {DateTime, Type, PersistBy, hasMobile, Latitude,
…}` (chunk `6340`) are not request forms; never send the GPS/offline one. (The «+» of «تردد و کارکرد» sends the same route
with a similar body **without coordinates**; that one is the request form, see Manual punch above.) Helpers:
`WebGetVacationGroupPeriodRuleForVacationRegistration?vacationId=`,
`VacationRequests/WebGetRemainVacationByPaperAndDateAndEmployeeId?vacationTypeId=&businessPartnerId=&beginDate=`.

**Overtime permit** `POST DailyExtraWorkPermission/AddExtraWork`:

```json
{"PermissionValue": 120, "PermissionValueInText": "02:00", "GroupGuid": null, "RegionId": 0, "ExtraWorkId": <id>,
 "Date": "1405/08/20", "ExtraWorkBeginDate": null, "ExtraWorkBeginTime": null, "ExtraWorkEndDate": null,
 "ExtraWorkEndTime": null, "ExtraWorkType": 0, "SelectedBusinsessPartnerId": {E}, "EmployeeIds": null,
 "Group": false, "Description": "", "RequestReason": "", "ExtraWorkRequestReasonId": null}
```

The date and time formats here are assumed from the other forms, not checked. `ExtraWorkType` 1 uses the begin/end
date and time fields instead of `Date`/`PermissionValue`. `ExtraWorkId` comes
from `DailyExtraWorkPermission/GetDailyExtraWorkPermissionType`, which is **empty** for this account (no overtime
kind defined for it yet); limits from `GetExtraWorkLimits?employeeId={E}`. Edit: `ModifyExtraWork` (+ `Id`,
`DontConfirm`). Withdraw: `RemoveExtraWorkRegisterationSheet` `{"ids": [<Id>]}`.

**Telework mission** `POST RegisterMission/AddMission`: Shenavar files a remote day as one (1405/09/07, the user's
choice in Settings and the send dialog), besides the two manual punch requests it can be instead. Read on 1405/09/07, at
the office, read-only:

- The kinds: `GET RegisterMission/WebGetMissionListByEmployeeIdForMissionRegistration?beginDate=1405/09/07` →
  `[{Id 10002, Name «دورکاری», MissionType 0, IsDefaultMission true}, {Id 10004, «ماموریت خارج از کشور», MissionType 1,
  IsDefaultMission false}]`. `MissionType` 0 = hourly («ساعتی», a day and times), 1 = daily. Shenavar takes the hourly one
  named «دورکاری», else the default hourly one (`map::telework_mission`); never a daily one.
- The rule: `GET RegisterMission/WebGetMissionGroupPeriodRuleForMissionRegistration?missionId=10002&beginDate=…` →
  `IsRequestable true, MissionActivation true`, every other flag false or null (no attachment, subject, origin, location,
  difficulty, cost, detail; `DontAllowRequestInWeekday 0`). `WebGetMissionConfig` → `false`.
- The archive row of the mission the user filed from the system that day (2:30 p.m.), for 1405/08/26 (a Tuesday):
  `{Id 4, MissionRegisterationId 4, LocalizedBeginDateInText «08:00 - 1405/08/26», LocalizedEndDateInText «17:00 - 1405/08/26»,
  BeginTimeInText «08:00», EndTimeInText «17:00», LocalizedAcceptanceStateInText «ثبت اولیه», LocalizedRequestDateInText
  «14:30 , 1405/09/07 », Name «دورکاری», TimeInText «08:00 - 17:00», MissionTypeHourly true, MissionType 0, AcceptanceState 0,
  Editable true, DurationInText «9:00»}`. `MissionDetailArchive/GetMissionRegistrationDetail?id=4` has the same plus
  `RequestReason ""`, `Description ""`, `MissionSubject ""` (so the server took an empty reason), the employee's name, code,
  place and work group (scrubbed in the fixture) and empty cost and detail lists.
- «کارکرد» (`DailyFunctionality/GetDailyFunctionalityData`) shows it on the day only as
  `MissionRequestFlagsWithId [{Id 4, Description «دورکاری - از ساعت  08:00 تا ساعت 17:00 - ثبت اولیه», AcceptanceState 0}]`
  (beside the day's own pending entry request, `IoRequestFlagsWithId [{Id 28029, «ورود - 08:00 - ثبت اولیه»}]`); the day
  was not calculated yet (`ConsideredWork 0`). How an approved mission shows there is unseen; Shenavar reads missions of
  every state from the archive.
- The body, from the mission form (chunk `2445`, the dialog the «+» → ماموریت opens; build 20260817100848). Fields the form
  leaves `undefined` (location, origin, shift types, report, difficulty, custom description, cost) are left out:

  ```json
  {"MissionId": 10002, "OperationType": "add", "MissionRegistrationId": 0, "MissionType": 0,
   "BeginDate": "1405/08/26", "EndDate": "1405/08/26", "BeginTime": "08:00", "EndTime": "17:00",
   "RequestReason": "<the note, else «دورکاری»>", "MissionSubject": "", "Description": "<the note>",
   "DistanceOfSource": 0, "MissionResidenceTypeId": null, "MissionTransportTypeId": null, "InitialMissionCost": 0,
   "MissionTransportTypeReturnTimeId": null, "MissionMembersTypeId": null, "PersistBy": "{E}",
   "MissionRegistrationDetails": [], "EmployeeIds": [], "SelectedEmployeeIds": [], "PersistByMe": true,
   "missionRegistrationCostDetails": [], "AttachedFiles": []}
  ```

  `PersistBy` is the `BusinessPartnerId` as a string (`localStorage.businessPartnerId`), as in `AddIo`. Never watched
  being sent, so Shenavar's first real mission is its test; `submit` finds it by diffing the archive's ids (the answer has
  no id, as far as the other writes go) and never sends it twice. The site also has a per-day telework calendar
  (`RegisterMission/GetTeleworkingList?missionId=&employeeId=&beginDate=&hasCartable=`, weeks of day rows with `IsCheck`,
  `IsHoliday`, `State`) whose tick sends a body without times (`{Id 0, OperationType "add", missionRegistrationId 0,
  missionId, missionName, missionType, beginDate, endDate, PersistBy: <userId>, persistByMe true, AttachedFiles []}`);
  Shenavar doesn't use it: an hourly mission carries its times. `ModifyMission` and `RemoveMission` exist (same mutation);
  not built, like every edit and withdrawal on the new system.

### Where the employee files them: «تردد و کارکرد» → «عملیات»

Opened live on 1405/08/20 with every create/edit/delete POST blocked in the tab; no form was sent. Each day row of
the «ورود و خروج» tab has two buttons:

**«+» → «ثبت درخواست جدید»**, four choices, each a form prefilled with the row's date:

| choice | form fields | reads on open | sends |
|---|---|---|---|
| ورود و خروج | نوع (ورود / خروج radio), تاریخ, زمان (`00:00`), علت (free text), توضیحات | `Auth/GetAdditionalUserInfo` → `{IsRequestableIo: false, IsRequestableIoGPS: false}` (the direct/GPS registration, off), `Shared/GetShiftSwapRequestAbleAndIsShiftWorking?employeeId={E}&&dateTime=2026/11/11` (Gregorian today), `RegisterIo/GetIoGroupPeriodRule?date=<today>&…` | `RegisterIo/AddIo` |
| مرخصی | نوع مرخصی (the six types; hourly entitled by default), بازه تاریخ (`1405/08/12-1405/08/12`), از / تا times (hourly kinds only; a daily kind hides them), علت, توضیحات | `EmployeePanelVacation/WebGetVacationListByEmployeeIdForVacationRegistration`, `…/WebGetVacationGroupPeriodRuleForVacationRegistration?vacationId=` (on every type change: `{IsRequestable, IsAttachmentable, IsAlternateJobPositionRequired, VacationActivation, …}`, all types requestable, no attachment or substitute needed), `…/WebGetEmployeeRemainVacationTypeRepositoryByDateAndEmployeeId`, `Shared/CheckIsRemainingLeaveUntilYearEndBaseOnPrecept` | `EmployeePanelVacation/AddVacation` |
| ماموریت | نوع ماموریت (the account's two), بازه تاریخ, از / تا (hourly kinds), علت, موضوع, توضیحات (read from the code 1405/09/07, not opened) | `RegisterMission/WebGetMissionListByEmployeeIdForMissionRegistration?beginDate=`, `…/WebGetMissionGroupPeriodRuleForMissionRegistration?missionId=&beginDate=` | `RegisterMission/AddMission` |
| اضافه کار | نوع اضافه کاری (required), بازه تاریخ, علت, توضیحات | `Shared/GetIsPossibleSelectRequestReasonInExtraWorkRequest` → false, `DailyExtraWorkPermission/GetDailyExtraWorkPermissionType` → `[]`, `GetExtraWorkLimits?employeeId=null` → `{MaxAccumulatedOvertimeForEmployees: "0:00", sumByHourAndMinFormat: "0:00"}` | `DailyExtraWorkPermission/AddExtraWork` |

- The type list for اضافه کار is **empty** («بی‌نتیجه»), so this account can't file an overtime permit at all for
  now. Shenavar should hide overtime requests when that list is empty.
- No form has a device picker, so `AddIo`'s `IOsourceId` stays unset.
- Every form also has «سوابق ورود و خروج» (`WebGetIoRecordDictionary`, the day ±2); the leave form has «جزئیات
  مانده مرخصی», labelling the balance fields: مانده کل تا کنون = `FormattedCurrentRemaining`, مانده سال جاری تا پایان
  سال = `FormattedCurrentYearRemainingToEndYear`, مانده کل تا پایان سال = `FormattedCurrentRemainingToEndYear`, مانده از
  سال قبل = `FormattedRemainingFromPreviousYear`, سهمیه مرخصی = `FormattedVacationQuota`, مقدار اخذ شده طی دوره =
  `FormattedTakenVacationDuringPeriod`.
- The forms read the period rule for **today**, not for the row's date.

**Green pencil → «ثبت هوشمند درخواست»** (smart request): the system's own counterpart of Shenavar's «ثبت سریع».

- Open: `GET RegisterSmartRequest/GetSmartRequest?selectedDate=1405/07/21&selectedEmployeeId=` →
  `{IsPossibleSelectRequestReason, Suggestions: [{Id, RangeType, BeginPoint, EndPoint, BeginTimePoint,
  EndTimePoint, Duration, VacationModel, MissionModel, IoModel, ExtraWorkModel}]}`. With no suggestions the app
  only shows «no suggestions found» (1405/08/13, a complete day).
- For 1405/07/21 (no punches, «غیبت») it proposed two rows, each with a checkbox:
  - «ورود و خروج ناقص»: `RangeType 4`, `EndPoint 1405/07/21`, `EndTimePoint 17:00`: an exit at 17:00 (type and time
    editable; `Duration` was a meaningless `"1065458460"`);
  - «مرخصی - ماموریت»: `RangeType 1`, 1405/07/21, 08:00–17:00, `Duration "540"`, defaulting to hourly entitled
    leave (type editable).
- The dialog also reads `IoListManagement/GetUiRecordIoType?onlyIo=true` (1 ورود, 2 خروج),
  `WorkFlowAuto/GetWorkFlowTypes` (0 مرخصی, 1 ماموریت, 2 ورود و خروج, 3 مجوز اضافه کار, 4 جزئیات ماموریت, 5 تغییر
  شیفت, 6 جابجایی شیفت, 7 تغییر گروه کاری, 8 سفارشی, 9 اضافه کار ویژه, 10 OnSite/OffSite, 11 گزارش سفارشی, 12 اعلام
  حضور, 13 سند) and the leave types.
- Send (never called): `POST RegisterSmartRequest/DoRegisterSmartRequest` with
  `{"automaticPermissionModels": [<ticked rows: RangeType, BeginPoint, EndPoint, BeginTimePoint, EndTimePoint,
  Duration, IoModel {Type, Description}, VacationModel {VacationId, VacationTypeId, VacationKind, Description},
  MissionModel {…}, ExtraWorkModel {ExtraWorkId, ExtraWorkDate | ExtraWorkBeginDate/EndDate, …}>],
  "AttachedFiles": [], "selectedEmployeeId": null}`. `RangeType`: 1 leave, 2 mission, 4 punch, 6/7 overtime.
- Its proposals differ from Shenavar's: it offers an exit with no entry, and a full-day hourly leave. Shenavar's
  «ثبت سریع» should keep its own proposals; this endpoint could serve as a second opinion, or as a one-call way to
  file a day's batch.

Single-clicking a punch only selects it; the clock icon shows the device as a tooltip.

## Server settings worth knowing

`GET ApplicationSetting/GetSettings?languageType=0`: `ApplicationLoginType 0`, `HasOTP false`,
`MaxIncomingSession 1`, `IsForceToLogOut true`, `LoginTryCount 5`, `LoginTryCountForCapcha 2`,
`LogOutByClosingTab false`, `IsPossibleSelectRequestReason false`, `SaveIo/RequestIo/Checkin false`,
`EnableOfflineMode false`, `ShowWorkdayWithTimeLine true`, `ItemPerPage 100`.
`GET Auth/GetLockInfo`: product version `VersionInfo "3.0"`, `Code "0.5"`, published 1405/05/26 (licence details
omitted here).

## Open questions

- Request row shapes (punch, leave, overtime archives) and the answer to a submit (does it return the id?). Still
  empty on 1405/08/23; the grid columns above give the field names. Wait until the user files a real request in
  the new system, then read the archive (the fixtures need a row of each kind).
- Do pending manual punches appear in `Shared/GetEmployeeIoInRange`'s `UiIOTimes`, or only in `IoRequestFlags` /
  `UiInitialRequests`? Same for pending leaves. Shenavar counts pending entries like approved ones (1405/07/29), so
  the punch and leave read paths depend on it.
- Does a token work from another IP (`RemoteAddress` claim)? Does a second login end the browser session
  (`MaxIncomingSession 1`)? Both decide how Shenavar logs in; test only with the user's agreement.
- Do repeated failed logins lock the account (5 tries)?
- The period print-out Shenavar saves today has no static report for this account. Are the IO/daily report screens
  enough, or should Shenavar render its own?
- Status 8 (تعلیق در خواست, suspended): pending or rejected for Shenavar?
- Is `eos.example.com` going away, and when? Until then both exist.
- When are periods closed? Period 8 (ended 08/20) was still open on 08/23, with four days not calculated.
- Will the old system's missing punch days (55 in periods 3–7 alone, everything before 1405/03/02) and its approved
  manual requests be brought over? Until they are, the system's 1405 totals count those days as absences.

Answered since 1405/08/20: the new server's names exist only in the office DNS, so it is not reachable from the
internet (1405/08/23); the leave-withdraw body is `{ids: [VacationRegistraionId]}` (from the bundle).

## How this was captured

The user's logged-in Chrome, read-only (as for the old server). In the tab,
`webpackChunkets_enterprise_presentation.push([[Symbol()], {}, r => window.__wr = r])` exposes webpack's `require`;
`__wr(44372).SP` is the app's own axios instance (base URL, `Authorization`, refresh), so replayed reads go out
exactly as the app's do, and an interceptor on it logs every call a screen makes. The JS bundles are public: the
chunk map is in `main.<build>.js` (`u.u = e => "static/js/" + … + ".<build>.chunk.js"`); fetch every id the bundles
reference (`.e(<id>)`) until no new ones appear, then list the `"Controller/Action"` string literals (253 chunks, 27 MB,
for build `20260817100848`). Grid columns are `accessorKey:"…"` (material-react-table); form bodies sit in each
form's `operation:"add" | "edit" | "delete"` switch.

The 1405/08/23 fixtures, also from the tab:

1. **A read-only guard first**, at the `XMLHttpRequest`/`fetch` level (below axios): any non-GET whose action doesn't
   start with `Get`, `Show`, `WebGet`, `Check`, `Is` or `Has` (or is the app's own `ReloginWithToken`) throws before
   it is sent. Tested on a made-up route (`Zzz/RemoveNothing`). Never call `Auth/GetUserInfo`.
2. Each read through `__wr(44372).SP`, then **scrubbed in the tab** before anything leaves it: by key (`FirstName`,
   `LastName`, `EmployeeCode`, `UserName`, `Email`, `PhoneNumber`, `UserIp`, `OrginalKeyNumber`, `Latitude`, …,
   tokens), the employee's and user's ids only in id fields (they are 3-digit numbers, so a plain substring
   replacement would also hit times and minute counts), names inside any text. A structural check refuses to save a
   capture that still has any of them.
3. The scrubbed JSON posted to a receiver on `127.0.0.1` (the SPA sends no CSP, so a page fetch to localhost works;
   use a fetch from a fresh `iframe`, since the guard wraps the page's own), written straight to disk, so the answers
   never pass through a terminal or a log. The token never leaves the tab.

Screenshots of the tab came back stale (Hyprland: the window on another workspace) and the page showed «اندازه صفحه
کوچکتر از حد مجاز است» at the default size, so screens weren't clicked this time; the bundles were enough.
