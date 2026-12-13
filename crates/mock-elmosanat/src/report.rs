//! The mock's period report (`wire::PERIOD_REPORT`), for both modes: the viewer's page and the
//! export it posts. The files are a one-page PDF and a one-paragraph Word document, made by hand
//! (no PDF or Word library) with the real formats' magic bytes. They are only for development and
//! tests: they say which period they are for, nothing else. (The real report is never captured:
//! it is a binary with the user's name in it.)

use std::collections::HashMap;
use std::io::Write;

use axum::http::{StatusCode, header};
use axum::response::{Html, IntoResponse, Response};
use provider_elmosanat::{render, wire};

fn server_error() -> Response {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Html("<h1>Server Error in '/' Application.</h1>"),
    )
        .into_response()
}

/// Where «مشاهده جزئیات» sends the browser: the detail page, its values in base64 as the real
/// server writes them (the personnel number right-aligned in ten characters).
pub fn detail_location(year: i32, period: u8, perno: &str) -> String {
    use base64::Engine;
    let b64 = |s: &str| {
        let e = base64::engine::general_purpose::STANDARD.encode(s);
        url::form_urlencoded::byte_serialize(e.as_bytes()).collect::<String>()
    };
    format!(
        "eosPeriodWorkDetail.aspx?Period={}&perno={}&year={}",
        b64(&period.to_string()),
        b64(&format!("{perno:>10}")),
        b64(&year.to_string())
    )
}

/// The year and period a detail page's query names (`Period`, `year`, in base64).
pub fn parse_detail_query(query: Option<&str>) -> Option<(i32, u8)> {
    use base64::Engine;
    let pairs: HashMap<_, _> = url::form_urlencoded::parse(query?.as_bytes())
        .into_owned()
        .collect();
    let decode = |k: &str| {
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(pairs.get(k)?)
            .ok()?;
        String::from_utf8(bytes).ok()
    };
    Some((
        decode("year")?.trim().parse().ok()?,
        decode("Period")?.trim().parse().ok()?,
    ))
}

/// The year and period `PERIOD_WORK`'s form names, when the real one lists them.
pub fn period_work_choice(year: &str, period: &str) -> Option<(i32, u8)> {
    let (y, p) = (year.parse::<i32>().ok()?, period.parse::<u8>().ok()?);
    ((1401..=1406).contains(&y) && (1..=12).contains(&p)).then_some((y, p))
}

/// The year and period a query like `Y=1405&POM=P&P=7` names, when the real server would answer:
/// a pay period (`POM=P`) 1–12 of a year it has (it answers 500 to anything else).
pub fn parse_query(query: Option<&str>) -> Option<(i32, u8)> {
    let pairs: HashMap<_, _> = url::form_urlencoded::parse(query?.as_bytes())
        .into_owned()
        .collect();
    let year: i32 = pairs.get(wire::report::YEAR)?.parse().ok()?;
    let period: u8 = pairs.get(wire::report::PERIOD)?.parse().ok()?;
    (pairs.get(wire::report::KIND)? == wire::report::PAY_PERIOD
        && (1390..=1410).contains(&year)
        && (1..=12).contains(&period))
    .then_some((year, period))
}

/// The viewer's page, naming its report `guid`; a server error for a report the real one refuses.
pub fn page(query: Option<&str>, guid: &str) -> Response {
    match parse_query(query) {
        Some((year, period)) => Html(render::period_report_page(
            &format!("Y={year}&POM=P&P={period}"),
            guid,
        ))
        .into_response(),
        None => server_error(),
    }
}

