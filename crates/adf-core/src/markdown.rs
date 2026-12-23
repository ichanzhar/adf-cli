//! Block-level Markdown to ADF. See README, "Markdown dialect".
//!
//! Beyond standard Markdown:
//! - `:::info` ... `:::` panel (info, note, tip, success, warning, error)
//! - `:::expand Title` ... `:::` expandable section
//! - ```` ```adf ```` fence: one raw ADF node, kept as is
//! - `:::adf {...}` ... `:::` raw container whose content is Markdown
//! - `%adf empty` empty paragraph, `%adf break` separates two lists,
//!   `%adf {...}` table settings for the table that follows

use crate::inline;
use crate::node::{self, kind, text};
use serde_json::{json, Map, Value};

const MAX_DEPTH: usize = 40;
const RAW: &str = "\u{0}raw";
pub const PANELS: &[&str] = &["info", "note", "tip", "success", "warning", "error"];

pub fn to_adf(md: &str) -> Result<Value, String> {
    let md = md.replace("\r\n", "\n");
    let lines: Vec<String> = md.split('\n').map(str::to_string).collect();
    Ok(node::doc(blocks(&lines, "doc", 0)?))
}

/// Parse lines as the content of `parent`. Used by the renderer to check itself.
pub(crate) fn blocks(lines: &[String], parent: &str, depth: usize) -> Result<Vec<Value>, String> {
    if depth > MAX_DEPTH {
        return Err("the text is nested too deeply".into());
    }
    let mut p = Blocks { lines, i: 0, depth, out: Vec::new(), table: None };
    p.run()?;
    fit(p.out, parent)
}

struct Blocks<'a> {
    lines: &'a [String],
    i: usize,
    depth: usize,
    out: Vec<Value>,
    table: Option<Value>,
}

fn indent_of(l: &str) -> usize {
    l.len() - l.trim_start_matches(' ').len()
}

fn blank(l: &str) -> bool {
    l.trim_matches([' ', '\t']).is_empty()
}

fn fence(l: &str) -> Option<(char, usize, &str)> {
    let t = l.trim_start_matches(' ');
    let c = t.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let n = t.chars().take_while(|x| *x == c).count();
    let info = t[n..].trim();
    (n >= 3 && !(c == '`' && info.contains('`'))).then_some((c, n, info))
}

fn heading(l: &str) -> Option<(usize, &str)> {
    let t = l.trim_start_matches(' ');
    let n = t.chars().take_while(|c| *c == '#').count();
    let rest = &t[n..];
    ((1..=6).contains(&n) && (rest.is_empty() || rest.starts_with(' '))).then_some((n, rest.trim_matches(' ')))
}

fn is_rule(l: &str) -> bool {
    let t: String = l.chars().filter(|c| *c != ' ').collect();
    t.len() >= 3 && matches!(t.as_bytes()[0], b'-' | b'*' | b'_') && t.bytes().all(|b| b == t.as_bytes()[0])
}

pub(crate) fn colons(l: &str) -> usize {
    let t = l.trim_start_matches(' ');
    let n = t.chars().take_while(|c| *c == ':').count();
    if n >= 3 { n } else { 0 }
}

struct Marker {
    ordered: Option<i64>,
    width: usize,
}

fn marker(l: &str) -> Option<Marker> {
    let pad = indent_of(l);
    let t = &l[pad..];
    let first = t.chars().next()?;
    let (len, ordered) = if matches!(first, '-' | '*' | '+') {
        (1, None)
    } else {
        let d = t.bytes().take_while(u8::is_ascii_digit).count();
        if d == 0 || d > 9 || !matches!(t.as_bytes().get(d), Some(b'.' | b')')) {
            return None;
        }
        (d + 1, Some(t[..d].parse().ok()?))
    };
    let rest = &t[len..];
    (rest.is_empty() || rest.starts_with(' ')).then_some(Marker { ordered, width: len + 1 })
}

/// Would this line start something other than a paragraph? `first` is false
/// for the later lines of a paragraph, where fewer things may interrupt it.
pub(crate) fn starts_block(l: &str, first: bool) -> bool {
    let list = marker(l).is_some_and(|m| first || (l.trim().len() >= m.width && m.ordered.unwrap_or(1) == 1));
    fence(l).is_some()
        || heading(l).is_some()
        || is_rule(l)
        || colons(l) > 0
        || list
        || l.trim_start_matches(' ').starts_with('>')
        || l.trim_start_matches(' ').starts_with("%adf ")
}

