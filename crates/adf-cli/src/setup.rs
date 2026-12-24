//! `configure`, `unlock`, `lock`, `logout`, `status`, `rules` and `skill`.

use crate::api;
use crate::args::Args;
use crate::config::{self, check_site, effective, slot, Access, App, Config};
use crate::error::{fail, usage, Code, Fail, Res};
use crate::http::{is_cloud_id, Client};
use crate::keystore;
use crate::read::{author, body_or_empty, print_json};
use crate::tty::Tty;
use crate::vault::{Key, Secret};
use adf_core::rules::{apply, Report};
use adf_core::{markdown::to_adf, node};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs;

const SLOTS: &[(App, Access, &str, &str)] = &[
    (App::Jira, Access::Read, "Jira, read only", "read:jira-work"),
    (App::Confluence, Access::Read, "Confluence, read only", "read:page:confluence, read:space:confluence"),
    (App::Jira, Access::Write, "Jira, write", "write:jira-work"),
    (App::Confluence, Access::Write, "Confluence, write", "write:page:confluence"),
];

fn ask_token(t: &mut Tty, q: &str) -> Res<Option<Secret>> {
    loop {
        let s = t.secret(q)?;
        if s.is_empty() {
            return Ok(None);
        }
        if s.len() >= 10 && s.bytes().all(|b| b.is_ascii_graphic()) {
            return Ok(Some(s));
        }
        t.say("That does not look like an API token, try again.");
    }
}

pub fn configure(args: &Args) -> Res<()> {
    args.allow(&["passphrase"])?;
    let mut t = Tty::open("configure")?;
    let old = if config::path()?.exists() { Config::load()? } else { Config::default() };
    let mut cfg = old.clone();
    t.say("Create tokens at https://id.atlassian.com/manage-profile/security/api-tokens\n");
    let site = loop {
        let s = t.ask("Site, like yourcompany.atlassian.net", old.text("site"))?;
        let s = s.trim_start_matches("https://").trim_end_matches('/').to_ascii_lowercase();
        match check_site(&s) {
            Ok(()) => break s,
            Err(e) => t.say(&e.msg),
        }
    };
    let email = loop {
        let e = t.ask("Email of your Atlassian account", old.text("email"))?;
        if e.contains('@') && !e.contains([':', ' ']) {
            break e;
        }
        t.say("That is not an email address.");
    };
    t.say("\nToken type:\n  1  with scopes, one token per app (safer)\n  2  classic, one token that can do everything you can");
    let scoped = loop {
        match t.ask("Type", "1")?.as_str() {
            "1" => break true,
            "2" => break false,
            _ => t.say("Type 1 or 2."),
        }
    };
    cfg.0.remove("tokens");
    cfg.0.insert("version".into(), json!(1));
    cfg.0.insert("site".into(), json!(site));
    cfg.0.insert("email".into(), json!(email));
    cfg.0.insert("auth".into(), json!(if scoped { "scoped" } else { "classic" }));
    cfg.0.insert("cloud_id".into(), json!(""));
    if scoped {
        let id = match Client::new(cfg.clone()).cloud_id() {
            Ok(id) => id,
            Err(e) => {
                t.say(&e.msg);
                t.ask("Cloud ID", "")?
            }
        };
        if !is_cloud_id(&id) {
            return usage("that is not a cloud id");
        }
        cfg.0.insert("cloud_id".into(), json!(id));
    }

    let mut tokens: HashMap<&'static str, Secret> = HashMap::new();
    if scoped {
        t.say("\nPaste each token, or press Enter to skip it. Nothing is shown while you type.");
        for (app, access, name, scopes) in SLOTS {
            if *access == Access::Write && !tokens.contains_key(slot(*app, Access::Read)) {
                continue;
            }
            t.say(&format!("\n{name}. Scopes: {scopes}"));
            if let Some(s) = ask_token(&mut t, "Token")? {
                tokens.insert(slot(*app, *access), s);
            }
        }
    } else {
        let Some(s) = ask_token(&mut t, "Token (nothing is shown while you type)")? else { return usage("no token given; nothing was saved") };
        let write = t.ask("Allow adf to write with it? y/N", "")?.eq_ignore_ascii_case("y");
        for (app, access, _, _) in SLOTS {
            if *access == Access::Read || write {
                tokens.insert(slot(*app, *access), s.clone());
            }
        }
    }

    let probe = Client::with_tokens(cfg.clone(), tokens.clone());
    let mut good = 0;
    for (app, path, name) in [(App::Jira, "/rest/api/3/project/search?maxResults=1", "Jira"), (App::Confluence, "/wiki/api/v2/spaces?limit=1", "Confluence")] {
        if !tokens.contains_key(slot(app, Access::Read)) {
            continue;
        }
        match probe.get(app, path) {
            Ok(_) => {
                t.say(&format!("{name}: reading works"));
                good += 1;
            }
            // A classic token covers both apps, but you may have only one.
            // A rate limit says nothing about the token, so do not drop it.
            Err(e) if !scoped && e.code != Code::RateLimit => {
                t.say(&format!("{name}: skipped, {}", e.msg));
                tokens.remove(slot(app, Access::Read));
                tokens.remove(slot(app, Access::Write));
            }
            Err(e) => return fail(e.code, format!("{name}: {}. Nothing was saved.", e.msg.trim_end_matches('.'))),
        }
    }
    if good == 0 {
        return fail(Code::Auth, "no working token; nothing was saved");
    }

    let (key, settings) = keystore::create(&mut t, args.on("passphrase"))?;
    cfg.0.insert("key".into(), settings);
    for (s, token) in &tokens {
        cfg.put_token(&key, s, token);
    }
    for (k, v) in adf_core::rules::defaults() {
        cfg.0.entry(k).or_insert(v);
    }
    cfg.save()?;
    t.say(&format!("\nSaved {}. Tokens are encrypted.", config::path()?.display()));
    if tokens.keys().any(|s| s.ends_with("write")) {
        t.say("Write access is on. It was not tested, because a test would change something.");
    } else {
        t.say("adf is read-only. Run `adf configure` again to add write access.");
    }
    t.say("Next: `adf skill install` teaches Claude Code how to use it.");
    Ok(())
}

