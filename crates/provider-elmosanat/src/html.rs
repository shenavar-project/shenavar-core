//! Reading WebForms pages: the form a browser would post back, grid rows, single values.

use scraper::{ElementRef, Html, Selector};

use crate::wire::{self, field};

fn sel(s: &str) -> Selector {
    Selector::parse(s).expect("static selector")
}

fn by_id(id: &str) -> Selector {
    sel(&format!(r#"[id="{id}"]"#))
}

/// Visible text of an element, normalized (ASCII digits, Persian letters, single spaces).
fn text(e: ElementRef<'_>) -> String {
    wire::normalize(&e.text().collect::<String>())
}

/// The fields of a page's first form, in document order, as a browser would post them
/// (buttons left out; radios and checkboxes only when checked).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Form {
    fields: Vec<(String, String)>,
}

impl Form {
    pub fn parse(page: &str) -> Result<Form, String> {
        let doc = Html::parse_document(page);
        let form = doc.select(&sel("form")).next().ok_or("page has no form")?;
        let mut fields = Vec::new();
        for e in form.select(&sel("input, select, textarea")) {
            let el = e.value();
            let Some(name) = el.attr("name") else {
                continue;
            };
            let value = match el.name() {
                "input" => {
                    let ty = el.attr("type").unwrap_or("text").to_ascii_lowercase();
                    match ty.as_str() {
                        "submit" | "button" | "image" | "reset" | "file" => continue,
                        "radio" | "checkbox" if el.attr("checked").is_none() => continue,
                        "radio" | "checkbox" => el.attr("value").unwrap_or("on").to_owned(),
                        _ => el.attr("value").unwrap_or("").to_owned(),
                    }
                }
                "select" => {
                    let options: Vec<_> = e.select(&sel("option")).collect();
                    options
                        .iter()
                        .find(|o| o.value().attr("selected").is_some())
                        .or(options.first())
                        .map(|o| o.value().attr("value").unwrap_or("").to_owned())
                        .unwrap_or_default()
                }
                _ => e.text().collect(),
            };
            fields.push((name.to_owned(), value));
        }
        if !fields.iter().any(|(k, _)| k == field::VIEWSTATE) {
            return Err("form has no __VIEWSTATE".into());
        }
        Ok(Form { fields })
    }

    pub fn get(&self, name: &str) -> Option<&str> {
        self.fields
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    pub fn has(&self, name: &str) -> bool {
        self.get(name).is_some()
    }

    /// Sets a field, adding it at the end if the page did not have it.
    pub fn set(&mut self, name: &str, value: &str) -> &mut Self {
        match self.fields.iter_mut().find(|(k, _)| k == name) {
            Some(slot) => slot.1 = value.to_owned(),
            None => self.fields.push((name.to_owned(), value.to_owned())),
        }
        self
    }

    /// The body of a postback that "clicks" `target` (`__doPostBack(target, '')`).
    pub fn postback(&self, target: &str) -> Vec<(String, String)> {
        self.postback_with(target, "")
    }

    /// `__doPostBack(target, argument)`, as a grid's row click (`wire::row_click`).
    pub fn postback_with(&self, target: &str, argument: &str) -> Vec<(String, String)> {
        let mut f = self.clone();
        f.set(field::EVENT_TARGET, target)
            .set(field::EVENT_ARGUMENT, argument);
        f.fields
    }

    pub fn fields(&self) -> &[(String, String)] {
        &self.fields
    }
}

/// Data rows of a RadGrid table, each as normalized cell texts.
/// `Err` when the grid is missing (not the page we expected, or a truncated body);
/// an empty grid («اطلاعاتی برای نمایش موجود نیست») is `Ok(vec![])`.
pub fn grid_rows(page: &str, grid_id: &str, min_cells: usize) -> Result<Vec<Vec<String>>, String> {
    let doc = Html::parse_document(page);
    let table = doc
        .select(&by_id(grid_id))
        .next()
        .ok_or_else(|| format!("grid {grid_id} not found"))?;
    let mut rows = Vec::new();
    let body_rows = children(table, "tbody").flat_map(|tbody| children(tbody, "tr"));
    for tr in body_rows {
        let class = tr.value().attr("class").unwrap_or("");
        if class.contains("rgNoRecords") {
            continue;
        }
        if !(class.contains("rgRow") || class.contains("rgAltRow")) {
            continue;
        }
        let cells: Vec<String> = children(tr, "td").map(text).collect();
        if cells.len() < min_cells {
            return Err(format!(
                "grid {grid_id}: row has {} cells, expected {min_cells}",
                cells.len()
            ));
        }
        rows.push(cells);
    }
    Ok(rows)
}

/// The selected row of `grid_id` (class `rgSelectedRow`, after a row click), as normalized cell
/// texts; `None` when no row is selected.
pub fn selected_row(page: &str, grid_id: &str) -> Option<Vec<String>> {
    let doc = Html::parse_document(page);
    let table = doc.select(&by_id(grid_id)).next()?;
    children(table, "tbody")
        .flat_map(|tbody| children(tbody, "tr"))
        .find(|tr| {
            tr.value()
                .attr("class")
                .is_some_and(|c| c.split_whitespace().any(|c| c == "rgSelectedRow"))
        })
        .map(|tr| children(tr, "td").map(text).collect())
}

/// The page has a control named `name` (a button the form parser leaves out, like «حذف برگه»).
pub fn has_control(page: &str, name: &str) -> bool {
    let doc = Html::parse_document(page);
    doc.select(&sel(&format!(r#"input[name="{name}"]"#)))
        .next()
        .is_some()
}

/// Where a paged grid stands, from its pager row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pager {
    /// The page shown, from 1.
    pub page: u32,
    pub pages: u32,
    /// The control that moves on a page. Its name depends on how many page links are shown.
    pub next: String,
}

/// The pager of `grid_id`; `None` if it has none, which is how a grid of one page looks.
pub fn pager(page: &str, grid_id: &str) -> Option<Pager> {
    let doc = Html::parse_document(page);
    let table = doc.select(&by_id(grid_id)).next()?;
    let next = table
        .select(&sel(&format!("input.{}", wire::class::PAGE_NEXT)))
        .next()?
        .value()
        .attr("name")?
        .to_owned();
    let info = table
        .select(&sel(&format!(".{}", wire::class::PAGE_INFO)))
        .next()?;
    let strong = sel("strong");
    let mut numbers = info.select(&strong).map(text);
    Some(Pager {
        page: numbers.next()?.parse().ok()?,
        pages: numbers.next()?.parse().ok()?,
        next,
    })
}

/// A page with what identifies the user or the session blanked out: the view state and event
/// validation (and generator), the name and the personnel number. For keeping a server answer.
pub fn sanitize(page: &str) -> String {
    let mut out = page.to_owned();
    for name in [
        field::VIEWSTATE,
        field::EVENT_VALIDATION,
        "__VIEWSTATEGENERATOR",
    ] {
        out = blank_value(&out, &format!(r#"name="{name}""#));
    }
    for id in [wire::id::FULL_NAME, wire::id::PERSONNEL_NO] {
        out = blank_text(&out, &format!(r#"id="{id}""#));
    }
    out
}

/// Empties `value="…"` in every tag containing `marker`.
fn blank_value(page: &str, marker: &str) -> String {
    let mut out = String::with_capacity(page.len());
    let mut rest = page;
    while let Some(i) = rest.find(marker) {
        let tag_end = rest[i..].find('>').map_or(rest.len(), |e| i + e);
        let tag_start = rest[..i].rfind('<').unwrap_or(i);
        let tag = &rest[tag_start..tag_end];
        out.push_str(&rest[..tag_start]);
        match tag.find(r#"value=""#) {
            Some(v) => {
                let v = v + r#"value=""#.len();
                let close = tag[v..].find('"').map_or(tag.len(), |c| v + c);
                out.push_str(&tag[..v]);
                out.push_str(&tag[close..]);
            }
            None => out.push_str(tag),
        }
        rest = &rest[tag_end..];
    }
    out.push_str(rest);
    out
}

/// Replaces the text of every element whose tag contains `marker` (up to its first child tag).
fn blank_text(page: &str, marker: &str) -> String {
    let mut out = String::with_capacity(page.len());
    let mut rest = page;
    while let Some(i) = rest.find(marker) {
        let Some(open_end) = rest[i..].find('>').map(|e| i + e + 1) else {
            break;
        };
        let text_end = rest[open_end..]
            .find('<')
            .map_or(rest.len(), |e| open_end + e);
        out.push_str(&rest[..open_end]);
        out.push('…');
        rest = &rest[text_end..];
    }
    out.push_str(rest);
    out
}

/// Header texts of a grid, in DOM order (the same order as its cells).
pub fn grid_headers(page: &str, grid_id: &str) -> Result<Vec<String>, String> {
    let doc = Html::parse_document(page);
    let table = doc
        .select(&by_id(grid_id))
        .next()
        .ok_or_else(|| format!("grid {grid_id} not found"))?;
    let row = children(table, "thead")
        .flat_map(|h| children(h, "tr"))
        .next()
        .ok_or_else(|| format!("grid {grid_id} has no header"))?;
    Ok(children(row, "th").map(text).collect())
}

/// Direct child elements named `tag` (nested grids must not leak their rows into ours).
fn children<'a>(e: ElementRef<'a>, tag: &'static str) -> impl Iterator<Item = ElementRef<'a>> {
    e.children()
        .filter_map(ElementRef::wrap)
        .filter(move |c| c.value().name() == tag)
}

/// `(label, value)` of each `td.<label_class>` with text, the value being the cell before it
/// (the page is laid out right to left). Both normalized.
pub fn labeled_cells(page: &str, label_class: &str) -> Vec<(String, String)> {
    let doc = Html::parse_document(page);
    doc.select(&sel(&format!("td.{label_class}")))
        .filter_map(|label| {
            let value = label.prev_siblings().find_map(ElementRef::wrap)?;
            Some((text(label), text(value)))
        })
        .filter(|(label, _)| !label.is_empty())
        .collect()
}

/// Normalized texts of the `td.<class>` cells that hold no other cell.
pub fn leaf_cells(page: &str, class: &str) -> Vec<String> {
    let doc = Html::parse_document(page);
    let inner = sel("td");
    doc.select(&sel(&format!("td.{class}")))
        .filter(|td| td.select(&inner).next().is_none())
        .map(text)
        .collect()
}

/// Normalized text of the element with this id.
pub fn text_by_id(page: &str, id: &str) -> Option<String> {
    let doc = Html::parse_document(page);
    doc.select(&by_id(id)).next().map(text)
}

/// What a page says, for a log line: scripts, styles and tags dropped, whitespace collapsed, cut
/// to `max` characters. For the server's error pages, which say what went wrong in a sentence.
pub fn text_snippet(page: &str, max: usize) -> String {
    let mut text = page.to_owned();
    for tag in ["style", "script"] {
        while let Some(start) = text.find(&format!("<{tag}")) {
            let end = text[start..]
                .find(&format!("</{tag}>"))
                .map_or(text.len(), |e| start + e + tag.len() + 3);
            text.replace_range(start..end, " ");
        }
    }
    let mut out = String::new();
    let mut in_tag = false;
    for c in text.chars() {
        match c {
            '<' => in_tag = true,
            '>' if in_tag => {
                in_tag = false;
                out.push(' ');
            }
            c if !in_tag => out.push(c),
            _ => {}
        }
    }
    let collapsed = out.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() > max {
        format!("{}…", collapsed.chars().take(max).collect::<String>())
    } else {
        collapsed
    }
}

/// The login page (what the server shows after a failed login), as opposed to an app page.
pub fn is_login_page(page: &str) -> bool {
    let doc = Html::parse_document(page);
    doc.select(&sel(&format!(r#"input[name="{}"]"#, field::USERNAME)))
        .next()
        .is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = r#"<html><body><form id="form1" method="post">
        <input type="hidden" name="__EVENTTARGET" value="" />
        <input type="hidden" name="__VIEWSTATE" value="vs" />
        <input name="txt" type="text" value="a" />
        <input type="radio" name="r" value="1" checked="checked" /><input type="radio" name="r" value="2" />
        <select name="s"><option value="0">x</option><option selected="selected" value="8">y</option></select>
        <select name="t"><option value="1">x</option></select>
        <textarea name="note">hi</textarea>
        <input type="button" name="btn" value="View" />
        <input type="submit" name="go" value="Go" />
        <table id="g"><thead><tr><th>h</th></tr></thead><tbody>
          <tr class="rgRow"><td> ۰۸:۵۳ </td><td>يک</td></tr>
          <tr class="rgAltRow"><td>17:00</td><td>b</td></tr>
        </tbody></table>
        <table id="empty"><tbody><tr class="rgNoRecords"><td>اطلاعاتی برای نمایش موجود نیست</td></tr></tbody></table>
        </form></body></html>"#;

    #[test]
    fn a_snippet_is_what_the_page_says() {
        let page = "<html><head><style>body { color: red }</style></head><body><h1>Runtime Error</h1>\n<script>var x = 1;</script><p>A <b>bad</b>   thing</p></body></html>";
        assert_eq!(text_snippet(page, 100), "Runtime Error A bad thing");
        assert_eq!(text_snippet(page, 7), "Runtime…");
        assert_eq!(text_snippet("", 10), "");
        assert_eq!(text_snippet("%PDF-1.4 plain", 100), "%PDF-1.4 plain");
    }

    #[test]
    fn form_posts_like_a_browser() {
        let f = Form::parse(PAGE).unwrap();
        let names: Vec<&str> = f.fields().iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(
            names,
            ["__EVENTTARGET", "__VIEWSTATE", "txt", "r", "s", "t", "note"]
        );
        assert_eq!(f.get("r"), Some("1"));
        assert_eq!(f.get("s"), Some("8"));
        assert_eq!(f.get("t"), Some("1"));
        assert_eq!(f.get("note"), Some("hi"));
        let body = f.postback("btn");
        assert!(body.contains(&("__EVENTTARGET".into(), "btn".into())));
        assert!(body.contains(&("__EVENTARGUMENT".into(), "".into())));
    }

    #[test]
    fn sanitize_blanks_what_identifies_the_user() {
        let page = format!(
            r#"<input type="hidden" name="{}" id="x" value="SECRETVS" /><input name="{}" value="EV" /><span id="{}">نام کامل</span> <span id="{}">۱۲۳۴</span><p>keep 08:00</p>"#,
            field::VIEWSTATE,
            field::EVENT_VALIDATION,
            wire::id::FULL_NAME,
            wire::id::PERSONNEL_NO
        );
        let clean = sanitize(&page);
        for gone in ["SECRETVS", "EV\"", "نام کامل", "۱۲۳۴"] {
            assert!(!clean.contains(gone), "{gone} in {clean}");
        }
        assert!(clean.contains("keep 08:00"));
    }

    #[test]
    fn grid_rows_skip_header_and_empty_marker() {
        assert_eq!(
            grid_rows(PAGE, "g", 2).unwrap(),
            vec![vec!["08:53", "یک"], vec!["17:00", "b"]]
        );
        assert!(grid_rows(PAGE, "empty", 2).unwrap().is_empty());
        assert!(grid_rows(PAGE, "nope", 2).is_err());
        assert!(grid_rows(PAGE, "g", 3).is_err());
    }

    #[test]
    fn no_form_or_no_viewstate_is_an_error() {
        assert!(Form::parse("<html></html>").is_err());
        assert!(Form::parse("<form><input name='a'/></form>").is_err());
    }
}
