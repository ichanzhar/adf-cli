//! ADF to text.
//!
//! *Edit* output converts back to the same ADF. Every block is checked by
//! parsing it again; a block that would change is written as raw ADF instead.
//!
//! *View* output is for reading: short, never parsed, and it shows the tags
//! that highlight rules added.

use crate::color;
use crate::markdown;
use crate::node::{self, attr, attr_str, children, kind, marks, normalize};
use serde_json::{json, Value};
use std::cell::Cell;

/// Mark added by highlight rules. Never sent to Atlassian.
pub const TAG: &str = "adf_tag";

pub fn to_edit(doc: &Value) -> String {
    let total = count(doc);
    let r = Edit { budget: Cell::new(total.saturating_mul(12).saturating_add(1000)) };
    let out = r.blocks(children(doc), "doc");
    let ok = markdown::to_adf(&out).is_ok_and(|back| normalize(&back) == normalize(&node::doc(children(doc).to_vec())));
    if ok { out } else { raw_fence(&node::doc(children(doc).to_vec())) }
}

fn count(n: &Value) -> usize {
    1 + children(n).iter().map(count).sum::<usize>()
}

fn depth(n: &Value) -> usize {
    1 + children(n).iter().map(depth).max().unwrap_or(0)
}

/// Text for reading, one string per top-level block.
pub fn to_view(doc: &Value) -> Vec<String> {
    children(doc).iter().map(view_block).filter(|s| !s.trim().is_empty()).collect()
}

// ---------------------------------------------------------------- edit

struct Edit {
    // Bounds total work on hostile documents; when used up, blocks go out raw.
    budget: Cell<usize>,
}

fn raw_fence(n: &Value) -> String {
    fenced("adf", &n.to_string())
}

fn longest_run(s: &str, c: char) -> usize {
    let (mut best, mut cur) = (0, 0);
    for x in s.chars() {
        cur = if x == c { cur + 1 } else { 0 };
        best = best.max(cur);
    }
    best
}

fn fenced(info: &str, body: &str) -> String {
    let f = "`".repeat(3.max(longest_run(body, '`') + 1));
    if body.is_empty() { format!("{f}{info}\n{f}") } else { format!("{f}{info}\n{body}\n{f}") }
}

fn boxed(head: &str, inner: &str) -> String {
    let n = inner.lines().map(markdown::colons).max().unwrap_or(0);
    let c = ":".repeat(3.max(n + 1));
    if inner.is_empty() { format!("{c}{head}\n{c}") } else { format!("{c}{head}\n{inner}\n{c}") }
}

fn hang(marker: &str, body: &str) -> String {
    let pad = " ".repeat(marker.len());
    let mut out = String::from(marker);
    for (i, l) in body.split('\n').enumerate() {
        if i > 0 {
            out.push('\n');
            if !l.is_empty() {
                out.push_str(&pad);
            }
        }
        out.push_str(l);
    }
    out
}

/// True when the node has no attributes besides `allowed`, and no marks.
fn only(n: &Value, allowed: &[&str]) -> bool {
    marks(n).is_empty() && attrs_of(n).keys().all(|k| allowed.contains(&k.as_str()))
}

fn attrs_of(n: &Value) -> serde_json::Map<String, Value> {
    // Normalize the node alone, without its content.
    let mut bare = n.clone();
    if let Some(o) = bare.as_object_mut() {
        o.remove("content");
    }
    normalize(&bare).get("attrs").and_then(Value::as_object).cloned().unwrap_or_default()
}

fn holds_blocks(k: &str) -> bool {
    matches!(
        k,
        "layoutSection" | "layoutColumn" | "bodiedExtension" | "expand" | "nestedExpand" | "panel" | "table" | "tableRow" | "tableCell" | "tableHeader"
    )
}

fn is_list(k: &str) -> bool {
    matches!(k, "bulletList" | "orderedList")
}

