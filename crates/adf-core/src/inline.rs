//! Inline Markdown to ADF text nodes.
//!
//! Standard: `**bold**`, `*italic*`, `~~strike~~`, `` `code` ``,
//! `[text](url)`, `<https://url>` (smart link), `\` at the end of a line
//! (line break).
//!
//! Added for ADF: `[text]{bold color=#ff0000 bg=#fff0b3 underline sub}`,
//! `@[Name](accountId)`, and `{{adf:{...}}}` for any other inline node.

use crate::color;
use crate::node;
use serde_json::{json, Value};

const MAX_DEPTH: usize = 40;

pub fn parse(s: &str) -> Vec<Value> {
    let chars: Vec<char> = s.chars().collect();
    let mut p = Parser { out: Vec::new(), buf: String::new() };
    p.run(&chars, &[], 0);
    node::merge_text(p.out)
}

struct Parser {
    out: Vec<Value>,
    buf: String,
}

impl Parser {
    fn flush(&mut self, marks: &[Value]) {
        if !self.buf.is_empty() {
            self.out.push(node::text(&std::mem::take(&mut self.buf), marks));
        }
    }

    fn push(&mut self, n: Value, marks: &[Value]) {
        self.flush(marks);
        self.out.push(n);
    }

    fn nested(&mut self, s: &[char], marks: &[Value], add: Vec<Value>, depth: usize) {
        self.flush(marks);
        let mut all = marks.to_vec();
        for m in add {
            all.retain(|x| node::kind(x) != node::kind(&m));
            all.push(m);
        }
        self.run(s, &all, depth + 1);
    }

    fn run(&mut self, s: &[char], marks: &[Value], depth: usize) {
        let mut i = 0;
        while i < s.len() {
            let c = s[i];
            let next = s.get(i + 1).copied();
            if depth < MAX_DEPTH {
                if let Some(used) = self.construct(s, i, marks, depth) {
                    i += used;
                    continue;
                }
            }
            match (c, next) {
                // A backslash that ends the paragraph is a line break too.
                ('\\', Some('\n')) | ('\\', None) => {
                    self.push(json!({"type": "hardBreak"}), marks);
                    i += 2;
                }
                ('\\', Some(n)) if n.is_ascii_punctuation() || n == ' ' => {
                    self.buf.push(n);
                    i += 2;
                }
                ('\n', _) => {
                    // Two spaces before a newline is a line break in Markdown.
                    if self.buf.ends_with("  ") {
                        let keep = self.buf.trim_end_matches(' ').len();
                        self.buf.truncate(keep);
                        self.push(json!({"type": "hardBreak"}), marks);
                    } else {
                        self.buf.push(' ');
                    }
                    i += 1;
                }
                _ => {
                    self.buf.push(c);
                    i += 1;
                }
            }
        }
        self.flush(marks);
    }

    /// Try to read one inline construct at `i`. Returns how many characters it
    /// used, or None when the character is plain text.
    fn construct(&mut self, s: &[char], i: usize, marks: &[Value], depth: usize) -> Option<usize> {
        match s[i] {
            '`' => {
                let run = run_len(s, i);
                let end = code_end(s, i)?;
                let mut code: String = s[i + run..end - run].iter().map(|c| if *c == '\n' { ' ' } else { *c }).collect();
                if code.len() > 1 && code.starts_with(' ') && code.ends_with(' ') && !code.trim().is_empty() {
                    code = code[1..code.len() - 1].to_string();
                }
                self.flush(marks);
                // ADF allows code together with links only.
                let mut ms: Vec<Value> = marks.iter().filter(|m| node::kind(m) == "link").cloned().collect();
                ms.push(json!({"type": "code"}));
                self.out.push(node::text(&code, &ms));
                Some(end - i)
            }
            '{' if starts(s, i, "{{adf:") => {
                let (n, used) = raw_inline(&s[i + 6..])?;
                self.push(n, marks);
                Some(6 + used)
            }
            '@' if s.get(i + 1) == Some(&'[') => {
                let close = bracket_end(s, i + 1)?;
                let (id, end) = paren(s, close + 1)?;
                let name = unescape(&s[i + 2..close]);
                if id.is_empty() || name.is_empty() {
                    return None;
                }
                self.push(json!({"type": "mention", "attrs": {"id": id, "text": format!("@{name}")}}), marks);
                Some(end - i)
            }
            '!' if s.get(i + 1) == Some(&'[') => {
                // Images need an upload, so keep them as a normal link.
                let close = bracket_end(s, i + 1)?;
                let (url, end) = paren(s, close + 1)?;
                let alt = unescape(&s[i + 2..close]);
                let label = if alt.is_empty() { url.clone() } else { alt };
                self.nested(&label.chars().collect::<Vec<_>>(), marks, vec![link(&url)], MAX_DEPTH);
                Some(end - i)
            }
            '[' => {
                let close = bracket_end(s, i)?;
                match s.get(close + 1) {
                    Some('(') => {
                        let (url, end) = paren(s, close + 1)?;
                        if url.is_empty() {
                            return None;
                        }
                        self.nested(&s[i + 1..close], marks, vec![link(&url)], depth);
                        Some(end - i)
                    }
                    Some('{') => {
                        let end = (close + 2..s.len()).find(|j| s[*j] == '}')?;
                        let spec: String = s[close + 2..end].iter().collect();
                        let add = span_marks(&spec)?;
                        self.nested(&s[i + 1..close], marks, add, depth);
                        Some(end + 1 - i)
                    }
                    _ => None,
                }
            }
            '<' => {
                let end = (i + 1..s.len()).find(|j| matches!(s[*j], '>' | ' ' | '\n' | '<'))?;
                let url: String = s[i + 1..end].iter().collect();
                if s[end] != '>' || !(url.starts_with("https://") || url.starts_with("http://")) {
                    return None;
                }
                self.push(json!({"type": "inlineCard", "attrs": {"url": url}}), marks);
                Some(end + 1 - i)
            }
            c @ ('*' | '_' | '~') => {
                let run = run_len(s, i);
                let after = s.get(i + run).copied()?;
                if after.is_whitespace() || (c == '_' && i > 0 && s[i - 1].is_alphanumeric()) {
                    return None;
                }
                let sizes: &[usize] = match (c, run) {
                    ('~', 2) => &[2],
                    ('~', _) => return None,
                    (_, 1) => &[1],
                    (_, 2) => &[2],
                    (_, 3) => &[3, 2, 1],
                    _ => return None,
                };
                for &n in sizes {
                    if let Some(end) = closer(s, i + n, c, n) {
                        let add = match (c, n) {
                            ('~', _) => vec![json!({"type": "strike"})],
                            (_, 1) => vec![json!({"type": "em"})],
                            (_, 2) => vec![json!({"type": "strong"})],
                            _ => vec![json!({"type": "strong"}), json!({"type": "em"})],
                        };
                        self.nested(&s[i + n..end], marks, add, depth);
                        return Some(end + n - i);
                    }
                }
                None
            }
            _ => None,
        }
    }
}

