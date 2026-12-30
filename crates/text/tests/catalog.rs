//! The catalog builds into code that says what the screens said before it moved there.

#[test]
fn texts_and_templates() {
    assert_eq!(text::today::TITLE, "امروز");
    // The half-space (ZWNJ) in «می‌توانی» is still there.
    assert_eq!(
        text::today::headline::leave_at("۸:۰۰"),
        "ساعت ۸:۰۰ می\u{200c}توانی بروی"
    );
    // Two placeholders are named; one used twice is one field.
    let note = text::common::note::BeforeWindow {
        at: "۷:۰۰",
        count_from: "۷:۳۰",
    };
    assert_eq!(
        note.to_string(),
        "ورود ۷:۰۰ پیش از ۷:۳۰ است؛ از ۷:۳۰ حساب می‌شود."
    );
}

#[test]
fn the_desktop_gets_its_own_wording() {
    // `[headline.desktop]` joins `headline` here; `[headline.phone]` is the phone's alone.
    assert_eq!(
        text::today::headline::NO_PUNCH_YET_SUB,
        "تردد دستگاه: معمولاً یک روز بعد"
    );
}