impl Edit {
    fn blocks(&self, kids: &[Value], parent: &str) -> String {
        let mut out = String::new();
        for (i, n) in kids.iter().enumerate() {
            if i > 0 {
                let prev = &kids[i - 1];
                let (a, b) = (kind(prev), kind(n));
                let tight = parent == "listItem"
                    && a == "paragraph"
                    && !children(prev).is_empty()
                    && (b == "bulletList" || (b == "orderedList" && attrs_of(n).is_empty()));
                out.push_str(match () {
                    () if is_list(a) && a == b => "\n\n%adf break\n\n",
                    () if tight => "\n",
                    () => "\n\n",
                });
            }
            out.push_str(&self.checked(n, parent));
        }
        out
    }

    /// Render one block and prove that it reads back the same.
    fn checked(&self, n: &Value, parent: &str) -> String {
        let left = self.budget.get();
        if left == 0 || depth(n) > 30 {
            return raw_fence(n);
        }
        self.budget.set(left - 1);
        let want = normalize(n);
        let ok = |s: &str| {
            let lines: Vec<String> = s.split('\n').map(str::to_string).collect();
            markdown::blocks(&lines, parent, 0).is_ok_and(|v| v.len() == 1 && normalize(&v[0]) == want)
        };
        let k = kind(n);
        if let Some(s) = self.friendly(n, false).filter(|s| ok(s)) {
            return s;
        }
        if matches!(k, "paragraph" | "heading" | "table") {
            if let Some(s) = self.friendly(n, true).filter(|s| ok(s)) {
                return s;
            }
        }
        if holds_blocks(k) && children(n).iter().all(|c| kind(c) != "text") {
            let mut head = n.clone();
            if let Some(o) = head.as_object_mut() {
                o.remove("content");
            }
            let s = boxed(&format!("adf {head}"), &self.blocks(children(n), "raw"));
            if ok(&s) {
                return s;
            }
        }
        raw_fence(n)
    }

    fn friendly(&self, n: &Value, spans: bool) -> Option<String> {
        let kids = children(n);
        match kind(n) {
            "paragraph" if only(n, &[]) => {
                let t = para_text(n, spans);
                Some(if t.is_empty() { "%adf empty".into() } else { t })
            }
            "heading" if only(n, &["level"]) => {
                let level = usize::try_from(attr(n, "level")?.as_u64()?).ok()?;
                let t = inline_text(n, spans);
                (1..=6).contains(&level).then(|| format!("{} {t}", "#".repeat(level)).trim_end().to_string())
            }
            "rule" if only(n, &[]) => Some("---".into()),
            "codeBlock" if only(n, &["language"]) => {
                let lang = attr_str(n, "language");
                let plain = kids.iter().all(|c| kind(c) == "text" && marks(c).is_empty());
                let good = lang != "adf" && !lang.contains(['`', ' ', '\n']);
                let body = node::plain_text(n);
                (plain && good && !body.contains('\r')).then(|| fenced(lang, &body))
            }
            "blockquote" if only(n, &[]) => {
                let inner = self.blocks(kids, "blockquote");
                Some(inner.split('\n').map(|l| format!("> {l}").trim_end_matches(' ').to_string()).collect::<Vec<_>>().join("\n"))
            }
            k @ ("bulletList" | "orderedList") if only(n, if k == "bulletList" { &[] } else { &["order"] }) => {
                let start = attr(n, "order").and_then(Value::as_i64).unwrap_or(1);
                let mut items = Vec::new();
                for (i, it) in kids.iter().enumerate() {
                    if kind(it) != "listItem" || !only(it, &[]) || children(it).is_empty() {
                        return None;
                    }
                    let mark = if k == "bulletList" { "- ".to_string() } else { format!("{}. ", start + i as i64) };
                    items.push(hang(&mark, &self.blocks(children(it), "listItem")));
                }
                Some(items.join("\n"))
            }
            "panel" if only(n, &["panelType"]) => {
                let t = attr_str(n, "panelType");
                markdown::PANELS.contains(&t).then(|| boxed(t, &self.blocks(kids, "panel")))
            }
            "expand" if only(n, &["title"]) => {
                let t = attr_str(n, "title");
                (!t.contains('\n')).then(|| boxed(format!("expand {t}").trim_end(), &self.blocks(kids, "expand")))
            }
            "table" => table(n, spans),
            _ => None,
        }
    }
}

