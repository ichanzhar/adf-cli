//! Random documents must survive ADF -> Markdown -> ADF, and random text must
//! never crash the parser. The generator is tiny and seeded, so a failure
//! can be repeated: ADF_FUZZ=100000 cargo test --release fuzz

use adf_core::{markdown::to_adf, node, render};
use serde_json::{json, Value};

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    fn chance(&mut self, pct: usize) -> bool {
        self.below(100) < pct
    }
    fn pick<'a, T>(&mut self, xs: &'a [T]) -> &'a T {
        &xs[self.below(xs.len())]
    }
}

const WORDS: &[&str] = &[
    "retry", "limit", " ", " ", " ", "*", "**", "_", "__", "~~", "~", "`", "``", "[", "]", "(", ")", "{", "}", "{{", "{{adf:", "\\", "|",
    "#", "# ", "- ", "1. ", "12) ", "> ", ":::", ":::info", "---", "<", ">", "<https://x.io>", "@", "@[", "!", "![", "a_b", "é", "Привіт", "🙂",
    "%adf ", "%adf empty", "```", "[x](y)", "[a]{bold}", "\u{a0}", "+", "=", "2.", "\t", "<important>", "\r",
];

fn words(r: &mut Rng) -> String {
    (0..1 + r.below(5)).map(|_| *r.pick(WORDS)).collect()
}

fn marks(r: &mut Rng) -> Vec<Value> {
    let mut out = Vec::new();
    if r.chance(12) {
        out.push(json!({"type":"code"}));
    } else {
        for m in ["strong", "em", "strike", "underline"] {
            if r.chance(18) {
                out.push(json!({"type": m}));
            }
        }
        if r.chance(15) {
            out.push(json!({"type":"textColor","attrs":{"color": *r.pick(&["#FF5630","#172b4d","#bf2600"])}}));
        }
        if r.chance(5) {
            out.push(json!({"type":"backgroundColor","attrs":{"color":"#fff0b3"}}));
        }
        if r.chance(5) {
            out.push(json!({"type":"subsup","attrs":{"type": *r.pick(&["sub","sup"])}}));
        }
        if r.chance(3) {
            out.push(json!({"type":"annotation","attrs":{"id":"c1","annotationType":"inlineComment"}}));
        }
    }
    if r.chance(8) {
        out.push(json!({"type":"link","attrs":{"href": *r.pick(&["https://x.io/a(b)c", "https://x.io/?q=a|b", "/rel\\ative"])}}));
    }
    out
}

fn inline(r: &mut Rng, breaks: bool) -> Vec<Value> {
    (0..r.below(6))
        .map(|_| match r.below(20) {
            0 if breaks => json!({"type":"hardBreak"}),
            1 => json!({"type":"mention","attrs":{"id":"557058:ab-1","text":"@Ann (QA)","accessLevel":""}}),
            2 => json!({"type":"mention","attrs":{"id":"557058:ab-1","text":"@Ann Lee","accessLevel":""}}),
            3 => json!({"type":"status","attrs":{"text":"DONE }} |","color":"green","localId":"q"}}),
            4 => json!({"type":"emoji","attrs":{"shortName":":x:","id":"1","text":"x"}}),
            5 => json!({"type":"inlineCard","attrs":{"url":"https://x.io/browse/A-1"}}),
            _ => node::text(&words(r), &marks(r)),
        })
        .collect()
}

fn para(r: &mut Rng, breaks: bool) -> Value {
    let mut p = node::block("paragraph", inline(r, breaks));
    if r.chance(20) {
        p["attrs"] = json!({"localId": format!("{:x}", r.next())});
    }
    if r.chance(3) {
        p["marks"] = json!([{"type":"alignment","attrs":{"align":"center"}}]);
    }
    p
}

fn many(r: &mut Rng, depth: usize, kinds: &[&str]) -> Vec<Value> {
    (0..1 + r.below(3)).map(|_| { let k = *r.pick(kinds); block(r, depth, k) }).collect()
}

