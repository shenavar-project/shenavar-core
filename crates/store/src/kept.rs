//! What the user keeps about a day and the system never has: the note, a day left out of the balance,
//! the noted times, a day marked remote or at the office. Each has a stamp of when it was last changed,
//! so that the phone and the desktop can hold the same
//! (`docs/superpowers/specs/2026-12-29-lan-sync-design.md`).

use std::collections::BTreeMap;

use domain::{Date, Minutes, PunchKind};
use serde::{Deserialize, Serialize};
use sqlx::sqlite::SqliteConnection;
use sqlx::{Row, Sqlite, Transaction};

use crate::{Result, Store, kind_str, parse_date};

/// One value kept about a day. The empty one (`None`, `false`, no times) is a deletion.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "k", content = "v", rename_all = "snake_case")]
pub enum Kept {
    Note(Option<String>),
    /// Left out of the balance.
    Skipped(bool),
    /// The noted arrival, and the noted departure. Each on its own: one may be noted on the phone and the other
    /// on the desktop before they meet.
    Arrived(Option<Minutes>),
    Left(Option<Minutes>),
    /// Remote (`true`), at the office (`false`), or what its weekday says. In the config, not here.
    Remote(Option<bool>),
}

impl Kept {
    fn kind(&self) -> &'static str {
        match self {
            Kept::Note(_) => NOTE,
            Kept::Skipped(_) => SKIPPED,
            Kept::Arrived(_) => ARRIVED,
            Kept::Left(_) => LEFT,
            Kept::Remote(_) => REMOTE,
        }
    }

    fn is_empty(&self) -> bool {
        match self {
            Kept::Note(t) => t.is_none(),
            Kept::Skipped(s) => !s,
            Kept::Arrived(t) | Kept::Left(t) => t.is_none(),
            Kept::Remote(r) => r.is_none(),
        }
    }
}

const NOTE: &str = "note";
const SKIPPED: &str = "skipped";
const ARRIVED: &str = "arrived";
const LEFT: &str = "left";
const REMOTE: &str = "remote";

/// A value, its day, and when it was last changed (ms since 1970; 0 before there were stamps).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeptDay {
    pub date: Date,
    pub at: i64,
    #[serde(flatten)]
    pub is: Kept,
}

/// Which value stands when both were changed at the same moment. The desktop keeps its own and the phone
/// takes the desktop's, so they end up the same.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ties {
    Mine,
    Theirs,
}

/// Whether the other device's value takes the place of a different one here, last changed at `mine`. Where
/// there never was one (`empty` and no stamp), whatever it has does, even from before the stamps.
pub fn theirs_wins(mine: Option<i64>, empty: bool, theirs: i64, ties: Ties) -> bool {
    let at = mine.unwrap_or_default();
    (mine.is_none() && empty) || theirs > at || (theirs == at && ties == Ties::Theirs)
}

/// Reads what the other device sent, passing over what a later version of it added.
pub fn kept_from_json(v: serde_json::Value) -> Vec<KeptDay> {
    let serde_json::Value::Array(all) = v else {
        return Vec::new();
    };
    all.into_iter()
        .filter_map(|x| serde_json::from_value(x).ok())
        .collect()
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or_default()
}

async fn stamp_of(c: &mut SqliteConnection, kind: &str, date: Date) -> Result<Option<i64>> {
    let row = sqlx::query("SELECT at FROM day_changes WHERE kind = ? AND date = ?")
        .bind(kind)
        .bind(date.to_string())
        .fetch_optional(c)
        .await?;
    Ok(row.map(|r| r.get("at")))
}

async fn stamp(c: &mut SqliteConnection, kind: &str, date: Date, at: i64) -> Result<()> {
    sqlx::query("INSERT OR REPLACE INTO day_changes (kind, date, at) VALUES (?, ?, ?)")
        .bind(kind)
        .bind(date.to_string())
        .bind(at)
        .execute(c)
        .await?;
    Ok(())
}

/// Marks a change of the user's as made now. Later than the last one always, also when that came from a
/// device whose clock is ahead.
async fn touch(c: &mut SqliteConnection, kind: &str, date: Date) -> Result<()> {
    let last = stamp_of(c, kind, date).await?.unwrap_or_default();
    stamp(c, kind, date, now_ms().max(last + 1)).await
}