fn delimiter_row(l: &str) -> bool {
    let t = l.trim();
    t.starts_with('|')
        && t.contains('-')
        && cells(t).iter().all(|c| {
            let c = c.trim().trim_start_matches(':').trim_end_matches(':');
            !c.is_empty() && c.bytes().all(|b| b == b'-')
        })
}

/// Split a table row on `|`, treating `\|` as a literal pipe.
fn cells(l: &str) -> Vec<String> {
    let t = l.trim();
    let t = t.strip_prefix('|').unwrap_or(t);
    let (mut out, mut cur) = (Vec::new(), String::new());
    let mut it = t.chars().peekable();
    let mut closed = false;
    while let Some(c) = it.next() {
        closed = false;
        match c {
            '\\' if it.peek() == Some(&'|') => {
                it.next();
                cur.push('|');
            }
            '\\' => {
                cur.push('\\');
                cur.extend(it.next());
            }
            '|' => {
                out.push(std::mem::take(&mut cur));
                closed = true;
            }
            _ => cur.push(c),
        }
    }
    if !closed {
        out.push(cur);
    }
    out
}

fn paragraph(s: &str) -> Value {
    node::block("paragraph", inline::parse(s.trim_matches([' ', '\t', '\n'])))
}

fn strip(l: &str, n: usize) -> String {
    l[indent_of(l).min(n)..].to_string()
}

