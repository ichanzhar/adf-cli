//! `adf read ...`

use crate::api;
use crate::args::Args;
use crate::config::{effective, Config};
use crate::error::{usage, Res};
use crate::file::Doc;
use crate::http::Client;
use crate::output::{when, Page};
use crate::vault::fingerprint;
use adf_core::node::{self, kind};
use adf_core::rules::{self, Action, Report, Rules, Style};
use adf_core::{render, rules::apply};
use serde_json::{json, Value};

const COMMON: &[&str] = &["raw", "json", "adf", "profile", "part"];

struct Ctx<'a> {
    c: Client,
    rules: Rules,
    args: &'a Args,
}

pub fn run(args: &Args) -> Res<()> {
    let cfg = Config::load()?;
    let rules = if args.on("raw") { Rules::off() } else { effective(&cfg, args.get("profile"))?.rules };
    let x = Ctx { c: Client::new(cfg), rules, args };
    let words: Vec<&str> = args.words[1..].iter().map(String::as_str).collect();
    let extra = |more: &[&str]| args.allow(&[COMMON, more].concat());
    match words[..] {
        ["issue", key] => {
            extra(&["comments", "fields", "out", "force"])?;
            x.issue(&api::issue_key(key, x.c.site())?)
        }
        ["comment", key, id] => {
            extra(&["out", "force"])?;
            x.comment(&api::issue_key(key, x.c.site())?, &api::numeric_id(id, x.c.site(), "comment")?)
        }
        ["search", jql] => {
            args.allow(&["limit", "style", "json", "part"])?;
            x.search(jql)
        }
        ["page", id] => {
            extra(&["out", "force"])?;
            x.page(&api::numeric_id(id, x.c.site(), "page")?)
        }
        ["search", ..] => usage("put the JQL in quotes: adf read search \"project = PAY\""),
        _ => usage("use: adf read issue KEY | comment KEY ID | search \"JQL\" | page ID"),
    }
}

pub fn empty_doc() -> Value {
    node::doc(vec![])
}

/// A description can be missing; treat that as an empty document.
pub fn body_or_empty(v: &Value) -> Value {
    if kind(v) == "doc" { v.clone() } else { empty_doc() }
}

pub fn print_json(v: &Value) {
    println!("{}", serde_json::to_string_pretty(v).unwrap_or_default());
}

pub fn author(c: &Value) -> &str {
    c["author"]["displayName"].as_str().unwrap_or("unknown")
}

/// Fingerprint of a body, kept in the edit file to notice later changes.
pub fn base_of(doc: &Value) -> String {
    fingerprint(&node::normalize(doc).to_string())
}

pub fn save_edit(args: &Args, path: &str, head: Vec<(&str, String)>, doc: &Value) -> Res<()> {
    let body = render::to_edit(doc);
    let raw = body.lines().filter(|l| l.trim_start_matches([' ', '>', '-']).starts_with("```adf")).count();
    let d = Doc { head: head.into_iter().map(|(k, v)| (k.to_string(), v)).collect(), body };
    d.save(path, args.on("force"))?;
    let note = if raw > 0 { format!(", {raw} parts kept as raw ADF") } else { String::new() };
    println!("saved {path}: full text, no rules applied{note}");
    Ok(())
}

/// Render a comment under the rules. None when a rule hides it completely.
pub fn view_comment(c: &Value, rules: &Rules, report: &mut Report) -> Option<Vec<String>> {
    let who = author(c);
    let hit = rules.comment(who);
    if hit.is_some_and(|r| r.action == Action::Drop) {
        report.hide(&format!("comment by {who}"), 1);
        return None;
    }
    let mut mine = rules.clone();
    mine.plain_by_default |= hit.is_some_and(|r| r.action == Action::Plain);
    let (d, rep) = apply(&body_or_empty(&c["body"]), &mine, who);
    report.add(rep);
    let mut out = render::to_view(&d);
    if out.is_empty() {
        out.push("(empty)".into());
    }
    if let Some(r) = hit.filter(|r| r.action == Action::Highlight) {
        out.insert(0, format!("<{}>", r.tag));
        out.push(format!("</{}>", r.tag));
    }
    Some(out)
}

pub fn comment_title(c: &Value) -> String {
    let mut s = format!("{}, {} (id {})", author(c), when(c["created"].as_str().unwrap_or("")), c["id"].as_str().unwrap_or("?"));
    if c["jsdPublic"] == false {
        s.push_str(" [internal]");
    }
    if let Some(v) = c["visibility"]["value"].as_str() {
        s.push_str(&format!(" [visible only to {v}]"));
    }
    s
}

fn name(v: &Value) -> &str {
    v["displayName"].as_str().or(v["name"].as_str()).unwrap_or("-")
}

fn issue_line(i: &Value) -> String {
    let f = &i["fields"];
    format!("{} | {} | {} | {} | {}", i["key"].as_str().unwrap_or("?"), name(&f["issuetype"]), name(&f["status"]), name(&f["assignee"]), f["summary"].as_str().unwrap_or(""))
}

