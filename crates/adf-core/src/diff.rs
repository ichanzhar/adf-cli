//! A small line diff, used by `--dry-run`.

pub fn lines(old: &str, new: &str) -> String {
    let (a, b): (Vec<&str>, Vec<&str>) = (old.lines().collect(), new.lines().collect());
    let start = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let end = a[start..].iter().rev().zip(b[start..].iter().rev()).take_while(|(x, y)| x == y).count();
    let (ma, mb) = (&a[start..a.len() - end], &b[start..b.len() - end]);
    let mut out = String::new();
    let mut push = |sign: char, l: &str| {
        out.push(sign);
        out.push(' ');
        out.push_str(l);
        out.push('\n');
    };
    // Very large rewrites: skip the table and show old then new.
    if ma.len().saturating_mul(mb.len()) > 4_000_000 {
        ma.iter().for_each(|l| push('-', l));
        mb.iter().for_each(|l| push('+', l));
        return out;
    }
    let w = mb.len() + 1;
    let mut t = vec![0u32; (ma.len() + 1) * w];
    for i in (0..ma.len()).rev() {
        for j in (0..mb.len()).rev() {
            t[i * w + j] = if ma[i] == mb[j] {
                t[(i + 1) * w + j + 1] + 1
            } else {
                t[(i + 1) * w + j].max(t[i * w + j + 1])
            };
        }
    }
    let (mut i, mut j) = (0, 0);
    while i < ma.len() || j < mb.len() {
        if i < ma.len() && j < mb.len() && ma[i] == mb[j] {
            i += 1;
            j += 1;
        } else if j == mb.len() || (i < ma.len() && t[(i + 1) * w + j] >= t[i * w + j + 1]) {
            push('-', ma[i]);
            i += 1;
        } else {
            push('+', mb[j]);
            j += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn shows_only_changes() {
        assert_eq!(super::lines("a\nb\nc\nd", "a\nx\nc\nd\ne"), "- b\n+ x\n+ e\n");
        assert_eq!(super::lines("same", "same"), "");
    }
}
