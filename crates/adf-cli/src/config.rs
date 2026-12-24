//! `~/.adf/config.json`: site, encrypted tokens and reading rules.
//! `.adf.json` in a repository can add reading rules and nothing else.

use crate::error::{fail, usage, Code, Fail, Res};
use crate::vault::{self, Key, Secret};
use adf_core::rules::Rules;
use serde_json::{json, Map, Value};
use std::fs;
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum App {
    Jira,
    Confluence,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Access {
    Read,
    Write,
}

pub fn slot(app: App, access: Access) -> &'static str {
    match (app, access) {
        (App::Jira, Access::Read) => "jira_read",
        (App::Jira, Access::Write) => "jira_write",
        (App::Confluence, Access::Read) => "confluence_read",
        (App::Confluence, Access::Write) => "confluence_write",
    }
}

const RULE_KEYS: &[&str] = &["rules", "default", "comments", "max_chars"];
const OWN_KEYS: &[&str] = &["version", "site", "email", "cloud_id", "auth", "key", "tokens"];

#[derive(Clone, Default)]
pub struct Config(pub Map<String, Value>);

pub fn dir() -> Res<PathBuf> {
    match std::env::var_os("HOME").filter(|h| !h.is_empty()) {
        Some(h) => Ok(PathBuf::from(h).join(".adf")),
        None => fail(Code::General, "HOME is not set"),
    }
}

pub fn path() -> Res<PathBuf> {
    Ok(dir()?.join("config.json"))
}

fn read_json(p: &Path) -> Res<Map<String, Value>> {
    let bad = |m: String| Fail { code: Code::General, msg: format!("{}: {m}", p.display()) };
    let s = fs::read_to_string(p).map_err(|e| bad(e.to_string()))?;
    match serde_json::from_str(&s) {
        Ok(Value::Object(o)) => Ok(o),
        Ok(_) => Err(bad("must be a JSON object".into())),
        Err(e) => Err(bad(e.to_string())),
    }
}

/// Save a file in `~/.adf` that only the user can read. It is written under a
/// new name and renamed, so a crash never leaves half a file.
pub fn replace(name: &str, body: &str) -> Res<()> {
    let d = dir()?;
    if !d.exists() {
        fs::DirBuilder::new().mode(0o700).create(&d)?;
    }
    fs::set_permissions(&d, fs::Permissions::from_mode(0o700))?;
    let tmp = d.join(format!("{name}.{}.tmp", vault::random_hex()));
    let mut f = fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?;
    let done = f.write_all(body.as_bytes()).and_then(|()| f.sync_all());
    if let Err(e) = done.and_then(|()| fs::rename(&tmp, d.join(name))) {
        let _ = fs::remove_file(&tmp);
        return Err(e.into());
    }
    Ok(())
}

impl Config {
    pub fn load() -> Res<Config> {
        let p = path()?;
        let Ok(meta) = fs::metadata(&p) else {
            return fail(Code::Auth, "adf is not set up. The user must run `adf configure` in their own terminal.");
        };
        if meta.permissions().mode() & 0o077 != 0 {
            return fail(Code::Auth, format!("other users can read {0}. Fix it with: chmod 600 {0}", p.display()));
        }
        let c = Config(read_json(&p)?);
        c.check_keys()?;
        check_site(c.text("site"))?;
        Ok(c)
    }

    /// For commands that only need rules, so they work before `configure`.
    pub fn load_or_default() -> Res<Config> {
        if path()?.exists() { Config::load() } else { Ok(Config(adf_core::rules::defaults())) }
    }

    fn check_keys(&self) -> Res<()> {
        for k in self.0.keys() {
            if !OWN_KEYS.contains(&k.as_str()) && !RULE_KEYS.contains(&k.as_str()) && k != "profiles" {
                return usage(format!("unknown key \"{k}\" in {}", path()?.display()));
            }
        }
        Ok(())
    }

    pub fn save(&self) -> Res<()> {
        let body = serde_json::to_string_pretty(&Value::Object(self.0.clone())).unwrap_or_default();
        replace("config.json", &format!("{body}\n"))
    }

    pub fn text(&self, k: &str) -> &str {
        self.0.get(k).and_then(Value::as_str).unwrap_or("")
    }

    pub fn scoped(&self) -> bool {
        self.text("auth") == "scoped"
    }

    /// What a token is tied to. Changing any part makes it unreadable.
    fn bind(&self, slot: &str) -> String {
        ["adf1", slot, self.text("site"), self.text("email"), self.text("cloud_id"), self.text("auth")].join("\n")
    }

