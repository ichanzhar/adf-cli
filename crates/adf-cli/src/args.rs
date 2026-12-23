//! A small argument reader: words, `--flag value`, `--flag=value`, `--switch`.
//! Unknown flags are errors, so a typo never goes unnoticed.

use crate::error::{usage, Res};

const SWITCHES: &[&str] = &["raw", "json", "adf", "force", "dry-run", "internal", "allow-removal", "here", "passphrase", "help"];
const VALUES: &[&str] = &[
    "out", "comments", "part", "profile", "fields", "limit", "style", "file", "id", "title", "space", "parent", "project", "type",
    "summary", "labels", "field", "message", "hours",
];

pub struct Args {
    pub words: Vec<String>,
    flags: Vec<(String, String)>,
}

impl Args {
    pub fn parse(argv: &[String]) -> Res<Args> {
        let mut out = Args { words: vec![], flags: vec![] };
        let mut it = argv.iter();
        while let Some(a) = it.next() {
            let Some(f) = a.strip_prefix("--") else {
                if a == "-h" {
                    out.flags.push(("help".into(), String::new()));
                } else if a.starts_with('-') && a.len() > 1 && !a[1..].starts_with(|c: char| c.is_ascii_digit()) {
                    return usage(format!("unknown flag {a}"));
                } else {
                    out.words.push(a.clone());
                }
                continue;
            };
            let (name, inline) = f.split_once('=').map_or((f, None), |(n, v)| (n, Some(v.to_string())));
            if SWITCHES.contains(&name) {
                if inline.is_some() {
                    return usage(format!("--{name} takes no value"));
                }
                out.flags.push((name.into(), String::new()));
            } else if VALUES.contains(&name) {
                let v = match inline {
                    Some(v) => v,
                    None => match it.next() {
                        Some(v) => v.clone(),
                        None => return usage(format!("--{name} needs a value")),
                    },
                };
                out.flags.push((name.into(), v));
            } else {
                return usage(format!("unknown flag --{name}"));
            }
        }
        Ok(out)
    }

    pub fn on(&self, name: &str) -> bool {
        self.flags.iter().any(|(n, _)| n == name)
    }

    pub fn get(&self, name: &str) -> Option<&str> {
        self.flags.iter().rev().find(|(n, _)| n == name).map(|(_, v)| v.as_str())
    }

    pub fn all(&self, name: &str) -> Vec<&str> {
        self.flags.iter().filter(|(n, _)| n == name).map(|(_, v)| v.as_str()).collect()
    }

    pub fn need(&self, name: &str) -> Res<&str> {
        self.get(name).map_or_else(|| usage(format!("--{name} is required")), Ok)
    }

    pub fn number(&self, name: &str) -> Res<Option<usize>> {
        match self.get(name) {
            None => Ok(None),
            Some(v) => v.parse().map(Some).or_else(|_| usage(format!("--{name} must be a number"))),
        }
    }

    /// Refuse flags that this command does not use.
    pub fn allow(&self, names: &[&str]) -> Res<()> {
        match self.flags.iter().find(|(n, _)| !names.contains(&n.as_str())) {
            Some((n, _)) => usage(format!("--{n} does not apply here")),
            None => Ok(()),
        }
    }

    /// The same command again, with `extra` flags instead of `without`.
    pub fn again(&self, without: &[&str], extra: &str) -> String {
        let mut s = String::from("adf");
        for w in &self.words {
            s.push(' ');
            s.push_str(&quote(w));
        }
        for (n, v) in self.flags.iter().filter(|(n, _)| !without.contains(&n.as_str())) {
            s.push_str(&format!(" --{n}"));
            if !SWITCHES.contains(&n.as_str()) {
                s.push_str(&format!(" {}", quote(v)));
            }
        }
        format!("{s} {extra}")
    }
}

fn quote(s: &str) -> String {
    let safe = !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_./:@,=%+".contains(&b));
    if safe { s.to_string() } else { format!("'{}'", s.replace('\'', r"'\''")) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(s: &[&str]) -> Res<Args> {
        Args::parse(&s.iter().map(|x| x.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn reads_flags_and_words() {
        let a = args(&["read", "search", "project = PAY", "--limit=5", "--raw", "--part", "1"]).unwrap();
        assert_eq!(a.words, ["read", "search", "project = PAY"]);
        assert_eq!(a.number("limit").unwrap(), Some(5));
        assert_eq!(a.again(&["part"], "--part 2"), "adf read search 'project = PAY' --limit 5 --raw --part 2");
    }

    #[test]
    fn refuses_mistakes() {
        assert!(args(&["--limt", "5"]).is_err());
        assert!(args(&["--limit"]).is_err());
        assert!(args(&["-x"]).is_err());
        assert!(args(&["--raw"]).unwrap().allow(&["json"]).is_err());
    }
}
