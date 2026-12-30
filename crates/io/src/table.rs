//! Rows of any workbook (a Shenavar export, or the user's own sheet of dates and times), read
//! for the import screen: which column holds the date, the arrival, the departure and the kind
//! of day, and each row's values. Deciding what a row may become is the caller's (`app-core`).

use std::io::Cursor;

use calamine::{Data, Reader, SheetVisible, Sheets, open_workbook_auto_from_rs};
use domain::{Date, Minutes};

use crate::{IoError, MONTHS, Result, xl};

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

/// The header is looked for this far down: a report often has its name, its dates and an empty row first.
const HEADER_WITHIN: usize = 20;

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

impl Row {
    /// The first of its cells that has something in it that isn't what the column holds.
    pub fn unread(&self) -> Option<&str> {
        fn bad<T>(c: &Cell<T>) -> Option<&str> {
            match c {
                Cell::Bad(s) => Some(s),
                _ => None,
            }
        }
        bad(&self.date)
            .or_else(|| bad(&self.arrival))
            .or_else(|| bad(&self.departure))
    }
}

/// The visible sheets of the workbook in `bytes`, in order, without reading any of them: the
/// import asks which one before it reads a big workbook's rows.
pub fn sheets(bytes: &[u8]) -> Result<Vec<String>> {
    Ok(visible(&open(bytes)?))
}