async fn read(c: &mut SqliteConnection, kind: &str, date: Date) -> Result<Kept> {
    let date = date.to_string();
    Ok(match kind {
        NOTE => Kept::Note(
            sqlx::query("SELECT text FROM day_notes WHERE date = ?")
                .bind(date)
                .fetch_optional(c)
                .await?
                .map(|r| r.get("text")),
        ),
        SKIPPED => Kept::Skipped(
            sqlx::query("SELECT date FROM skipped_days WHERE date = ?")
                .bind(date)
                .fetch_optional(c)
                .await?
                .is_some(),
        ),
        ARRIVED => Kept::Arrived(read_time(c, PunchKind::In, date).await?),
        _ => Kept::Left(read_time(c, PunchKind::Out, date).await?),
    })
}

async fn read_time(
    c: &mut SqliteConnection,
    side: PunchKind,
    date: String,
) -> Result<Option<Minutes>> {
    let row = sqlx::query("SELECT at FROM noted_punches WHERE date = ? AND kind = ?")
        .bind(date)
        .bind(kind_str(side))
        .fetch_optional(c)
        .await?;
    Ok(row.map(|r| Minutes(r.get("at"))))
}

async fn write_time(
    c: &mut SqliteConnection,
    side: PunchKind,
    date: String,
    at: Option<Minutes>,
) -> Result<()> {
    let q = match at {
        Some(at) => {
            sqlx::query("INSERT OR REPLACE INTO noted_punches (date, kind, at) VALUES (?, ?, ?)")
                .bind(date)
                .bind(kind_str(side))
                .bind(at.0)
        }
        None => sqlx::query("DELETE FROM noted_punches WHERE date = ? AND kind = ?")
            .bind(date)
            .bind(kind_str(side)),
    };
    q.execute(c).await?;
    Ok(())
}

async fn write(c: &mut SqliteConnection, date: Date, value: &Kept) -> Result<()> {
    let date = date.to_string();
    match value {
        Kept::Note(Some(text)) => {
            sqlx::query("INSERT OR REPLACE INTO day_notes (date, text) VALUES (?, ?)")
                .bind(date)
                .bind(text)
                .execute(c)
                .await?;
        }
        Kept::Note(None) => {
            sqlx::query("DELETE FROM day_notes WHERE date = ?")
                .bind(date)
                .execute(c)
                .await?;
        }
        Kept::Skipped(true) => {
            sqlx::query("INSERT OR IGNORE INTO skipped_days (date) VALUES (?)")
                .bind(date)
                .execute(c)
                .await?;
        }
        Kept::Skipped(false) => {
            sqlx::query("DELETE FROM skipped_days WHERE date = ?")
                .bind(date)
                .execute(c)
                .await?;
        }
        Kept::Arrived(at) => write_time(c, PunchKind::In, date, *at).await?,
        Kept::Left(at) => write_time(c, PunchKind::Out, date, *at).await?,
        // The config's.
        Kept::Remote(_) => {}
    }
    Ok(())
}

/// The user's own change: written and stamped, unless it is what was there.
async fn change(tx: &mut Transaction<'_, Sqlite>, date: Date, value: Kept) -> Result<()> {
    let before = read(tx, value.kind(), date).await?;
    write(tx, date, &value).await?;
    if read(tx, value.kind(), date).await? != before {
        touch(tx, value.kind(), date).await?;
    }
    Ok(())
}

/// Two notes from before the stamps: neither may be lost.
fn both(mine: &str, theirs: &str) -> String {
    if mine.contains(theirs) {
        mine.to_owned()
    } else if theirs.contains(mine) {
        theirs.to_owned()
    } else {
        format!("{mine}\n{theirs}")
    }
}

/// A noted arrival or departure, and when it was last changed (`None`: never).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Side {
    at: Option<i64>,
    time: Option<Minutes>,
}

impl Side {
    fn new(at: i64, time: Option<Minutes>) -> Side {
        Side { at: Some(at), time }
    }
}

/// A day's noted times are nothing, an arrival, or an arrival and a later departure (`AppCore::note`).
fn stands([arrived, left]: [Option<Minutes>; 2]) -> bool {
    left.is_none_or(|l| arrived.is_some_and(|a| a < l))
}