/// `adf auth ...`, named like the GitHub CLI.
pub fn auth(args: &Args) -> Res<()> {
    match args.words[1..].iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["login"] => configure(args),
        ["status"] => status(args),
        ["logout"] => logout(args),
        ["token"] => usage("adf never prints tokens; create a new one if you need it elsewhere"),
        _ => usage("use: adf auth login | status | logout"),
    }
}

pub fn unlock(args: &Args) -> Res<()> {
    args.allow(&["hours"])?;
    let cfg = Config::load()?;
    let check = |k: &Key| -> Res<()> {
        let s = SLOTS.iter().map(|(a, x, _, _)| slot(*a, *x)).find(|s| cfg.has(s));
        s.map_or_else(|| fail(Code::Auth, "no tokens saved; run `adf configure`"), |s| cfg.token(k, s).map(|_| ()))
    };
    println!("{}", keystore::unlock(&cfg.key_settings(), args.number("hours")?.unwrap_or(8), &check)?);
    Ok(())
}

pub fn lock(args: &Args) -> Res<()> {
    args.allow(&[])?;
    println!("{}", keystore::lock(&Config::load()?.key_settings())?);
    Ok(())
}

pub fn logout(args: &Args) -> Res<()> {
    args.allow(&[])?;
    let mut cfg = Config::load()?;
    let key = cfg.key_settings();
    cfg.0.remove("tokens");
    cfg.0.remove("key");
    cfg.save()?;
    keystore::forget(&key)?;
    println!("tokens and key deleted, rules kept. Also revoke the tokens at https://id.atlassian.com/manage-profile/security/api-tokens");
    Ok(())
}

pub fn status(args: &Args) -> Res<()> {
    args.allow(&[])?;
    let cfg = Config::load()?;
    println!("site: {}\nemail: {}\ntoken type: {}", cfg.text("site"), cfg.text("email"), cfg.text("auth"));
    for (app, access, name, _) in SLOTS {
        println!("{name}: {}", if cfg.has(slot(*app, *access)) { "yes" } else { "no" });
    }
    for line in crate::limit::describe(cfg.text("site")) {
        println!("{line}");
    }
    let key = cfg.key_settings();
    match keystore::load(&key) {
        Ok(_) => println!("key: available, kept in: {}", keystore::describe(&key)),
        Err(e) => println!("key: {} (kept in: {})", e.msg, keystore::describe(&key)),
    }
    Ok(())
}

