//! The core's crates that speak to the user keep no Persian in their string literals: a text goes into
//! the catalog (`text/*.toml`). The providers and the mock are left out (their Persian is the real
//! servers' own), and so are `domain`'s holiday names (calendar data).

use std::path::Path;

const MONTHS: &[&str] = &[
    "فروردین",
    "اردیبهشت",
    "خرداد",
    "تیر",
    "مرداد",
    "شهریور",
    "مهر",
    "آبان",
    "آذر",
    "دی",
    "بهمن",
    "اسفند",
];
const WEEKDAYS: &[&str] = &[
    "شنبه",
    "یکشنبه",
    "دوشنبه",
    "سه‌شنبه",
    "چهارشنبه",
    "پنجشنبه",
    "جمعه",
];
/// Words looked for in a file the user imports, never shown.
const IMPORT: &[&str] = &[
    "تاریخ",
    "ورود",
    "خروج",
    "نوع",
    "خالی",
    "دورکاری",
    "حضوری",
    // A time's column, and those of a length of time.
    "ساعت",
    "زمان",
    "تاخیر",
    "تعجیل",
    "زودتر",
    "دیرکرد",
    "مدت",
    "تعداد",
    "شرح",
    // A line that adds the days up.
    "جمع",
    "مجموع",
    "میانگین",
    "متوسط",
    "تراز",
    // Beside an hour: before noon, after noon.
    "ق.ظ.",
    "ق.ظ",
    "قبل از ظهر",
    "صبح",
    "ب.ظ.",
    "ب.ظ",
    "بعد از ظهر",
    "بعدازظهر",
    "عصر",
];

#[test]
fn the_core_keeps_no_persian_literals() {
    let found = text_gen::scan::left_in(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join(".."),
        &[
            "app-core/src",
            "io/src",
            "mobile-ffi/src",
            "pair/src",
            "rules/src",
            "store/src",
            "sync/src",
        ],
        &[
            ("app-core/src/service.rs", MONTHS),
            ("io/src/lib.rs", MONTHS),
            ("io/src/lib.rs", WEEKDAYS),
            ("io/src/table.rs", IMPORT),
        ],
    );
    assert!(
        found.is_empty(),
        "Persian text in the code; put it in text/*.toml:\n{}",
        found.join("\n")
    );
}