impl Blocks<'_> {
    fn run(&mut self) -> Result<(), String> {
        while self.i < self.lines.len() {
            let l = self.lines[self.i].as_str();
            if blank(l) {
                self.i += 1;
            } else if let Some((c, n, info)) = fence(l) {
                self.code(c, n, info, indent_of(l))?;
            } else if let Some(d) = l.trim_start_matches(' ').strip_prefix("%adf ") {
                self.directive(d.trim())?;
                continue;
            } else if colons(l) > 0 {
                self.container()?;
            } else if let Some((level, t)) = heading(l) {
                let mut h = node::block("heading", inline::parse(t));
                h["attrs"] = json!({"level": level});
                self.out.push(h);
                self.i += 1;
            } else if is_rule(l) {
                self.out.push(json!({"type": "rule"}));
                self.i += 1;
            } else if l.trim_start_matches(' ').starts_with('>') {
                self.quote()?;
            } else if marker(l).is_some() {
                self.list()?;
            } else if l.trim_start_matches(' ').starts_with('|')
                && self.lines.get(self.i + 1).is_some_and(|n| delimiter_row(n))
            {
                self.table_block()?;
                continue;
            } else {
                self.para();
            }
            if self.table.is_some() && !self.out.is_empty() {
                return Err("a `%adf {...}` line must be directly above a table".into());
            }
        }
        if self.table.is_some() {
            return Err("a `%adf {...}` line must be directly above a table".into());
        }
        Ok(())
    }

    fn para(&mut self) {
        let start = self.i;
        self.i += 1;
        while self.i < self.lines.len() {
            let l = &self.lines[self.i];
            let table = l.trim_start_matches(' ').starts_with('|')
                && self.lines.get(self.i + 1).is_some_and(|n| delimiter_row(n));
            if blank(l) || starts_block(l, false) || table {
                break;
            }
            self.i += 1;
        }
        let joined: Vec<&str> =
            self.lines[start..self.i].iter().map(|l| l.trim_start_matches([' ', '\t'])).collect();
        self.out.push(paragraph(&joined.join("\n")));
    }

    fn code(&mut self, c: char, n: usize, info: &str, pad: usize) -> Result<(), String> {
        let start = self.i + 1;
        let end = (start..self.lines.len())
            .find(|j| {
                let t = self.lines[*j].trim();
                t.chars().count() >= n && t.chars().all(|x| x == c)
            })
            .ok_or_else(|| format!("the code block opened on line {} is never closed", self.i + 1))?;
        let body: Vec<String> = self.lines[start..end].iter().map(|l| strip(l, pad)).collect();
        let body = body.join("\n");
        self.i = end + 1;
        if info == "adf" {
            let mut raw: Value =
                serde_json::from_str(&body).map_err(|e| format!("broken JSON in an ```adf block: {e}"))?;
            if kind(&raw).is_empty() {
                return Err("an ```adf block must hold one ADF node with a \"type\"".into());
            }
            if kind(&raw) == "doc" {
                for mut n in node::children(&raw).to_vec() {
                    n[RAW] = json!(true);
                    self.out.push(n);
                }
            } else {
                raw[RAW] = json!(true);
                self.out.push(raw);
            }
            return Ok(());
        }
        let content = if body.is_empty() { vec![] } else { vec![text(&body, &[])] };
        let mut b = node::block("codeBlock", content);
        if !info.is_empty() {
            b["attrs"] = json!({"language": info});
        }
        self.out.push(b);
        Ok(())
    }

    fn directive(&mut self, d: &str) -> Result<(), String> {
        self.i += 1;
        match d {
            "break" => {}
            "empty" => self.out.push(json!({"type": "paragraph"})),
            _ => {
                let v: Value = serde_json::from_str(d).map_err(|_| format!("unknown directive `%adf {d}`"))?;
                if !v.is_object() {
                    return Err(format!("unknown directive `%adf {d}`"));
                }
                self.table = Some(v);
                while self.i < self.lines.len() && blank(&self.lines[self.i]) {
                    self.i += 1;
                }
                if !self.lines.get(self.i + 1).is_some_and(|n| delimiter_row(n)) {
                    return Err("a `%adf {...}` line must be directly above a table".into());
                }
            }
        }
        Ok(())
    }

    fn container(&mut self) -> Result<(), String> {
        let l = self.lines[self.i].trim();
        let n = colons(l);
        let head = l[n..].trim();
        if head.is_empty() {
            return Err(format!("line {}: `:::` closes a block that was never opened", self.i + 1));
        }
        let (mut open, mut end) = (1, None);
        for j in self.i + 1..self.lines.len() {
            let t = self.lines[j].trim();
            if colons(t) == n {
                if t.len() == n {
                    open -= 1;
                    if open == 0 {
                        end = Some(j);
                        break;
                    }
                } else {
                    open += 1;
                }
            }
        }
        let end = end.ok_or_else(|| format!("the `:::{head}` block on line {} is never closed", self.i + 1))?;
        let inner = &self.lines[self.i + 1..end];
        let made = if let Some(raw) = head.strip_prefix("adf ") {
            let mut v: Value =
                serde_json::from_str(raw).map_err(|e| format!("broken JSON after `:::adf`: {e}"))?;
            if kind(&v).is_empty() {
                return Err("`:::adf` needs a JSON node with a \"type\"".into());
            }
            let body = blocks(inner, "raw", self.depth + 1)?;
            if !body.is_empty() {
                v["content"] = Value::Array(body);
            }
            v[RAW] = json!(true);
            v
        } else if PANELS.contains(&head) {
            let mut b = node::block("panel", blocks(inner, "panel", self.depth + 1)?);
            b["attrs"] = json!({"panelType": head});
            b
        } else if head == "expand" || head.starts_with("expand ") {
            let mut b = node::block("expand", blocks(inner, "expand", self.depth + 1)?);
            b["attrs"] = json!({"title": head[6..].trim()});
            b
        } else {
            return Err(format!("unknown block `:::{head}`; use one of {}, expand", PANELS.join(", ")));
        };
        self.out.push(made);
        self.i = end + 1;
        Ok(())
    }

    fn quote(&mut self) -> Result<(), String> {
        let mut inner = Vec::new();
        while self.i < self.lines.len() {
            let Some(t) = self.lines[self.i].trim_start_matches(' ').strip_prefix('>') else { break };
            inner.push(t.strip_prefix(' ').unwrap_or(t).to_string());
            self.i += 1;
        }
        self.out.push(node::block("blockquote", blocks(&inner, "blockquote", self.depth + 1)?));
        Ok(())
    }

    fn list(&mut self) -> Result<(), String> {
        let base = indent_of(&self.lines[self.i]);
        let first = marker(&self.lines[self.i]).expect("checked by caller");
        let mut items: Vec<Vec<String>> = Vec::new();
        while self.i < self.lines.len() {
            let l = &self.lines[self.i];
            let Some(m) = marker(l) else { break };
            if m.ordered.is_some() != first.ordered.is_some() || indent_of(l) >= base + 2 || indent_of(l) < base || is_rule(l) {
                break;
            }
            let width = indent_of(l) + m.width;
            let mut item = vec![l.get(width..).unwrap_or("").to_string()];
            self.i += 1;
            while self.i < self.lines.len() {
                let l = &self.lines[self.i];
                if blank(l) {
                    let next = self.lines[self.i..].iter().find(|x| !blank(x));
                    if !next.is_some_and(|x| indent_of(x) >= base + 2) {
                        break;
                    }
                    item.push(strip(l, width));
                } else if indent_of(l) >= base + 2 {
                    item.push(strip(l, width));
                } else {
                    break;
                }
                self.i += 1;
            }
            items.push(item);
            // Blank lines between items of one list are fine.
            let mut j = self.i;
            while j < self.lines.len() && blank(&self.lines[j]) {
                j += 1;
            }
            if self.lines.get(j).is_some_and(|l| marker(l).is_some() && indent_of(l) >= base) {
                self.i = j;
            }
        }
        if items.is_empty() {
            // Cannot happen for a line that has a marker, but never loop.
            self.para();
            return Ok(());
        }
        let task = |it: &Vec<String>| ["[ ] ", "[x] ", "[X] "].iter().any(|p| it[0].starts_with(p));
        if first.ordered.is_none() && items.iter().all(task) {
            let t = self.tasks(items)?;
            self.out.push(t);
            return Ok(());
        }
        let mut content = Vec::new();
        for it in items {
            let mut c = blocks(&it, "listItem", self.depth + 1)?;
            if c.is_empty() {
                c.push(json!({"type": "paragraph"}));
            }
            content.push(node::block("listItem", c));
        }
        let mut l = node::block(if first.ordered.is_some() { "orderedList" } else { "bulletList" }, content);
        if let Some(n) = first.ordered.filter(|n| *n != 1) {
            l["attrs"] = json!({"order": n});
        }
        self.out.push(l);
        Ok(())
    }

    fn tasks(&mut self, items: Vec<Vec<String>>) -> Result<Value, String> {
        let mut content = Vec::new();
        for (k, it) in items.iter().enumerate() {
            let state = if it[0].starts_with("[ ]") { "TODO" } else { "DONE" };
            let mut lines = vec![it[0][4..].to_string()];
            lines.extend_from_slice(&it[1..]);
            let seed = format!("{}/{}/{}/{}", self.i, self.depth, k, lines.join("\n"));
            for b in blocks(&lines, "raw", self.depth + 1)? {
                match kind(&b) {
                    "paragraph" => {
                        let mut t = node::block("taskItem", node::children(&b).to_vec());
                        t["attrs"] = json!({"localId": fnv(&seed), "state": state});
                        content.push(t);
                    }
                    "taskList" => content.push(b),
                    other => return Err(format!("a checkbox item can hold only text and nested checkboxes, not {other}")),
                }
            }
        }
        let mut l = node::block("taskList", content);
        l["attrs"] = json!({"localId": fnv(&format!("list/{}/{}", self.i, self.depth))});
        Ok(l)
    }

    fn table_block(&mut self) -> Result<(), String> {
        let set = self.table.take().unwrap_or_else(|| json!({}));
        let header = set.get("header").and_then(Value::as_str).unwrap_or("row");
        let (row_head, col_head) = match header {
            "row" => (true, false),
            "col" => (false, true),
            "both" => (true, true),
            "none" => (false, false),
            other => return Err(format!("unknown table header setting \"{other}\"")),
        };
        let mut rows = vec![cells(&self.lines[self.i])];
        self.i += 2;
        while self.i < self.lines.len() && self.lines[self.i].trim_start_matches(' ').starts_with('|') {
            rows.push(cells(&self.lines[self.i]));
            self.i += 1;
        }
        let width = rows.iter().map(Vec::len).max().unwrap_or(0);
        let made = rows
            .into_iter()
            .enumerate()
            .map(|(r, mut row)| {
                row.resize(width, String::new());
                let cs = row.iter().enumerate().map(|(c, t)| {
                    let head = (r == 0 && row_head) || (c == 0 && col_head);
                    let mut cell = node::block(if head { "tableHeader" } else { "tableCell" }, vec![paragraph(t)]);
                    if let Some(a) = set.get("cols").and_then(|v| v.get(c)).filter(|a| a.as_object().is_some_and(|o| !o.is_empty())) {
                        cell["attrs"] = a.clone();
                    }
                    cell
                });
                node::block("tableRow", cs.collect())
            })
            .collect();
        let mut t = node::block("table", made);
        if let Some(a) = set.get("attrs") {
            t["attrs"] = a.clone();
        }
        self.out.push(t);
        Ok(())
    }
}

