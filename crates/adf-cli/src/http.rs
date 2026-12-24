//! The only place that talks to the network.
//!
//! Requests go to your own site or api.atlassian.com over HTTPS, and nowhere
//! else. Redirects are never followed, so a token cannot be sent elsewhere.

use crate::config::{slot, Access, App, Config};
use crate::error::{fail, Code, Fail, Res};
use crate::keystore;
use crate::limit;
use crate::vault::{self, Secret};
use serde_json::Value;
use std::cell::RefCell;
use std::collections::HashMap;
use std::time::Duration;
use zeroize::Zeroizing;

const MAX_BODY: u64 = 64 * 1024 * 1024;

pub struct Client {
    agent: ureq::Agent,
    cfg: Config,
    /// Decrypted when first needed, wiped when the client is dropped.
    tokens: RefCell<HashMap<&'static str, Secret>>,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Method {
    Get,
    /// A POST that only reads, such as search. Safe to repeat.
    Query,
    Post,
    Put,
}

impl Client {
    pub fn new(cfg: Config) -> Client {
        Client::with_tokens(cfg, HashMap::new())
    }

    /// Used by `configure`, which tests tokens before it saves them.
    pub fn with_tokens(cfg: Config, tokens: HashMap<&'static str, Secret>) -> Client {
        // rustls marks the ring provider as deprecated because it has no
        // post-quantum key exchange. It is used on purpose: the alternative
        // brings a C library with a CMake build, five more crates.
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
        let agent = ureq::Agent::config_builder()
            .https_only(!cfg!(feature = "test-server"))
            .max_redirects(0)
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(60)))
            .timeout_connect(Some(Duration::from_secs(15)))
            .user_agent(concat!("adf-cli/", env!("CARGO_PKG_VERSION")))
            .build()
            .new_agent();
        Client { agent, cfg, tokens: RefCell::new(tokens) }
    }

    pub fn site(&self) -> &str {
        self.cfg.text("site")
    }

    fn base(&self, app: App) -> String {
        let site = self.site();
        #[cfg(feature = "test-server")]
        if let Ok(b) = std::env::var("ADF_TEST_BASE") {
            return if self.cfg.scoped() { format!("{b}{}", self.gateway(app)) } else { b };
        }
        if self.cfg.scoped() { format!("https://api.atlassian.com{}", self.gateway(app)) } else { format!("https://{site}") }
    }

    fn gateway(&self, app: App) -> String {
        let name = if app == App::Jira { "jira" } else { "confluence" };
        format!("/ex/{name}/{}", self.cfg.text("cloud_id"))
    }

    fn auth(&self, slot: &'static str) -> Res<Zeroizing<String>> {
        if !self.tokens.borrow().contains_key(slot) {
            // Look for the token first, for a clearer message when it is missing.
            if !self.cfg.has(slot) {
                self.cfg.token(&Default::default(), slot)?;
            }
            let key = keystore::load(&self.cfg.key_settings())?;
            let t = self.cfg.token(&key, slot)?;
            self.tokens.borrow_mut().insert(slot, t);
        }
        let tokens = self.tokens.borrow();
        let pair = Zeroizing::new(format!("{}:{}", self.cfg.text("email"), tokens[slot].as_str()));
        Ok(Zeroizing::new(format!("Basic {}", Zeroizing::new(vault::encode(pair.as_bytes())).as_str())))
    }

    pub fn get(&self, app: App, path: &str) -> Res<Value> {
        self.call(app, Access::Read, Method::Get, path, None)
    }

    pub fn call(&self, app: App, access: Access, method: Method, path: &str, body: Option<&Value>) -> Res<Value> {
        let slot = slot(app, access);
        let url = format!("{}{path}", self.base(app));
        let auth = self.auth(slot)?;
        let payload = body.map(Value::to_string);
        let repeat = matches!(method, Method::Get | Method::Query);
        let mut tries = 0;
        loop {
            tries += 1;
            limit::check(self.site(), app, access)?;
            let sent = match method {
                Method::Get => self.agent.get(&url).header("Authorization", auth.as_str()).header("Accept", "application/json").call(),
                m => {
                    let r = if m == Method::Put { self.agent.put(&url) } else { self.agent.post(&url) };
                    r.header("Authorization", auth.as_str())
                        .header("Accept", "application/json")
                        .header("Content-Type", "application/json")
                        .send(payload.as_deref().unwrap_or("{}"))
                }
            };
            let mut resp = match sent {
                Ok(r) => r,
                Err(e) if repeat && tries < 3 && matches!(e, ureq::Error::Io(_) | ureq::Error::ConnectionFailed) => {
                    std::thread::sleep(Duration::from_secs(tries));
                    continue;
                }
                Err(e) => {
                    let note = if repeat { "" } else { ". The change may or may not have been saved; check before you repeat it" };
                    return fail(Code::Network, format!("cannot reach Atlassian: {e}{note}"));
                }
            };
            let status = resp.status().as_u16();
            let head = |k: &str| resp.headers().get(k).and_then(|v| v.to_str().ok());
            let wait = limit::reported(head("retry-after"), head("x-ratelimit-reset").filter(|_| status == 429));
            if let (429, Some(secs)) = (status, wait) {
                limit::block(self.site(), app, head("ratelimit-reason"), secs);
            }
            if repeat && tries < 5 && (status == 429 || (tries < 3 && matches!(status, 502..=504))) {
                // The reported time is a minimum; without it, back off 2, 4, 8, 16 s.
                let secs = wait.unwrap_or(1 << tries);
                if secs <= limit::PATIENCE {
                    std::thread::sleep(Duration::from_secs(secs) + limit::jitter());
                    continue;
                }
            }
            let text = resp.body_mut().with_config().limit(MAX_BODY).read_to_string();
            let text = text.map_err(|e| Fail { code: Code::Network, msg: format!("the answer was cut off: {e}") })?;
            if (200..300).contains(&status) {
                if text.trim().is_empty() {
                    return Ok(Value::Null);
                }
                return serde_json::from_str(&text)
                    .map_err(|_| Fail { code: Code::Network, msg: "Atlassian answered with something that is not JSON".into() });
            }
            return Err(explain(status, &text, slot, wait));
        }
    }

    /// The cloud id of a site. Public, so it is asked for without a token.
    pub fn cloud_id(&self) -> Res<String> {
        let base = format!("https://{}", self.site());
        #[cfg(feature = "test-server")]
        let base = std::env::var("ADF_TEST_BASE").unwrap_or(base);
        let answer = self.agent.get(format!("{base}/_edge/tenant_info")).call();
        let id = answer
            .ok()
            .filter(|r| r.status().as_u16() == 200)
            .and_then(|mut r| r.body_mut().read_to_string().ok())
            .and_then(|s| serde_json::from_str::<Value>(&s).ok())
            .and_then(|v| v["cloudId"].as_str().map(str::to_string))
            .filter(|s| is_cloud_id(s));
        match id {
            Some(s) => Ok(s),
            None => fail(Code::Network, format!("could not look up the cloud id of {}", self.site())),
        }
    }
}

