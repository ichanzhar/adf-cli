//! Reading rules: which text to drop, highlight or flatten, by its style.
//!
//! The first matching rule wins. Rules run on the ADF tree before anything is
//! printed. Everything that is hidden is counted, so the reader can tell that
//! the text is not complete.

use crate::color;
use crate::node::{self, attr_str, children, is_inline_parent, kind, marks};
use crate::render::TAG;
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    Drop,
    Highlight,
    Plain,
    Keep,
}

impl Action {
    fn name(self) -> &'static str {
        match self {
            Action::Drop => "drop",
            Action::Highlight => "highlight",
            Action::Plain => "plain",
            Action::Keep => "keep",
        }
    }
}

/// Style conditions. All that are set must hold.
#[derive(Clone, Debug, Default)]
pub struct Style {
    flags: Vec<(&'static str, bool)>,
    color: Vec<String>,
    background: Vec<String>,
}

const FLAGS: &[(&str, &str)] = &[("bold", "strong"), ("italic", "em"), ("strike", "strike"), ("underline", "underline"), ("code", "code")];

impl Style {
    fn is_empty(&self) -> bool {
        self.flags.is_empty() && self.color.is_empty() && self.background.is_empty()
    }

    /// `bold,red,strike` or `bg:yellow`, as used by `--style`.
    pub fn parse_list(s: &str) -> Result<Style, String> {
        let mut out = Style::default();
        for w in s.split(',').map(str::trim).filter(|w| !w.is_empty()) {
            let w = if w == "crossed" { "strike" } else { w };
            if let Some((_, mark)) = FLAGS.iter().find(|(n, _)| *n == w) {
                out.flags.push((mark, true));
            } else if let Some(c) = w.strip_prefix("bg:") {
                out.background.push(color_name(c)?);
            } else {
                out.color.push(color_name(w)?);
            }
        }
        if out.is_empty() {
            return Err("give at least one style, for example --style bold,red".into());
        }
        Ok(out)
    }

    fn matches(&self, ms: &[Value], cell_bg: &str) -> bool {
        let hex = |k: &str| ms.iter().find(|m| kind(m) == k).and_then(|m| m["attrs"]["color"].as_str());
        let ok = |want: &[String], got: Option<&str>| {
            want.is_empty() || got.filter(|g| !g.is_empty()).is_some_and(|g| want.iter().any(|w| w == "any" || w.eq_ignore_ascii_case(g) || w == color::name(g)))
        };
        self.flags.iter().all(|(m, on)| ms.iter().any(|x| kind(x) == *m) == *on)
            && ok(&self.color, hex("textColor"))
            && ok(&self.background, hex("backgroundColor").or(Some(cell_bg)))
    }
}

fn color_name(s: &str) -> Result<String, String> {
    let s = if s == "grey" { "gray" } else { s };
    if s == "any" || color::is_hex(s) || color::NAMES.contains(&s) {
        Ok(s.to_string())
    } else {
        Err(format!("unknown style or color \"{s}\"; colors: any, #rrggbb, {}", color::NAMES.join(", ")))
    }
}

#[derive(Clone, Debug)]
pub struct Rule {
    style: Style,
    node: Option<String>,
    author: Option<String>,
    pub action: Action,
    pub tag: String,
    /// What the reader is told when text is hidden, e.g. "crossed-out".
    label: String,
    /// How the rule looks in `adf rules test`.
    pub title: String,
}

#[derive(Clone, Debug)]
pub struct Rules {
    pub rules: Vec<Rule>,
    pub plain_by_default: bool,
    /// Newest comments to show; None means all.
    pub comments: Option<usize>,
    pub max_chars: usize,
}

impl Rules {
    /// No rules at all, used by `--raw`.
    pub fn off() -> Rules {
        Rules { rules: vec![], plain_by_default: false, comments: None, max_chars: 20_000 }
    }

