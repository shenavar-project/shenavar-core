//! Rows of any workbook (a Shenavar export, or the user's own sheet of dates and times), read
//! for the import screen: which column holds the date, the arrival, the departure and the kind
//! of day, and each row's values. Deciding what a row may become is the caller's (`app-core`).

use std::io::Cursor;

use calamine::{Data, Reader, SheetVisible, Sheets, open_workbook_auto_from_rs};
use domain::{Date, Minutes};

use crate::{IoError, Result, xl};

/// One sheet of a workbook: its header row and the rows under it.
#[derive(Debug, Clone)]
pub struct Table {
    /// The workbook's visible sheets.
    pub sheets: Vec<String>,
    pub sheet: String,
    pub headers: Vec<String>,
    /// With each row's 1-based number in the sheet. Wholly empty rows are left out.
    rows: Vec<Numbered>,
}

/// A row's 1-based number in the sheet, and its cells.
type Numbered = (usize, Vec<Data>);

/// Columns read, counted from the sheet's first column with a value; cells further right are
/// ignored. A sheet of times needs a handful, but one stray cell far to the right (column
/// 16,000) made every row that wide: seconds of reading and a column list of thousands
/// (1405/08/23).
pub const MAX_COLUMNS: usize = 100;

/// The column (index into `Table::headers`) each field is read from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Mapping {
    pub date: Option<usize>,
    pub arrival: Option<usize>,
    pub departure: Option<usize>,
    pub kind: Option<usize>,
}

/// A cell as read: empty, a value, or text that isn't one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cell<T> {
    Empty,
    Value(T),
    Bad(String),
}

