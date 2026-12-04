//! Les pièces jointes d'un message au copilote (repris d'insights). Un classeur
//! Excel, un document Word ou PowerPoint devient du texte (un CSV par feuille pour un classeur) que
//! tout fournisseur comprend ; une image va telle quelle au modèle. Elles sont gardées dans la
//! conversation entre balises `<piece_jointe>`, comme données et non comme instructions.
//!
//! Un PDF est lu comme `unpdf` (pdf.js) le lit : voir [`crate::pdf`].

use std::collections::HashMap;
use std::io::Read;
use std::sync::LazyLock;

use base64::Engine;
use dblumi_engine::dblumi_driver::value::js_number_string;
use regex::Regex;
use serde_json::{json, Value};


/// The first `n` UTF-16 units of a text, as JavaScript's `slice(0, n)`.
pub(crate) fn utf16_prefix(s: &str, n: usize) -> String {
    let mut units = 0;
    let mut end = 0;
    for (i, c) in s.char_indices() {
        let w = c.len_utf16();
        if units + w > n {
            break;
        }
        units += w;
        end = i + c.len_utf8();
    }
    s[..end].to_string()
}

/// A rejected attachment: its message, for the person.
#[derive(Debug)]
pub struct Rejected {
    pub message: String,
}

fn invalid(message: String, _: Option<()>) -> Rejected {
    Rejected { message }
}

pub const MAX_ATTACHMENTS: usize = 5;
pub const MAX_ATTACHMENT_BYTES: usize = 10 * 1024 * 1024;
const MAX_TOTAL_BYTES: usize = 20 * 1024 * 1024;
const MAX_IMAGE_BYTES: usize = 5 * 1024 * 1024;
const MAX_TEXT: usize = 100_000;
const MAX_TEXT_TOTAL: usize = 250_000;
const MAX_INFLATED: usize = 100 * 1024 * 1024;
const ROWS_PER_SHEET: usize = 5000;

fn re(src: &str) -> Regex {
    Regex::new(src).expect("regex")
}

fn extension_of(name: &str) -> String {
    static RE: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)\.([a-z0-9]+)$"));
    RE.captures(name).map(|c| c[1].to_ascii_lowercase()).unwrap_or_default()
}

fn image_type(ext: &str) -> Option<&'static str> {
    Some(match ext {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        _ => return None,
    })
}

const TEXT_EXTENSIONS: &[&str] = &["txt", "csv", "tsv", "md", "markdown", "json", "xml", "sql", "log", "yaml", "yml", "html", "htm"];

pub fn format_of(name: &str) -> Option<&'static str> {
    let ext = extension_of(name);
    match ext.as_str() {
        "pdf" => Some("PDF"),
        "xlsx" | "xlsm" => Some("Excel"),
        "docx" => Some("Word"),
        "pptx" => Some("PowerPoint"),
        e if image_type(e).is_some() => Some("image"),
        e if TEXT_EXTENSIONS.contains(&e) => Some("texte"),
        _ => None,
    }
}

const OPEN: &str = "<piece_jointe ";

fn attr(s: &str) -> String {
    let replaced: String = s.chars().map(|c| if matches!(c, '"' | '<' | '>' | '\n' | '\r') { ' ' } else { c }).collect();
    utf16_prefix(&replaced, 200)
}

fn header(name: &str, format: &str) -> String {
    format!("{OPEN}nom=\"{}\" format=\"{format}\">", attr(name))
}

