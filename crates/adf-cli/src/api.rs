//! Jira and Confluence calls, and checks on the ids that go into URLs.

use crate::config::{Access, App};
use crate::error::{fail, usage, Code, Res};
use crate::http::{encode, Client, Method};
use serde_json::{json, Value};

/// `PAY-12` or `https://site/browse/PAY-12`.
pub fn issue_key(s: &str, site: &str) -> Res<String> {
    let k = from_url(s, site, &["/browse/"])?.to_ascii_uppercase();
    let ok = k.split_once('-').is_some_and(|(p, n)| {
        p.starts_with(|c: char| c.is_ascii_uppercase())
            && p.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
            && !n.is_empty()
            && n.bytes().all(|b| b.is_ascii_digit())
    });
    if ok { Ok(k) } else { usage(format!("\"{s}\" is not an issue key; it must look like PAY-12")) }
}

/// `123` or `https://site/wiki/spaces/X/pages/123/Title`.
pub fn numeric_id(s: &str, site: &str, what: &str) -> Res<String> {
    let id = from_url(s, site, &["/pages/edit-v2/", "/pages/"])?;
    if !id.is_empty() && id.len() <= 20 && id.bytes().all(|b| b.is_ascii_digit()) {
        Ok(id)
    } else {
        usage(format!("\"{s}\" is not a {what} id; it must be a number"))
    }
}

fn from_url(s: &str, site: &str, after: &[&str]) -> Res<String> {
    let Some(rest) = s.strip_prefix("https://") else { return Ok(s.to_string()) };
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    if !host.eq_ignore_ascii_case(site) {
        return usage(format!("this link is for {host}, but adf is set up for {site}"));
    }
    let path = format!("/{path}");
    let tail = after.iter().find_map(|a| path.split_once(a)).map_or("", |(_, t)| t);
    Ok(tail.split(['/', '?', '#']).next().unwrap_or("").to_string())
}

// ---------------------------------------------------------------- Jira

pub const ISSUE_FIELDS: &str = "summary,status,issuetype,priority,assignee,reporter,labels,created,updated,duedate,parent,subtasks,issuelinks,attachment,description";

pub fn issue(c: &Client, key: &str, extra: &str) -> Res<Value> {
    let fields = if extra.is_empty() { ISSUE_FIELDS.to_string() } else { format!("{ISSUE_FIELDS},{extra}") };
    c.get(App::Jira, &format!("/rest/api/3/issue/{key}?fields={}", encode(&fields)))
}

/// The newest `last` comments (None: all), oldest first, and the total number.
pub fn comments(c: &Client, key: &str, last: Option<usize>) -> Res<(Vec<Value>, usize)> {
    let want = last.unwrap_or(usize::MAX);
    let (mut out, mut total): (Vec<Value>, usize) = (Vec::new(), 0);
    while out.len() < want {
        let n = (want - out.len()).min(100);
        let v = c.get(App::Jira, &format!("/rest/api/3/issue/{key}/comment?orderBy=-created&startAt={}&maxResults={n}", out.len()))?;
        total = v["total"].as_u64().unwrap_or(0) as usize;
        let got = v["comments"].as_array().cloned().unwrap_or_default();
        if got.is_empty() {
            break;
        }
        out.extend(got);
        if out.len() >= total {
            break;
        }
    }
    out.truncate(want);
    out.reverse();
    Ok((out, total))
}

pub fn comment(c: &Client, key: &str, id: &str) -> Res<Value> {
    c.get(App::Jira, &format!("/rest/api/3/issue/{key}/comment/{id}"))
}

/// Up to `limit` issues. The flag says whether there are more.
pub fn search(c: &Client, jql: &str, limit: usize, fields: &[&str]) -> Res<(Vec<Value>, bool)> {
    let mut out: Vec<Value> = Vec::new();
    let mut token: Option<String> = None;
    loop {
        let mut body = json!({"jql": jql, "maxResults": (limit - out.len()).min(100), "fields": fields});
        if let Some(t) = &token {
            body["nextPageToken"] = json!(t);
        }
        let v = c.call(App::Jira, Access::Read, Method::Query, "/rest/api/3/search/jql", Some(&body))?;
        let got = v["issues"].as_array().cloned().unwrap_or_default();
        let empty = got.is_empty();
        out.extend(got);
        let next = v["nextPageToken"].as_str().map(str::to_string);
        // Users have reported result pages that never end, so do not trust
        // the token alone.
        let more = next.is_some() && next != token && !empty;
        if out.len() >= limit || !more {
            let extra = out.len() > limit || more;
            out.truncate(limit);
            return Ok((out, extra));
        }
        token = next;
    }
}

pub fn write(c: &Client, app: App, method: Method, path: &str, body: &Value) -> Res<Value> {
    c.call(app, Access::Write, method, path, Some(body))
}

// ---------------------------------------------------------------- Confluence

pub fn page(c: &Client, id: &str) -> Res<Value> {
    c.get(App::Confluence, &format!("/wiki/api/v2/pages/{id}?body-format=atlas_doc_format"))
}

/// The page body. Confluence sends it as JSON inside a string.
pub fn page_body(p: &Value) -> Res<Value> {
    match p["body"]["atlas_doc_format"]["value"].as_str() {
        Some("") => Ok(json!({"type": "doc", "version": 1, "content": []})),
        Some(s) => match serde_json::from_str(s) {
            Ok(v) => Ok(v),
            Err(e) => fail(Code::Rejected, format!("the page body is not valid ADF: {e}")),
        },
        None => fail(Code::Rejected, "Confluence sent no page body"),
    }
}

pub fn space_id(c: &Client, key: &str) -> Res<String> {
    let v = c.get(App::Confluence, &format!("/wiki/api/v2/spaces?keys={}", encode(key)))?;
    match v["results"][0]["id"].as_str() {
        Some(s) => Ok(s.to_string()),
        None => fail(Code::NotFound, format!("no space with the key {key}, or this account cannot see it")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_and_links() {
        let s = "acme.atlassian.net";
        assert_eq!(issue_key("pay-12", s).unwrap(), "PAY-12");
        assert_eq!(issue_key("https://acme.atlassian.net/browse/PAY-12?focused=1", s).unwrap(), "PAY-12");
        assert_eq!(numeric_id("https://acme.atlassian.net/wiki/spaces/ENG/pages/123/My+page", s, "page").unwrap(), "123");
        for bad in ["PAY", "PAY-", "PAY-1/../x", "../PAY-1", "PAY-1?x=1", "https://evil.net/browse/PAY-1", ""] {
            assert!(issue_key(bad, s).is_err(), "{bad}");
        }
        for bad in ["", "12a", "1/2", "-1", "123456789012345678901"] {
            assert!(numeric_id(bad, s, "page").is_err(), "{bad}");
        }
    }
}