impl<T: Copy> Cell<T> {
    pub fn value(&self) -> Option<T> {
        match self {
            Cell::Value(v) => Some(*v),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// 1-based, as Excel numbers it.
    pub row: usize,
    pub date: Cell<Date>,
    pub arrival: Cell<Minutes>,
    pub departure: Cell<Minutes>,
    /// `Some(true)` for a row marked remote (دورکاری), `Some(false)` for an office day,
    /// `None` when the kind column is missing or says neither.
    pub remote: Option<bool>,
}

/// The visible sheets of the workbook in `bytes`, in order, without reading any of them: the
/// import asks which one before it reads a big workbook's rows.
pub fn sheets(bytes: &[u8]) -> Result<Vec<String>> {
    let wb = open_workbook_auto_from_rs(Cursor::new(bytes.to_vec())).map_err(xl)?;
    Ok(visible(&wb))
}

fn visible<R: Reader<Cursor<Vec<u8>>>>(wb: &R) -> Vec<String> {
    wb.sheets_metadata()
        .iter()
        .filter(|s| s.visible == SheetVisible::Visible && s.name != crate::META)
        .map(|s| s.name.clone())
        .collect()
}

/// Reads `sheet` of the workbook in `bytes` (xlsx, xls, xlsb or ods), or the first sheet whose
/// headers name a date and an arrival column, else the first sheet.
pub fn read(bytes: &[u8], sheet: Option<&str>) -> Result<Table> {
    let mut wb = open_workbook_auto_from_rs(Cursor::new(bytes.to_vec())).map_err(xl)?;
    let sheets = visible(&wb);
    let mut read_one = |name: &str| -> Result<(Vec<String>, Vec<Numbered>)> {
        let mut rows = grid(&mut wb, name)?.into_iter();
        let headers = rows
            .next()
            .map(|(_, r)| r.iter().map(text).collect())
            .unwrap_or_default();
        Ok((headers, rows.collect()))
    };
    let chosen = match sheet {
        Some(s) if sheets.iter().any(|x| x == s) => Some((s.to_string(), read_one(s)?)),
        Some(s) => return Err(IoError::Excel(format!("no sheet {s:?}"))),
        None => {
            let mut found = None;
            for s in &sheets {
                let t = read_one(s)?;
                let m = suggest(&t.0);
                if m.date.is_some() && m.arrival.is_some() {
                    found = Some((s.clone(), t));
                    break;
                }
            }
            match (found, sheets.first()) {
                (Some(f), _) => Some(f),
                (None, Some(s)) => Some((s.clone(), read_one(s)?)),
                (None, None) => None,
            }
        }
    };
    let (sheet, (headers, rows)) =
        chosen.ok_or_else(|| IoError::Excel("the workbook has no sheet".into()))?;
    Ok(Table {
        sheets,
        sheet,
        headers,
        rows,
    })
}

/// The rows of `name` that have a value, each with its 1-based number, from the sheet's first
/// column with a value and at most `MAX_COLUMNS` wide. xlsx and xlsb are read cell by cell, so
/// the empty space a stray far cell spans is never built; xls (256 columns at most) and ods are
/// read whole and cut.
fn grid(wb: &mut Sheets<Cursor<Vec<u8>>>, name: &str) -> Result<Vec<Numbered>> {
    let mut cells: Vec<(u32, u32, Data)> = Vec::new();
    let mut keep = |(r, c): (u32, u32), d: Data| {
        if !blank(&d) {
            cells.push((r, c, d));
        }
    };
    match wb {
        Sheets::Xlsx(x) => {
            let mut reader = x.worksheet_cells_reader(name).map_err(xl)?;
            while let Some(c) = reader.next_cell().map_err(xl)? {
                keep(c.get_position(), Data::from(c.get_value().clone()));
            }
        }
        Sheets::Xlsb(x) => {
            let mut reader = x.worksheet_cells_reader(name).map_err(xl)?;
            while let Some(c) = reader.next_cell().map_err(xl)? {
                keep(c.get_position(), Data::from(c.get_value().clone()));
            }
        }
        _ => {
            let range = wb.worksheet_range(name).map_err(xl)?;
            for (r, c, d) in range.used_cells() {
                keep((r as u32, c as u32), d.clone());
            }
            let (top, left) = range.start().unwrap_or((0, 0));
            for cell in &mut cells {
                cell.0 += top;
                cell.1 += left;
            }
        }
    }
    let Some(left) = cells.iter().map(|c| c.1).min() else {
        return Ok(Vec::new());
    };
    cells.retain(|c| ((c.1 - left) as usize) < MAX_COLUMNS);
    let width = cells
        .iter()
        .map(|c| (c.1 - left) as usize + 1)
        .max()
        .unwrap_or(0);
    // Row by row, in order (the readers give them so, but a sheet's XML needn't).
    cells.sort_by_key(|c| (c.0, c.1));
    let mut rows: Vec<Numbered> = Vec::new();
    for (r, c, d) in cells {
        let n = r as usize + 1;
        if rows.last().is_none_or(|(m, _)| *m != n) {
            rows.push((n, vec![Data::Empty; width]));
        }
        let row = &mut rows.last_mut().expect("pushed above").1;
        row[(c - left) as usize] = d;
    }
    Ok(rows)
}

impl Table {
    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// Every row under the header, read with `m`.
    pub fn rows(&self, m: Mapping) -> Vec<Row> {
        fn cell(r: &[Data], c: Option<usize>) -> &Data {
            c.and_then(|c| r.get(c)).unwrap_or(&Data::Empty)
        }
        self.rows
            .iter()
            .map(|(n, r)| Row {
                row: *n,
                date: date_cell(cell(r, m.date)),
                arrival: time_cell(cell(r, m.arrival)),
                departure: time_cell(cell(r, m.departure)),
                remote: remote_cell(&text(cell(r, m.kind))),
            })
            .collect()
    }
}

/// The columns whose headers name a field: «تاریخ», «ورود», «خروج», «نوع روز», or Date,
/// Time In / In / Arrival, Time Out / Out / Departure, Kind / Type.
pub fn suggest(headers: &[String]) -> Mapping {
    let norm: Vec<(String, Vec<String>)> = headers
        .iter()
        .map(|h| {
            let h = h.trim().to_lowercase().replace('\u{200c}', "");
            let words = h
                .split(|c: char| !c.is_alphanumeric())
                .filter(|w| !w.is_empty())
                .map(str::to_string)
                .collect();
            (h, words)
        })
        .collect();
    let find = |fa: &[&str], en: &[&str]| {
        norm.iter().position(|(h, words)| {
            fa.iter().any(|f| h.contains(f)) || words.iter().any(|w| en.contains(&w.as_str()))
        })
    };
    Mapping {
        date: find(&["تاریخ"], &["date"]),
        arrival: find(&["ورود"], &["in", "arrival", "entry", "enter", "start"]),
        departure: find(&["خروج"], &["out", "departure", "exit", "end"]),
        kind: find(&["نوع"], &["kind", "type", "mode"]),
    }
}

fn blank(d: &Data) -> bool {
    matches!(d, Data::Empty) || matches!(d, Data::String(s) if s.trim().is_empty())
}

fn text(d: &Data) -> String {
    match d {
        Data::String(s) => s.trim().to_owned(),
        Data::Empty => String::new(),
        other => other.to_string(),
    }
}

/// Persian and Arabic-Indic digits as ASCII.
fn ascii_digits(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            '۰'..='۹' => char::from(b'0' + (c as u32 - '۰' as u32) as u8),
            '٠'..='٩' => char::from(b'0' + (c as u32 - '٠' as u32) as u8),
            c => c,
        })
        .collect()
}