fn block(r: &mut Rng, d: usize, k: &str) -> Value {
    const ANY: &[&str] = &["paragraph", "paragraph", "paragraph", "heading", "bulletList", "orderedList", "codeBlock", "panel", "expand", "blockquote", "table", "rule", "taskList", "layoutSection", "extension", "mediaSingle"];
    const IN_LIST: &[&str] = &["paragraph", "bulletList", "orderedList", "codeBlock", "mediaSingle"];
    if d > 4 {
        return para(r, true);
    }
    match k {
        "any" => { let k = *r.pick(ANY); block(r, d, k) }
        "heading" => { let mut h = node::block("heading", inline(r, true)); h["attrs"] = json!({"level": 1 + r.below(6)}); h }
        "bulletList" | "orderedList" => {
            let items = (0..1 + r.below(3)).map(|_| {
                let mut c = vec![para(r, true)];
                if r.chance(40) { c.extend(many(r, d + 1, IN_LIST)); }
                if r.chance(5) { c.remove(0); }
                if c.is_empty() { c.push(para(r, true)); }
                node::block("listItem", c)
            }).collect();
            let mut l = node::block(k, items);
            if k == "orderedList" && r.chance(40) { l["attrs"] = json!({"order": *r.pick(&[1, 3, 9])}); }
            l
        }
        "codeBlock" => {
            let t = *r.pick(&["fn a() {}\n\n    b\n", "```\nx\n```", ":::info\nx\n:::", "\n", "a\n  \nb", "- x\n# y"]);
            let mut c = node::block("codeBlock", vec![node::text(t, &[])]);
            if r.chance(60) { c["attrs"] = json!({"language": *r.pick(&["rust", "adf", "c++"])}); }
            c
        }
        "panel" => { let mut p = node::block("panel", many(r, d + 1, &["paragraph", "bulletList", "codeBlock", "heading"])); p["attrs"] = json!({"panelType": *r.pick(&["info", "warning", "custom"])}); p }
        "expand" => { let mut p = node::block("expand", many(r, d + 1, &["paragraph", "panel", "table", "orderedList"])); p["attrs"] = json!({"title": words(r)}); p }
        "blockquote" => node::block("blockquote", many(r, d + 1, &["paragraph", "bulletList", "codeBlock"])),
        "table" => {
            let (w, h, rich) = (1 + r.below(3), 1 + r.below(3), r.chance(20));
            let head = r.below(4);
            let rows = (0..h).map(|y| node::block("tableRow", (0..w).map(|x| {
                let th = match head { 0 => y == 0, 1 => x == 0, 2 => x == 0 || y == 0, _ => false };
                let c = if rich { many(r, d + 1, &["paragraph", "bulletList"]) } else { vec![para(r, false)] };
                let mut c = node::block(if th { "tableHeader" } else { "tableCell" }, c);
                c["attrs"] = if r.chance(5) { json!({"colspan": 2}) } else { json!({"colwidth": [100 + x]}) };
                c
            }).collect())).collect();
            let mut t = node::block("table", rows);
            if r.chance(60) { t["attrs"] = json!({"layout": "default", "isNumberColumnEnabled": false, "localId": "z"}); }
            t
        }
        "rule" => json!({"type": "rule"}),
        "taskList" => json!({"type":"taskList","attrs":{"localId":"t"},"content":[{"type":"taskItem","attrs":{"localId":"i","state":"TODO"},"content": inline(r, false)}]}),
        "layoutSection" => { let c = (0..2).map(|_| { let mut c = node::block("layoutColumn", many(r, d + 1, &["any"])); c["attrs"] = json!({"width": 50}); c }).collect(); node::block("layoutSection", c) }
        "extension" => json!({"type":"extension","attrs":{"extensionType":"com.atlassian.confluence.macro.core","extensionKey":"toc","parameters":{"macroParams":{"x":{"value":"```"}}}}}),
        "mediaSingle" => json!({"type":"mediaSingle","attrs":{"layout":"center"},"content":[{"type":"media","attrs":{"id":"m","type":"file","collection":"c"}}]}),
        _ => para(r, true),
    }
}

fn rounds(default: usize) -> usize {
    std::env::var("ADF_FUZZ").ok().and_then(|v| v.parse().ok()).unwrap_or(default)
}

#[test]
fn fuzz_documents_survive_editing() {
    let (mut top, mut raw) = (0, 0);
    for seed in 1..=rounds(4000) as u64 {
        let mut r = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        let doc = node::doc(many(&mut r, 0, &["any"]));
        let md = render::to_edit(&doc);
        let back = to_adf(&md).unwrap_or_else(|e| panic!("seed {seed}: {e}\n{md}"));
        assert!(node::same(&back, &doc), "seed {seed}\n--- markdown\n{md}\n--- want\n{}\n--- got\n{}", node::normalize(&doc), node::normalize(&back));
        // Rendering what we parsed must be stable as well.
        let again = to_adf(&render::to_edit(&back)).unwrap();
        assert!(node::same(&again, &doc), "seed {seed}: second pass differs");
        assert!(!(md.contains("\"type\":\"doc\"")), "seed {seed}: whole document went raw: {}", node::children(&doc).iter().map(|n| render::to_edit(&node::doc(vec![n.clone()]))).collect::<Vec<_>>().join("\n=====\n"));
        for n in node::children(&doc) {
            if ["paragraph", "heading", "bulletList", "orderedList"].contains(&node::kind(n)) && n.get("marks").is_none() {
                top += 1;
                raw += usize::from(render::to_edit(&node::doc(vec![n.clone()])).starts_with("```adf"));
            }
        }
        render::to_view(&doc);
    }
    println!("text blocks written as raw ADF: {raw} of {top}");
    assert!(raw * 100 < top * 12, "too many blocks fall back to raw ADF: {raw} of {top}");
}

#[test]
fn fuzz_parser_never_panics() {
    for seed in 1..=rounds(20_000) as u64 {
        let mut r = Rng(seed.wrapping_mul(0xD134_2543_DE82_EF95));
        let n = 1 + r.below(30);
        let s: String = (0..n).map(|_| if r.chance(25) { "\n" } else if r.chance(10) { "  " } else { *r.pick(WORDS) }).collect();
        if let Ok(doc) = to_adf(&s) {
            let back = to_adf(&render::to_edit(&doc)).unwrap_or_else(|e| panic!("seed {seed}: {e}\n{s:?}"));
            assert!(node::same(&back, &doc), "seed {seed}\n{s:?}\n{}", render::to_edit(&doc));
        }
    }
}

#[test]
fn hostile_nesting_is_quick() {
    let mut n = json!({"type":"paragraph","content":[{"type":"text","text":"x"}]});
    for i in 0..55 {
        n = json!({"type": if i % 2 == 0 {"panel"} else {"expand"}, "attrs":{"panelType":"odd","title":"a\nb"}, "content":[n]});
    }
    let doc = node::doc(vec![n]);
    let t = std::time::Instant::now();
    let md = render::to_edit(&doc);
    assert!(node::same(&to_adf(&md).unwrap(), &doc));
    render::to_view(&doc);
    assert!(t.elapsed().as_secs() < 5);
    let t = std::time::Instant::now();
    for s in ["*a ", "[", "[a]{bold", "~~a ", "`", "{{adf:", "@[", "**a *b "] {
        let _ = to_adf(&s.repeat(4000));
    }
    assert!(t.elapsed().as_secs() < 60, "{:?}", t.elapsed());
}
