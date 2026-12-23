//! When an edited page is saved, blocks that did not change are sent back
//! exactly as they came from the server, including generated ids. Changed
//! blocks keep the `localId` of the block they replace.

use crate::node::{children, is_inline_parent, kind, normalize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet, VecDeque};

pub fn merge(original: &Value, edited: &Value) -> Value {
    let mut out = edited.clone();
    out["content"] = Value::Array(merge_lists(children(original), children(edited)));
    out
}

fn merge_lists(old: &[Value], new: &[Value]) -> Vec<Value> {
    let mut by_form: HashMap<String, VecDeque<usize>> = HashMap::new();
    for (i, o) in old.iter().enumerate() {
        by_form.entry(normalize(o).to_string()).or_default().push_back(i);
    }
    let exact: Vec<Option<usize>> = new
        .iter()
        .map(|n| by_form.get_mut(&normalize(n).to_string()).and_then(VecDeque::pop_front))
        .collect();
    let mut used: HashSet<usize> = exact.iter().flatten().copied().collect();
    let mut from = 0;
    new.iter()
        .enumerate()
        .map(|(at, n)| {
            if let Some(i) = exact[at] {
                from = i + 1;
                return old[i].clone();
            }
            // Only look between the neighbours that did not change, so a newly
            // added block does not take the id of a later one.
            let limit = exact[at..].iter().flatten().copied().find(|i| *i >= from).unwrap_or(old.len());
            let twin = (from..limit).find(|i| !used.contains(i) && kind(&old[*i]) == kind(n));
            let Some(i) = twin else { return n.clone() };
            used.insert(i);
            from = i + 1;
            let mut out = n.clone();
            if let Some(id) = old[i].get("attrs").and_then(|a| a.get("localId")) {
                if out.get("attrs").is_none() {
                    out["attrs"] = json!({});
                }
                if out["attrs"].get("localId").is_none() {
                    out["attrs"]["localId"] = id.clone();
                }
            }
            if !is_inline_parent(kind(n)) && kind(n) != "codeBlock" && !children(n).is_empty() {
                out["content"] = Value::Array(merge_lists(children(&old[i]), children(n)));
            }
            out
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn untouched_blocks_keep_everything() {
        let p = |t: &str, id: &str| json!({"type":"paragraph","attrs":{"localId":id},"content":[{"type":"text","text":t}]});
        let bare = |t: &str| json!({"type":"paragraph","content":[{"type":"text","text":t}]});
        let old = json!({"type":"doc","version":1,"content":[p("one","a"),p("two ","b"),p("three","c")]});
        let new = json!({"type":"doc","version":1,"content":[bare("one"),bare("added"),bare("two"),bare("THREE")]});
        let got = merge(&old, &new);
        assert_eq!(got["content"][0], old["content"][0]);
        assert_eq!(got["content"][2], old["content"][1], "trailing space and id kept");
        assert_eq!(got["content"][3]["attrs"]["localId"], "c");
        assert_eq!(got["content"][3]["content"][0]["text"], "THREE");
    }
}