    pub fn has(&self, slot: &str) -> bool {
        self.0.get("tokens").and_then(|t| t.get(slot)).is_some_and(Value::is_object)
    }

    pub fn put_token(&mut self, key: &Key, slot: &str, token: &str) {
        let sealed = vault::seal(key, &self.bind(slot), token);
        self.0.entry("tokens").or_insert_with(|| json!({}))[slot] = sealed;
    }

    pub fn token(&self, key: &Key, slot: &str) -> Res<Secret> {
        match self.0.get("tokens").and_then(|t| t.get(slot)).filter(|v| v.is_object()) {
            Some(v) => vault::open(key, &self.bind(slot), v),
            None if slot.ends_with("write") => fail(
                Code::Auth,
                format!("adf is read-only for this app: no {slot} token. The user can add one with `adf configure`."),
            ),
            None => fail(Code::Auth, format!("no {slot} token. The user can add one with `adf configure`.")),
        }
    }

    pub fn key_settings(&self) -> Value {
        self.0.get("key").cloned().unwrap_or(Value::Null)
    }
}

pub fn check_site(s: &str) -> Res<()> {
    let name = s.strip_suffix(".atlassian.net").unwrap_or("");
    if !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
        Ok(())
    } else {
        usage(format!("\"{s}\" is not an Atlassian Cloud site; it must look like yourcompany.atlassian.net"))
    }
}

/// `.adf.json` in this directory or the nearest parent, up to the repository root.
fn repo_file() -> Option<PathBuf> {
    let mut d = std::env::current_dir().ok()?;
    let home = std::env::var_os("HOME").map(PathBuf::from);
    loop {
        let f = d.join(".adf.json");
        if f.is_file() {
            return Some(f);
        }
        if d.join(".git").exists() || Some(&d) == home.as_ref() || !d.pop() {
            return None;
        }
    }
}

pub struct Effective {
    pub json: Value,
    pub rules: Rules,
    pub sources: Vec<String>,
}

/// Merge user config, the repository file and a profile into the rules to use.
/// Repository rules are tried first; its other settings replace yours.
pub fn effective(user: &Config, profile: Option<&str>) -> Res<Effective> {
    let mut all = Map::new();
    let mut profiles = user.0.get("profiles").cloned().unwrap_or(json!({}));
    let mut sources = vec!["~/.adf/config.json".to_string()];
    for k in RULE_KEYS {
        if let Some(v) = user.0.get(*k) {
            all.insert((*k).into(), v.clone());
        }
    }
    if let Some(p) = repo_file() {
        let repo = read_json(&p)?;
        for (k, v) in repo {
            match k.as_str() {
                "rules" => {
                    let mut list = v.as_array().cloned().unwrap_or_default();
                    list.extend(all.get("rules").and_then(Value::as_array).cloned().unwrap_or_default());
                    all.insert(k, Value::Array(list));
                }
                "profiles" => {
                    for (n, p) in v.as_object().into_iter().flatten() {
                        profiles[n] = p.clone();
                    }
                }
                _ if RULE_KEYS.contains(&k.as_str()) => {
                    all.insert(k, v);
                }
                _ => return usage(format!("{}: \"{k}\" is not allowed; this file can only set {}, profiles", p.display(), RULE_KEYS.join(", "))),
            }
        }
        sources.insert(0, p.display().to_string());
    }
    if let Some(name) = profile {
        let Some(p) = profiles.get(name).and_then(Value::as_object) else {
            let known: Vec<&str> = profiles.as_object().map(|o| o.keys().map(String::as_str).collect()).unwrap_or_default();
            return usage(format!("no profile \"{name}\"; known profiles: {}", known.join(", ")));
        };
        if let Some(k) = p.keys().find(|k| !RULE_KEYS.contains(&k.as_str())) {
            return usage(format!("profile \"{name}\": unknown key \"{k}\""));
        }
        all.extend(p.clone());
        sources.insert(0, format!("profile {name}"));
    }
    let json = Value::Object(all);
    let rules = Rules::parse(&json).map_err(|msg| Fail { code: Code::Usage, msg: format!("reading rules: {msg}") })?;
    Ok(Effective { json, rules, sources })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_atlassian_sites() {
        assert!(check_site("my-company.atlassian.net").is_ok());
        for s in ["", ".atlassian.net", "evil.com", "a.b.atlassian.net", "x.atlassian.net.evil.com", "evil.com/x.atlassian.net", "a@b.atlassian.net"] {
            assert!(check_site(s).is_err(), "{s}");
        }
    }
}
