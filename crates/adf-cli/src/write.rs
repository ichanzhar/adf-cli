//! `adf write ...`
//!
//! Edits start from a file made by `adf read ... --out`. Before saving, the
//! current version is read again and compared with what the file came from.

use crate::api;
use crate::args::Args;
use crate::config::{App, Config};
use crate::error::{fail, usage, Code, Res};
use crate::file::Doc;
use crate::http::{Client, Method};
use crate::read::{base_of, body_or_empty, print_json};
use adf_core::node::{self, attr_str, children, kind};
use adf_core::{diff, markdown::to_adf, merge::merge, render};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;

pub fn run(args: &Args) -> Res<()> {
    let c = Client::new(Config::load()?);
    let words: Vec<&str> = args.words[1..].iter().map(String::as_str).collect();
    let fields = ["file", "summary", "labels", "field", "dry-run", "allow-removal"];
    match words[..] {
        ["issue"] => {
            args.allow(&["project", "type", "parent", "file", "summary", "labels", "field", "dry-run"])?;
            new_issue(&c, args)
        }
        ["issue", key] => {
            args.allow(&fields)?;
            edit_issue(&c, args, &api::issue_key(key, c.site())?)
        }
        ["comment", key] => {
            args.allow(&["file", "id", "internal", "dry-run", "allow-removal"])?;
            comment(&c, args, &api::issue_key(key, c.site())?)
        }
        ["page"] => {
            args.allow(&["space", "title", "parent", "file", "dry-run"])?;
            new_page(&c, args)
        }
        ["page", id] => {
            args.allow(&["file", "title", "message", "dry-run", "allow-removal"])?;
            edit_page(&c, args, &api::numeric_id(id, c.site(), "page")?)
        }
        _ => usage("use: adf write issue [KEY] | comment KEY | page [ID]"),
    }
}

/// Text for something new. An edit file here means a mix-up.
fn fresh(args: &Args) -> Res<Value> {
    let d = Doc::load(args.need("file")?)?;
    if !d.head.is_empty() {
        return usage(format!("this file is an editable copy of an existing {}; give its id to save it", d.get("adf")));
    }
    if d.body.trim().is_empty() {
        return fail(Code::Rejected, "the file is empty");
    }
    Ok(to_adf(&d.body)?)
}

/// The edited document, checked against what is on the server now.
fn edited(args: &Args, what: &str, id_key: &str, id: &str, now: &Value) -> Res<(Doc, Value)> {
    let path = args.need("file")?;
    let d = Doc::load(path)?;
    if d.get("adf") != what || d.get(id_key) != id {
        let hint = format!("adf read {what} ... --out FILE");
        return usage(if d.head.is_empty() {
            format!("{path} is not an editable copy. Make one with `{hint}` and change that, so nothing gets lost.")
        } else {
            format!("{path} belongs to {} {}, not to {what} {id}", d.get("adf"), d.get(id_key))
        });
    }
    if d.get("base") != base_of(now) {
        return fail(Code::Conflict, format!("this {what} changed since {path} was made. Read it again into a new file and repeat your change."));
    }
    let new = merge(now, &to_adf(&d.body)?);
    guard_removal(args, now, &new)?;
    Ok((d, new))
}

/// Things that plain text cannot bring back.
fn precious(n: &Value, out: &mut BTreeMap<String, i64>, step: i64) {
    let name = match kind(n) {
        "extension" | "bodiedExtension" | "inlineExtension" | "multiBodiedExtension" => format!("macro {}", attr_str(n, "extensionKey")),
        "media" | "mediaInline" => "image or file".into(),
        k @ ("syncBlock" | "bodiedSyncBlock" | "embedCard" | "blockCard") => k.to_string(),
        _ => String::new(),
    };
    if !name.is_empty() {
        *out.entry(name).or_insert(0) += step;
    }
    children(n).iter().for_each(|c| precious(c, out, step));
}

fn guard_removal(args: &Args, old: &Value, new: &Value) -> Res<()> {
    let mut n = BTreeMap::new();
    precious(old, &mut n, 1);
    precious(new, &mut n, -1);
    let lost: Vec<String> = n.iter().filter(|(_, c)| **c > 0).map(|(k, c)| format!("{c} {k}")).collect();
    if lost.is_empty() || args.on("allow-removal") {
        return Ok(());
    }
    fail(Code::Rejected, format!("this edit removes {}. If that is intended, add --allow-removal.", lost.join(", ")))
}