fn table(n: &Value, spans: bool) -> Option<String> {
    let rows = children(n);
    let width = children(rows.first()?).len();
    if width == 0 || !marks(n).is_empty() {
        return None;
    }
    let mut cols: Vec<Value> = Vec::new();
    let mut heads = Vec::new();
    let mut text = Vec::new();
    for (r, row) in rows.iter().enumerate() {
        let cells = children(row);
        if kind(row) != "tableRow" || !only(row, &[]) || cells.len() != width {
            return None;
        }
        let mut line = Vec::new();
        for (c, cell) in cells.iter().enumerate() {
            let a = Value::Object(attrs_of(cell));
            if r == 0 {
                cols.push(a);
            } else if cols[c] != a {
                return None;
            }
            let [p] = children(cell) else { return None };
            if kind(p) != "paragraph" || !only(p, &[]) || !marks(cell).is_empty() {
                return None;
            }
            let t = inline_text(p, spans);
            if t.contains('\n') {
                return None;
            }
            line.push(t.replace('|', "\\|"));
            heads.push(kind(cell) == "tableHeader");
        }
        text.push(format!("| {} |", line.join(" | ")));
    }
    let shape = |row: bool, col: bool| {
        heads.iter().enumerate().all(|(i, h)| *h == ((row && i < width) || (col && i % width == 0)))
    };
    let mut set = json!({});
    if !shape(true, false) {
        set["header"] = json!(match () {
            () if shape(false, false) => "none",
            () if shape(true, true) => "both",
            () if shape(false, true) => "col",
            () => return None,
        });
    }
    let own = attrs_of(n);
    if !own.is_empty() {
        set["attrs"] = Value::Object(own);
    }
    if cols.iter().any(|c| c.as_object().is_some_and(|o| !o.is_empty())) {
        set["cols"] = Value::Array(cols);
    }
    text.insert(1, format!("|{}", "---|".repeat(width)));
    let body = text.join("\n");
    Some(if set == json!({}) { body } else { format!("%adf {set}\n{body}") })
}

fn inline_text(n: &Value, spans: bool) -> String {
    let n = normalize(n);
    Inline { view: false, spans }.run(children(&n))
}

/// Paragraph text with escapes so that no line looks like another block.
fn para_text(n: &Value, spans: bool) -> String {
    let t = inline_text(n, spans);
    let lines: Vec<String> = t
        .split('\n')
        .enumerate()
        .map(|(i, l)| {
            if l.starts_with([' ', '|']) {
                format!("\\{l}")
            } else if markdown::starts_block(l, i == 0) {
                let digits = l.bytes().take_while(u8::is_ascii_digit).count();
                format!("{}\\{}", &l[..digits], &l[digits..])
            } else {
                l.to_string()
            }
        })
        .collect();
    lines.join("\n")
}

// ---------------------------------------------------------------- inline

struct Inline {
    view: bool,
    /// Write every style as `[text]{...}`; always unambiguous.
    spans: bool,
}

#[derive(Clone)]
struct Piece {
    marks: Vec<Value>,
    text: String,
    code: bool,
}

fn has(p: &Piece, k: &str) -> bool {
    p.marks.iter().any(|m| kind(m) == k)
}

impl Inline {
    fn run(&self, kids: &[Value]) -> String {
        let pieces: Vec<Piece> = kids
            .iter()
            .enumerate()
            .map(|(i, n)| self.piece(n, i + 1 == kids.len()))
            .filter(|p| !p.text.is_empty())
            .collect();
        self.level(&pieces, 0)
    }