/// The file a posted export asks for. `known(guid)` says whether the page gave out that
/// `clientGuid`.
pub fn export(
    query: Option<&str>,
    form: &HashMap<String, String>,
    known: impl Fn(&str) -> bool,
) -> Response {
    use base64::Engine;
    let Some((year, period)) = parse_query(query) else {
        return server_error();
    };
    let asks = form.get(wire::report::ACTION).map(String::as_str) == Some(wire::report::EXPORT)
        && form.get(wire::report::COMPONENT).map(String::as_str) == Some(wire::report::VIEWER);
    let params = form
        .get(wire::report::PARAMETERS)
        .and_then(|b| base64::engine::general_purpose::STANDARD.decode(b).ok())
        .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok());
    let (true, Some(params)) = (asks, params) else {
        return server_error();
    };
    if !known(params["clientGuid"].as_str().unwrap_or_default()) {
        return server_error();
    }
    let text = format!("Shenavar mock report: year {year}, period {period}");
    let (bytes, format) = match params["exportFormat"].as_str() {
        Some("Pdf") => (pdf(&text), wire::ReportFormat::Pdf),
        Some("Word2007") => (docx(&text), wire::ReportFormat::Word),
        _ => return server_error(),
    };
    let name = format!("Report.{}", format.extension());
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, format.mime().to_owned()),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{name}\"; filename*=UTF-8''{name}"),
            ),
        ],
        bytes,
    )
        .into_response()
}

/// A one-page PDF with `text` in Helvetica (ASCII only).
pub fn pdf(text: &str) -> Vec<u8> {
    let text: String = text
        .chars()
        .map(|c| {
            if c.is_ascii() && c != '(' && c != ')' && c != '\\' {
                c
            } else {
                '?'
            }
        })
        .collect();
    let content = format!("BT /F1 18 Tf 72 760 Td ({text}) Tj ET");
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Contents 4 0 R \
         /Resources << /Font << /F1 5 0 R >> >> >>"
            .to_owned(),
        format!(
            "<< /Length {} >>\nstream\n{content}\nendstream",
            content.len()
        ),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_owned(),
    ];
    let mut out = b"%PDF-1.4\n".to_vec();
    let mut offsets = Vec::new();
    for (i, body) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend(format!("{} 0 obj\n{body}\nendobj\n", i + 1).bytes());
    }
    let xref = out.len();
    out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).bytes());
    for o in offsets {
        out.extend(format!("{o:010} 00000 n \n").bytes());
    }
    out.extend(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objects.len() + 1
        )
        .bytes(),
    );
    out
}

/// A Word (`.docx`) document with one paragraph, `text`.
pub fn docx(text: &str) -> Vec<u8> {
    let esc = text
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    let parts = [
        (
            "[Content_Types].xml",
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#.to_owned(),
        ),
        (
            "_rels/.rels",
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#.to_owned(),
        ),
        (
            "word/document.xml",
            format!(
                r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:t>{esc}</w:t></w:r></w:p></w:body></w:document>"#
            ),
        ),
    ];
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let opts = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    for (name, body) in parts {
        zip.start_file(name, opts).expect("a zip entry starts");
        zip.write_all(body.as_bytes()).expect("a zip entry writes");
    }
    zip.finish().expect("a zip finishes").into_inner()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_detail_link_round_trips() {
        let to = detail_location(1405, 7, "385");
        let query = to.split_once('?').unwrap().1;
        assert_eq!(parse_detail_query(Some(query)), Some((1405, 7)));
        // As on the real link: «       385» in base64.
        assert!(to.contains("perno=ICAgICAgIDM4NQ%3D%3D"), "{to}");
        assert_eq!(period_work_choice("1405", "7"), Some((1405, 7)));
        assert_eq!(period_work_choice("1500", "7"), None);
        assert_eq!(period_work_choice("1405", "13"), None);
    }

    #[test]
    fn only_the_reports_the_real_server_answers_are_named() {
        assert_eq!(parse_query(Some("Y=1405&POM=P&P=7")), Some((1405, 7)));
        assert_eq!(parse_query(Some("P=7&Y=1405&POM=P")), Some((1405, 7)));
        for bad in [
            "Y=1405&POM=M&P=7",
            "Y=1405&POM=P&P=13",
            "Y=1500&POM=P&P=1",
            "POM=P",
            "",
        ] {
            assert_eq!(parse_query(Some(bad)), None, "{bad}");
        }
        assert_eq!(parse_query(None), None);
    }

    #[test]
    fn the_files_have_their_formats_magic() {
        assert!(pdf("period 7").starts_with(b"%PDF-"));
        assert!(pdf("period 7").ends_with(b"%%EOF\n"));
        let d = docx("period 7");
        assert!(d.starts_with(b"PK"));
        let mut z = zip::ZipArchive::new(std::io::Cursor::new(d)).unwrap();
        assert!(z.by_name("word/document.xml").is_ok());
    }
}
