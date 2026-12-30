//! Local cache (SQLite) and settings (`config.toml`).

mod config;
mod kept;

use std::path::{Path, PathBuf};

use domain::{
    ApprovalStatus, Date, DateRange, Leave, LeaveKind, Minutes, Punch, PunchKind, PunchSource,
};
use sqlx::Row;
use sqlx::migrate::Migrator;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePool, SqlitePoolOptions};

pub use config::{
    CONFIG_SCHEMA_VERSION, Config, ConfigError, DEFAULT_REQUEST_REASON, MAX_REQUEST_REASON,
    PolicyOverrides, SystemKind, Theme, TitleBar,
};

pub use kept::{Kept, KeptDay, Ties, kept_from_json, theirs_wins};

/// How many notifications the list keeps.
const NOTICES_KEPT: i64 = 60;

/// A notification as it was given (the bell's list).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewNotice {
    /// When it was given.
    pub day: Date,
    pub minute: Minutes,
    /// `dto::NoticeKind`, as it serializes.
    pub kind: String,
    pub title: String,
    pub text: String,
    /// The day it is about.
    pub about: Option<Date>,
}

/// A kept notification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub id: i64,
    pub read: bool,
    pub is: NewNotice,
}

static MIGRATOR: Migrator = sqlx::migrate!("./migrations");

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("database: {0}")]
    Db(#[from] sqlx::Error),
    #[error("migration: {0}")]
    Migrate(#[from] sqlx::migrate::MigrateError),
    #[error("backup before migration failed: {0}")]
    Backup(std::io::Error),
    #[error("corrupt row: {0}")]
    Corrupt(String),
}

pub type Result<T> = std::result::Result<T, StoreError>;

/// Where Shenavar keeps its files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paths {
    pub config: PathBuf,
    pub db: PathBuf,
    /// Used only when the OS keyring is unavailable.
    pub secrets_fallback: PathBuf,
}

impl Paths {
    /// Platform locations (e.g. `~/.config/shenavar`, `~/.local/share/shenavar` on Linux).
    pub fn discover() -> Option<Paths> {
        let dirs = directories::ProjectDirs::from("ir", "Shenavar", "Shenavar")?;
        Some(Paths {
            config: dirs.config_dir().join("config.toml"),
            db: dirs.data_dir().join("shenavar.db"),
            secrets_fallback: dirs.data_dir().join("secrets.bin"),
        })
    }

    /// Everything under one directory (dev runs and tests).
    pub fn in_dir(dir: &Path) -> Paths {
        Paths {
            config: dir.join("config.toml"),
            db: dir.join("shenavar.db"),
            secrets_fallback: dir.join("secrets.bin"),
        }
    }
}

/// One day of the server's work calendar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CalendarDay {
    pub date: Date,
    /// `false` for «تعطیل رسمی»: Thursdays, Fridays and official holidays.
    pub workday: bool,
}

/// The system's own figures for one day, gross (deficit and overtime never netted).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SystemDay {
    pub date: Date,
    pub presence: Minutes,
    pub leave: Minutes,
    pub mission: Minutes,
    pub overtime: Minutes,
    pub deficit: Minutes,
}

/// An overtime permit request and its status.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OvertimePermit {
    pub id: String,
    pub date: Date,
    pub start: Minutes,
    pub end: Minutes,
    pub status: ApprovalStatus,
}

/// The system's remaining leave quota («مانده مرخصی»).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LeaveBalance {
    pub to_end_of_last_period: Minutes,
    pub to_end_of_year: Minutes,
}