fn link(url: &str) -> Value {
    json!({"type": "link", "attrs": {"href": url}})
}

fn starts(s: &[char], i: usize, what: &str) -> bool {
    what.chars().enumerate().all(|(k, c)| s.get(i + k) == Some(&c))
}

fn run_len(s: &[char], i: usize) -> usize {
    s[i..].iter().take_while(|c| **c == s[i]).count()
}

/// End (exclusive) of the code span that starts at `i`.
fn code_end(s: &[char], i: usize) -> Option<usize> {
    let run = run_len(s, i);
    let mut j = i + run;
    while j < s.len() {
        if s[j] == '`' {
            let r = run_len(s, j);
            if r == run {
                return Some(j + r);
            }
            j += r;
        } else {
            j += 1;
        }
    }
    None
}

/// Skip things whose content must not be searched for closing marks.
fn skip_opaque(s: &[char], j: usize) -> Option<usize> {
    match s[j] {
        '\\' => Some(2),
        '`' => Some(code_end(s, j).map_or(run_len(s, j), |e| e - j)),
        '{' if starts(s, j, "{{adf:") => raw_inline(&s[j + 6..]).map(|(_, used)| used + 6),
        _ => None,
    }
}

fn bracket_end(s: &[char], open: usize) -> Option<usize> {
    let (mut depth, mut j) = (0usize, open);
    while j < s.len() {
        if let Some(n) = skip_opaque(s, j) {
            j += n;
            continue;
        }
        match s[j] {
            '[' => depth += 1,
            ']' => {
                depth -= 1;
                if depth == 0 {
                    return Some(j);
                }
            }
            _ => {}
        }
        j += 1;
    }
    None
}

/// Reads `(...)` at `open`. Balanced inner parentheses are allowed in URLs.
fn paren(s: &[char], open: usize) -> Option<(String, usize)> {
    if s.get(open) != Some(&'(') {
        return None;
    }
    let (mut depth, mut j) = (0usize, open);
    while j < s.len() {
        match s[j] {
            '\\' => j += 1,
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return Some((unescape(&s[open + 1..j]), j + 1));
                }
            }
            c if c.is_whitespace() => return None,
            _ => {}
        }
        j += 1;
    }
    None
}

fn unescape(s: &[char]) -> String {
    let mut out = String::new();
    let mut i = 0;
    while i < s.len() {
        if s[i] == '\\' && s.get(i + 1).is_some_and(char::is_ascii_punctuation) {
            i += 1;
        }
        out.push(s[i]);
        i += 1;
    }
    out
}