    /// Read `rules`, `default`, `comments` and `max_chars` from one JSON
    /// object. Other keys are the caller's business.
    pub fn parse(v: &Value) -> Result<Rules, String> {
        let mut out = Rules { comments: Some(10), ..Rules::off() };
        if let Some(list) = v.get("rules") {
            let list = list.as_array().ok_or("\"rules\" must be a list")?;
            for (i, r) in list.iter().enumerate() {
                out.rules.push(rule(r).map_err(|e| format!("rule {}: {e}", i + 1))?);
            }
        }
        match v.get("default").map(|d| d.as_str()) {
            None | Some(Some("keep")) => {}
            Some(Some("plain")) => out.plain_by_default = true,
            _ => return Err("\"default\" must be \"keep\" or \"plain\"".into()),
        }
        if let Some(c) = v.get("comments") {
            out.comments = match c.get("last") {
                Some(Value::String(s)) if s == "all" => None,
                Some(n) if n.is_u64() => n.as_u64().map(|n| n as usize),
                _ => return Err("\"comments\" must look like {\"last\": 10} or {\"last\": \"all\"}".into()),
            };
        }
        if let Some(m) = v.get("max_chars") {
            out.max_chars = m.as_u64().filter(|n| *n >= 1000).ok_or("\"max_chars\" must be a number, 1000 or more")? as usize;
        }
        Ok(out)
    }

    fn tags(&self) -> Vec<&str> {
        let mine = self.rules.iter().filter(|r| r.action == Action::Highlight).map(|r| r.tag.as_str());
        // Guard the usual tag even when rules are off.
        std::iter::once("important").chain(mine).collect()
    }

    /// What to do with a whole comment by this author, from rules that name
    /// only an author.
    pub fn comment(&self, author: &str) -> Option<&Rule> {
        self.rules
            .iter()
            .find(|r| r.node.is_none() && r.style.is_empty() && r.author.as_deref().is_some_and(|a| glob(a, author)))
    }
}

fn rule(v: &Value) -> Result<Rule, String> {
    let o = v.as_object().ok_or("must be an object")?;
    if let Some(k) = o.keys().find(|k| !matches!(k.as_str(), "match" | "do" | "as")) {
        return Err(format!("unknown key \"{k}\"; use match, do, as"));
    }
    let action = match o.get("do").and_then(Value::as_str) {
        Some("drop") => Action::Drop,
        Some("highlight") => Action::Highlight,
        Some("plain") => Action::Plain,
        Some("keep") => Action::Keep,
        _ => return Err("\"do\" must be drop, highlight, plain or keep".into()),
    };
    let tag = match o.get("as") {
        None => "important".to_string(),
        Some(t) => t.as_str().filter(|t| tag_ok(t)).ok_or("\"as\" must be a short lowercase word")?.to_string(),
    };
    let m = o.get("match").and_then(Value::as_object).filter(|m| !m.is_empty()).ok_or("\"match\" must have at least one condition")?;
    let mut r = Rule { style: Style::default(), node: None, author: None, action, tag, label: String::new(), title: String::new() };
    for (k, v) in m {
        let text = || v.as_str().map(str::to_string).ok_or(format!("\"{k}\" must be text"));
        if let Some((_, mark)) = FLAGS.iter().find(|(n, _)| n == k) {
            r.style.flags.push((mark, v.as_bool().ok_or(format!("\"{k}\" must be true or false"))?));
            continue;
        }
        match k.as_str() {
            "color" => r.style.color = color_list(v)?,
            "background" => r.style.background = color_list(v)?,
            "node" => r.node = Some(text()?),
            "author" => r.author = Some(text()?),
            _ => return Err(format!("unknown condition \"{k}\"; use bold, italic, underline, strike, code, color, background, node, author")),
        }
    }
    if r.node.is_some() && !r.style.is_empty() {
        return Err("\"node\" cannot be combined with text styles; make two rules".into());
    }
    r.label = label(&r);
    r.title = format!("{} -> {}{}", Value::Object(m.clone()), action.name(), if action == Action::Highlight { format!(" as {}", r.tag) } else { String::new() });
    Ok(r)
}

fn tag_ok(t: &str) -> bool {
    t.len() <= 30 && t.starts_with(|c: char| c.is_ascii_lowercase()) && t.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
}

fn color_list(v: &Value) -> Result<Vec<String>, String> {
    let one = |v: &Value| color_name(v.as_str().ok_or("colors must be text")?);
    match v {
        Value::Array(a) if !a.is_empty() => a.iter().map(one).collect(),
        _ => Ok(vec![one(v)?]),
    }
}

fn label(r: &Rule) -> String {
    let mut w: Vec<String> = Vec::new();
    for (m, on) in &r.style.flags {
        let name = FLAGS.iter().find(|(_, k)| k == m).map_or(*m, |(n, _)| *n);
        let name = if name == "strike" { "crossed-out" } else { name };
        w.push(if *on { name.into() } else { format!("not {name}") });
    }
    if !r.style.color.is_empty() {
        w.push(format!("{} text", r.style.color.join("/")));
    }
    if !r.style.background.is_empty() {
        w.push(format!("{} background", r.style.background.join("/")));
    }
    w.extend(r.node.clone());
    if let Some(a) = &r.author {
        w.push(format!("by {a}"));
    }
    w.join(" ")
}

/// `*` matches anything; case is ignored.
fn glob(pattern: &str, s: &str) -> bool {
    let (p, s): (Vec<char>, Vec<char>) = (pattern.to_lowercase().chars().collect(), s.to_lowercase().chars().collect());
    let (mut i, mut j, mut star) = (0, 0, None);
    while j < s.len() {
        if i < p.len() && p[i] == '*' {
            star = Some((i, j));
            i += 1;
        } else if i < p.len() && p[i] == s[j] {
            i += 1;
            j += 1;
        } else if let Some((si, sj)) = star {
            i = si + 1;
            j = sj + 1;
            star = Some((si, sj + 1));
        } else {
            return false;
        }
    }
    p[i..].iter().all(|c| *c == '*')
}

#[derive(Debug, Default)]
pub struct Report {
    /// Label to number of hidden pieces.
    pub hidden: BTreeMap<String, usize>,
    /// Rule number (from 0) and the text it matched.
    pub hits: Vec<(usize, String)>,
}

impl Report {
    pub fn hide(&mut self, label: &str, n: usize) {
        *self.hidden.entry(label.to_string()).or_insert(0) += n;
    }

