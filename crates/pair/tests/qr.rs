//! The styled code still reads: rendered as a camera would see it, then decoded.

use resvg::{tiny_skia, usvg};

fn read(svg: &str, px: u32) -> Option<String> {
    let tree = usvg::Tree::from_str(svg, &usvg::Options::default()).ok()?;
    let mut map = tiny_skia::Pixmap::new(px, px)?;
    map.fill(tiny_skia::Color::from_rgba8(240, 240, 240, 255));
    let s = px as f32 / tree.size().width();
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(s, s),
        &mut map.as_mut(),
    );
    if let Ok(dir) = std::env::var("PAIR_QR_PNG") {
        let rgba = image::RgbaImage::from_raw(px, px, map.data().to_vec())?;
        rgba.save(format!("{dir}/pair-qr-{px}.png")).ok()?;
    }
    let data = map.data();
    let mut img = rqrr::PreparedImage::prepare_from_greyscale(px as usize, px as usize, |x, y| {
        let i = (y * px as usize + x) * 4;
        let (r, g, b) = (data[i] as u32, data[i + 1] as u32, data[i + 2] as u32);
        ((r * 299 + g * 587 + b * 114) / 1000) as u8
    });
    let grids = img.detect_grids();
    let (_, text) = grids.first()?.decode().ok()?;
    Some(text)
}

#[test]
fn the_styled_code_decodes() {
    let offer = pair::Offer {
        addrs: vec![
            "192.168.10.24".parse().unwrap(),
            "172.17.0.1".parse().unwrap(),
        ],
        port: 49821,
        key: [0xA5; 32],
        // As long as a real server name (13 characters): a longer one makes a denser code.
        base_url: Some("es.corp.local".into()),
        username: Some("10001".into()),
        host_name: Some("DESKTOP-7Q2K".into()),
    };
    let url = offer.url();
    let svg = pair::qr_svg(&url, 320).unwrap();
    let results: Vec<(u32, bool)> = [300, 420, 640, 900, 1200]
        .into_iter()
        .map(|px| (px, read(&svg, px).as_deref() == Some(url.as_str())))
        .collect();
    eprintln!("{} chars: {results:?}", url.len());
    assert!(results.iter().all(|r| r.1), "{results:?}");
}