/// Day 0 of Excel's serial dates (the 1900 system, with its phantom 29 Feb 1900).
fn excel_epoch() -> Date {
    Date::new(1899, 12, 30).expect("valid date")
}

fn from_serial(serial: f64) -> Option<Date> {
    (1.0..2_958_466.0)
        .contains(&serial)
        .then(|| excel_epoch().add_days(serial.floor() as i32))
}

/// A cell's value as minutes since midnight: the time part of a serial date-time, floored to
/// the minute (seconds are dropped, as in `12:34:56`).
fn from_fraction(serial: f64) -> Option<Minutes> {
    let day = serial - serial.floor();
    let m = (day * 1440.0 + 1e-6).floor() as i32;
    (0..1440).contains(&m).then_some(Minutes(m))
}

fn date_cell(d: &Data) -> Cell<Date> {
    if blank(d) {
        return Cell::Empty;
    }
    let found = match d {
        Data::DateTime(dt) => from_serial(dt.as_f64()),
        Data::Float(f) => from_serial(*f),
        Data::Int(i) => from_serial(*i as f64),
        Data::DateTimeIso(s) | Data::String(s) => parse_date(s),
        _ => None,
    };
    found.map_or_else(|| Cell::Bad(text(d)), Cell::Value)
}

/// `1405/07/12`, `1405-7-12`, `۱۴۰۵/۰۷/۱۲` (Jalali, year before 1700), or `2026-10-04`
/// (Gregorian); a time after the date is ignored.
pub fn parse_date(s: &str) -> Option<Date> {
    let s = ascii_digits(s.trim());
    let s = s.split(['T', ' ']).next()?;
    let parts: Vec<i32> = s
        .split(['/', '-', '.'])
        .map(|p| p.parse().ok())
        .collect::<Option<_>>()?;
    let [y, m, d] = parts[..] else {
        return None;
    };
    let (m, d) = (u8::try_from(m).ok()?, u8::try_from(d).ok()?);
    if y < 1700 {
        Date::from_jalali(y, m, d)
    } else {
        Date::new(y, m, d)
    }
}

fn time_cell(d: &Data) -> Cell<Minutes> {
    if blank(d) {
        return Cell::Empty;
    }
    let found = match d {
        Data::DateTime(dt) => from_fraction(dt.as_f64()),
        Data::Float(f) if (0.0..1.0).contains(f) => from_fraction(*f),
        // A whole hour typed as a number: `8`.
        Data::Float(f) if f.fract() == 0.0 && (0.0..24.0).contains(f) => {
            Some(Minutes::hm(*f as i32, 0))
        }
        Data::Int(i) if (0..24).contains(i) => Some(Minutes::hm(*i as i32, 0)),
        Data::DateTimeIso(s) => s.rsplit('T').next().and_then(parse_time),
        Data::String(s) => match s.trim() {
            "-" | "–" | "—" | "خالی" => return Cell::Empty,
            s => parse_time(s),
        },
        _ => None,
    };
    found.map_or_else(|| Cell::Bad(text(d)), Cell::Value)
}