/// ADF in a file: a document, or an answer of the Jira or Confluence API.
fn from_file(path: &str) -> Res<Value> {
    let s = fs::read_to_string(path).or_else(|e| fail(Code::General, format!("{path}: {e}")))?;
    if path.ends_with(".md") {
        return Ok(to_adf(&crate::file::Doc::parse(&s)?.body)?);
    }
    let v: Value = serde_json::from_str(&s).map_err(|e| Fail { code: Code::Rejected, msg: format!("{path}: {e}") })?;
    for d in [&v, &v["fields"]["description"], &v["description"], &v["body"]] {
        if node::kind(d) == "doc" {
            return Ok(d.clone());
        }
    }
    if v["body"]["atlas_doc_format"].is_object() {
        return api::page_body(&v);
    }
    fail(Code::Rejected, format!("{path}: no ADF document in it"))
}

pub fn rules(args: &Args) -> Res<()> {
    args.allow(&["profile", "file"])?;
    let cfg = Config::load_or_default()?;
    let eff = effective(&cfg, args.get("profile"))?;
    let words: Vec<&str> = args.words[1..].iter().map(String::as_str).collect();
    if words == ["show"] {
        println!("from: {}", eff.sources.join(", then "));
        print_json(&eff.json);
        return Ok(());
    }
    let mut report = Report::default();
    let mut run = |doc: &Value, who: &str| report.add(apply(doc, &eff.rules, who).1);
    match (&words[..], args.get("file")) {
        (["test"], Some(p)) => run(&from_file(p)?, ""),
        (["test", key], None) => {
            let c = Client::new(cfg);
            let key = api::issue_key(key, c.site())?;
            run(&body_or_empty(&api::issue(&c, &key, "")?["fields"]["description"]), "");
            for m in api::comments(&c, &key, eff.rules.comments)?.0 {
                run(&body_or_empty(&m["body"]), author(&m));
            }
        }
        (["test", "page", id], None) => {
            let c = Client::new(cfg);
            let id = api::numeric_id(id, c.site(), "page")?;
            run(&api::page_body(&api::page(&c, &id)?)?, "");
        }
        _ => return usage("use: adf rules show | test KEY | test page ID | test --file FILE.json"),
    }
    for (i, r) in eff.rules.rules.iter().enumerate() {
        let hits: Vec<&String> = report.hits.iter().filter(|(n, _)| *n == i).map(|(_, t)| t).collect();
        println!("{}. {}  ({} matches)", i + 1, r.title, hits.len());
        for t in hits.iter().take(5) {
            let short: String = crate::output::clean(t).0.replace('\n', " ").chars().take(100).collect();
            println!("     {short:?}");
        }
        if hits.len() > 5 {
            println!("     and {} more", hits.len() - 5);
        }
    }
    Ok(())
}

pub fn skill(args: &Args) -> Res<()> {
    args.allow(&["here", "force"])?;
    if args.words[1..] != ["install"] {
        return usage("use: adf skill install [--here]");
    }
    let root = if args.on("here") {
        std::env::current_dir()?
    } else {
        config::dir()?.parent().map(|p| p.to_path_buf()).unwrap_or_default()
    };
    let dir = root.join(".claude/skills/adf");
    let file = dir.join("SKILL.md");
    let text = include_str!("../../../skill/SKILL.md");
    if fs::read_to_string(&file).is_ok_and(|old| old != text) && !args.on("force") {
        return usage(format!("{} was changed; add --force to replace it", file.display()));
    }
    fs::create_dir_all(&dir)?;
    fs::write(&file, text)?;
    println!("installed {}", file.display());
    println!("Add this to ~/.claude/settings.json so reading is free and writing asks first:\n");
    println!("{}", include_str!("../../../skill/permissions.json").trim());
    Ok(())
}
