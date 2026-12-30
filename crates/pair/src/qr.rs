//! The pairing QR as an SVG in Shenavar's look: the code in the icon's blue (darkened towards one
//! corner), modules that flow together where they touch (a liquid look; a corner is round only
//! where it is outside), finder eyes like the icon's clock (a ring with a round hub), and the icon
//! itself in the middle. Error correction H leaves room for the icon; the finder patterns keep
//! their 1:1:3:1:1 proportions and the quiet zone its four modules, so the code still reads
//! (`tests/qr.rs` decodes the rendered image).

use std::fmt::Write as _;

use qrcode::{Color, EcLevel, QrCode};

/// The quiet zone around the code, in modules.
const QUIET: usize = 4;
/// The icon's side as a share of the code's.
const LOGO: f64 = 0.24;

/// How the code is drawn; [`svg`] uses [`Style::SHENAVAR`].
#[doc(hidden)]
#[derive(Debug, Clone, Copy)]
pub struct Style {
    /// The icon's side as a share of the code's (0 = no icon).
    pub logo: f64,
    /// A module's side, as a share of its cell.
    pub module: f64,
    /// A module's corner radius, as a share of its cell.
    pub radius: f64,
    /// The finder patterns as a softly rounded square ring and a round hub, the clock's rim and
    /// hub (else plain squares).
    pub round_eyes: bool,
    /// The eye ring's outer corner radius and the hub's, in modules (the hub is 3 wide).
    pub eye_radius: f64,
    pub hub_radius: f64,
}

impl Style {
    pub const SHENAVAR: Style = Style {
        logo: LOGO,
        module: 1.0,
        radius: 0.46,
        round_eyes: true,
        // A rounded ring stops strict decoders (quirc) finding its corners at some sizes, even
        // softly rounded; the hub can be round (the clock's hub).
        eye_radius: 0.5,
        hub_radius: 1.5,
    };
}

/// The code for `text`, `px` wide (the SVG scales; this is its natural size).
pub fn svg(text: &str, px: u32) -> Option<String> {
    svg_with(text, px, &Style::SHENAVAR)
}