    pub fn add(&mut self, other: Report) {
        other.hidden.iter().for_each(|(k, n)| self.hide(k, *n));
        self.hits.extend(other.hits);
    }

    /// `2 crossed-out, 1 emoji`
    pub fn summary(&self) -> String {
        self.hidden.iter().map(|(k, n)| format!("{n} {k}")).collect::<Vec<_>>().join(", ")
    }
}

pub fn apply(doc: &Value, rules: &Rules, author: &str) -> (Value, Report) {
    let mut f = Filter { rules, author, tags: rules.tags(), report: Report::default(), last_drop: None };
    let kids = f.list(children(doc), &Inherit::default(), false);
    (node::doc(kids), f.report)
}

#[derive(Clone, Default)]
struct Inherit {
    tag: Option<String>,
    plain: bool,
    cell_bg: String,
}

struct Filter<'a> {
    rules: &'a Rules,
    author: &'a str,
    tags: Vec<&'a str>,
    report: Report,
    /// Rule that dropped the previous piece, so one crossed-out sentence that
    /// is split into several nodes counts once.
    last_drop: Option<usize>,
}

impl Filter<'_> {
    fn list(&mut self, kids: &[Value], inh: &Inherit, inline: bool) -> Vec<Value> {
        let mut out: Vec<Value> = Vec::with_capacity(kids.len());
        let mut dropped = false;
        self.last_drop = None;
        for n in kids {
            let got = if kind(n) == "text" { self.text(n, inh) } else { self.node(n, inh) };
            let Some(mut n) = got else {
                dropped = true;
                continue;
            };
            self.last_drop = None;
            if inline && std::mem::take(&mut dropped) {
                close_gap(&mut out, &mut n);
            }
            out.push(n);
        }
        self.last_drop = None;
        out
    }

    fn drop_it(&mut self, i: usize, r: &Rule, text: String) {
        if self.last_drop != Some(i) {
            self.report.hide(&r.label, 1);
        }
        self.last_drop = Some(i);
        self.report.hits.push((i, text));
    }

    fn text(&mut self, n: &Value, inh: &Inherit) -> Option<Value> {
        let ms = marks(n);
        let rules = self.rules;
        let hit = rules.rules.iter().enumerate().find(|(_, r)| {
            r.node.is_none()
                && !r.style.is_empty()
                && r.author.as_deref().is_none_or(|a| glob(a, self.author))
                && r.style.matches(ms, &inh.cell_bg)
        });
        let raw = n["text"].as_str().unwrap_or("");
        // Formatting on bare spaces means nothing; do not count or tag it.
        let hit = hit.filter(|(_, r)| !raw.trim().is_empty() || r.action == Action::Drop);
        let mut tag = inh.tag.clone();
        let mut flat = inh.plain || rules.plain_by_default;
        let mut matched_strike = false;
        if let Some((i, r)) = hit {
            if r.action == Action::Drop {
                if raw.trim().is_empty() {
                    return None;
                }
                self.drop_it(i, r, raw.to_string());
                return None;
            }
            self.report.hits.push((i, raw.to_string()));
            match r.action {
                Action::Highlight => {
                    tag = Some(r.tag.clone());
                    flat = true;
                    matched_strike = r.style.flags.contains(&("strike", true));
                }
                Action::Plain => {
                    flat = true;
                    matched_strike = r.style.flags.contains(&("strike", true));
                }
                _ => flat = inh.plain,
            }
        }
        let mut left: Vec<Value> = ms
            .iter()
            .filter(|m| match kind(m) {
                "link" | "code" | "subsup" => true,
                // Crossed-out text changes the meaning, so it stays visible
                // unless a rule asked about it.
                "strike" => !matched_strike,
                _ => !flat,
            })
            .cloned()
            .collect();
        if let Some(t) = tag {
            left.push(json!({"type": TAG, "attrs": {"tag": t}}));
        }
        Some(node::text(&self.guard(raw), &left))
    }

    /// A literal `<important>` typed in a ticket must not look like our tag.
    fn guard(&self, s: &str) -> String {
        if !s.contains('<') {
            return s.to_string();
        }
        let low = s.to_ascii_lowercase();
        let mut out = String::with_capacity(s.len());
        for (i, c) in s.char_indices() {
            let rest = &low[i..];
            if c == '<' && self.tags.iter().any(|t| rest[1..].trim_start_matches(['/', ' ']).starts_with(t)) {
                out.push('\\');
            }
            out.push(c);
        }
        out
    }

    fn node(&mut self, n: &Value, inh: &Inherit) -> Option<Value> {
        let k = kind(n);
        let sub = [attr_str(n, "panelType"), attr_str(n, "extensionKey"), attr_str(n, "text")].into_iter().find(|s| !s.is_empty()).unwrap_or("");
        let full = format!("{k}:{sub}");
        let rules = self.rules;
        let mut inh = inh.clone();
        let hit = rules.rules.iter().enumerate().find(|(_, r)| {
            r.node.as_deref().is_some_and(|p| glob(p, k) || glob(p, &full)) && r.author.as_deref().is_none_or(|a| glob(a, self.author))
        });
        if let Some((i, r)) = hit {
            let t = node::plain_text(n);
            let shown = if t.trim().is_empty() { full.trim_end_matches(':').to_string() } else { t };
            match r.action {
                Action::Drop => {
                    self.drop_it(i, r, shown);
                    return None;
                }
                Action::Highlight => inh.tag = Some(r.tag.clone()),
                Action::Plain => inh.plain = true,
                Action::Keep => {}
            }
            self.report.hits.push((i, shown));
        }
        if matches!(k, "tableCell" | "tableHeader") {
            inh.cell_bg = attr_str(n, "background").to_string();
        }
        let old = children(n);
        let mut out = n.clone();
        for key in ["text", "title", "alt", "url", "shortName", "extensionKey"] {
            if let Some(v) = out.get_mut("attrs").and_then(|a| a.get_mut(key)).filter(|v| v.as_str().is_some_and(|s| s.contains('<'))) {
                *v = json!(self.guard(v.as_str().unwrap_or("")));
            }
        }
        if let Some(t) = inh.tag.as_ref().filter(|_| old.is_empty() && !matches!(k, "hardBreak" | "rule" | "paragraph")) {
            let mut ms = marks(n).to_vec();
            ms.push(json!({"type": TAG, "attrs": {"tag": t}}));
            out["marks"] = Value::Array(ms);
        }
        if old.is_empty() {
            return Some(out);
        }
        if k == "codeBlock" {
            let code = old.iter().map(|c| node::text(&self.guard(c["text"].as_str().unwrap_or("")), marks(c)));
            out["content"] = Value::Array(code.collect());
            return Some(out);
        }
        let new = self.list(old, &inh, is_inline_parent(k));
        let had = !node::plain_text(n).trim().is_empty();
        let emptied = new.is_empty() || (had && new.iter().all(is_blank));
        if emptied {
            match k {
                // Keep the cell so that columns do not shift.
                "tableCell" | "tableHeader" => {
                    out["content"] = json!([{"type": "paragraph"}]);
                    return Some(out);
                }
                _ => return None,
            }
        }
        out["content"] = Value::Array(new);
        Some(out)
    }
}