/// `attachmentOf`: the attachment a text block of the conversation holds, if it holds one.
pub fn attachment_of(text: &str) -> Option<(String, String)> {
    static RE: LazyLock<Regex> = LazyLock::new(|| re(r#"^<piece_jointe nom="([^"]*)" format="([^"]*)">"#));
    if !text.starts_with(OPEN) {
        return None;
    }
    RE.captures(text).map(|c| (c[1].to_string(), c[2].to_string()))
}

/// `Buffer.from(text, 'base64')`: lenient — other characters skipped, URL-safe ones taken,
/// stopped at the first `=`.
pub fn decode_base64(text: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let mut acc: u32 = 0;
    let mut n = 0;
    for b in text.bytes() {
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' => break,
            _ => continue,
        } as u32;
        acc = (acc << 6) | v;
        n += 1;
        if n == 4 {
            out.extend_from_slice(&[(acc >> 16) as u8, (acc >> 8) as u8, acc as u8]);
            acc = 0;
            n = 0;
        }
    }
    match n {
        2 => out.push((acc >> 4) as u8),
        3 => out.extend_from_slice(&[(acc >> 10) as u8, (acc >> 2) as u8]),
        _ => {}
    }
    out
}

fn utf16_len(s: &str) -> usize {
    s.encode_utf16().count()
}

/// `attachmentBlocks`: the content blocks of a message's attachments, read and checked.
pub fn attachment_blocks(files: &[Value]) -> Result<Vec<Value>, Rejected> {
    if files.len() > MAX_ATTACHMENTS {
        return Err(invalid(format!("{MAX_ATTACHMENTS} pièces jointes au plus par message."), None));
    }
    static CRLF: LazyLock<Regex> = LazyLock::new(|| re(r"\r\n?"));
    static BLANKS: LazyLock<Regex> = LazyLock::new(|| re(r"\n{3,}"));
    let mut blocks = vec![];
    let mut total = 0;
    let mut text_left = MAX_TEXT_TOTAL as i64;
    for file in files {
        let raw_name = file.get("name").and_then(Value::as_str).unwrap_or("");
        let name = if js_trim(raw_name).is_empty() { "fichier".to_string() } else { js_trim(raw_name).to_string() };
        let Some(format) = format_of(&name) else {
            return Err(invalid(
                format!(
                    "Format non pris en charge : {name}. Joignez un PDF, un classeur Excel (.xlsx), un document Word (.docx) ou PowerPoint (.pptx), un fichier texte ou CSV, ou une image."
                ),
                None,
            ));
        };
        let data = decode_base64(file.get("data").and_then(Value::as_str).unwrap_or(""));
        total += data.len();
        if data.len() > MAX_ATTACHMENT_BYTES || total > MAX_TOTAL_BYTES {
            return Err(invalid(format!("Pièce jointe trop lourde : {name} (10 Mo par fichier, 20 Mo par message)."), None));
        }
        if format == "image" {
            if data.len() > MAX_IMAGE_BYTES {
                return Err(invalid(format!("Image trop lourde : {name} (5 Mo au plus)."), None));
            }
            let media = image_type(&extension_of(&name)).unwrap_or("image/png");
            blocks.push(json!({ "type": "text", "text": format!("{}</piece_jointe>", header(&name, format)) }));
            blocks.push(json!({
                "type": "image",
                "source": { "type": "base64", "media_type": media, "data": base64::engine::general_purpose::STANDARD.encode(&data) },
            }));
            continue;
        }
        let text = text_of(format, &data).ok_or_else(|| invalid(format!("Pièce jointe illisible : {name}."), None))?;
        let text = CRLF.replace_all(&text, "\n");
        let text = BLANKS.replace_all(&text, "\n\n");
        let text = js_trim(&text).to_string();
        if text.is_empty() {
            return Err(invalid(format!("Pièce jointe sans texte lisible : {name}."), None));
        }
        let keep = (MAX_TEXT as i64).min(text_left);
        if keep <= 0 {
            blocks.push(json!({
                "type": "text",
                "text": format!("{}\n[contenu non inclus : le message dépasse {MAX_TEXT_TOTAL} caractères de pièces jointes]\n</piece_jointe>", header(&name, format)),
            }));
            continue;
        }
        let len = utf16_len(&text) as i64;
        let cut = len > keep;
        text_left -= len.min(keep);
        let body = if cut { format!("{}\n[… tronqué : {keep} caractères gardés sur {len}]", utf16_prefix(&text, keep as usize)) } else { text };
        blocks.push(json!({ "type": "text", "text": format!("{}\n{body}\n</piece_jointe>", header(&name, format)) }));
    }
    Ok(blocks)
}

/// JavaScript's `trim()`: its whitespace includes the byte-order mark.
pub fn js_trim(s: &str) -> &str {
    s.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
}

fn text_of(format: &str, data: &[u8]) -> Option<String> {
    match format {
        "PDF" => crate::pdf::pdf_text(data),
        "Excel" => xlsx_text(&unzip(data)?),
        "Word" => Some(runs_text(&xml(&unzip(data)?, "word/document.xml"), "w")),
        "PowerPoint" => pptx_text(&unzip(data)?),
        "texte" => {
            let t = String::from_utf8_lossy(data);
            Some(t.strip_prefix('\u{feff}').unwrap_or(&t).to_string())
        }
        _ => None,
    }
}

// ── Zip ─────────────────────────────────────────────────────────────────────

fn u16_at(b: &[u8], i: usize) -> Option<usize> {
    Some(u16::from_le_bytes(b.get(i..i + 2)?.try_into().ok()?) as usize)
}

fn u32_at(b: &[u8], i: usize) -> Option<usize> {
    Some(u32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?) as usize)
}

