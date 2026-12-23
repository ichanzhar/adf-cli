//! Turns hex colors into names, by hue. "red" covers dark red, bright red and
//! the pale red used for backgrounds.

pub const NAMES: &[&str] =
    &["red", "orange", "yellow", "green", "teal", "blue", "purple", "pink", "gray", "black", "white"];

pub fn is_hex(s: &str) -> bool {
    s.len() == 7 && s.starts_with('#') && s[1..].bytes().all(|b| b.is_ascii_hexdigit())
}

pub fn name(hex: &str) -> &'static str {
    if !is_hex(hex) {
        return "unknown";
    }
    let part = |i: usize| f64::from(u8::from_str_radix(&hex[i..i + 2], 16).unwrap_or(0)) / 255.0;
    let (r, g, b) = (part(1), part(3), part(5));
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let (light, chroma) = ((max + min) / 2.0, max - min);
    let sat = if chroma == 0.0 { 0.0 } else { chroma / (1.0 - (2.0 * light - 1.0).abs()) };
    // Jira's default text color is a very dark navy, so dark means black.
    if light < 0.2 && chroma < 0.3 {
        return "black";
    }
    if sat < 0.2 || (sat < 0.3 && chroma < 0.2) {
        // Dark gray such as #333333 is ordinary text pasted from another tool,
        // so it counts as black. A rule that drops gray must not hide it.
        return match light {
            l if l > 0.97 => "white",
            l if l < 0.38 => "black",
            _ => "gray",
        };
    }
    let hue = 60.0
        * if max == r {
            ((g - b) / chroma).rem_euclid(6.0)
        } else if max == g {
            (b - r) / chroma + 2.0
        } else {
            (r - g) / chroma + 4.0
        };
    match hue {
        h if !(20.0..345.0).contains(&h) => "red",
        h if h < 38.0 => "orange",
        h if h < 70.0 => "yellow",
        h if h < 165.0 => "green",
        h if h < 196.0 => "teal",
        h if h < 245.0 => "blue",
        h if h < 300.0 => "purple",
        _ => "pink",
    }
}

/// The hex value written when Markdown names a color, e.g. `{color=red}`.
pub fn hex_for(name: &str) -> Option<&'static str> {
    Some(match name {
        "red" => "#ff5630",
        "orange" => "#ff991f",
        "yellow" => "#ffc400",
        "green" => "#36b37e",
        "teal" => "#00b8d9",
        "blue" => "#4c9aff",
        "purple" => "#6554c0",
        "pink" => "#cd519d",
        "gray" | "grey" => "#97a0af",
        "black" => "#172b4d",
        "white" => "#ffffff",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jira_palette_gets_sensible_names() {
        let cases = [
            ("red", "#ff5630 #de350b #bf2600 #ffbdad #ffebe6 #ff0000 #ae2e24 #c9372c #8b0000"),
            ("orange", "#ff991f #ff8b00 #a54800"),
            ("yellow", "#ffc400 #ffab00 #7f5f01 #fff0b3"),
            ("green", "#36b37e #006644 #00875a #57d9a3 #abf5d1 #00ff00"),
            ("teal", "#00b8d9 #008da6"),
            ("blue", "#4c9aff #0747a6 #deebff #0000ff"),
            ("purple", "#6554c0 #403294 #5e4db2"),
            ("pink", "#cd519d #943d73"),
            ("gray", "#97a0af #6b778c #f4f5f7 #808080 #999999"),
            ("black", "#172b4d #091e42 #42526e #000000 #333333 #555555"),
            ("white", "#ffffff"),
        ];
        for (want, list) in cases {
            for hex in list.split(' ') {
                assert_eq!(name(hex), want, "{hex}");
            }
        }
    }

    #[test]
    fn written_colors_read_back_as_the_same_name() {
        for n in NAMES {
            assert_eq!(name(hex_for(n).unwrap()), *n);
        }
    }

    #[test]
    fn bad_input_is_unknown() {
        for s in ["", "red", "#fff", "#gggggg", "#фыва12"] {
            assert_eq!(name(s), "unknown");
        }
    }
}
