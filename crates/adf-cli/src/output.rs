//! Text for the reader. Everything that came from Atlassian is put between
//! markers with a random id, so text in a ticket cannot pretend to be the end
//! of the ticket.

use crate::args::Args;
use crate::vault;
use adf_core::rules::Report;

/// Remove characters that can hide text or control the terminal.
pub fn clean(s: &str) -> (String, usize) {
    let mut hidden = 0;
    let out = s
        .chars()
        .filter(|&c| {
            let bad = match c {
                '\n' | '\t' => false,
                '\r' => return false,
                c if c.is_control() => true,
                '\u{200b}' | '\u{200e}' | '\u{200f}' | '\u{2060}'..='\u{2064}' | '\u{feff}' | '\u{ad}' => true,
                '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' => true,
                '\u{e0000}'..='\u{e01ef}' => true,
                _ => false,
            };
            hidden += usize::from(bad);
            !bad
        })
        .collect();
    (out, hidden)
}

/// Split chunks into parts of at most `max` characters, between chunks when
/// possible and between lines when one chunk is too long.
fn parts(chunks: &[String], max: usize) -> Vec<String> {
    let mut out: Vec<String> = vec![String::new()];
    let mut size = 0;
    let mut add = |piece: &str, sep: &str| {
        let n = piece.chars().count() + sep.len();
        if size > 0 && size + n > max {
            out.push(String::new());
            size = 0;
        }
        let last = out.last_mut().expect("never empty");
        if size > 0 {
            last.push_str(sep);
        }
        last.push_str(piece);
        size += n;
    };
    for c in chunks {
        if c.chars().count() <= max {
            add(c, "\n\n");
            continue;
        }
        for (i, l) in c.split('\n').enumerate() {
            let cs: Vec<char> = l.chars().collect();
            if cs.is_empty() {
                add("", "\n");
            }
            for (j, piece) in cs.chunks(max).enumerate() {
                let sep = if j > 0 { "" } else if i == 0 { "\n\n" } else { "\n" };
                add(&piece.iter().collect::<String>(), sep);
            }
        }
    }
    out
}

pub struct Page<'a> {
    pub source: String,
    pub chunks: Vec<String>,
    pub report: Report,
    pub notes: Vec<String>,
    pub max: usize,
    pub args: &'a Args,
}

impl Page<'_> {
    pub fn print(mut self) -> crate::error::Res<()> {
        let mut bad = 0;
        for c in &mut self.chunks {
            let (s, n) = clean(c);
            *c = s;
            bad += n;
        }
        if bad > 0 {
            self.report.hide("invisible characters", bad);
        }
        let all = parts(&self.chunks, self.max);
        let n = self.args.number("part")?.unwrap_or(1);
        if n == 0 || n > all.len() {
            return crate::error::usage(format!("--part must be from 1 to {}", all.len()));
        }
        let id = vault::random_hex();
        println!("<external id={id} source=\"{}\">\n{}\n</external id={id}>", self.source, all[n - 1].trim_matches('\n'));
        if n < all.len() {
            println!("[part {n} of {}. Next: {}]", all.len(), self.args.again(&["part"], &format!("--part {}", n + 1)));
        }
        if !self.report.hidden.is_empty() {
            let raw = self.args.again(&["raw", "part", "profile"], "--raw");
            println!("[hidden by rules: {}. Full text: {raw}]", self.report.summary());
        }
        for n in &self.notes {
            println!("[{n}]");
        }
        Ok(())
    }
}

/// `2026-12-01T10:22:33.000+0200` to `2026-12-01 10:22`.
pub fn when(s: &str) -> String {
    match (s.get(..10), s.get(11..16)) {
        (Some(d), Some(t)) => format!("{d} {t}"),
        _ => s.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invisible_text_is_removed_and_counted() {
        assert_eq!(clean("a\u{1b}[31mb\u{200b}c\u{e0041}\n"), ("a[31mbc\n".into(), 3));
        assert_eq!(clean("Привіт 👩‍👩‍👧 é\r\n"), ("Привіт 👩‍👩‍👧 é\n".into(), 0));
    }

    #[test]
    fn long_text_is_split_without_loss() {
        let chunks: Vec<String> = (0..50).map(|i| format!("block {i} {}", "x".repeat(i * 9))).collect();
        let p = parts(&chunks, 1000);
        assert!(p.len() > 5 && p.iter().all(|s| s.chars().count() <= 1010));
        assert_eq!(p.join("\n\n"), chunks.join("\n\n"));
        let one = vec!["é".repeat(2500)];
        assert_eq!(parts(&one, 1000).concat(), one[0]);
        assert_eq!(parts(&[], 1000), [""]);
    }
}