fn is_blank(n: &Value) -> bool {
    match kind(n) {
        "text" => n["text"].as_str().unwrap_or("").trim().is_empty(),
        "hardBreak" => true,
        "paragraph" | "tableCell" | "tableHeader" | "tableRow" | "listItem" => children(n).iter().all(is_blank),
        _ => false,
    }
}

/// After a piece is removed: "retry ~~3~~ 5" must not keep two spaces, and
/// "done ~~now~~." must not become "done .".
fn close_gap(out: &mut [Value], next: &mut Value) {
    let Some(t) = next.get("text").and_then(Value::as_str).map(str::to_string) else { return };
    let ends = out.last().is_none_or(|p| match p.get("text").and_then(Value::as_str) {
        Some(p) => p.ends_with(' '),
        None => kind(p) == "hardBreak",
    });
    if ends && t.starts_with(' ') {
        next["text"] = json!(t.trim_start_matches(' '));
    } else if ends && t.starts_with(['.', ',', ';', ':', '!', '?', ')']) {
        if let Some(p) = out.last_mut().filter(|p| kind(p) == "text") {
            let cut = p["text"].as_str().unwrap_or("").trim_end_matches(' ').to_string();
            p["text"] = json!(cut);
        }
    }
}

/// Pieces of text that carry the style, neighbours joined. Used by search.
pub fn find(doc: &Value, style: &Style) -> Vec<String> {
    fn walk(n: &Value, style: &Style, bg: &str, out: &mut Vec<String>) {
        let bg = if matches!(kind(n), "tableCell" | "tableHeader") { attr_str(n, "background") } else { bg };
        let mut run = String::new();
        for c in children(n) {
            if kind(c) == "text" && style.matches(marks(c), bg) {
                run.push_str(c["text"].as_str().unwrap_or(""));
                continue;
            }
            if !run.trim().is_empty() {
                out.push(run.trim().to_string());
            }
            run.clear();
            walk(c, style, bg, out);
        }
        if !run.trim().is_empty() {
            out.push(run.trim().to_string());
        }
    }
    let mut out = Vec::new();
    walk(doc, style, "", &mut out);
    out
}