/// `8:15`, `08:15:40` (seconds dropped), `۸:۱۵`.
pub fn parse_time(s: &str) -> Option<Minutes> {
    let s = ascii_digits(s.trim());
    let mut it = s.split(':');
    let h: i32 = it.next()?.trim().parse().ok()?;
    let m: i32 = it.next()?.trim().parse().ok()?;
    if let Some(sec) = it.next() {
        let sec: f64 = sec.trim().parse().ok()?;
        if !(0.0..60.0).contains(&sec) {
            return None;
        }
    }
    if it.next().is_some() {
        return None;
    }
    ((0..24).contains(&h) && (0..60).contains(&m)).then(|| Minutes::hm(h, m))
}

fn remote_cell(s: &str) -> Option<bool> {
    let s = s.to_lowercase().replace(['\u{200c}', ' ', '-'], "");
    if s.is_empty() {
        return None;
    }
    if ["دورکاری", "remote", "telework", "wfh", "home"]
        .iter()
        .any(|k| s.contains(k))
    {
        Some(true)
    } else if ["حضوری", "office", "onsite"].iter().any(|k| s.contains(k)) {
        Some(false)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_in_every_spelling() {
        let mehr12 = Date::from_jalali(1405, 7, 12);
        for s in [
            "1405/07/12",
            "1405/7/12",
            "۱۴۰۵/۰۷/۱۲",
            "1405-07-12",
            "1405/07/12 08:00",
        ] {
            assert_eq!(parse_date(s), mehr12, "{s}");
        }
        assert_eq!(parse_date("2026-10-04"), Date::new(2026, 10, 4));
        assert_eq!(parse_date("1405/13/01"), None);
        assert_eq!(parse_date("12 مهر"), None);
        // 46299 is 2026-10-04 in Excel's 1900 system.
        assert_eq!(from_serial(46299.0), Date::new(2026, 10, 4));
        assert_eq!(from_serial(46299.75), Date::new(2026, 10, 4));
    }

    #[test]
    fn times_in_every_spelling() {
        let t = Some(Minutes::hm(8, 15));
        for s in ["8:15", "08:15", "08:15:40", "۸:۱۵", " 8:15 "] {
            assert_eq!(parse_time(s), t, "{s}");
        }
        assert_eq!(parse_time("24:00"), None);
        assert_eq!(parse_time("8"), None);
        assert_eq!(parse_time("8:15:99"), None);
        // 08:15 is 0.34375 of a day; float error mustn't drop a minute.
        assert_eq!(from_fraction(0.34375), t);
        assert_eq!(
            from_fraction(46299.0 + 17.0 / 24.0),
            Some(Minutes::hm(17, 0))
        );
        assert_eq!(time_cell(&Data::Int(8)), Cell::Value(Minutes::hm(8, 0)));
        assert_eq!(time_cell(&Data::String("–".into())), Cell::Empty);
        assert_eq!(
            time_cell(&Data::String("صبح".into())),
            Cell::Bad("صبح".into())
        );
    }

    #[test]
    fn kinds_of_day() {
        assert_eq!(remote_cell("دورکاری"), Some(true));
        assert_eq!(remote_cell("دور کاری"), Some(true));
        assert_eq!(remote_cell("Remote"), Some(true));
        assert_eq!(remote_cell("حضوری"), Some(false));
        assert_eq!(remote_cell("تعطیل رسمی"), None);
        assert_eq!(remote_cell(""), None);
    }

    #[test]
    fn headers_suggest_columns() {
        let h = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            suggest(&h(&["Date", "Time In", "Time Out", "Kind"])),
            Mapping {
                date: Some(0),
                arrival: Some(1),
                departure: Some(2),
                kind: Some(3)
            }
        );
        // Shenavar's own days sheet: «روز» is the weekday, not the date.
        let ours = suggest(&h(&["تاریخ", "روز", "نوع روز", "ورود", "خروج", "ترددها"]));
        assert_eq!(
            ours,
            Mapping {
                date: Some(0),
                arrival: Some(3),
                departure: Some(4),
                kind: Some(2)
            }
        );
        assert_eq!(suggest(&h(&["minutes"])), Mapping::default());
    }
}
