//! The file you edit: a short header that says what it is, then Markdown.

use crate::error::{fail, usage, Code, Res};
use std::fs;
use std::io::{Read, Write};

#[derive(Debug, Default, PartialEq)]
pub struct Doc {
    /// Header lines in order, empty for a file written from scratch.
    pub head: Vec<(String, String)>,
    pub body: String,
}

impl Doc {
    pub fn get(&self, k: &str) -> &str {
        self.head.iter().find(|(n, _)| n == k).map_or("", |(_, v)| v)
    }

    pub fn to_text(&self) -> String {
        let mut s = String::from("---\n");
        for (k, v) in &self.head {
            s.push_str(&format!("{k}: {}\n", v.replace(['\n', '\r'], " ")));
        }
        format!("{s}---\n\n{}\n", self.body)
    }

    pub fn parse(text: &str) -> Res<Doc> {
        let text = text.strip_prefix('\u{feff}').unwrap_or(text).replace("\r\n", "\n");
        // Filtered output has gaps. Saving it would delete the hidden text.
        if text.lines().any(|l| l.starts_with("<external id=") || l.starts_with("[hidden by rules:")) {
            return fail(
                Code::Rejected,
                "this file was made from reading output, which can have text left out. Get an editable copy with `adf read ... --out FILE`.",
            );
        }
        let Some(rest) = text.strip_prefix("---\nadf: ") else {
            return Ok(Doc { head: vec![], body: text });
        };
        let rest = format!("adf: {rest}");
        let Some((head, body)) = rest.split_once("\n---\n") else {
            return fail(Code::Rejected, "the header at the top of the file has no closing `---`");
        };
        let head = head
            .lines()
            .map(|l| match l.split_once(':') {
                Some((k, v)) => Ok((k.trim().to_string(), v.trim().to_string())),
                None => fail(Code::Rejected, format!("cannot read the header line \"{l}\"")),
            })
            .collect::<Res<_>>()?;
        Ok(Doc { head, body: body.trim_matches('\n').to_string() })
    }

    pub fn load(path: &str) -> Res<Doc> {
        let mut s = String::new();
        if path == "-" {
            std::io::stdin().read_to_string(&mut s)?;
        } else {
            s = fs::read_to_string(path).or_else(|e| fail(Code::General, format!("{path}: {e}")))?;
        }
        Doc::parse(&s)
    }

    pub fn save(&self, path: &str, force: bool) -> Res<()> {
        let mut o = fs::OpenOptions::new();
        o.write(true);
        if force { o.create(true).truncate(true) } else { o.create_new(true) };
        match o.open(path) {
            Ok(mut f) => Ok(f.write_all(self.to_text().as_bytes())?),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => usage(format!("{path} already exists; add --force to replace it")),
            Err(e) => fail(Code::General, format!("{path}: {e}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_round_trip() {
        let d = Doc { head: vec![("adf".into(), "page".into()), ("title".into(), "A: b --- c".into())], body: "---\n\ntext".into() };
        assert_eq!(Doc::parse(&d.to_text()).unwrap(), d);
        assert_eq!(Doc::parse(&d.to_text().replace('\n', "\r\n")).unwrap(), d);
        let plain = Doc::parse("---\n\nrule first").unwrap();
        assert!(plain.head.is_empty() && plain.body.starts_with("---"));
    }

    #[test]
    fn filtered_output_is_refused() {
        assert!(Doc::parse("<external id=ab source=\"x\">\ntext").is_err());
        assert!(Doc::parse("text\n[hidden by rules: 1 crossed-out]").is_err());
    }
}