fn fnv(s: &str) -> String {
    let h = s.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3));
    format!("adf-{h:016x}")
}

/// Jira rejects some nestings (a heading inside a list, for example). Rewrite
/// what has an obvious equivalent and refuse the rest with a clear message.
/// Raw nodes came from the server, so they are left alone.
fn fit(nodes: Vec<Value>, parent: &str) -> Result<Vec<Value>, String> {
    let mut out = Vec::with_capacity(nodes.len());
    for mut n in nodes {
        if n.as_object_mut().and_then(|o| o.remove(RAW)).is_some() {
            out.push(n);
            continue;
        }
        let k = kind(&n).to_string();
        let tight = matches!(parent, "listItem" | "blockquote");
        match (parent, k.as_str()) {
            (_, "heading") if tight => out.push(node::block("paragraph", bold(node::children(&n)))),
            (_, "rule") if tight => {}
            ("listItem", "blockquote") => out.extend(node::children(&n).to_vec()),
            ("listItem" | "blockquote" | "panel", "table" | "panel" | "expand")
            | ("listItem" | "blockquote", "taskList")
            | ("panel" | "blockquote", "blockquote")
            | ("expand", "expand") => {
                return Err(format!("Atlassian does not allow a {k} inside a {parent}; move it out"));
            }
            _ => out.push(n),
        }
    }
    Ok(out)
}