/// The files of a zip (Office documents are zips), by name, in the directory's order.
fn unzip(buf: &[u8]) -> Option<Vec<(String, Vec<u8>)>> {
    let mut eocd = None;
    if buf.len() >= 22 {
        let low = buf.len().saturating_sub(65_557);
        let mut i = buf.len() - 22;
        loop {
            if u32_at(buf, i)? == 0x0605_4b50 {
                eocd = Some(i);
                break;
            }
            if i == low {
                break;
            }
            i -= 1;
        }
    }
    let eocd = eocd?;
    let count = u16_at(buf, eocd + 10)?;
    let mut at = u32_at(buf, eocd + 16)?;
    let mut files: Vec<(String, Vec<u8>)> = vec![];
    let mut inflated = 0usize;
    for _ in 0..count {
        if u32_at(buf, at)? != 0x0201_4b50 {
            return None;
        }
        let method = u16_at(buf, at + 10)?;
        let size = u32_at(buf, at + 20)?;
        let name_len = u16_at(buf, at + 28)?;
        let extra_len = u16_at(buf, at + 30)?;
        let comment_len = u16_at(buf, at + 32)?;
        let local = u32_at(buf, at + 42)?;
        let name = String::from_utf8_lossy(buf.get(at + 46..(at + 46 + name_len).min(buf.len()))?).to_string();
        at += 46 + name_len + extra_len + comment_len;
        let start = local + 30 + u16_at(buf, local + 26)? + u16_at(buf, local + 28)?;
        let raw = buf.get(start.min(buf.len())..(start + size).min(buf.len()))?;
        let out = match method {
            0 => raw.to_vec(),
            8 => {
                let limit = MAX_INFLATED - inflated;
                let mut out = vec![];
                flate2::read::DeflateDecoder::new(raw).take(limit as u64 + 1).read_to_end(&mut out).ok()?;
                if out.len() > limit {
                    return None;
                }
                out
            }
            _ => continue,
        };
        inflated += out.len();
        match files.iter_mut().find(|(n, _)| *n == name) {
            Some(slot) => slot.1 = out,
            None => files.push((name, out)),
        }
    }
    Some(files)
}

// ── XML ─────────────────────────────────────────────────────────────────────