/// The other device's times for a day: the later change wins, the arrival and the departure each on their own. Where
/// the two together would be no day (a departure before the arrival, or without one), the device that changed
/// its day last has it whole. Answers whether anything is different here now.
async fn take_times(
    c: &mut SqliteConnection,
    date: Date,
    theirs: [Side; 2],
    ties: Ties,
) -> Result<bool> {
    const SIDES: [(&str, PunchKind); 2] = [(ARRIVED, PunchKind::In), (LEFT, PunchKind::Out)];
    let mut mine = [Side::default(); 2];
    for (m, (kind, side)) in mine.iter_mut().zip(SIDES) {
        m.at = stamp_of(c, kind, date).await?;
        m.time = read_time(c, side, date.to_string()).await?;
    }
    let both = |s: [Side; 2]| s.map(|s| s.time);
    let mut now = mine;
    for (n, t) in now.iter_mut().zip(theirs) {
        let Some(at) = t.at else { continue };
        if n.time == t.time {
            n.at = n.at.max((at > 0).then_some(at));
        } else if theirs_wins(n.at, n.time.is_none(), at, ties) {
            *n = Side {
                at: (at > 0).then_some(at),
                time: t.time,
            };
        }
    }
    let whole = !stands(both(now));
    if whole {
        let last = |s: [Side; 2]| s.iter().filter_map(|s| s.at).max().unwrap_or_default();
        let (m, t) = (last(mine), last(theirs));
        let take = t > m || (t == m && ties == Ties::Theirs);
        now = if take && stands(both(theirs)) {
            theirs
        } else {
            mine
        };
    }
    for ((n, m), (kind, side)) in now.iter().zip(mine).zip(SIDES) {
        if n.time != m.time {
            write_time(c, side, date.to_string(), n.time).await?;
        }
        if whole {
            // Newer than either's, so the other device takes this day as it is.
            let past = theirs.iter().filter_map(|t| t.at).max().unwrap_or_default();
            let mine = stamp_of(c, kind, date).await?.unwrap_or_default();
            stamp(c, kind, date, now_ms().max(past + 1).max(mine + 1)).await?;
        } else if let Some(at) = n.at.filter(|_| n.at != m.at) {
            stamp(c, kind, date, at).await?;
        }
    }
    Ok(both(now) != both(mine))
}