fn bold(kids: &[Value]) -> Vec<Value> {
    kids.iter()
        .map(|n| {
            let mut n = n.clone();
            let mut ms = node::marks(&n).to_vec();
            let skip = ms.iter().any(|m| matches!(kind(m), "strong" | "code"));
            if kind(&n) == "text" && !skip {
                ms.push(Map::from_iter([("type".to_string(), json!("strong"))]).into());
                n["marks"] = Value::Array(ms);
            }
            n
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Compact form of the tree, e.g. `ul(li(p"a"))`.
    fn show(n: &Value) -> String {
        let inner: Vec<String> = node::children(n).iter().map(show).collect();
        match kind(n) {
            "text" => format!("{:?}", n["text"].as_str().unwrap()),
            "paragraph" => format!("p{}", inner.concat()),
            k => format!("{}({})", k, inner.join(" ")),
        }
    }

    fn md(s: &str) -> String {
        show(&to_adf(s).unwrap()).trim_start_matches("doc(").strip_suffix(')').unwrap().to_string()
    }

    #[test]
    fn blocks_people_write() {
        assert_eq!(md("# T\ntext\nmore\n\n---\n> q"), r#"heading("T") p"text more" rule() blockquote(p"q")"#);
        assert_eq!(md("- a\n  - b\n- c"), r#"bulletList(listItem(p"a" bulletList(listItem(p"b"))) listItem(p"c"))"#);
        assert_eq!(md("1. a\n   - b\n2. c"), md("1. a\n  - b\n\n2. c"), "loose indents are accepted");
        assert_eq!(md("```rust\nfn a() {}\n\n  b\n```"), r#"codeBlock("fn a() {}\n\n  b")"#);
        assert_eq!(md(":::warning\nCareful\n:::"), r#"panel(p"Careful")"#);
        assert_eq!(md("- a\n\n%adf break\n\n- b"), r#"bulletList(listItem(p"a")) bulletList(listItem(p"b"))"#);
        assert_eq!(md("- [ ] a\n- [x] b"), r#"taskList(taskItem("a") taskItem("b"))"#);
        assert_eq!(md("a\n- b"), r#"p"a" bulletList(listItem(p"b"))"#);
        assert_eq!(md("in 2020. x\n2021. y"), r#"p"in 2020. x 2021. y""#);
    }

    #[test]
    fn tables() {
        let t = to_adf("| a | b |\n|---|:-:|\n| 1 \\| 2 | `x\\|y` |\n| 3 |").unwrap();
        let t = &t["content"][0];
        assert_eq!(show(t), r#"table(tableRow(tableHeader(p"a") tableHeader(p"b")) tableRow(tableCell(p"1 | 2") tableCell(p"x|y")) tableRow(tableCell(p"3") tableCell(p)))"#);
        assert_eq!(md("| just a pipe"), r#"p"| just a pipe""#);
    }

    #[test]
    fn invalid_nesting_is_rewritten_or_refused() {
        assert_eq!(md("- # Title\n- > q"), r#"bulletList(listItem(p"Title") listItem(p"q"))"#);
        assert!(to_adf("- a\n\n  | x |\n  |---|\n").unwrap_err().contains("table inside a listItem"));
        assert!(to_adf("```\nopen").unwrap_err().contains("never closed"));
        assert!(to_adf(":::info\nopen").unwrap_err().contains("never closed"));
        assert!(to_adf("```adf\n{oops\n```").unwrap_err().contains("broken JSON"));
        assert!(to_adf(&">".repeat(500)).unwrap_err().contains("too deeply"));
    }
}
