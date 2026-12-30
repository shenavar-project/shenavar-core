# The phone and the desktop keep the same notes, over the LAN

Asked 1405/10/08: "I want to sync data like notes between mobile and desktop, if they are in the same network, they can
share data, but please know that this should work in the office network too, u can see mineparty95 project, that project
works in the office network".

## What crosses

What the user keeps in Shenavar about a day, and the system never has: the day's note (`day_notes`), a day left out of the
balance (`skipped_days`), the noted times (`noted_punches`), and one day marked remote or at the office (`remote_dates`,
`office_dates` in the config). Not the notifications, the look, the reminders, requests or anything the system has.

## How it stays right

- Every such value has a stamp: when it was last changed, ms (`day_changes(kind, date, at)`, migration 0006), written in the
  transaction that changes it, as `max(now, last + 1)`. A stamp without a value is a deletion.
- One exchange carries both directions: the phone sends all it has, the desktop takes what is newer and answers with all it
  has after that, and the phone takes what is not older. The newer change wins. Sending the same thing twice changes nothing.
- A noted arrival and a noted departure have a stamp each, so the arrival noted on the phone and the departure noted on the desktop make one
  day, whichever came first. When the two together make no day (a departure without an arrival, or before it), the device
  that changed the day last has it whole.
- A screen that saves one time writes that one only (`AppCore::note_side`): the other device may have brought the other time
  since the screen was read, and writing the screen's old "none" with it would be a newer deletion, on both.
- The same for the remote dates: saving the weekdays leaves them alone, and a date is put in or taken out by itself (`set_remote_date`).
- What was there before the stamps has stamp 0. Two different notes at 0 are both kept, one under the other. Of the rest
  the desktop's wins, and something always wins over nothing.
- Signing out clears the values, the stamps and the link, so there is nothing left to send: it never empties the other one.

## How they find each other

As in mineparty95: plain IPv4, one TCP connection from the phone, and a UDP broadcast to find the desktop.

1. The desktop listens on a fixed port (TCP and UDP `48732`; another one when it is taken), only while a phone is linked.
2. The phone tries the addresses it last reached the desktop at. This works across subnets, and where broadcasts are dropped.
3. Nothing there: it broadcasts a probe (255.255.255.255 and each interface's own). The desktop answers with its port.
   iOS needs an entitlement from Apple for this, so an iPhone has only step 2.
4. Still nothing: the phone says the computer isn't on this network. A new code links them again at the new address.

The phone runs it (on its own thread) when it is opened, after a change and on a pull to refresh, for a few seconds at most, and never waits for
it. No address range is ever scanned.

## Who may

- The pairing code (`pair`) hands the phone a random 256-bit key of its own, beside the password. A phone that is signed in
  already reads the same code from Settings, and takes the key without signing in again.
- The key is kept where the password is (`secrets`), never in the config, the database, a log or a report.
- Every line is sealed with it (ChaCha20-Poly1305), the answer bound to its question. In clear there is only a version and a
  nonce: no name, no username, no id. The desktop tries the keys of its linked phones, at most 8.
- Both must be signed in to the same system as the same person; the desktop refuses otherwise.
- A line that doesn't open is dropped, not counted: anyone on the network could otherwise stop the listener. Lines, time and
  connections at once are limited.

## Shown

Settings → «حساب و همگام‌سازی», under «گوشی»: each linked phone, when it last exchanged, and a way to unlink it. The phone has the
same for the computer. The texts that said "only on this computer" now say it doesn't go to «سامانه».