#[doc(hidden)]
pub fn svg_with(text: &str, px: u32, st: &Style) -> Option<String> {
    let code = QrCode::with_error_correction_level(text.as_bytes(), EcLevel::H).ok()?;
    let n = code.width();
    let colors = code.to_colors();
    let dark = |x: usize, y: usize| colors[y * n + x] == Color::Dark;
    let total = n + 2 * QUIET;
    let q = QUIET as f64;

    // The icon's square, centered, on whole modules, with one module of white around it.
    let side = if st.logo > 0.0 {
        ((n as f64 * st.logo).round() as usize) | 1
    } else {
        0
    };
    let lo = (n - side) / 2;
    let hi = lo + side;
    let under_logo =
        |x: usize, y: usize| side > 0 && x + 1 >= lo && x < hi + 1 && y + 1 >= lo && y < hi + 1;
    let in_finder = |x: usize, y: usize| {
        let near = |a: usize, b: usize| x >= a && x < a + 7 && y >= b && y < b + 7;
        near(0, 0) || near(n - 7, 0) || near(0, n - 7)
    };

    let mut s = String::new();
    let _ = write!(
        s,
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {total} {total}" width="{px}" height="{px}" role="img" aria-label="{label}">"##,
        label = text::errors::pair::PICTURE
    );
    // One gradient across the whole code, so the eyes and the modules share it.
    let _ = write!(
        s,
        r##"<defs><linearGradient id="sq" gradientUnits="userSpaceOnUse" x1="{q}" y1="{q}" x2="{e}" y2="{e}">"##,
        e = q + n as f64
    );
    s.push_str(concat!(
        r##"<stop offset="0" stop-color="#1f63df"/><stop offset="1" stop-color="#0f3f9e"/></linearGradient>"##,
        r##"<linearGradient id="st" x1="0" y1="0" x2="0" y2="1">"##,
        r##"<stop offset="0" stop-color="#4f86ea"/><stop offset=".5" stop-color="#1f63df"/></linearGradient>"##,
        r##"</defs>"##,
    ));
    // The white card, its corners as round as the icon's.
    let _ = write!(
        s,
        r##"<rect width="{total}" height="{total}" rx="{r:.2}" fill="#ffffff"/>"##,
        r = total as f64 * 0.12
    );

    // The modules, as rounded squares in the gradient.
    s.push_str(r##"<g fill="url(#sq)">"##);
    let mut path = String::new();
    for y in 0..n {
        for x in 0..n {
            if !dark(x, y) || in_finder(x, y) || under_logo(x, y) {
                continue;
            }
            if st.module >= 1.0 {
                // Liquid: a corner is round only where neither neighbour beside it is dark, so
                // touching modules flow into one shape and the grid stays whole for a camera.
                let on = |dx: isize, dy: isize| {
                    let (xx, yy) = (x as isize + dx, y as isize + dy);
                    xx >= 0
                        && yy >= 0
                        && (xx as usize) < n
                        && (yy as usize) < n
                        && dark(xx as usize, yy as usize)
                        && !in_finder(xx as usize, yy as usize)
                        && !under_logo(xx as usize, yy as usize)
                };
                let r = st.radius;
                let c = [
                    !on(0, -1) && !on(-1, 0),
                    !on(0, -1) && !on(1, 0),
                    !on(0, 1) && !on(1, 0),
                    !on(0, 1) && !on(-1, 0),
                ];
                liquid(
                    &mut path,
                    x as f64 + q,
                    y as f64 + q,
                    c.map(|round| if round { r } else { 0.0 }),
                );
            } else {
                let pad = (1.0 - st.module) / 2.0;
                rounded(
                    &mut path,
                    x as f64 + q + pad,
                    y as f64 + q + pad,
                    st.module,
                    st.radius.max(0.001),
                );
            }
        }
    }
    let _ = write!(s, r##"<path d="{path}"/>"##);

    // The eyes: a square ring with softly rounded corners (the clock's rim) and a round hub.
    for (fx, fy) in [(0, 0), (n - 7, 0), (0, n - 7)] {
        let (x, y) = (fx as f64 + q, fy as f64 + q);
        if !st.round_eyes {
            let _ = write!(
                s,
                r##"<path d="M{x} {y}h7v7h-7zM{a} {b}v5h5v-5zM{c} {d}h3v3h-3z" fill-rule="evenodd"/>"##,
                a = x + 1.0,
                b = y + 1.0,
                c = x + 2.0,
                d = y + 2.0
            );
            continue;
        }
        let _ = write!(
            s,
            r##"<rect x="{:.2}" y="{:.2}" width="6" height="6" rx="{:.2}" fill="none" stroke="url(#sq)" stroke-width="1"/>"##,
            x + 0.5,
            y + 0.5,
            (st.eye_radius - 0.5).max(0.0)
        );
        let _ = write!(
            s,
            r##"<rect x="{:.2}" y="{:.2}" width="3" height="3" rx="{:.2}"/>"##,
            x + 2.0,
            y + 2.0,
            st.hub_radius.min(1.5)
        );
    }
    s.push_str("</g>");

    if side == 0 {
        s.push_str("</svg>");
        return Some(s);
    }
    // The icon, as the apps draw it (the desktop's `app/icons/icon.svg`): a pane of blue, two
    // sheets of water and the clock over them, from a 26 box. Plain paths, no filter or clip, so
    // every reader of the picture draws the same.
    let at = lo as f64 + q;
    let k = side as f64 / 26.0;
    let _ = write!(
        s,
        r##"<g transform="translate({at:.3} {at:.3}) scale({k:.5})">"##
    );
    s.push_str(concat!(
        r##"<rect width="26" height="26" rx="6" fill="url(#st)"/>"##,
        r##"<path d="M0 17.6q1.625-1.9 3.25 0t3.25 0t3.25 0t3.25 0t3.25 0t3.25 0t3.25 0t3.25 0V20a6 6 0 0 1-6 6H6a6 6 0 0 1-6-6z" fill="#ffffff" fill-opacity=".16"/>"##,
        r##"<path d="M0 20.4q1.625-1.9 3.25 0t3.25 0t3.25 0t3.25 0t3.25 0t3.25 0t3.25 0t3.25 0a6 6 0 0 1-6 5.6H6a6 6 0 0 1-6-5.6z" fill="#ffffff" fill-opacity=".24"/>"##,
        r##"<g fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">"##,
        r##"<circle cx="13" cy="10.5" r="5.6" fill="#ffffff" fill-opacity=".24" stroke-width="2"/>"##,
        r##"<path d="M13 7.5v3l2 1"/>"##,
        r##"<path d="M6 20q2.3-2 4.6 0t4.6 0t4.6 0"/>"##,
        r##"</g></g>"##,
    ));
    s.push_str("</svg>");
    Some(s)
}

/// A unit square with each corner's own radius (top-left, top-right, bottom-right, bottom-left),
/// a hair larger so touching squares leave no seam.
fn liquid(out: &mut String, x: f64, y: f64, r: [f64; 4]) {
    let (x0, y0, x1, y1) = (x - 0.01, y - 0.01, x + 1.01, y + 1.01);
    let _ = write!(out, "M{:.2} {:.2}", x0 + r[0], y0);
    let _ = write!(out, "L{:.2} {:.2}", x1 - r[1], y0);
    if r[1] > 0.0 {
        let _ = write!(out, "Q{x1:.2} {y0:.2} {x1:.2} {:.2}", y0 + r[1]);
    }
    let _ = write!(out, "L{x1:.2} {:.2}", y1 - r[2]);
    if r[2] > 0.0 {
        let _ = write!(out, "Q{x1:.2} {y1:.2} {:.2} {y1:.2}", x1 - r[2]);
    }
    let _ = write!(out, "L{:.2} {y1:.2}", x0 + r[3]);
    if r[3] > 0.0 {
        let _ = write!(out, "Q{x0:.2} {y1:.2} {x0:.2} {:.2}", y1 - r[3]);
    }
    let _ = write!(out, "L{x0:.2} {:.2}", y0 + r[0]);
    if r[0] > 0.0 {
        let _ = write!(out, "Q{x0:.2} {y0:.2} {:.2} {y0:.2}", x0 + r[0]);
    }
    out.push('Z');
}

/// A rounded square as path commands.
fn rounded(out: &mut String, x: f64, y: f64, w: f64, r: f64) {
    let _ = write!(
        out,
        "M{:.2} {:.2}h{:.2}a{r} {r} 0 0 1 {r} {r}v{:.2}a{r} {r} 0 0 1 -{r} {r}h-{:.2}a{r} {r} 0 0 1 -{r} -{r}v-{:.2}a{r} {r} 0 0 1 {r} -{r}z",
        x + r,
        y,
        w - 2.0 * r,
        w - 2.0 * r,
        w - 2.0 * r,
        w - 2.0 * r,
    );
}