/// The user's details from the server's profile page, and the colleagues it greeted on their
/// birthday on `birthdays_on` (the page lists only that day's), with that day's occasions. Kept in
/// `sync_state`, so logout forgets it; the fields added later default, so an older one still loads.
#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub struct Profile {
    pub full_name: Option<String>,
    pub personnel_no: Option<String>,
    pub birth_date: Option<Date>,
    pub part: Option<String>,
    pub work_group: Option<String>,
    /// «پست سازمانی» (the new system only).
    #[serde(default)]
    pub job_title: Option<String>,
    /// «چارت سازمانی» (the new system's «اطلاعات پرسنل» only).
    #[serde(default)]
    pub org_chart: Option<String>,
    /// «شماره تماس» (the new system only). Never logged.
    #[serde(default)]
    pub phone: Option<String>,
    /// «پست الکترونیکی» (the new system only). Never logged.
    #[serde(default)]
    pub email: Option<String>,
    pub birthdays: Vec<String>,
    /// The day the page was read: its birthdays and occasions are that day's.
    pub birthdays_on: Option<Date>,
    /// The day's occasions as the system's home page named them (the new system's navbar).
    #[serde(default)]
    pub occasions: Vec<String>,
}

/// A colleague's birthday as the home page greeted it on a day: the Jalali month and day,
/// remembered so the next one can be reminded ahead (the page names only the day's). Kept in
/// `sync_state`, so logout forgets it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SeenBirthday {
    pub name: String,
    pub month: u8,
    pub day: u8,
}

#[derive(Clone)]
pub struct Store {
    pool: SqlitePool,
}