fn show_dry(what: &str, old: Option<&Value>, new: Option<&Value>, extra: &Map<String, Value>) {
    println!("dry run, nothing was saved: {what}");
    for (k, v) in extra {
        println!("{k}: {}", v.as_str().map_or_else(|| v.to_string(), str::to_string));
    }
    match (old, new) {
        (Some(o), Some(n)) => {
            let d = diff::lines(&render::to_edit(o), &render::to_edit(n));
            print!("{}", if d.is_empty() { "text: no change\n".to_string() } else { d });
        }
        (None, Some(n)) => print!("{}", diff::lines("", &render::to_edit(n))),
        _ => {}
    }
}

fn extra_fields(args: &Args) -> Res<Map<String, Value>> {
    let mut f = Map::new();
    if let Some(s) = args.get("summary") {
        f.insert("summary".into(), json!(s));
    }
    if let Some(l) = args.get("labels") {
        f.insert("labels".into(), l.split(',').map(str::trim).filter(|s| !s.is_empty()).collect());
    }
    for kv in args.all("field") {
        let Some((k, v)) = kv.split_once('=') else { return usage("--field must look like customfield_10010=value") };
        // JSON when it is JSON, otherwise plain text.
        f.insert(k.trim().into(), serde_json::from_str(v).unwrap_or_else(|_| json!(v)));
    }
    Ok(f)
}

fn new_issue(c: &Client, args: &Args) -> Res<()> {
    let mut f = extra_fields(args)?;
    args.need("summary")?;
    f.insert("project".into(), json!({"key": args.need("project")?}));
    f.insert("issuetype".into(), json!({"name": args.need("type")?}));
    if let Some(p) = args.get("parent") {
        f.insert("parent".into(), json!({"key": api::issue_key(p, c.site())?}));
    }
    let body = args.on("file").then(|| fresh(args)).transpose()?;
    if args.on("dry-run") {
        show_dry("new issue", None, body.as_ref(), &f);
        return Ok(());
    }
    if let Some(b) = body {
        f.insert("description".into(), b);
    }
    let r = api::write(c, App::Jira, Method::Post, "/rest/api/3/issue", &json!({ "fields": f }))?;
    let key = r["key"].as_str().unwrap_or("?");
    println!("created {key}: https://{}/browse/{key}", c.site());
    Ok(())
}

fn edit_issue(c: &Client, args: &Args, key: &str) -> Res<()> {
    let mut f = extra_fields(args)?;
    let mut change = None;
    if args.on("file") {
        let i = api::issue(c, key, "")?;
        let now = body_or_empty(&i["fields"]["description"]);
        let (d, new) = edited(args, "issue", "key", key, &now)?;
        if !d.get("summary").is_empty() && i["fields"]["summary"] != d.get("summary") {
            f.entry("summary").or_insert_with(|| json!(d.get("summary")));
        }
        if !node::same(&now, &new) {
            change = Some((now, new));
        }
    }
    if f.is_empty() && change.is_none() {
        if args.on("file") {
            println!("no changes in {key}");
            return Ok(());
        }
        return usage("nothing to change: give --file, --summary, --labels or --field");
    }
    if args.on("dry-run") {
        let (o, n) = change.as_ref().map_or((None, None), |(o, n)| (Some(o), Some(n)));
        show_dry(&format!("edit {key}"), o, n, &f);
        return Ok(());
    }
    if let Some((_, new)) = change {
        f.insert("description".into(), new);
    }
    api::write(c, App::Jira, Method::Put, &format!("/rest/api/3/issue/{key}"), &json!({ "fields": f }))?;
    println!("saved {key}: https://{}/browse/{key}", c.site());
    Ok(())
}