    fn piece(&self, n: &Value, last: bool) -> Piece {
        if kind(n) != "text" {
            let text = if self.view { view_atom(n) } else { edit_atom(n) };
            let marks = if self.view { marks(n).to_vec() } else { vec![] };
            return Piece { marks, text, code: false };
        }
        let raw = n["text"].as_str().unwrap_or("");
        let ms = marks(n);
        let code = ms.iter().any(|m| kind(m) == "code");
        if self.view {
            let text = if code { code_span(raw) } else { raw.to_string() };
            return Piece { marks: ms.to_vec(), text, code };
        }
        let known = ms.iter().all(|m| {
            let a = m.get("attrs").and_then(Value::as_object);
            let one = |k: &str| a.is_some_and(|a| a.len() == 1 && a.get(k).is_some_and(Value::is_string));
            match kind(m) {
                "strong" | "em" | "strike" | "underline" => a.is_none() && !code,
                "code" => a.is_none(),
                "textColor" | "backgroundColor" => one("color") && !code && color::is_hex(m["attrs"]["color"].as_str().unwrap_or("")),
                "subsup" => one("type") && !code,
                "link" => one("href") && !m["attrs"]["href"].as_str().unwrap_or("").contains(char::is_whitespace),
                _ => false,
            }
        });
        // Line breaks inside a text node would be read as Markdown lines.
        if !known || raw.contains(['\n', '\r']) {
            return Piece { marks: vec![], text: format!("{{{{adf:{n}}}}}"), code: false };
        }
        let text = if code { code_span(raw) } else { escape(raw, last) };
        Piece { marks: ms.to_vec(), text, code }
    }

    /// Group neighbours by one mark at a time, outermost first.
    fn level(&self, ps: &[Piece], lv: usize) -> String {
        const LAST: usize = 6;
        if lv == LAST {
            return ps.iter().map(|p| p.text.as_str()).collect();
        }
        let key = |p: &Piece| -> Option<String> {
            match lv {
                0 => p.marks.iter().find(|m| kind(m) == TAG).map(|m| m["attrs"]["tag"].as_str().unwrap_or("").to_string()),
                1 => p.marks.iter().find(|m| kind(m) == "link").map(|m| m["attrs"]["href"].as_str().unwrap_or("").to_string()),
                2 => Some(self.span_spec(p)).filter(|s| !s.is_empty()),
                3 => (!self.spans && has(p, "strong")).then(|| "**".into()),
                4 => (!self.spans && has(p, "em")).then(|| "*".into()),
                _ => (!self.spans && has(p, "strike")).then(|| "~~".into()),
            }
        };
        let mut out = String::new();
        let mut i = 0;
        while i < ps.len() {
            let k = key(&ps[i]);
            let end = (i..ps.len()).find(|j| key(&ps[*j]) != k).unwrap_or(ps.len());
            let inner = self.level(&ps[i..end], lv + 1);
            i = end;
            let Some(k) = k else {
                out.push_str(&inner);
                continue;
            };
            match lv {
                0 => out.push_str(&spaced(&inner, |s| format!("<{k}>{s}</{k}>"))),
                1 if self.view && inner == k => out.push_str(&inner),
                1 => {
                    let url: String = k.chars().flat_map(|c| if matches!(c, '(' | ')' | '\\') && !self.view { vec!['\\', c] } else { vec![c] }).collect();
                    out.push_str(&format!("[{inner}]({url})"));
                }
                2 => out.push_str(&spaced_if(self.view, &inner, |s| format!("[{s}]{{{k}}}"))),
                _ if self.view => out.push_str(&spaced(&inner, |s| format!("{k}{s}{k}"))),
                _ => {
                    let word = match k.as_str() {
                        "**" => "bold",
                        "*" => "italic",
                        _ => "strike",
                    };
                    let c = k.chars().next().unwrap_or('*');
                    let edge = |x: Option<char>| x.is_none_or(char::is_whitespace);
                    let clash = edge(inner.chars().next()) || edge(inner.chars().last()) || out.ends_with(c);
                    out.push_str(&if clash { format!("[{inner}]{{{word}}}") } else { format!("{k}{inner}{k}") });
                }
            }
        }
        out
    }

    fn span_spec(&self, p: &Piece) -> String {
        let mut w: Vec<String> = Vec::new();
        for (k, name) in [("strong", "bold"), ("em", "italic"), ("strike", "strike")] {
            if self.spans && has(p, k) {
                w.push(name.into());
            }
        }
        if has(p, "underline") {
            w.push("underline".into());
        }
        for (k, name) in [("textColor", "color"), ("backgroundColor", "bg")] {
            if let Some(m) = p.marks.iter().find(|m| kind(m) == k) {
                let hex = m["attrs"]["color"].as_str().unwrap_or("");
                w.push(format!("{name}={}", if self.view { color::name(hex) } else { hex }));
            }
        }
        if let Some(m) = p.marks.iter().find(|m| kind(m) == "subsup") {
            w.push(m["attrs"]["type"].as_str().unwrap_or("sub").into());
        }
        if p.code && self.view { String::new() } else { w.join(" ") }
    }
}