fn open(bytes: &[u8]) -> Result<Sheets<Cursor<Vec<u8>>>> {
    // A workbook with a password is an old-style file that holds the real one encrypted.
    let locked = || {
        let name: Vec<u8> = "EncryptedPackage"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        bytes.starts_with(&[0xD0, 0xCF, 0x11, 0xE0]) && bytes.windows(name.len()).any(|w| w == name)
    };
    if locked() {
        return Err(IoError::Locked);
    }
    open_workbook_auto_from_rs(Cursor::new(bytes.to_vec())).map_err(xl)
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
    let mut wb = open(bytes)?;
    let sheets = visible(&wb);
    let mut read_one = |name: &str| -> Result<(Vec<String>, Vec<Numbered>)> {
        let mut rows = grid(&mut wb, name)?;
        let (headers, used) = header(&rows);
        rows.drain(..used);
        Ok((headers, rows))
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

/// The header, and how many rows it and what is over it take: the first row that names a date and a time in
/// columns of their own, or two rows that do together (a merged «تردد» over «ورود» and «خروج»). Without one,
/// the first row with more than one value.
fn header(rows: &[Numbered]) -> (Vec<String>, usize) {
    let texts = |r: &Numbered| r.1.iter().map(text).collect::<Vec<_>>();
    let names = |h: &[String]| {
        let m = suggest(h);
        m.date.is_some()
            && [m.arrival, m.departure]
                .iter()
                .any(|c| c.is_some() && *c != m.date)
    };
    let top = &rows[..rows.len().min(HEADER_WITHIN)];
    for (i, row) in top.iter().enumerate() {
        let one = texts(row);
        if names(&one) {
            return (one, i + 1);
        }
        let Some(under) = top.get(i + 1).map(texts) else {
            continue;
        };
        // Under a header come its own second row or the data, and data has digits.
        if one.iter().filter(|h| !h.is_empty()).count() > 1
            && !under.iter().any(|h| h.contains(|c: char| c.is_numeric()))
        {
            let both: Vec<String> = one
                .iter()
                .zip(&under)
                .map(|(a, b)| format!("{a} {b}").trim().to_string())
                .collect();
            if names(&both) {
                return (both, i + 2);
            }
        }
    }
    let first = top
        .iter()
        .position(|(_, r)| r.iter().filter(|d| !blank(d)).count() > 1)
        .unwrap_or(0);
    match top.get(first) {
        Some(row) => (texts(row), first + 1),
        None => (Vec::new(), 0),
    }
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

    /// Every row under the header, read with `m`, but the lines under the days that add them up.
    pub fn rows(&self, m: Mapping) -> Vec<Row> {
        fn cell(r: &[Data], c: Option<usize>) -> &Data {
            c.and_then(|c| r.get(c)).unwrap_or(&Data::Empty)
        }
        self.rows
            .iter()
            .filter(|(_, r)| !sums(&text(cell(r, m.date))))
            .map(|(n, r)| Row {
                row: *n,
                date: date_cell(cell(r, m.date)),
                arrival: clock_cell(cell(r, m.arrival)),
                departure: clock_cell(cell(r, m.departure)),
                remote: remote_cell(&text(cell(r, m.kind))),
            })
            .collect()
    }
}

/// Whether a line's date cell says it adds the days up («جمع», «میانگین», Total): a line of the sheet's
/// own, not a day whose date is wrong.
fn sums(date: &str) -> bool {
    let s = fold(date);
    let first = s.split(|c: char| !c.is_alphabetic()).next().unwrap_or("");
    [
        "جمع",
        "مجموع",
        "میانگین",
        "متوسط",
        "تراز",
        "total",
        "totals",
        "sum",
        "average",
        "balance",
    ]
    .contains(&first)
}

/// `s` for comparing: small letters, Persian ی and ک for the Arabic ones many keyboards and systems
/// write, plain alef, and no half-spaces, stretches or vowel marks.
fn fold(s: &str) -> String {
    s.trim()
        .to_lowercase()
        .chars()
        .filter_map(|c| match c {
            'ي' | 'ى' | 'ئ' => Some('ی'),
            'ك' => Some('ک'),
            'أ' | 'إ' | 'آ' => Some('ا'),
            '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{feff}' | 'ـ' => None,
            '\u{64b}'..='\u{655}' => None,
            '\u{a0}' | '\u{202f}' => Some(' '),
            c => Some(c),
        })
        .collect()
}

/// The columns whose headers name a field: «تاریخ», «ورود», «خروج», «نوع روز», or Date,
/// Time In / In / Arrival, Time Out / Out / Departure, Kind / Type. «تاریخ ورود» is a date and
/// «تأخیر ورود» a length of time, so neither is the arrival; «تاریخ و ساعت ورود» is both.
pub fn suggest(headers: &[String]) -> Mapping {
    struct Name {
        whole: String,
        words: Vec<String>,
    }
    let names: Vec<Name> = headers
        .iter()
        .map(|h| {
            let whole = fold(h);
            let words = whole
                .split(|c: char| !c.is_alphanumeric())
                .filter(|w| !w.is_empty())
                .map(str::to_string)
                .collect();
            Name { whole, words }
        })
        .collect();
    let has = |n: &Name, fa: &[&str], en: &[&str]| {
        fa.iter().any(|f| n.whole.contains(f)) || n.words.iter().any(|w| en.contains(&w.as_str()))
    };
    let is_date = |n: &Name| has(n, &["تاریخ"], &["date"]);
    let is_time = |n: &Name| has(n, &["ساعت", "زمان"], &["time"]);
    let length = |n: &Name| {
        has(
            n,
            &["تاخیر", "تعجیل", "زودتر", "دیرکرد", "مدت", "تعداد", "شرح"],
            &["late", "early", "delay", "duration", "count", "note"],
        )
    };
    let find = |fa: &[&str], en: &[&str]| {
        let named = |n: &&Name| has(n, fa, en) && !length(n);
        let at = |keep: &dyn Fn(&Name) -> bool| names.iter().position(|n| named(&n) && keep(n));
        at(&|n| !is_date(n)).or_else(|| at(&is_time))
    };
    Mapping {
        date: names.iter().position(is_date),
        arrival: find(&["ورود"], &["in", "arrival", "entry", "enter", "start"]),
        departure: find(&["خروج"], &["out", "departure", "exit", "end"]),
        kind: names
            .iter()
            .position(|n| has(n, &["نوع"], &["kind", "type", "mode"])),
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

/// The years a sheet of times can be of; a number or a slip of the hand outside them is no date (one in
/// the year 9999 had the import look through eight thousand years).
const JALALI_YEARS: std::ops::RangeInclusive<i32> = 1330..=1500;
const YEARS: std::ops::RangeInclusive<i32> = 1950..=2121;

fn sane(date: Date) -> Option<Date> {
    YEARS.contains(&date.year).then_some(date)
}

fn from_serial(serial: f64) -> Option<Date> {
    (1.0..2_958_466.0)
        .contains(&serial)
        .then(|| excel_epoch().add_days(serial.floor() as i32))
        .and_then(sane)
}

/// A cell's value as minutes since midnight: the time part of a serial date-time to the nearest second
/// (some programs write few digits, and 08:30 came out as 08:29), then without its seconds.
fn from_fraction(serial: f64) -> Option<Minutes> {
    let day = serial - serial.floor();
    let m = (day * 86_400.0).round() as i32 / 60;
    (0..1440).contains(&m).then_some(Minutes(m))
}

pub(crate) fn date_cell(d: &Data) -> Cell<Date> {
    if blank(d) {
        return Cell::Empty;
    }
    let found = match d {
        // By its parts: a workbook of the old Mac Excel counts its days from 1904.
        Data::DateTime(dt) if dt.as_f64() >= 1.0 => {
            let (y, m, d, ..) = dt.to_ymd_hms_milli();
            Date::new(i32::from(y), m, d).and_then(sane)
        }
        // `14050712` typed as a number.
        Data::Float(f) if *f >= 10_000_000.0 && f.fract() == 0.0 => parse_date(&f.to_string()),
        Data::Int(i) if *i >= 10_000_000 => parse_date(&i.to_string()),
        Data::Float(f) => from_serial(*f),
        Data::Int(i) => from_serial(*i as f64),
        Data::DateTimeIso(s) | Data::String(s) => parse_date(s),
        _ => None,
    };
    found.map_or_else(|| Cell::Bad(text(d)), Cell::Value)
}

/// `1405/07/12`, `1405-7-12`, `۱۴۰۵/۰۷/۱۲`, `12/07/1405`, `05/07/12`, `14050712`, `12 مهر 1405` (Jalali), or
/// `2026-10-04` and `20261004` (Gregorian); a weekday before or a time after it is passed over. A
/// Gregorian date with its year last may be either way round, so it is none.
pub fn parse_date(s: &str) -> Option<Date> {
    let s = fold(&ascii_digits(s));
    let parts: Vec<&str> = s
        .split(|c: char| c.is_whitespace() || matches!(c, '،' | ',' | 't'))
        .filter(|p| !p.is_empty())
        .collect();
    let written = parts.iter().find_map(|p| {
        let n: Vec<i32> = p
            .split(['/', '-', '.'])
            .map(|n| n.parse().ok())
            .collect::<Option<_>>()?;
        match n[..] {
            [y, m, d] => Some((p.split(['/', '-', '.']).next()?.len(), y, m, d)),
            [n] if p.len() == 8 => Some((4, n / 10_000, n / 100 % 100, n % 100)),
            _ => None,
        }
    });
    let (y, m, d) = match written {
        // The year in two digits, first as Persian has it: 1400 and on, or before.
        Some((2, y, m, d)) if d < 100 => (if y < 50 { 1400 + y } else { 1300 + y }, m, d),
        // The day first.
        Some((_, d, m, y)) if d < 100 && JALALI_YEARS.contains(&y) => (y, m, d),
        Some((_, y, m, d)) => (y, m, d),
        None => {
            let month = MONTHS
                .iter()
                .position(|name| parts.iter().any(|p| *p == fold(name)))?;
            let numbers: Vec<i32> = parts.iter().filter_map(|p| p.parse().ok()).collect();
            match numbers[..] {
                [d, y] if d < 100 => (y, month as i32 + 1, d),
                [y, d] => (y, month as i32 + 1, d),
                _ => return None,
            }
        }
    };
    let (m, d) = (u8::try_from(m).ok()?, u8::try_from(d).ok()?);
    if JALALI_YEARS.contains(&y) {
        Date::from_jalali(y, m, d)
    } else {
        Date::new(y, m, d).and_then(sane)
    }
}

/// A time of the day. Midnight is an empty cell: what a formula makes of one, and what the devices' own
/// reports write where there was no punch.
pub(crate) fn clock_cell(d: &Data) -> Cell<Minutes> {
    let found = match d {
        _ if blank(d) => return Cell::Empty,
        Data::DateTime(dt) => from_fraction(dt.as_f64()),
        Data::Float(f) if (0.0..1.0).contains(f) => from_fraction(*f),
        // A whole hour typed as a number, `8`, or an hour and its minutes, `1730`.
        Data::Float(f) if f.fract() == 0.0 => whole(*f as i64),
        Data::Int(i) => whole(*i),
        Data::DateTimeIso(s) => s.rsplit('T').next().and_then(parse_time),
        // What an ODS file keeps a time as: `PT08H30M00S`.
        Data::DurationIso(s) => parse_time(
            &s.trim_start_matches("PT")
                .trim_end_matches('S')
                .replace(['H', 'M'], ":"),
        ),
        Data::String(s) => match s.trim() {
            "-" | "–" | "—" | "خالی" => return Cell::Empty,
            s => parse_time(s),
        },
        _ => None,
    };
    match found {
        Some(Minutes(0)) => Cell::Empty,
        Some(m) => Cell::Value(m),
        None => Cell::Bad(text(d)),
    }
}

/// `8` → 8:00, `830` → 8:30, `1730` → 17:30.
fn whole(n: i64) -> Option<Minutes> {
    let n = i32::try_from(n).ok()?;
    let (h, m) = if n < 24 { (n, 0) } else { (n / 100, n % 100) };
    // From 100 on: 24 to 99 is neither an hour nor an hour and its minutes.
    ((0..24).contains(&n) || (100..2400).contains(&n) && m < 60).then(|| Minutes::hm(h, m))
}

/// `8:15`, `08:15:40` (seconds dropped), `۸:۱۵`, `0815`, `5:40 PM`, `۵:۴۰ ب.ظ`.
pub fn parse_time(s: &str) -> Option<Minutes> {
    let s = fold(&ascii_digits(s));
    let ends = |marks: &[&str]| {
        marks
            .iter()
            .find_map(|m| s.strip_suffix(m).or_else(|| s.strip_prefix(m)))
    };
    let morning = ends(&["a.m.", "am", "ق.ظ.", "ق.ظ", "قبل از ظهر", "صبح"]);
    let evening = ends(&["p.m.", "pm", "ب.ظ.", "ب.ظ", "بعد از ظهر", "بعدازظهر", "عصر"]);
    let digits = evening.or(morning).unwrap_or(&s).trim();
    let (h, m) = if matches!(digits.len(), 3 | 4) && digits.bytes().all(|b| b.is_ascii_digit()) {
        let n: i32 = digits.parse().ok()?;
        (n / 100, n % 100)
    } else {
        let mut it = digits.split(':');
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
        (h, m)
    };
    let h = match (morning, evening) {
        (_, Some(_)) if h < 12 => h + 12,
        (Some(_), _) if h == 12 => 0,
        _ => h,
    };
    ((0..24).contains(&h) && (0..60).contains(&m)).then(|| Minutes::hm(h, m))
}

fn remote_cell(s: &str) -> Option<bool> {
    let s = fold(s).replace([' ', '-'], "");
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
            "12/07/1405",
            "05/07/12",
            "۰۵/۷/۱۲",
            "14050712",
            "یکشنبه 1405/07/12",
            "1405/07/12 - یکشنبه",
            "12 مهر 1405",
            "یکشنبه، ۱۲ مهر ۱۴۰۵",
            "1405 مهر 12",
        ] {
            assert_eq!(parse_date(s), mehr12, "{s}");
        }
        assert_eq!(date_cell(&Data::Float(14_050_712.0)).value(), mehr12);
        assert_eq!(parse_date("2026-10-04T08:00:00"), Date::new(2026, 10, 4));
        // Either way round, or no year a sheet of times is of.
        for s in [
            "10/04/2026",
            "9999/01/01",
            "0001/01/01",
            "1405/07/32",
            "140507",
        ] {
            assert_eq!(parse_date(s), None, "{s}");
        }
        assert_eq!(from_serial(2_958_465.0), None, "the year 9999");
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
        for s in [
            "8:15",
            "08:15",
            "08:15:40",
            "۸:۱۵",
            " 8:15 ",
            "0815",
            "815",
            "8:15 AM",
            "۸:۱۵ ق.ظ",
            "8:15 صبح",
        ] {
            assert_eq!(parse_time(s), t, "{s}");
        }
        for s in [
            "5:40 PM",
            "05:40 ب.ظ",
            "17:40",
            "5:40 عصر",
            "5:40 p.m.",
            "1740",
        ] {
            assert_eq!(parse_time(s), Some(Minutes::hm(17, 40)), "{s}");
        }
        assert_eq!(parse_time("12:05 AM"), Some(Minutes(5)));
        assert_eq!(parse_time("12:05 PM"), Some(Minutes::hm(12, 5)));
        assert_eq!(parse_time("24:00"), None);
        assert_eq!(parse_time("8"), None);
        assert_eq!(parse_time("8:15:99"), None);
        // 08:15 is 0.34375 of a day; float error mustn't drop a minute.
        assert_eq!(from_fraction(0.34375), t);
        assert_eq!(
            from_fraction(46299.0 + 17.0 / 24.0),
            Some(Minutes::hm(17, 0))
        );
        // Eight digits of 08:30, a hair under it.
        assert_eq!(from_fraction(0.35416666), Some(Minutes::hm(8, 30)));
        assert_eq!(clock_cell(&Data::Int(8)), Cell::Value(Minutes::hm(8, 0)));
        assert_eq!(
            clock_cell(&Data::Float(1730.0)),
            Cell::Value(Minutes::hm(17, 30))
        );
        assert!(
            matches!(clock_cell(&Data::Float(8.3)), Cell::Bad(_)),
            "8:18 or 8:30?"
        );
        assert!(matches!(clock_cell(&Data::Int(45)), Cell::Bad(_)));
        assert_eq!(
            clock_cell(&Data::DurationIso("PT08H15M00S".into())),
            Cell::Value(Minutes::hm(8, 15))
        );
        for none in [Data::Float(0.0), Data::Int(0), Data::String("00:00".into())] {
            assert_eq!(clock_cell(&none), Cell::Empty, "{none:?}");
        }
        assert_eq!(clock_cell(&Data::String("–".into())), Cell::Empty);
        assert_eq!(
            clock_cell(&Data::String("صبح".into())),
            Cell::Bad("صبح".into())
        );
    }

    #[test]
    fn kinds_of_day() {
        assert_eq!(remote_cell("دورکاری"), Some(true));
        assert_eq!(remote_cell("دور کاری"), Some(true));
        assert_eq!(remote_cell("دوركاري"), Some(true), "Arabic letters");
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
        let of = |v: &[&str]| {
            let m = suggest(&h(v));
            (m.date, m.arrival, m.departure)
        };
        // Arabic letters; a date and a time of each side; a delay before the time itself.
        assert_eq!(of(&["تاريخ", "ورود", "خروج"]), (Some(0), Some(1), Some(2)));
        assert_eq!(
            of(&["تاریخ ورود", "ساعت ورود", "تاریخ خروج", "ساعت خروج"]),
            (Some(0), Some(1), Some(3))
        );
        assert_eq!(
            of(&["تاریخ", "تأخیر ورود", "تعجیل خروج", "ورود", "خروج"]),
            (Some(0), Some(3), Some(4))
        );
        assert_eq!(
            of(&["تاریخ و ساعت ورود", "تاریخ و ساعت خروج"]),
            (Some(0), Some(0), Some(1))
        );
    }
}