fn comment(c: &Client, args: &Args, key: &str) -> Res<()> {
    let path = format!("/rest/api/3/issue/{key}/comment");
    let Some(id) = args.get("id") else {
        let doc = fresh(args)?;
        if args.on("dry-run") {
            show_dry(&format!("new comment on {key}"), None, Some(&doc), &Map::new());
            return Ok(());
        }
        let mut body = json!({ "body": doc });
        if args.on("internal") {
            body["properties"] = json!([{"key": "sd.public.comment", "value": {"internal": true}}]);
        }
        let r = api::write(c, App::Jira, Method::Post, &path, &body)?;
        println!("added comment {} to {key}", r["id"].as_str().unwrap_or("?"));
        return Ok(());
    };
    if args.on("internal") {
        return usage("--internal works only for a new comment");
    }
    let id = api::numeric_id(id, c.site(), "comment")?;
    let old = api::comment(c, key, &id)?;
    let now = body_or_empty(&old["body"]);
    let (_, new) = edited(args, "comment", "id", &id, &now)?;
    if node::same(&now, &new) {
        println!("no changes in comment {id}");
        return Ok(());
    }
    if args.on("dry-run") {
        show_dry(&format!("edit comment {id} on {key}"), Some(&now), Some(&new), &Map::new());
        return Ok(());
    }
    let mut body = json!({ "body": new });
    // Send the restriction back, so an edit never makes a comment public.
    if old["visibility"].is_object() {
        body["visibility"] = old["visibility"].clone();
    }
    api::write(c, App::Jira, Method::Put, &format!("{path}/{id}"), &body)?;
    println!("saved comment {id} on {key}");
    Ok(())
}

fn page_payload(doc: &Value) -> Value {
    json!({"representation": "atlas_doc_format", "value": doc.to_string()})
}

fn page_link(c: &Client, p: &Value) -> String {
    p["_links"]["webui"].as_str().map(|u| format!(": https://{}/wiki{u}", c.site())).unwrap_or_default()
}

fn new_page(c: &Client, args: &Args) -> Res<()> {
    let (space, title) = (args.need("space")?, args.need("title")?);
    let doc = fresh(args)?;
    let mut body = json!({"status": "current", "title": title});
    if let Some(p) = args.get("parent") {
        body["parentId"] = json!(api::numeric_id(p, c.site(), "page")?);
    }
    if args.on("dry-run") {
        let mut info = body.as_object().cloned().unwrap_or_default();
        info.insert("space".into(), json!(space));
        show_dry("new page", None, Some(&doc), &info);
        return Ok(());
    }
    body["spaceId"] = json!(api::space_id(c, space)?);
    body["body"] = page_payload(&doc);
    let r = api::write(c, App::Confluence, Method::Post, "/wiki/api/v2/pages", &body)?;
    println!("created page {}{}", r["id"].as_str().unwrap_or("?"), page_link(c, &r));
    Ok(())
}

fn edit_page(c: &Client, args: &Args, id: &str) -> Res<()> {
    let p = api::page(c, id)?;
    let now = api::page_body(&p)?;
    let version = p["version"]["number"].as_u64().unwrap_or(0);
    let (d, new) = edited(args, "page", "id", id, &now)?;
    if d.get("version") != version.to_string() {
        return fail(Code::Conflict, format!("the page is at version {version}, but this file came from version {}. Read it again into a new file and repeat your change.", d.get("version")));
    }
    let old_title = p["title"].as_str().unwrap_or("");
    let title = args.get("title").or(Some(d.get("title")).filter(|t| !t.is_empty())).unwrap_or(old_title);
    if node::same(&now, &new) && title == old_title {
        println!("no changes in page {id}");
        return Ok(());
    }
    if args.on("dry-run") {
        let mut info = Map::new();
        if title != old_title {
            info.insert("title".into(), json!(format!("{old_title} -> {title}")));
        }
        show_dry(&format!("edit page {id}, version {version} -> {}", version + 1), Some(&now), Some(&new), &info);
        return Ok(());
    }
    let body = json!({
        "id": id, "status": "current", "title": title, "body": page_payload(&new),
        "version": {"number": version + 1, "message": args.get("message").unwrap_or("Edited with adf")},
    });
    let r = api::write(c, App::Confluence, Method::Put, &format!("/wiki/api/v2/pages/{id}"), &body)?;
    println!("saved page {id}, version {}{}", version + 1, page_link(c, &r));
    Ok(())
}

/// `adf convert FILE.md`: show the ADF that a file would become.
pub fn convert(args: &Args) -> Res<()> {
    args.allow(&[])?;
    let [_, path] = &args.words[..] else { return usage("use: adf convert FILE.md") };
    print_json(&to_adf(&Doc::load(path)?.body)?);
    Ok(())
}
