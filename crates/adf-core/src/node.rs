//! Small helpers over `serde_json::Value`, plus the normal form used to decide
//! whether two ADF trees mean the same thing.

use serde_json::{json, Map, Value};

pub fn kind(n: &Value) -> &str {
    n.get("type").and_then(Value::as_str).unwrap_or("")
}

pub fn children(n: &Value) -> &[Value] {
    n.get("content").and_then(Value::as_array).map_or(&[], |v| v.as_slice())
}

pub fn marks(n: &Value) -> &[Value] {
    n.get("marks").and_then(Value::as_array).map_or(&[], |v| v.as_slice())
}

pub fn attr<'a>(n: &'a Value, key: &str) -> Option<&'a Value> {
    n.get("attrs").and_then(|a| a.get(key)).filter(|v| !v.is_null())
}

pub fn attr_str<'a>(n: &'a Value, key: &str) -> &'a str {
    attr(n, key).and_then(Value::as_str).unwrap_or("")
}

pub fn text(s: &str, marks: &[Value]) -> Value {
    if marks.is_empty() {
        json!({"type": "text", "text": s})
    } else {
        json!({"type": "text", "text": s, "marks": marks})
    }
}

pub fn block(kind: &str, content: Vec<Value>) -> Value {
    if content.is_empty() {
        json!({"type": kind})
    } else {
        json!({"type": kind, "content": content})
    }
}

pub fn doc(content: Vec<Value>) -> Value {
    json!({"type": "doc", "version": 1, "content": content})
}

pub fn is_inline_parent(kind: &str) -> bool {
    matches!(kind, "paragraph" | "heading" | "taskItem" | "decisionItem" | "caption")
}

/// All plain text below a node.
pub fn plain_text(n: &Value) -> String {
    let mut out = String::new();
    collect_text(n, &mut out);
    out
}

fn collect_text(n: &Value, out: &mut String) {
    match kind(n) {
        "text" => out.push_str(n.get("text").and_then(Value::as_str).unwrap_or("")),
        "hardBreak" => out.push(' '),
        _ => children(n).iter().for_each(|c| collect_text(c, out)),
    }
}

fn keeps_local_id(kind: &str) -> bool {
    matches!(kind, "taskList" | "taskItem" | "decisionList" | "decisionItem")
}

/// Reduce a tree to a form where trees that look the same in Jira or
/// Confluence compare equal. Ignored: generated `localId`s, empty and default
/// attributes, mark order, how text is split into nodes, and spaces at the
/// start or end of a paragraph.
pub fn normalize(n: &Value) -> Value {
    let k = kind(n).to_string();
    let mut out = Map::new();
    out.insert("type".into(), Value::String(k.clone()));
    if let Some(t) = n.get("text") {
        out.insert("text".into(), t.clone());
    }
    let attrs = normal_attrs(&k, n.get("attrs"));
    if !attrs.is_empty() {
        out.insert("attrs".into(), Value::Object(attrs));
    }
    let mut ms: Vec<Value> = marks(n).iter().map(normal_mark).collect();
    if !ms.is_empty() {
        ms.sort_by_key(|m| m.to_string());
        ms.dedup();
        out.insert("marks".into(), Value::Array(ms));
    }
    let mut kids: Vec<Value> = children(n).iter().map(normalize).collect();
    if is_inline_parent(&k) || k == "codeBlock" {
        kids = merge_text(kids);
    }
    if is_inline_parent(&k) {
        trim_edges(&mut kids);
    }
    if !kids.is_empty() {
        out.insert("content".into(), Value::Array(kids));
    }
    for (key, v) in n.as_object().into_iter().flatten() {
        if !matches!(key.as_str(), "type" | "text" | "attrs" | "marks" | "content" | "version") {
            out.insert(key.clone(), v.clone());
        }
    }
    Value::Object(out)
}

fn normal_attrs(k: &str, attrs: Option<&Value>) -> Map<String, Value> {
    let mut out = Map::new();
    if k == "hardBreak" {
        return out;
    }
    for (key, v) in attrs.and_then(Value::as_object).into_iter().flatten() {
        let skip = v.is_null()
            || (key == "localId" && !keeps_local_id(k))
            || (k == "mention" && key == "accessLevel" && v == "")
            || (k == "orderedList" && key == "order" && v == 1)
            || (matches!(key.as_str(), "colspan" | "rowspan") && v == 1)
            || (matches!(k, "expand" | "nestedExpand") && key == "title" && v == "")
            || (k == "codeBlock" && key == "language" && v == "");
        if !skip {
            out.insert(key.clone(), v.clone());
        }
    }
    out
}

fn normal_mark(m: &Value) -> Value {
    let k = kind(m).to_string();
    let mut attrs = Map::new();
    for (key, v) in m.get("attrs").and_then(Value::as_object).into_iter().flatten() {
        if v.is_null() {
            continue;
        }
        let v = match (key.as_str(), v.as_str()) {
            ("color", Some(s)) => Value::String(s.to_ascii_lowercase()),
            _ => v.clone(),
        };
        attrs.insert(key.clone(), v);
    }
    if attrs.is_empty() {
        json!({"type": k})
    } else {
        json!({"type": k, "attrs": attrs})
    }
}

fn same_marks(a: &Value, b: &Value) -> bool {
    marks(a) == marks(b)
}

/// Join neighbouring text nodes that carry the same marks.
pub fn merge_text(nodes: Vec<Value>) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::with_capacity(nodes.len());
    for n in nodes {
        if kind(&n) == "text" {
            let t = n.get("text").and_then(Value::as_str).unwrap_or("");
            if t.is_empty() {
                continue;
            }
            if let Some(last) = out.last_mut() {
                if kind(last) == "text" && same_marks(last, &n) {
                    let joined = format!("{}{}", last["text"].as_str().unwrap_or(""), t);
                    last["text"] = Value::String(joined);
                    continue;
                }
            }
        }
        out.push(n);
    }
    out
}

fn trim_edges(kids: &mut Vec<Value>) {
    while let Some(first) = kids.first_mut().filter(|n| kind(n) == "text") {
        let t = first["text"].as_str().unwrap_or("").trim_start_matches([' ', '\t']).to_string();
        if t.is_empty() {
            kids.remove(0);
        } else {
            first["text"] = Value::String(t);
            break;
        }
    }
    while let Some(last) = kids.last_mut().filter(|n| kind(n) == "text") {
        let t = last["text"].as_str().unwrap_or("").trim_end_matches([' ', '\t']).to_string();
        if t.is_empty() {
            kids.pop();
        } else {
            last["text"] = Value::String(t);
            break;
        }
    }
}

pub fn same(a: &Value, b: &Value) -> bool {
    normalize(a) == normalize(b)
}