pub fn is_cloud_id(s: &str) -> bool {
    (8..=64).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')
}

/// One line that says what went wrong and what to do.
fn explain(status: u16, text: &str, slot: &str, wait: Option<u64>) -> Fail {
    let said = server_message(text);
    let with = |m: &str| if said.is_empty() { m.to_string() } else { format!("{m}. Atlassian says: {said}") };
    let (code, msg) = match status {
        300..=399 => (Code::Network, "Atlassian sent a redirect, which adf does not follow. Check the site name.".into()),
        401 => (Code::Auth, with(&format!("the {slot} token was not accepted: expired, revoked or missing a scope. The user can replace it with `adf configure`"))),
        403 => (Code::Auth, with(&format!("no permission for this with the {slot} token"))),
        404 => (Code::NotFound, with("not found, or this account cannot see it")),
        409 => (Code::Conflict, with("someone changed it in the meantime. Read it again and repeat the change")),
        429 => (Code::RateLimit, format!("too many requests{}", wait.map(|w| format!("; try again in {w} s")).unwrap_or_default())),
        500..=599 => (Code::Network, with(&format!("Atlassian has a problem (HTTP {status})"))),
        _ => (Code::Rejected, with(&format!("Atlassian refused the request (HTTP {status})"))),
    };
    Fail { code, msg }
}

fn server_message(text: &str) -> String {
    let Ok(v) = serde_json::from_str::<Value>(text) else { return String::new() };
    let mut out: Vec<String> = Vec::new();
    let mut add = |s: Option<&str>| out.extend(s.filter(|s| !s.is_empty()).map(str::to_string));
    for m in v["errorMessages"].as_array().into_iter().flatten() {
        add(m.as_str());
    }
    match &v["errors"] {
        // Jira: field name to problem. Confluence: a list of problems.
        Value::Object(o) => o.iter().for_each(|(k, m)| add(Some(&format!("{k}: {}", m.as_str().unwrap_or("invalid"))))),
        Value::Array(a) => a.iter().for_each(|e| {
            add(e["title"].as_str());
            add(e["detail"].as_str());
        }),
        _ => {}
    }
    if out.is_empty() {
        out.extend(v["message"].as_str().map(str::to_string));
    }
    let s: String = out.join("; ").chars().filter(|c| !c.is_control()).take(600).collect();
    s.trim_end_matches('.').to_string()
}

/// Percent-encode a query value.
pub fn encode(s: &str) -> String {
    s.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_messages_are_short_and_useful() {
        let jira = r#"{"errorMessages":[],"errors":{"customfield_10010":"Team is required."}}"#;
        assert_eq!(server_message(jira), "customfield_10010: Team is required");
        let conf = r#"{"errors":[{"status":409,"code":"CONFLICT","title":"Version conflict","detail":null}]}"#;
        assert_eq!(server_message(conf), "Version conflict");
        assert_eq!(server_message("<html>"), "");
        assert_eq!(explain(401, "", "jira_read", None).code, Code::Auth);
    }

    #[test]
    fn encodes_queries() {
        assert_eq!(encode("a b&c=д"), "a%20b%26c%3D%D0%B4");
    }
}