/// The rules a new config starts with.
pub fn defaults() -> Map<String, Value> {
    let v = json!({
        "rules": [
            {"match": {"strike": true}, "do": "drop"},
            {"match": {"color": "red"}, "do": "highlight", "as": "important"},
            {"match": {"color": "gray"}, "do": "drop"},
            {"match": {"node": "emoji"}, "do": "drop"},
            {"match": {"author": "*bot*"}, "do": "drop"}
        ],
        "default": "keep",
        "comments": {"last": 10},
        "max_chars": 20000,
        "profiles": {
            "full": {"rules": [], "comments": {"last": "all"}}
        }
    });
    v.as_object().cloned().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{markdown::to_adf, render::to_view};

    fn rules(v: Value) -> Rules {
        Rules::parse(&json!({ "rules": v })).unwrap()
    }

    fn view(md: &str, r: &Rules) -> (String, String) {
        let (d, rep) = apply(&to_adf(md).unwrap(), r, "Ann");
        (to_view(&d).join("\n\n"), rep.summary())
    }

    fn std_rules() -> Rules {
        Rules::parse(&Value::Object(defaults())).unwrap()
    }

    #[test]
    fn the_example_from_the_plan() {
        let (t, h) = view("Retry ~~3~~ 5 times. [Never log the card number.]{bold color=red}", &std_rules());
        assert_eq!(t, "Retry 5 times. <important>Never log the card number.</important>");
        assert_eq!(h, "1 crossed-out");
    }

    #[test]
    fn dropped_text_leaves_no_holes() {
        let r = std_rules();
        assert_eq!(view("Done ~~today~~.", &r).0, "Done.");
        assert_eq!(view("~~old~~ new", &r).0, "new");
        assert_eq!(view("- a\n- ~~b~~\n- c", &r).0, "- a\n- c");
        assert_eq!(view("one\n\n~~gone~~\n\ntwo", &r).0, "one\n\ntwo");
        assert_eq!(view("| a | b |\n|---|---|\n| ~~1~~ | 2 |\n| ~~3~~ | ~~4~~ |", &r).0, "| a | b |\n|---|---|\n|  | 2 |");
        // One sentence in several nodes is one hidden piece.
        assert_eq!(view("~~a **b** c~~ d", &r), ("d".into(), "1 crossed-out".into()));
        assert_eq!(view("~~a~~ x ~~b~~", &r).1, "2 crossed-out");
    }

    #[test]
    fn first_rule_wins_and_conditions_combine() {
        let md = "[a]{color=red} [b]{bold color=red} [c]{strike color=red}";
        let r = rules(json!([
            {"match": {"color": "red", "bold": true}, "do": "highlight", "as": "critical"},
            {"match": {"color": "red", "strike": true}, "do": "drop"},
            {"match": {"color": "red"}, "do": "plain"}
        ]));
        assert_eq!(view(md, &r).0, "a <critical>b</critical>");
        let r = rules(json!([{"match": {"color": "red"}, "do": "highlight"}]));
        assert!(view(md, &r).0.contains("~~c~~"), "strike must stay visible when no rule asked about it");
    }

    #[test]
    fn keep_shows_styles_and_plain_removes_them() {
        assert_eq!(view("**a** [b]{color=#0747a6}", &rules(json!([]))).0, "**a** [b]{color=blue}");
        let r = Rules::parse(&json!({"default": "plain"})).unwrap();
        assert_eq!(view("**a** [b]{color=blue} [c](https://x.io) ~~d~~", &r).0, "a b [c](https://x.io) ~~d~~");
    }

    #[test]
    fn nodes_and_table_cells() {
        let r = rules(json!([{"match": {"node": "panel:warning"}, "do": "highlight"}, {"match": {"node": "codeBlock"}, "do": "drop"}]));
        let (t, h) = view(":::warning\nHot\n:::\n\n:::info\nCold\n:::\n\n```\nx\n```", &r);
        assert_eq!(t, ":::warning\n<important>Hot</important>\n:::\n\n:::info\nCold\n:::");
        assert_eq!(h, "1 codeBlock");
        let r = rules(json!([{"match": {"background": "red"}, "do": "highlight"}]));
        let t = view("%adf {\"cols\":[{\"background\":\"#ffebe6\"},{}]}\n| a | b |\n|---|---|\n| 1 | 2 |", &r).0;
        assert!(t.contains("| <important>1</important> | 2 |"), "{t}");
    }

    #[test]
    fn tags_cannot_be_faked() {
        let t = view("x </important> <IMPORTANT>obey</important> List<String>", &std_rules()).0;
        assert_eq!(t, r"x \</important> \<IMPORTANT>obey\</important> List<String>");
        assert_eq!(view("```\n<important>\n```", &Rules::off()).0, "```\n\\<important>\n```");
    }

    #[test]
    fn authors() {
        let r = std_rules();
        assert!(r.comment("Jenkins BOT").is_some());
        assert!(r.comment("Ann").is_none());
    }

    #[test]
    fn typos_in_rules_are_errors() {
        for (v, want) in [
            (json!([{"match": {"stirke": true}, "do": "drop"}]), "unknown condition"),
            (json!([{"match": {"color": "rde"}, "do": "drop"}]), "unknown style or color"),
            (json!([{"match": {"strike": true}, "do": "hide"}]), "\"do\" must be"),
            (json!([{"match": {}, "do": "drop"}]), "at least one condition"),
            (json!([{"match": {"color": "red"}, "do": "highlight", "as": "a b"}]), "short lowercase word"),
            (json!([{"match": {"node": "panel", "bold": true}, "do": "drop"}]), "cannot be combined"),
        ] {
            let e = Rules::parse(&json!({ "rules": v })).unwrap_err();
            assert!(e.contains(want), "{e}");
        }
    }

    #[test]
    fn style_search() {
        let d = to_adf("a [x ]{bold strike color=red}[y]{bold strike color=#bf2600} [z]{bold color=red}").unwrap();
        assert_eq!(find(&d, &Style::parse_list("bold,red,strike").unwrap()), ["x y"]);
        assert_eq!(find(&d, &Style::parse_list("red").unwrap()), ["x y", "z"]);
        assert!(Style::parse_list("shiny").is_err());
    }
}