fn unescape(s: &str) -> Option<String> {
    static RE: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)&(#x[0-9a-f]+|#[0-9]+|[A-Za-z0-9_]+);"));
    let mut out = String::with_capacity(s.len());
    let mut last = 0;
    for c in RE.captures_iter(s) {
        let whole = c.get(0)?;
        out.push_str(&s[last..whole.start()]);
        last = whole.end();
        let e = &c[1];
        if let Some(num) = e.strip_prefix('#') {
            let code = if num.starts_with(['x', 'X']) { u32::from_str_radix(&num[1..], 16).ok()? } else { num.parse::<u32>().ok()? };
            out.push(char::from_u32(code)?);
        } else {
            out.push_str(match e {
                "lt" => "<",
                "gt" => ">",
                "amp" => "&",
                "quot" => "\"",
                "apos" => "'",
                _ => whole.as_str(),
            });
        }
    }
    out.push_str(&s[last..]);
    Some(out)
}

fn xml(files: &[(String, Vec<u8>)], name: &str) -> String {
    files.iter().find(|(n, _)| n == name).map(|(_, b)| String::from_utf8_lossy(b).to_string()).unwrap_or_default()
}

fn attr_of(tag: &str, name: &str) -> Option<String> {
    let r = Regex::new(&format!(r#"\s{}="([^"]*)""#, regex::escape(name))).ok()?;
    r.captures(tag).map(|c| c[1].to_string())
}

/// JavaScript's `Number(text)`.
fn js_num(s: Option<&str>) -> f64 {
    match s {
        None => f64::NAN,
        Some(s) => {
            let t = js_trim(s);
            if t.is_empty() { 0.0 } else { t.parse::<f64>().unwrap_or(f64::NAN) }
        }
    }
}

// ── Excel ───────────────────────────────────────────────────────────────────

const DATE_FORMATS: &[i64] = &[14, 15, 16, 17, 18, 19, 20, 21, 22, 45, 46, 47];

fn t_runs(body: &str) -> Option<String> {
    static T: LazyLock<Regex> = LazyLock::new(|| re(r"<t(?:\s[^>]*)?>([\s\S]*?)</t>"));
    T.captures_iter(body).map(|t| unescape(&t[1])).collect::<Option<Vec<_>>>().map(|v| v.concat())
}

fn xlsx_text(files: &[(String, Vec<u8>)]) -> Option<String> {
    static REL: LazyLock<Regex> = LazyLock::new(|| re(r"<Relationship\b[^>]*>"));
    static SI: LazyLock<Regex> = LazyLock::new(|| re(r"<si>([\s\S]*?)</si>"));
    static RPH: LazyLock<Regex> = LazyLock::new(|| re(r"<rPh\b[\s\S]*?</rPh>"));
    static NUMFMT: LazyLock<Regex> = LazyLock::new(|| re(r"<numFmt\b[^>]*>"));
    static QUOTED: LazyLock<Regex> = LazyLock::new(|| re(r#""[^"]*"|\[[^\]]*\]"#));
    static DMYH: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)[dmyh]"));
    static XFS: LazyLock<Regex> = LazyLock::new(|| re(r"<cellXfs\b[^>]*>([\s\S]*?)</cellXfs>"));
    static XF: LazyLock<Regex> = LazyLock::new(|| re(r"<xf\b[^>]*>"));
    static SHEET: LazyLock<Regex> = LazyLock::new(|| re(r"<sheet\b[^>]*>"));
    static ROW: LazyLock<Regex> = LazyLock::new(|| re(r"<row\b[^>]*>([\s\S]*?)</row>"));
    static CELL: LazyLock<Regex> = LazyLock::new(|| re(r"<c\b([^>]*?)(?:/>|>([\s\S]*?)</c>)"));
    static V: LazyLock<Regex> = LazyLock::new(|| re(r"<v>([\s\S]*?)</v>"));
    static DOT: LazyLock<Regex> = LazyLock::new(|| re(r"^\./"));

    let book = xml(files, "xl/workbook.xml");
    let rels_xml = xml(files, "xl/_rels/workbook.xml.rels");
    let mut rels: HashMap<Option<String>, String> = HashMap::new();
    for m in REL.find_iter(&rels_xml) {
        rels.insert(attr_of(m.as_str(), "Id"), attr_of(m.as_str(), "Target").unwrap_or_default());
    }
    let shared_xml = xml(files, "xl/sharedStrings.xml");
    let mut shared = vec![];
    for m in SI.captures_iter(&shared_xml) {
        shared.push(t_runs(&RPH.replace_all(&m[1], ""))?);
    }
    let styles = xml(files, "xl/styles.xml");
    let custom: Vec<f64> = NUMFMT
        .find_iter(&styles)
        .filter(|m| DMYH.is_match(&QUOTED.replace_all(&attr_of(m.as_str(), "formatCode").unwrap_or_default(), "")))
        .map(|m| js_num(attr_of(m.as_str(), "numFmtId").as_deref()))
        .collect();
    let xfs = XFS.captures(&styles).map(|c| c[1].to_string()).unwrap_or_default();
    let date_styles: Vec<bool> = XF
        .find_iter(&xfs)
        .map(|m| {
            let id = js_num(Some(attr_of(m.as_str(), "numFmtId").as_deref().unwrap_or("0")));
            DATE_FORMATS.iter().any(|d| *d as f64 == id) || custom.contains(&id)
        })
        .collect();
    let mut out = vec![];
    for m in SHEET.find_iter(&book) {
        let tag = m.as_str();
        let target = rels.get(&attr_of(tag, "r:id")).cloned().unwrap_or_default();
        let name = unescape(&attr_of(tag, "name").unwrap_or_default())?;
        let path = match target.strip_prefix('/') {
            Some(t) => t.to_string(),
            None => format!("xl/{}", DOT.replace(&target, "")),
        };
        let sheet = xml(files, &path);
        let mut rows: Vec<Vec<String>> = vec![];
        let mut total = 0;
        for row in ROW.captures_iter(&sheet) {
            total += 1;
            if rows.len() >= ROWS_PER_SHEET {
                continue;
            }
            let mut cells: Vec<Option<String>> = vec![];
            for c in CELL.captures_iter(&row[1]) {
                let tag = c.get(1).map(|m| m.as_str()).unwrap_or("");
                let body = c.get(2).map(|m| m.as_str()).unwrap_or("");
                let col = column_index(&attr_of(tag, "r").unwrap_or_default()).unwrap_or(cells.len());
                let kind = attr_of(tag, "t");
                let v = V.captures(body).map(|m| m[1].to_string());
                let value = match kind.as_deref() {
                    Some("s") => {
                        let i = js_num(v.as_deref());
                        if i >= 0.0 && i.fract() == 0.0 { shared.get(i as usize).cloned().unwrap_or_default() } else { String::new() }
                    }
                    Some("inlineStr") => t_runs(body)?,
                    Some("b") => if v.as_deref() == Some("1") { "VRAI" } else { "FAUX" }.to_string(),
                    _ => match v {
                        None => String::new(),
                        Some(v) if matches!(kind.as_deref(), Some("str") | Some("e")) => unescape(&v)?,
                        Some(v) => {
                            let s = js_num(Some(attr_of(tag, "s").as_deref().unwrap_or("0")));
                            let dated = s >= 0.0 && s.fract() == 0.0 && date_styles.get(s as usize).copied().unwrap_or(false);
                            if dated { excel_date(js_num(Some(&v)))? } else { v }
                        }
                    },
                };
                if cells.len() <= col {
                    cells.resize(col + 1, None);
                }
                cells[col] = Some(value);
            }
            rows.push(cells.into_iter().map(Option::unwrap_or_default).collect());
        }
        while rows.last().is_some_and(|r| r.iter().all(String::is_empty)) {
            rows.pop();
        }
        if rows.is_empty() {
            continue;
        }
        let head = if total > rows.len() { format!(" ({} premières lignes sur {total})", rows.len()) } else { String::new() };
        let csv = rows.iter().map(|r| r.iter().map(|c| csv_cell(c)).collect::<Vec<_>>().join(",")).collect::<Vec<_>>().join("\n");
        out.push(format!("## Feuille « {name} »{head}\n{csv}"));
    }
    Some(out.join("\n\n"))
}

fn column_index(r: &str) -> Option<usize> {
    let letters: String = r.chars().take_while(|c| c.is_ascii_uppercase()).collect();
    if letters.is_empty() {
        return None;
    }
    let mut n: usize = 0;
    for ch in letters.chars() {
        n = n.checked_mul(26)?.checked_add(ch as usize - 64)?;
    }
    Some(n - 1)
}

/// A date of Excel (days since 1899-12-30), as ISO.
fn excel_date(serial: f64) -> Option<String> {
    if !serial.is_finite() {
        return Some(js_number_string(serial));
    }
    let ms = ((serial - 25569.0) * 86_400_000.0 + 0.5).floor();
    if ms.abs() > 8.64e15 {
        return None;
    }
    let d = chrono::DateTime::from_timestamp_millis(ms as i64)?;
    let iso = d.format("%Y-%m-%dT%H:%M:%S").to_string();
    if !(0..=9999).contains(&chrono::Datelike::year(&d)) {
        return None;
    }
    Some(if serial % 1.0 == 0.0 { iso[..10].to_string() } else { iso.replacen('T', " ", 1) })
}

fn csv_cell(v: &str) -> String {
    if v.contains(['"', ',', '\n']) {
        format!("\"{}\"", v.replace('"', "\"\""))
    } else {
        v.to_string()
    }
}

// ── Word, PowerPoint ────────────────────────────────────────────────────────

fn runs_text(body: &str, prefix: &str) -> String {
    let r = re(&format!(
        r"<{prefix}:t(?:\s[^>]*)?>([\s\S]*?)</{prefix}:t>|<{prefix}:(tab|br)\b[^>]*/>|</{prefix}:p>|<w:tc\b[^>]*>|</w:tc>|</w:tr>"
    ));
    static TRAIL: LazyLock<Regex> = LazyLock::new(|| re(r"[ \t]+\n"));
    let mut out = String::new();
    let mut in_cell = 0i64;
    for m in r.captures_iter(body) {
        let tag = &m[0];
        if let Some(t) = m.get(1) {
            out.push_str(&unescape(t.as_str()).unwrap_or_else(|| t.as_str().to_string()));
        } else if m.get(2).map(|x| x.as_str()) == Some("tab") {
            out.push('\t');
        } else if m.get(2).map(|x| x.as_str()) == Some("br") {
            out.push('\n');
        } else if tag.starts_with("<w:tc") {
            in_cell += 1;
        } else if tag == "</w:tc>" {
            in_cell -= 1;
            out = format!("{} | ", out.trim_end());
        } else if tag == "</w:tr>" {
            if let Some(s) = out.strip_suffix(" | ") {
                out = s.to_string();
            }
            out.push('\n');
        } else {
            out.push(if in_cell > 0 { ' ' } else { '\n' });
        }
    }
    TRAIL.replace_all(&out, "\n").to_string()
}

fn pptx_text(files: &[(String, Vec<u8>)]) -> Option<String> {
    static SLIDE: LazyLock<Regex> = LazyLock::new(|| re(r"^ppt/slides/slide([0-9]+)\.xml$"));
    let mut slides: Vec<(f64, &str)> = files
        .iter()
        .filter_map(|(name, _)| SLIDE.captures(name).map(|c| (js_num(Some(&c[1])), name.as_str())))
        .filter(|(n, _)| n.is_finite())
        .collect();
    slides.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    Some(
        slides
            .iter()
            .map(|(n, name)| format!("--- Diapositive {} ---\n{}", js_number_string(*n), js_trim(&runs_text(&xml(files, name), "a"))))
            .collect::<Vec<_>>()
            .join("\n\n"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn zip(files: &[(&str, &str)]) -> Vec<u8> {
        // Stored (method 0) entries, as a minimal writer would make them.
        let mut out = vec![];
        let mut central = vec![];
        for (name, body) in files {
            let local = out.len() as u32;
            out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
            out.extend_from_slice(&[20, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
            out.extend_from_slice(&(body.len() as u32).to_le_bytes());
            out.extend_from_slice(&(body.len() as u32).to_le_bytes());
            out.extend_from_slice(&(name.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(name.as_bytes());
            out.extend_from_slice(body.as_bytes());
            central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
            central.extend_from_slice(&[20, 0, 20, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
            central.extend_from_slice(&(body.len() as u32).to_le_bytes());
            central.extend_from_slice(&(body.len() as u32).to_le_bytes());
            central.extend_from_slice(&(name.len() as u16).to_le_bytes());
            central.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
            central.extend_from_slice(&local.to_le_bytes());
            central.extend_from_slice(name.as_bytes());
        }
        let at = out.len() as u32;
        let size = central.len() as u32;
        out.extend_from_slice(&central);
        out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        out.extend_from_slice(&[0, 0, 0, 0]);
        out.extend_from_slice(&(files.len() as u16).to_le_bytes());
        out.extend_from_slice(&(files.len() as u16).to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&at.to_le_bytes());
        out.extend_from_slice(&[0, 0]);
        out
    }

    #[test]
    fn lenient_base64() {
        assert_eq!(decode_base64("aGVs bG8=garbage"), b"hello");
        assert_eq!(decode_base64("aGk"), b"hi");
    }

    #[test]
    fn excel_sheets_as_csv() {
        let data = zip(&[
            ("xl/workbook.xml", r#"<workbook><sheets><sheet name="Ventes &amp; co" sheetId="1" r:id="rId1"/></sheets></workbook>"#),
            ("xl/_rels/workbook.xml.rels", r#"<Relationships><Relationship Id="rId1" Target="worksheets/sheet1.xml"/></Relationships>"#),
            ("xl/sharedStrings.xml", r#"<sst><si><t>Région</t></si><si><r><t>a,</t></r><r><t>b</t></r></si></sst>"#),
            ("xl/styles.xml", r#"<styleSheet><cellXfs><xf numFmtId="0"/><xf numFmtId="14"/></cellXfs></styleSheet>"#),
            (
                "xl/worksheets/sheet1.xml",
                r#"<sheetData><row><c r="A1" t="s"><v>0</v></c><c r="C1" t="b"><v>1</v></c></row><row><c r="A2" t="s"><v>1</v></c><c r="B2" s="1"><v>45000</v></c></row><row><c r="A3"/></row></sheetData>"#,
            ),
        ]);
        assert_eq!(text_of("Excel", &data).unwrap(), "## Feuille « Ventes & co » (2 premières lignes sur 3)\nRégion,,VRAI\n\"a,b\",2023-03-15");
    }

    #[test]
    fn word_rows_on_one_line() {
        let doc = r#"<w:body><w:p><w:r><w:t>Titre</w:t></w:r></w:p><w:tbl><w:tr><w:tc><w:p><w:t>a</w:t></w:p></w:tc><w:tc><w:p><w:t>b</w:t></w:p></w:tc></w:tr></w:tbl></w:body>"#;
        assert_eq!(runs_text(doc, "w"), "Titre\na | b\n");
    }

    #[test]
    fn blocks_cut_and_named() {
        let files = vec![json!({ "name": " notes.txt ", "data": base64::engine::general_purpose::STANDARD.encode("\u{feff}a\r\n\r\n\r\nb") })];
        let blocks = attachment_blocks(&files).unwrap();
        assert_eq!(blocks[0]["text"], "<piece_jointe nom=\"notes.txt\" format=\"texte\">\na\n\nb\n</piece_jointe>");
        assert_eq!(attachment_of(blocks[0]["text"].as_str().unwrap()), Some(("notes.txt".into(), "texte".into())));
        let err = attachment_blocks(&[json!({ "name": "x.exe", "data": "" })]).unwrap_err();
        assert!(err.message.starts_with("Format non pris en charge : x.exe."));
    }
}