impl Store {
    /// Opens (creating if needed) and migrates. An existing file with pending migrations is
    /// first copied to `<path>.bak-<last applied version>`.
    pub async fn open(path: &Path) -> Result<Store> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(StoreError::Backup)?;
        }
        if path.exists() {
            backup_if_pending(path).await?;
        }
        let store = Store::open_without_migrating(path).await?;
        MIGRATOR.run(&store.pool).await?;
        Ok(store)
    }

    #[doc(hidden)]
    pub async fn open_without_migrating(path: &Path) -> Result<Store> {
        let opts = SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true);
        Ok(Store {
            pool: SqlitePoolOptions::new()
                .max_connections(4)
                .connect_with(opts)
                .await?,
        })
    }

    pub async fn in_memory() -> Result<Store> {
        let opts = SqliteConnectOptions::new().in_memory(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(opts)
            .await?;
        MIGRATOR.run(&pool).await?;
        Ok(Store { pool })
    }

    pub async fn close(self) {
        self.pool.close().await;
    }

    /// Forgets everything cached: punches, leaves, the server's calendar and daily figures,
    /// the leave balance, the last-sync time, the noted times, the day notes, the days left out of
    /// the balance and the notifications. For a full logout: the cache isn't kept per
    /// user, so the next account must not see this one's data.
    pub async fn clear(&self) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        for table in [
            "punches",
            "leaves",
            "sync_state",
            "work_calendar",
            "system_days",
            "noted_punches",
            "overtime_permits",
            "day_notes",
            "skipped_days",
            "notices",
            "day_changes",
        ] {
            sqlx::query(&format!("DELETE FROM {table}"))
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// Makes `range` hold exactly these rows: the server's view is authoritative.
    pub async fn replace_range(
        &self,
        range: DateRange,
        punches: &[Punch],
        leaves: &[Leave],
    ) -> Result<()> {
        let (from, to) = (range.start.to_string(), range.end.to_string());
        let mut tx = self.pool.begin().await?;
        sqlx::query("DELETE FROM punches WHERE date BETWEEN ? AND ?")
            .bind(&from)
            .bind(&to)
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM leaves WHERE date BETWEEN ? AND ?")
            .bind(&from)
            .bind(&to)
            .execute(&mut *tx)
            .await?;
        for p in punches.iter().filter(|p| range.contains(p.date)) {
            sqlx::query("INSERT OR REPLACE INTO punches (date, at, kind, status, source) VALUES (?, ?, ?, ?, ?)")
                .bind(p.date.to_string())
                .bind(p.at.0)
                .bind(kind_str(p.kind))
                .bind(status_str(p.status))
                .bind(source_str(p.source))
                .execute(&mut *tx)
                .await?;
        }
        for l in leaves.iter().filter(|l| range.contains(l.date)) {
            let (kind, start, end) = leave_kind_cols(l.kind);
            sqlx::query("INSERT OR REPLACE INTO leaves (id, date, kind, start, end, status) VALUES (?, ?, ?, ?, ?, ?)")
                .bind(&l.id)
                .bind(l.date.to_string())
                .bind(kind)
                .bind(start)
                .bind(end)
                .bind(status_str(l.status))
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// Replaces only the leaves of `range` (the year's leave archive read before the synced
    /// months, for the yearly sick-day count): punches and the synced ranges stay as they are.
    pub async fn replace_leaves(&self, range: DateRange, leaves: &[Leave]) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        sqlx::query("DELETE FROM leaves WHERE date BETWEEN ? AND ?")
            .bind(range.start.to_string())
            .bind(range.end.to_string())
            .execute(&mut *tx)
            .await?;
        for l in leaves.iter().filter(|l| range.contains(l.date)) {
            let (kind, start, end) = leave_kind_cols(l.kind);
            sqlx::query("INSERT OR REPLACE INTO leaves (id, date, kind, start, end, status) VALUES (?, ?, ?, ?, ?, ?)")
                .bind(&l.id)
                .bind(l.date.to_string())
                .bind(kind)
                .bind(start)
                .bind(end)
                .bind(status_str(l.status))
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// The day the year's leave archive was last read (`replace_leaves`), if ever.
    pub async fn year_leaves_read(&self) -> Result<Option<Date>> {
        Ok(self
            .state("year_leaves_read")
            .await?
            .and_then(|v| v.parse().ok()))
    }

    pub async fn set_year_leaves_read(&self, on: Date) -> Result<()> {
        self.set_state("year_leaves_read", &on.to_string()).await
    }

    pub async fn punches(&self, range: DateRange) -> Result<Vec<Punch>> {
        let rows = sqlx::query(
            "SELECT date, at, kind, status, source FROM punches WHERE date BETWEEN ? AND ? ORDER BY date, at, kind",
        )
        .bind(range.start.to_string())
        .bind(range.end.to_string())
        .fetch_all(&self.pool)
        .await?;
        rows.iter()
            .map(|r| {
                Ok(Punch {
                    date: parse_date(r.get("date"))?,
                    at: Minutes(r.get("at")),
                    kind: parse_kind(r.get("kind"))?,
                    status: parse_status(r.get("status"))?,
                    source: match r.get::<&str, _>("source") {
                        "Device" => PunchSource::Device,
                        "Manual" => PunchSource::Manual,
                        "Unlisted" => PunchSource::Unlisted,
                        "Mission" => PunchSource::Mission,
                        s => return Err(StoreError::Corrupt(format!("punch source {s:?}"))),
                    },
                })
            })
            .collect()
    }

    pub async fn leaves(&self, range: DateRange) -> Result<Vec<Leave>> {
        let rows = sqlx::query(
            "SELECT id, date, kind, start, end, status FROM leaves WHERE date BETWEEN ? AND ? ORDER BY date, id",
        )
        .bind(range.start.to_string())
        .bind(range.end.to_string())
        .fetch_all(&self.pool)
        .await?;
        rows.iter()
            .map(|r| {
                let kind = match (
                    r.get::<&str, _>("kind"),
                    r.get::<Option<i32>, _>("start"),
                    r.get::<Option<i32>, _>("end"),
                ) {
                    ("Daily", _, _) => LeaveKind::Daily,
                    ("Sick", _, _) => LeaveKind::Sick,
                    ("Women", _, _) => LeaveKind::Women,
                    ("Unpaid", _, _) => LeaveKind::Unpaid,
                    ("Hourly", Some(s), Some(e)) => LeaveKind::Hourly {
                        start: Minutes(s),
                        end: Minutes(e),
                    },
                    (k, _, _) => return Err(StoreError::Corrupt(format!("leave kind {k:?}"))),
                };
                Ok(Leave {
                    id: r.get("id"),
                    date: parse_date(r.get("date"))?,
                    kind,
                    status: parse_status(r.get("status"))?,
                })
            })
            .collect()
    }

    /// Unix seconds of the last successful sync.
    pub async fn last_sync(&self) -> Result<Option<i64>> {
        let row = sqlx::query("SELECT value FROM sync_state WHERE key = 'last_sync'")
            .fetch_optional(&self.pool)
            .await?;
        row.map(|r| {
            r.get::<String, _>("value")
                .parse()
                .map_err(|_| StoreError::Corrupt("last_sync".into()))
        })
        .transpose()
    }

    pub async fn set_last_sync(&self, unix_secs: i64) -> Result<()> {
        self.set_state("last_sync", &unix_secs.to_string()).await
    }

    /// The date ranges whose punches and leaves have been fetched, sorted and merged. A work day
    /// with no punches is only charged inside them (`rules::evaluate_month`'s `known`).
    pub async fn synced(&self) -> Result<Vec<DateRange>> {
        let Some(v) = self.state("synced").await? else {
            return Ok(Vec::new());
        };
        serde_json::from_str(&v).map_err(|_| StoreError::Corrupt("synced".into()))
    }

    /// Records that `range` was fetched.
    pub async fn add_synced(&self, range: DateRange) -> Result<()> {
        let mut all = self.synced().await?;
        all.push(range);
        all.sort_by_key(|r| r.start);
        let mut merged: Vec<DateRange> = Vec::with_capacity(all.len());
        for r in all {
            match merged.last_mut() {
                Some(last) if r.start <= last.end.add_days(1) => last.end = last.end.max(r.end),
                _ => merged.push(r),
            }
        }
        let v = serde_json::to_string(&merged).map_err(|_| StoreError::Corrupt("synced".into()))?;
        self.set_state("synced", &v).await
    }

    /// What is known of the linked devices besides their keys, as `app-core` wrote it.
    pub async fn links(&self) -> Result<Option<String>> {
        self.state("links").await
    }

    pub async fn set_links(&self, text: &str) -> Result<()> {
        self.set_state("links", text).await
    }

    async fn state(&self, key: &str) -> Result<Option<String>> {
        Ok(sqlx::query("SELECT value FROM sync_state WHERE key = ?")
            .bind(key)
            .fetch_optional(&self.pool)
            .await?
            .map(|r| r.get("value")))
    }

    async fn set_state(&self, key: &str, value: &str) -> Result<()> {
        sqlx::query("INSERT OR REPLACE INTO sync_state (key, value) VALUES (?, ?)")
            .bind(key)
            .bind(value)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Adds or updates calendar days; days not given are kept (the server sends one year at a time).
    pub async fn upsert_calendar(&self, days: &[CalendarDay]) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        for d in days {
            sqlx::query("INSERT OR REPLACE INTO work_calendar (date, workday) VALUES (?, ?)")
                .bind(d.date.to_string())
                .bind(d.workday)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn calendar(&self, range: DateRange) -> Result<Vec<CalendarDay>> {
        let rows = sqlx::query(
            "SELECT date, workday FROM work_calendar WHERE date BETWEEN ? AND ? ORDER BY date",
        )
        .bind(range.start.to_string())
        .bind(range.end.to_string())
        .fetch_all(&self.pool)
        .await?;
        rows.iter()
            .map(|r| {
                Ok(CalendarDay {
                    date: parse_date(r.get("date"))?,
                    workday: r.get("workday"),
                })
            })
            .collect()
    }

    /// Makes `range` hold exactly these system days.
    pub async fn replace_system_days(&self, range: DateRange, days: &[SystemDay]) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        sqlx::query("DELETE FROM system_days WHERE date BETWEEN ? AND ?")
            .bind(range.start.to_string())
            .bind(range.end.to_string())
            .execute(&mut *tx)
            .await?;
        for d in days.iter().filter(|d| range.contains(d.date)) {
            sqlx::query(
                "INSERT OR REPLACE INTO system_days (date, presence, leave, mission, overtime, deficit) VALUES (?, ?, ?, ?, ?, ?)",
            )
            .bind(d.date.to_string())
            .bind(d.presence.0)
            .bind(d.leave.0)
            .bind(d.mission.0)
            .bind(d.overtime.0)
            .bind(d.deficit.0)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn system_days(&self, range: DateRange) -> Result<Vec<SystemDay>> {
        let rows = sqlx::query(
            "SELECT date, presence, leave, mission, overtime, deficit FROM system_days WHERE date BETWEEN ? AND ? ORDER BY date",
        )
        .bind(range.start.to_string())
        .bind(range.end.to_string())
        .fetch_all(&self.pool)
        .await?;
        rows.iter()
            .map(|r| {
                Ok(SystemDay {
                    date: parse_date(r.get("date"))?,
                    presence: Minutes(r.get("presence")),
                    leave: Minutes(r.get("leave")),
                    mission: Minutes(r.get("mission")),
                    overtime: Minutes(r.get("overtime")),
                    deficit: Minutes(r.get("deficit")),
                })
            })
            .collect()
    }

    /// Times the user noted in `range` (one In and one Out per day at most), as pending manual
    /// punches. Local only: never sent anywhere.
    pub async fn noted(&self, range: DateRange) -> Result<Vec<Punch>> {
        let rows = sqlx::query(
            "SELECT date, at, kind FROM noted_punches WHERE date BETWEEN ? AND ? ORDER BY date, at, kind",
        )
        .bind(range.start.to_string())
        .bind(range.end.to_string())
        .fetch_all(&self.pool)
        .await?;
        rows.iter()
            .map(|r| {
                Ok(Punch {
                    date: parse_date(r.get("date"))?,
                    at: Minutes(r.get("at")),
                    kind: parse_kind(r.get("kind"))?,
                    status: ApprovalStatus::Pending,
                    source: PunchSource::Manual,
                })
            })
            .collect()
    }

    /// The days in `range` with a note of the user's.
    pub async fn day_note_dates(&self, range: DateRange) -> Result<Vec<Date>> {
        self.dates(
            "SELECT date FROM day_notes WHERE date BETWEEN ? AND ? ORDER BY date",
            range,
        )
        .await
    }

    /// The days in `range` the user left out of the balance.
    pub async fn skipped_days(&self, range: DateRange) -> Result<Vec<Date>> {
        self.dates(
            "SELECT date FROM skipped_days WHERE date BETWEEN ? AND ? ORDER BY date",
            range,
        )
        .await
    }

    async fn dates(&self, query: &'static str, range: DateRange) -> Result<Vec<Date>> {
        let rows = sqlx::query(query)
            .bind(range.start.to_string())
            .bind(range.end.to_string())
            .fetch_all(&self.pool)
            .await?;
        rows.iter().map(|r| parse_date(r.get("date"))).collect()
    }

    /// The user's note on `date`.
    pub async fn day_note(&self, date: Date) -> Result<Option<String>> {
        let row = sqlx::query("SELECT text FROM day_notes WHERE date = ?")
            .bind(date.to_string())
            .fetch_optional(&self.pool)
            .await?;
        Ok(row.map(|r| r.get("text")))
    }

    /// Adds a notification to the list, which keeps its newest `NOTICES_KEPT`. One that says the
    /// same as an older one takes its place (a remote day still to be entered, another failed sync).
    pub async fn add_notice(&self, n: &NewNotice) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        sqlx::query("DELETE FROM notices WHERE kind = ? AND title = ? AND text = ? AND about IS ?")
            .bind(&n.kind)
            .bind(&n.title)
            .bind(&n.text)
            .bind(n.about.map(|d| d.to_string()))
            .execute(&mut *tx)
            .await?;
        sqlx::query(
            "INSERT INTO notices (day, minute, kind, title, text, about) VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(n.day.to_string())
        .bind(n.minute.0)
        .bind(&n.kind)
        .bind(&n.title)
        .bind(&n.text)
        .bind(n.about.map(|d| d.to_string()))
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "DELETE FROM notices WHERE id NOT IN (SELECT id FROM notices ORDER BY id DESC LIMIT ?)",
        )
        .bind(NOTICES_KEPT)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }

    /// The notifications given, newest first.
    pub async fn notices(&self) -> Result<Vec<Notice>> {
        let rows = sqlx::query(
            "SELECT id, day, minute, kind, title, text, about, read FROM notices ORDER BY id DESC",
        )
        .fetch_all(&self.pool)
        .await?;
        rows.iter()
            .map(|r| {
                Ok(Notice {
                    id: r.get("id"),
                    read: r.get::<i64, _>("read") != 0,
                    is: NewNotice {
                        day: parse_date(r.get("day"))?,
                        minute: Minutes(r.get("minute")),
                        kind: r.get("kind"),
                        title: r.get("title"),
                        text: r.get("text"),
                        about: r
                            .get::<Option<String>, _>("about")
                            .map(|d| parse_date(&d))
                            .transpose()?,
                    },
                })
            })
            .collect()
    }

    /// Marks one notification read, or all of them.
    pub async fn read_notices(&self, id: Option<i64>) -> Result<()> {
        sqlx::query("UPDATE notices SET read = 1 WHERE read = 0 AND (?1 IS NULL OR id = ?1)")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Makes `range` hold exactly these overtime permits.
    pub async fn replace_overtime(
        &self,
        range: DateRange,
        permits: &[OvertimePermit],
    ) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        sqlx::query("DELETE FROM overtime_permits WHERE date BETWEEN ? AND ?")
            .bind(range.start.to_string())
            .bind(range.end.to_string())
            .execute(&mut *tx)
            .await?;
        for p in permits.iter().filter(|p| range.contains(p.date)) {
            sqlx::query(
                "INSERT OR REPLACE INTO overtime_permits (id, date, start, end, status) VALUES (?, ?, ?, ?, ?)",
            )
            .bind(&p.id)
            .bind(p.date.to_string())
            .bind(p.start.0)
            .bind(p.end.0)
            .bind(status_str(p.status))
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn overtime(&self, range: DateRange) -> Result<Vec<OvertimePermit>> {
        let rows = sqlx::query(
            "SELECT id, date, start, end, status FROM overtime_permits WHERE date BETWEEN ? AND ? ORDER BY date, start",
        )
        .bind(range.start.to_string())
        .bind(range.end.to_string())
        .fetch_all(&self.pool)
        .await?;
        rows.iter()
            .map(|r| {
                Ok(OvertimePermit {
                    id: r.get("id"),
                    date: parse_date(r.get("date"))?,
                    start: Minutes(r.get("start")),
                    end: Minutes(r.get("end")),
                    status: parse_status(r.get("status"))?,
                })
            })
            .collect()
    }

    pub async fn leave_balance(&self) -> Result<Option<LeaveBalance>> {
        let Some(v) = self.state("leave_balance").await? else {
            return Ok(None);
        };
        let corrupt = || StoreError::Corrupt(format!("leave_balance {v:?}"));
        let (a, b) = v.split_once(',').ok_or_else(corrupt)?;
        Ok(Some(LeaveBalance {
            to_end_of_last_period: Minutes(a.parse().map_err(|_| corrupt())?),
            to_end_of_year: Minutes(b.parse().map_err(|_| corrupt())?),
        }))
    }

    pub async fn set_leave_balance(&self, b: LeaveBalance) -> Result<()> {
        let v = format!("{},{}", b.to_end_of_last_period.0, b.to_end_of_year.0);
        self.set_state("leave_balance", &v).await
    }

    pub async fn profile(&self) -> Result<Option<Profile>> {
        let Some(v) = self.state("profile").await? else {
            return Ok(None);
        };
        serde_json::from_str(&v)
            .map(Some)
            .map_err(|e| StoreError::Corrupt(format!("profile: {e}")))
    }

    pub async fn set_profile(&self, p: &Profile) -> Result<()> {
        let v = serde_json::to_string(p).expect("a profile serializes");
        self.set_state("profile", &v).await
    }

    /// The kinds of leave the system last listed for this account, each as (its kind, the
    /// system's name for it), in its order; `None` before it ever listed them. Kept so a restart
    /// away from the system still offers them (report 1405/09/24: after an update off the office
    /// network the requests page offered no leave at all). `clear` forgets them.
    pub async fn leave_types(&self) -> Result<Option<Vec<(String, String)>>> {
        let Some(v) = self.state("leave_types").await? else {
            return Ok(None);
        };
        serde_json::from_str(&v)
            .map(Some)
            .map_err(|e| StoreError::Corrupt(format!("leave_types: {e}")))
    }

    pub async fn set_leave_types(&self, types: &[(String, String)]) -> Result<()> {
        let v = serde_json::to_string(types).expect("strings serialize");
        self.set_state("leave_types", &v).await
    }

    /// Every colleague's birthday seen greeted so far, by name.
    pub async fn seen_birthdays(&self) -> Result<Vec<SeenBirthday>> {
        let Some(v) = self.state("birthdays_seen").await? else {
            return Ok(Vec::new());
        };
        serde_json::from_str(&v).map_err(|e| StoreError::Corrupt(format!("birthdays_seen: {e}")))
    }

    /// Remembers that the page greeted `names` on `on` (a name seen again takes the new date).
    pub async fn add_seen_birthdays(&self, on: Date, names: &[String]) -> Result<()> {
        if names.is_empty() {
            return Ok(());
        }
        let j = on.jalali();
        let mut seen = self.seen_birthdays().await?;
        for n in names {
            seen.retain(|s| &s.name != n);
            seen.push(SeenBirthday {
                name: n.clone(),
                month: j.month,
                day: j.day,
            });
        }
        seen.sort_by(|a, b| (a.month, a.day, &a.name).cmp(&(b.month, b.day, &b.name)));
        let v = serde_json::to_string(&seen).expect("birthdays serialize");
        self.set_state("birthdays_seen", &v).await
    }
}

async fn backup_if_pending(path: &Path) -> Result<()> {
    let opts = SqliteConnectOptions::new().filename(path);
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(opts)
        .await?;
    let has_table: bool = sqlx::query(
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = '_sqlx_migrations'",
    )
    .fetch_optional(&pool)
    .await?
    .is_some();
    let applied: Vec<i64> = if has_table {
        sqlx::query("SELECT version FROM _sqlx_migrations WHERE success = 1")
            .fetch_all(&pool)
            .await?
            .iter()
            .map(|r| r.get("version"))
            .collect()
    } else {
        Vec::new()
    };
    pool.close().await;
    if MIGRATOR.iter().any(|m| !applied.contains(&m.version)) {
        let last = applied.iter().max().copied().unwrap_or(0);
        let mut backup = path.as_os_str().to_owned();
        backup.push(format!(".bak-{last}"));
        std::fs::copy(path, &backup).map_err(StoreError::Backup)?;
        tracing::info!(backup = %PathBuf::from(&backup).display(), "backed up database before migrating");
    }
    Ok(())
}

fn kind_str(k: PunchKind) -> &'static str {
    match k {
        PunchKind::In => "In",
        PunchKind::Out => "Out",
    }
}

fn source_str(s: PunchSource) -> &'static str {
    match s {
        PunchSource::Device => "Device",
        PunchSource::Manual => "Manual",
        PunchSource::Unlisted => "Unlisted",
        PunchSource::Mission => "Mission",
    }
}

fn status_str(s: ApprovalStatus) -> &'static str {
    match s {
        ApprovalStatus::Approved => "Approved",
        ApprovalStatus::Pending => "Pending",
        ApprovalStatus::Rejected => "Rejected",
    }
}

fn parse_status(s: &str) -> Result<ApprovalStatus> {
    match s {
        "Approved" => Ok(ApprovalStatus::Approved),
        "Pending" => Ok(ApprovalStatus::Pending),
        "Rejected" => Ok(ApprovalStatus::Rejected),
        s => Err(StoreError::Corrupt(format!("status {s:?}"))),
    }
}

fn parse_kind(s: &str) -> Result<PunchKind> {
    match s {
        "In" => Ok(PunchKind::In),
        "Out" => Ok(PunchKind::Out),
        k => Err(StoreError::Corrupt(format!("punch kind {k:?}"))),
    }
}

fn parse_date(s: &str) -> Result<Date> {
    s.parse().map_err(StoreError::Corrupt)
}

/// A leave's kind as the `leaves` table keeps it: its name, and an hourly leave's times.
fn leave_kind_cols(kind: LeaveKind) -> (&'static str, Option<i32>, Option<i32>) {
    match kind {
        LeaveKind::Hourly { start, end } => ("Hourly", Some(start.0), Some(end.0)),
        LeaveKind::Daily => ("Daily", None, None),
        LeaveKind::Sick => ("Sick", None, None),
        LeaveKind::Women => ("Women", None, None),
        LeaveKind::Unpaid => ("Unpaid", None, None),
    }
}