fn facts(i: &Value) -> String {
    let f = &i["fields"];
    let day = |k: &str| f[k].as_str().and_then(|s| s.get(..10)).unwrap_or("-");
    let mut out = vec![
        format!("# {}: {}", i["key"].as_str().unwrap_or("?"), f["summary"].as_str().unwrap_or("")),
        format!(
            "{} | {} | priority {} | assignee {} | reporter {} | created {} | updated {}",
            name(&f["issuetype"]), name(&f["status"]), name(&f["priority"]), name(&f["assignee"]), name(&f["reporter"]), day("created"), day("updated")
        ),
    ];
    let list = |k: &str| f[k].as_array().cloned().unwrap_or_default();
    let mut add = |label: &str, items: Vec<String>| {
        if !items.is_empty() {
            out.push(format!("{label}: {}", items.join("; ")));
        }
    };
    add("labels", list("labels").iter().filter_map(|l| l.as_str().map(str::to_string)).collect());
    add("due", f["duedate"].as_str().map(str::to_string).into_iter().collect());
    let short = |i: &Value| format!("{} ({}) {}", i["key"].as_str().unwrap_or("?"), name(&i["fields"]["status"]), i["fields"]["summary"].as_str().unwrap_or(""));
    add("parent", f["parent"].is_object().then(|| short(&f["parent"])).into_iter().collect());
    add("subtasks", list("subtasks").iter().map(short).collect());
    add(
        "links",
        list("issuelinks")
            .iter()
            .map(|l| {
                let (dir, other) = if l["outwardIssue"].is_object() { ("outward", &l["outwardIssue"]) } else { ("inward", &l["inwardIssue"]) };
                format!("{} {}", l["type"][dir].as_str().unwrap_or("linked to"), short(other))
            })
            .collect(),
    );
    add("attachments", list("attachment").iter().filter_map(|a| a["filename"].as_str().map(str::to_string)).collect());
    out.join("\n")
}