/// Put markers around the text but outside its edge spaces.
fn spaced(s: &str, f: impl Fn(&str) -> String) -> String {
    let core = s.trim();
    if core.is_empty() {
        return s.to_string();
    }
    let start = s.len() - s.trim_start().len();
    format!("{}{}{}", &s[..start], f(core), &s[start + core.len()..])
}

fn spaced_if(yes: bool, s: &str, f: impl Fn(&str) -> String) -> String {
    if yes { spaced(s, f) } else { f(s) }
}

fn code_span(s: &str) -> String {
    let t = "`".repeat(longest_run(s, '`') + 1);
    let pad = s.starts_with('`') || s.ends_with('`') || (s.starts_with(' ') && s.ends_with(' ') && !s.trim().is_empty());
    if pad { format!("{t} {s} {t}") } else { format!("{t}{s}{t}") }
}

fn escape(s: &str, last: bool) -> String {
    let cs: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len() + 8);
    for (i, &c) in cs.iter().enumerate() {
        let next = cs.get(i + 1).copied();
        let prev = i.checked_sub(1).map(|j| cs[j]);
        // At the end of a node the next character is unknown, so be careful.
        let open_end = next.is_none() && !last;
        let word = |x: Option<char>| x.is_some_and(char::is_alphanumeric);
        let must = match c {
            '\\' | '`' | '*' | '[' | ']' => true,
            '_' => !(word(prev) && word(next)),
            '~' => next == Some('~') || prev == Some('~') || open_end || prev.is_none(),
            '<' => next == Some('h') || open_end,
            '{' => next == Some('{') || open_end,
            '@' | '!' => next == Some('[') || open_end,
            _ => false,
        };
        if must {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

fn edit_atom(n: &Value) -> String {
    let bare = marks(n).is_empty();
    let a = attrs_of(n);
    match kind(n) {
        "hardBreak" if bare => return "\\\n".into(),
        "mention" if bare && a.len() == 2 => {
            let (id, t) = (attr_str(n, "id"), attr_str(n, "text"));
            if let Some(name) = t.strip_prefix('@') {
                let odd = |s: &str| s.is_empty() || s.contains(['[', ']', '(', ')', '\\', '`', '\n', '{']);
                if !odd(name) && !odd(id) && !id.contains(' ') {
                    return format!("@[{name}]({id})");
                }
            }
        }
        "inlineCard" if bare && a.len() == 1 => {
            let url = attr_str(n, "url");
            if (url.starts_with("https://") || url.starts_with("http://")) && !url.contains([' ', '<', '>', '\n']) {
                return format!("<{url}>");
            }
        }
        _ => {}
    }
    format!("{{{{adf:{n}}}}}")
}

// ---------------------------------------------------------------- view

fn view_atom(n: &Value) -> String {
    let or = |a: &str, b: &str| if a.is_empty() { b.to_string() } else { a.to_string() };
    match kind(n) {
        "hardBreak" => "\n".into(),
        "mention" => {
            let t = attr_str(n, "text");
            if t.starts_with('@') { t.into() } else { format!("@{}", or(t, attr_str(n, "id"))) }
        }
        "emoji" => or(attr_str(n, "text"), attr_str(n, "shortName")),
        "date" => date(attr_str(n, "timestamp")),
        "status" => format!("[{}]", attr_str(n, "text")),
        "inlineCard" => or(attr_str(n, "url"), "[link]"),
        "placeholder" => attr_str(n, "text").into(),
        "media" | "mediaInline" => {
            let what = if attr_str(n, "type") == "file" && attr_str(n, "alt").is_empty() { "file" } else { "image" };
            format!("[{}]", [what, attr_str(n, "alt"), attr_str(n, "url")].iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join(": "))
        }
        "inlineExtension" | "extension" | "bodiedExtension" => format!("[macro: {}]", or(attr_str(n, "extensionKey"), "unknown")),
        k => format!("[{k}]"),
    }
}

/// Milliseconds since 1970 as YYYY-MM-DD (UTC).
fn date(ms: &str) -> String {
    let Ok(ms) = ms.parse::<i64>() else { return ms.to_string() };
    let z = ms.div_euclid(86_400_000).clamp(-100_000_000, 100_000_000) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (d, m) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

fn view_inline(n: &Value) -> String {
    let kids = node::merge_text(children(n).to_vec());
    let out = Inline { view: true, spans: false }.run(&kids);
    out.trim().to_string()
}

fn view_kids(n: &Value, sep: &str) -> String {
    children(n).iter().map(view_block).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(sep)
}

fn view_block(n: &Value) -> String {
    match kind(n) {
        "text" => n["text"].as_str().unwrap_or("").to_string(),
        "paragraph" | "caption" => view_inline(n),
        "heading" => {
            let level = attr(n, "level").and_then(Value::as_u64).unwrap_or(1).clamp(1, 6) as usize;
            let t = view_inline(n);
            if t.is_empty() { t } else { format!("{} {t}", "#".repeat(level)) }
        }
        "rule" => "---".into(),
        "codeBlock" => fenced(attr_str(n, "language"), &node::plain_text(n)),
        "blockquote" => {
            let inner = view_kids(n, "\n\n");
            if inner.is_empty() { inner } else { inner.lines().map(|l| format!("> {l}")).collect::<Vec<_>>().join("\n") }
        }
        k @ ("bulletList" | "orderedList" | "taskList" | "decisionList") => {
            let start = attr(n, "order").and_then(Value::as_i64).unwrap_or(1);
            let line = |(i, it): (usize, &Value)| {
                let mark = match (k, kind(it)) {
                    ("orderedList", _) => format!("{}. ", start.saturating_add(i as i64)),
                    (_, "taskItem") => if attr_str(it, "state") == "DONE" { "- [x] ".into() } else { "- [ ] ".into() },
                    (_, "taskList") => "  ".into(),
                    (_, "decisionItem") => "- (decision) ".into(),
                    _ => "- ".to_string(),
                };
                let body = match kind(it) {
                    "taskItem" | "decisionItem" => view_inline(it),
                    "taskList" => view_block(it),
                    _ => view_kids(it, "\n"),
                };
                if body.is_empty() { String::new() } else { hang(&mark, &body) }
            };
            children(n).iter().enumerate().map(line).filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n")
        }
        "panel" => boxed_view(attr_str(n, "panelType"), n),
        "expand" | "nestedExpand" => boxed_view(format!("expand {}", attr_str(n, "title")).trim_end(), n),
        "table" => {
            let mut rows: Vec<String> = Vec::new();
            for (r, row) in children(n).iter().enumerate() {
                let cells: Vec<String> = children(row).iter().map(|c| view_kids(c, " / ").replace('\n', " ").replace('|', "\\|")).collect();
                rows.push(format!("| {} |", cells.join(" | ")));
                if r == 0 && !cells.is_empty() && children(row).iter().all(|c| kind(c) == "tableHeader") {
                    rows.push(format!("|{}", "---|".repeat(cells.len())));
                }
            }
            rows.join("\n")
        }
        "mediaSingle" | "mediaGroup" => view_kids(n, " "),
        "blockCard" | "embedCard" => attr_str(n, "url").into(),
        "bodiedExtension" => format!("{}\n{}", view_atom(n), view_kids(n, "\n\n")),
        _ if !children(n).is_empty() => view_kids(n, "\n\n"),
        "layoutSection" | "layoutColumn" | "listItem" | "doc" => String::new(),
        _ => view_atom(n),
    }
}

fn boxed_view(head: &str, n: &Value) -> String {
    let inner = view_kids(n, "\n\n");
    if inner.is_empty() { inner } else { boxed(head, &inner) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates() {
        assert_eq!(date("0"), "1970-01-01");
        assert_eq!(date("1798000000000"), "2026-12-23");
        assert_eq!(date("951782400000"), "2000-02-29");
        assert_eq!(date("-86400000"), "1969-12-31");
        assert_eq!(date("soon"), "soon");
    }
}