impl Store {
    /// A transaction that reads what it is about to change: it takes the write lock first, so that a sync
    /// writing at the same time makes it wait and not fail.
    async fn writing(&self) -> Result<Transaction<'static, Sqlite>> {
        Ok(self.pool.begin_with("BEGIN IMMEDIATE").await?)
    }

    /// Replaces the times noted for `date` (an empty slice forgets them).
    pub async fn set_noted(&self, date: Date, times: &[(Minutes, PunchKind)]) -> Result<()> {
        self.set_noted_days(&[(date, times.to_vec())]).await
    }

    /// Changes the day's noted times by what they are now, in one transaction, so that nothing a sync brings in
    /// between is lost. `f` gets the arrival and the departure, and answers the new ones or why not.
    pub async fn change_noted<E>(
        &self,
        date: Date,
        f: impl FnOnce([Option<Minutes>; 2]) -> std::result::Result<[Option<Minutes>; 2], E>,
    ) -> Result<std::result::Result<(), E>> {
        let mut tx = self.writing().await?;
        let day = date.to_string();
        let arrived = read_time(&mut tx, PunchKind::In, day.clone()).await?;
        let left = read_time(&mut tx, PunchKind::Out, day).await?;
        match f([arrived, left]) {
            Ok([arrived, left]) => {
                change(&mut tx, date, Kept::Arrived(arrived)).await?;
                change(&mut tx, date, Kept::Left(left)).await?;
                tx.commit().await?;
                Ok(Ok(()))
            }
            Err(e) => Ok(Err(e)),
        }
    }

    /// `set_noted` for several days at once: all of them, or none.
    pub async fn set_noted_days(&self, days: &[(Date, Vec<(Minutes, PunchKind)>)]) -> Result<()> {
        let mut tx = self.writing().await?;
        for (date, times) in days {
            let side = |kind| times.iter().find(|(_, k)| *k == kind).map(|(at, _)| *at);
            change(&mut tx, *date, Kept::Arrived(side(PunchKind::In))).await?;
            change(&mut tx, *date, Kept::Left(side(PunchKind::Out))).await?;
        }
        Ok(tx.commit().await?)
    }

    /// Replaces the note on `date` (`None` forgets it).
    pub async fn set_day_note(&self, date: Date, text: Option<&str>) -> Result<()> {
        let mut tx = self.writing().await?;
        change(&mut tx, date, Kept::Note(text.map(str::to_owned))).await?;
        Ok(tx.commit().await?)
    }

    /// Leaves `dates` out of the balance, or puts them back: all of them, or none.
    pub async fn set_skipped(&self, dates: &[Date], skipped: bool) -> Result<()> {
        let mut tx = self.writing().await?;
        for date in dates {
            change(&mut tx, *date, Kept::Skipped(skipped)).await?;
        }
        Ok(tx.commit().await?)
    }

    /// Everything kept here, deletions too, by day. The remote days are the config's
    /// (`remote_stamps`).
    pub async fn kept(&self) -> Result<Vec<KeptDay>> {
        let mut tx = self.pool.begin().await?;
        let mut keys: BTreeMap<(Date, &'static str), i64> = BTreeMap::new();
        for (kind, query) in [
            (NOTE, "SELECT date FROM day_notes"),
            (SKIPPED, "SELECT date FROM skipped_days"),
            (ARRIVED, "SELECT date FROM noted_punches WHERE kind = 'In'"),
            (LEFT, "SELECT date FROM noted_punches WHERE kind = 'Out'"),
        ] {
            for r in sqlx::query(query).fetch_all(&mut *tx).await? {
                keys.insert((parse_date(r.get("date"))?, kind), 0);
            }
            let stamps = sqlx::query("SELECT date, at FROM day_changes WHERE kind = ?")
                .bind(kind)
                .fetch_all(&mut *tx)
                .await?;
            for r in stamps {
                keys.insert((parse_date(r.get("date"))?, kind), r.get("at"));
            }
        }
        let mut out = Vec::with_capacity(keys.len());
        for ((date, kind), at) in keys {
            let is = read(&mut tx, kind, date).await?;
            out.push(KeptDay { date, at, is });
        }
        Ok(out)
    }

    /// Takes what the other device has changed since: a later change wins, and `ties` says who does at the
    /// same moment. Remote days are passed over; they are for whoever holds the config. All of it, or
    /// nothing; answers the days that are different now.
    pub async fn take(&self, theirs: &[KeptDay], ties: Ties) -> Result<Vec<Date>> {
        let mut tx = self.writing().await?;
        let mut changed = Vec::new();
        let mut times: BTreeMap<Date, [Side; 2]> = BTreeMap::new();
        for t in theirs {
            match t.is {
                Kept::Remote(_) => continue,
                Kept::Arrived(v) => {
                    times.entry(t.date).or_default()[0] = Side::new(t.at, v);
                    continue;
                }
                Kept::Left(v) => {
                    times.entry(t.date).or_default()[1] = Side::new(t.at, v);
                    continue;
                }
                Kept::Note(_) | Kept::Skipped(_) => {}
            }
            let kind = t.is.kind();
            let mine = stamp_of(&mut tx, kind, t.date).await?;
            let have = read(&mut tx, kind, t.date).await?;
            let at = mine.unwrap_or_default();
            if have == t.is {
                if t.at > at {
                    stamp(&mut tx, kind, t.date, t.at).await?;
                }
                continue;
            }
            if let (0, 0, Kept::Note(Some(a)), Kept::Note(Some(b))) = (at, t.at, &have, &t.is) {
                let text = both(a, b);
                write(&mut tx, t.date, &Kept::Note(Some(text))).await?;
                touch(&mut tx, kind, t.date).await?;
                changed.push(t.date);
                continue;
            }
            if theirs_wins(mine, have.is_empty(), t.at, ties) {
                write(&mut tx, t.date, &t.is).await?;
                if t.at > 0 {
                    stamp(&mut tx, kind, t.date, t.at).await?;
                }
                changed.push(t.date);
            }
        }
        for (date, theirs) in times {
            if take_times(&mut tx, date, theirs, ties).await? {
                changed.push(date);
            }
        }
        tx.commit().await?;
        changed.sort();
        changed.dedup();
        Ok(changed)
    }

    /// The days whose remote mark the user changed, and when.
    pub async fn remote_stamps(&self) -> Result<Vec<(Date, i64)>> {
        let rows = sqlx::query("SELECT date, at FROM day_changes WHERE kind = ? ORDER BY date")
            .bind(REMOTE)
            .fetch_all(&self.pool)
            .await?;
        rows.iter()
            .map(|r| Ok((parse_date(r.get("date"))?, r.get("at"))))
            .collect()
    }

    /// The user changed the remote mark of these days, in the config.
    pub async fn touch_remote(&self, dates: &[Date]) -> Result<()> {
        let mut tx = self.writing().await?;
        for date in dates {
            touch(&mut tx, REMOTE, *date).await?;
        }
        Ok(tx.commit().await?)
    }

    /// The remote marks taken from the other device, with its stamps.
    pub async fn stamp_remote(&self, days: &[(Date, i64)]) -> Result<()> {
        let mut tx = self.writing().await?;
        for (date, at) in days {
            stamp(&mut tx, REMOTE, *date, *at).await?;
        }
        Ok(tx.commit().await?)
    }
}