impl Ctx<'_> {
    fn render(&self, doc: &Value, report: &mut Report) -> Vec<String> {
        let (d, rep) = apply(doc, &self.rules, "");
        report.add(rep);
        render::to_view(&d)
    }

    fn print(&self, source: String, chunks: Vec<String>, report: Report, notes: Vec<String>) -> Res<()> {
        Page { source, chunks, report, notes, max: self.rules.max_chars, args: self.args }.print()
    }

    fn issue(&self, key: &str) -> Res<()> {
        let extra = self.args.get("fields").unwrap_or("");
        if !extra.bytes().all(|b| b.is_ascii_alphanumeric() || b"_,-".contains(&b)) {
            return usage("--fields takes field ids, for example --fields customfield_10010,fixVersions");
        }
        let i = api::issue(&self.c, key, extra)?;
        let f = &i["fields"];
        let desc = body_or_empty(&f["description"]);
        if let Some(p) = self.args.get("out") {
            let head = vec![("adf", "issue".into()), ("key", key.to_string()), ("summary", f["summary"].as_str().unwrap_or("").into()), ("base", base_of(&desc))];
            return save_edit(self.args, p, head, &desc);
        }
        let last = match self.args.get("comments") {
            None => self.rules.comments,
            Some("all") => None,
            Some(_) => self.args.number("comments")?,
        };
        let (comments, total) = if last == Some(0) { (vec![], 0) } else { api::comments(&self.c, key, last)? };
        if self.args.on("adf") {
            let cs: Vec<Value> = comments.iter().map(|c| json!({"id": c["id"], "author": author(c), "body": c["body"]})).collect();
            print_json(&json!({"description": desc, "comments": cs}));
            return Ok(());
        }
        let mut report = Report::default();
        let mut chunks = vec![facts(&i)];
        for id in extra.split(',').filter(|s| !s.is_empty()) {
            let v = &f[id];
            let text = if kind(v) == "doc" { self.render(v, &mut report).join("\n\n") } else { v.as_str().map_or_else(|| v.to_string(), str::to_string) };
            chunks.push(format!("{id}: {text}"));
        }
        let body = self.render(&desc, &mut report);
        let mut shown = Vec::new();
        for c in &comments {
            if let Some(t) = view_comment(c, &self.rules, &mut report) {
                shown.push((c, t));
            }
        }
        if self.args.on("json") {
            let cs: Vec<Value> = shown
                .iter()
                .map(|(c, t)| json!({"id": c["id"], "author": author(c), "created": c["created"], "internal": c["jsdPublic"] == false, "body": t.join("\n\n")}))
                .collect();
            print_json(&json!({
                "key": key, "url": format!("https://{}/browse/{key}", self.c.site()), "summary": f["summary"], "type": name(&f["issuetype"]),
                "status": name(&f["status"]), "priority": name(&f["priority"]), "assignee": name(&f["assignee"]), "labels": f["labels"],
                "updated": f["updated"], "description": body.join("\n\n"), "comments": cs, "comments_total": total, "hidden": report.hidden,
            }));
            return Ok(());
        }
        chunks.push("## Description".into());
        if body.is_empty() { chunks.push("(empty)".into()) } else { chunks.extend(body) }
        let mut notes = Vec::new();
        if total > 0 {
            chunks.push(format!("## Comments, {} of {total}", comments.len()));
            for (c, t) in shown {
                chunks.push(format!("### {}\n{}", comment_title(c), t[0]));
                chunks.extend(t.into_iter().skip(1));
            }
            if comments.len() < total {
                notes.push(format!("{} older comments not shown. All: {}", total - comments.len(), self.args.again(&["comments", "part"], "--comments all")));
            }
        }
        self.print(format!("jira {key}"), chunks, report, notes)
    }

    fn comment(&self, key: &str, id: &str) -> Res<()> {
        let c = api::comment(&self.c, key, id)?;
        let doc = body_or_empty(&c["body"]);
        if let Some(p) = self.args.get("out") {
            let head = vec![("adf", "comment".into()), ("key", key.to_string()), ("id", id.to_string()), ("base", base_of(&doc))];
            return save_edit(self.args, p, head, &doc);
        }
        if self.args.on("adf") {
            print_json(&doc);
            return Ok(());
        }
        let mut report = Report::default();
        let text = view_comment(&c, &self.rules, &mut report).unwrap_or_default();
        if self.args.on("json") {
            print_json(&json!({"id": id, "author": author(&c), "created": c["created"], "body": text.join("\n\n"), "hidden": report.hidden}));
            return Ok(());
        }
        let mut chunks = vec![comment_title(&c)];
        chunks.extend(text);
        self.print(format!("jira {key} comment {id}"), chunks, report, vec![])
    }

    fn page(&self, id: &str) -> Res<()> {
        let p = api::page(&self.c, id)?;
        let doc = api::page_body(&p)?;
        let (title, version) = (p["title"].as_str().unwrap_or(""), p["version"]["number"].as_u64().unwrap_or(0));
        if let Some(path) = self.args.get("out") {
            let head = vec![("adf", "page".into()), ("id", id.to_string()), ("title", title.into()), ("version", version.to_string()), ("base", base_of(&doc))];
            return save_edit(self.args, path, head, &doc);
        }
        if self.args.on("adf") {
            print_json(&doc);
            return Ok(());
        }
        let mut report = Report::default();
        let body = self.render(&doc, &mut report);
        if self.args.on("json") {
            print_json(&json!({"id": id, "title": title, "version": version, "updated": p["version"]["createdAt"], "body": body.join("\n\n"), "hidden": report.hidden}));
            return Ok(());
        }
        let mut chunks = vec![format!("# {title}\npage {id} | version {version} | updated {}", when(p["version"]["createdAt"].as_str().unwrap_or("-")))];
        chunks.extend(body);
        self.print(format!("confluence page {id}"), chunks, report, vec![])
    }

    fn search(&self, jql: &str) -> Res<()> {
        let limit = self.args.number("limit")?.unwrap_or(20);
        if !(1..=500).contains(&limit) {
            return usage("--limit must be from 1 to 500");
        }
        let style = self.args.get("style").map(Style::parse_list).transpose().or_else(usage)?;
        let mut fields = vec!["summary", "status", "issuetype", "assignee", "updated"];
        if style.is_some() {
            fields.push("description");
        }
        let (issues, more) = api::search(&self.c, jql, limit, &fields)?;
        let mut lines = Vec::new();
        let mut found = Vec::new();
        for i in &issues {
            let mut line = issue_line(i);
            let mut hits = Vec::new();
            if let Some(st) = &style {
                let key = api::issue_key(i["key"].as_str().unwrap_or(""), self.c.site())?;
                for t in rules::find(&body_or_empty(&i["fields"]["description"]), st) {
                    hits.push(json!({"in": "description", "text": t}));
                }
                for c in api::comments(&self.c, &key, None)?.0 {
                    for t in rules::find(&body_or_empty(&c["body"]), st) {
                        hits.push(json!({"in": format!("comment {} by {}", c["id"].as_str().unwrap_or("?"), author(&c)), "text": t}));
                    }
                }
                if hits.is_empty() {
                    continue;
                }
                for h in &hits {
                    line.push_str(&format!("\n  {}: {}", h["in"].as_str().unwrap_or(""), h["text"].as_str().unwrap_or("")));
                }
            }
            lines.push(line);
            let f = &i["fields"];
            let mut v = json!({"key": i["key"], "type": name(&f["issuetype"]), "status": name(&f["status"]), "assignee": name(&f["assignee"]), "updated": f["updated"], "summary": f["summary"]});
            if style.is_some() {
                v["matches"] = Value::Array(hits);
            }
            found.push(v);
        }
        if self.args.on("json") {
            print_json(&json!({"issues": found, "more": more}));
            return Ok(());
        }
        let mut notes = Vec::new();
        if style.is_some() {
            notes.push(format!("searched {} issues for this style, {} have it", issues.len(), lines.len()));
        }
        if more {
            notes.push(format!("more issues match the JQL. Raise the limit: {}", self.args.again(&["limit", "part"], &format!("--limit {}", (limit * 2).min(500)))));
        }
        let chunks = if lines.is_empty() { vec!["no issues found".into()] } else { vec![lines.join("\n")] };
        self.print("jira search".into(), chunks, Report::default(), notes)
    }
}