fn closer(s: &[char], from: usize, c: char, n: usize) -> Option<usize> {
    let mut j = from;
    // While looking for `**`, a single `*...*` may be open inside, and the
    // other way round.
    let mut inner_open = false;
    while j < s.len() {
        if let Some(k) = skip_opaque(s, j) {
            j += k;
            continue;
        }
        if s[j] == '[' {
            if let Some(e) = bracket_end(s, j) {
                j = e + 1;
                continue;
            }
        }
        if s[j] != c {
            j += 1;
            continue;
        }
        let run = run_len(s, j);
        let after = s.get(j + run).copied();
        let can_close = j > from && !s[j - 1].is_whitespace() && !(c == '_' && after.is_some_and(char::is_alphanumeric));
        let can_open = after.is_some_and(|a| !a.is_whitespace());
        if c == '~' || n == 3 {
            if run == n && can_close {
                return Some(j);
            }
        } else if inner_open && can_close {
            let other = 3 - n;
            if run == other {
                inner_open = false;
            } else if run >= 3 {
                return Some(j + other);
            }
        } else if run == n && can_close {
            return Some(j);
        } else if run == 3 - n && can_open {
            inner_open = true;
        } else if run == 3 && can_close {
            return Some(j);
        }
        j += run;
    }
    None
}

/// Reads the JSON of `{{adf:JSON}}`; `s` starts at the JSON.
fn raw_inline(s: &[char]) -> Option<(Value, usize)> {
    let tail: String = s.iter().collect();
    let mut it = serde_json::Deserializer::from_str(&tail).into_iter::<Value>();
    let n = it.next()?.ok()?;
    let used = it.byte_offset();
    if !tail[used..].starts_with("}}") || node::kind(&n).is_empty() {
        return None;
    }
    Some((n, tail[..used].chars().count() + 2))
}

fn span_marks(spec: &str) -> Option<Vec<Value>> {
    let mut out = Vec::new();
    for word in spec.split_whitespace() {
        out.push(match word.split_once('=') {
            Some(("color", v)) => json!({"type": "textColor", "attrs": {"color": hex(v)?}}),
            Some(("bg", v)) => json!({"type": "backgroundColor", "attrs": {"color": hex(v)?}}),
            Some(_) => return None,
            None => match word {
                "bold" => json!({"type": "strong"}),
                "italic" => json!({"type": "em"}),
                "strike" => json!({"type": "strike"}),
                "underline" => json!({"type": "underline"}),
                "sub" | "sup" => json!({"type": "subsup", "attrs": {"type": word}}),
                _ => return None,
            },
        });
    }
    (!out.is_empty()).then_some(out)
}

fn hex(v: &str) -> Option<String> {
    if color::is_hex(v) {
        Some(v.to_ascii_lowercase())
    } else {
        color::hex_for(v).map(str::to_string)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Compact form: `bold,italic:text`.
    fn show(s: &str) -> Vec<String> {
        parse(s)
            .iter()
            .map(|n| {
                let ms: Vec<&str> = node::marks(n).iter().map(node::kind).collect();
                match n["text"].as_str() {
                    Some(t) if ms.is_empty() => t.to_string(),
                    Some(t) => format!("{}:{t}", ms.join(",")),
                    None => format!("<{}>", node::kind(n)),
                }
            })
            .collect()
    }

    #[test]
    fn common_markdown() {
        assert_eq!(show("a **b** *c* _d_ ~~e~~ `f`"), ["a ", "strong:b", " ", "em:c", " ", "em:d", " ", "strike:e", " ", "code:f"]);
        assert_eq!(show("***x***"), ["strong,em:x"]);
        assert_eq!(show("**a *b***"), ["strong:a ", "strong,em:b"]);
        assert_eq!(show("***a* b**"), ["strong,em:a", "strong: b"]);
        assert_eq!(show("*a **b** c*"), ["em:a ", "em,strong:b", "em: c"]);
        assert_eq!(show("~~**x**~~"), ["strike,strong:x"]);
    }

    #[test]
    fn plain_text_stays_plain() {
        for s in ["snake_case_name", "2 * 3 * 4", "a ~ b", "x[0] = y", "List<String>", "5 < 6 > 4", "**open", "{not adf}", "a@b.com", "~~~"] {
            assert_eq!(show(s), [s], "{s}");
        }
        assert_eq!(show(r"\*not italic\*"), ["*not italic*"]);
    }

    #[test]
    fn adf_extras() {
        let n = &parse("[old limit]{bold strike color=red}")[0];
        assert_eq!(n["text"], "old limit");
        assert_eq!(node::marks(n)[2]["attrs"]["color"], "#ff5630");
        assert_eq!(parse("@[Ann Lee](5b10:ab)")[0]["attrs"], json!({"id": "5b10:ab", "text": "@Ann Lee"}));
        assert_eq!(parse("<https://x.io/a>")[0]["type"], "inlineCard");
        assert_eq!(parse(r#"{{adf:{"type":"status","attrs":{"text":"}}"}}}}"#)[0]["attrs"]["text"], "}}");
        assert_eq!(parse("[a](https://x.io/f(1))")[0]["marks"][0]["attrs"]["href"], "https://x.io/f(1)");
        assert_eq!(show("one\\\ntwo"), ["one", "<hardBreak>", "two"]);
        assert_eq!(show("one\ntwo"), ["one two"]);
    }
}
