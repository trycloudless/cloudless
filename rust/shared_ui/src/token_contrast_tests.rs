//! WCAG contrast check over `tokens.css` (UX-A11Y-03 / D11).
//!
//! The colour tokens are CSS custom properties, so nothing in the compiler stops a
//! later edit from making text unreadable again. This test parses the real file
//! (`include_str!`), computes the WCAG 2.x contrast ratio of every token that is
//! used as a text colour against every background text sits on, and requires at
//! least 4.5:1 (WCAG AA for normal text), per theme.
//!
//! Text tokens checked ([`TEXT_TOKENS`]), chosen from the tokens that appear as
//! `text-*` classes in the UI: `text-primary`, `text-secondary` (body text),
//! `primary` and `primary-light` (links, active nav and tabs), `accent` and
//! `accent-light` (success-ish links and hover text), `error`, `warning`,
//! `success`, `info` (status text).
//!
//! Backgrounds ([`BACKGROUNDS`]): `bg` (the page), `surface` (cards; it is
//! translucent, so it is composited over `bg` first) and `surface-elevated`
//! (raised panels).
//!
//! Pairs that are known to fail and whose fix is a design decision (dark-theme
//! values are out of scope for D11) are listed in [`KNOWN_EXCEPTIONS`]. A second
//! test checks that every exception still fails, so a fixed pair can't stay
//! silently exempt.

/// The token file, read at compile time so the test always checks the real values.
const TOKENS_CSS: &str = include_str!("../tokens.css");

/// Minimum contrast ratio for normal-size text (WCAG 2.x AA).
const MIN_TEXT_CONTRAST: f64 = 4.5;

/// Tokens used as text colours (without the `--color-` prefix).
const TEXT_TOKENS: &[&str] = &[
    "text-primary",
    "text-secondary",
    "primary",
    "primary-light",
    "accent",
    "accent-light",
    "error",
    "warning",
    "success",
    "info",
];

/// Backgrounds text is drawn on (without the `--color-` prefix).
const BACKGROUNDS: &[&str] = &["bg", "surface", "surface-elevated"];

/// (theme, text token, background) pairs that currently fail 4.5:1 and are left
/// for Rohit to decide. Do not add to this list to make a new failure pass.
const KNOWN_EXCEPTIONS: &[(&str, &str, &str)] = &[
    // Light: D11 deliberately changed only six values; error (#dc2626) was not one
    // of them and is 4.41:1 on the raised surface.
    ("light", "error", "surface-elevated"),
    // Light: D11's accent-light #059669 is about 3.6:1. It is used for hover text
    // and gradients; reaching 4.5:1 needs a darker shade than D11 chose.
    ("light", "accent-light", "bg"),
    ("light", "accent-light", "surface"),
    ("light", "accent-light", "surface-elevated"),
    // Dark theme is unchanged by D11. primary #6366f1 is 4.0:1 on the page and
    // lower on cards.
    ("dark", "primary", "bg"),
    ("dark", "primary", "surface"),
    ("dark", "primary", "surface-elevated"),
    // Dark: error #ef4444 passes on the page (4.74) but not on cards.
    ("dark", "error", "surface"),
    ("dark", "error", "surface-elevated"),
    // Dark: success #16a34a is 4.45:1 on the raised surface.
    ("dark", "success", "surface-elevated"),
];

/// An sRGB colour with alpha, channels 0-255 and alpha 0-1.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Rgba {
    r: f64,
    g: f64,
    b: f64,
    a: f64,
}

/// Parse `#rgb`, `#rrggbb`, `rgb(r, g, b)` or `rgba(r, g, b, a)`. Returns `None`
/// for anything else (shadows, sizes), which the caller treats as "not a colour".
fn parse_color(value: &str) -> Option<Rgba> {
    let v = value.trim();
    if let Some(hex) = v.strip_prefix('#') {
        let expanded: String = match hex.len() {
            3 => hex.chars().flat_map(|c| [c, c]).collect(),
            6 => hex.to_string(),
            _ => return None,
        };
        let channel = |i: usize| u8::from_str_radix(&expanded[i..i + 2], 16).ok();
        return Some(Rgba {
            r: f64::from(channel(0)?),
            g: f64::from(channel(2)?),
            b: f64::from(channel(4)?),
            a: 1.0,
        });
    }
    let inner = v
        .strip_prefix("rgba(")
        .or_else(|| v.strip_prefix("rgb("))?
        .strip_suffix(')')?;
    let parts: Vec<f64> = inner
        .split(',')
        .map(|p| p.trim().parse::<f64>())
        .collect::<Result<_, _>>()
        .ok()?;
    match parts.as_slice() {
        [r, g, b] => Some(Rgba {
            r: *r,
            g: *g,
            b: *b,
            a: 1.0,
        }),
        [r, g, b, a] => Some(Rgba {
            r: *r,
            g: *g,
            b: *b,
            a: *a,
        }),
        _ => None,
    }
}

/// Collect the `--name: value` declarations of every `[data-theme="<theme>"]`
/// block in `css` (the file has two per theme: colours and elevation).
fn theme_vars(css: &str, theme: &str) -> Vec<(String, String)> {
    let selector = format!("[data-theme=\"{theme}\"]");
    let mut vars = Vec::new();
    let mut rest = css;
    while let Some(pos) = rest.find(&selector) {
        let after = &rest[pos + selector.len()..];
        let Some(open) = after.find('{') else { break };
        let Some(close) = after[open..].find('}') else {
            break;
        };
        let body = &after[open + 1..open + close];
        for decl in body.split(';') {
            // Drop comments that precede a declaration in the same chunk.
            let decl = match decl.rfind("*/") {
                Some(i) => &decl[i + 2..],
                None => decl,
            };
            if let Some((name, value)) = decl.trim().split_once(':')
                && name.trim().starts_with("--")
            {
                vars.push((name.trim().to_string(), value.trim().to_string()));
            }
        }
        rest = &after[open + close..];
    }
    vars
}

/// Look up `--color-<token>` in a theme's declarations and parse it as a colour.
fn token(vars: &[(String, String)], name: &str) -> Option<Rgba> {
    let key = format!("--color-{name}");
    vars.iter()
        .find(|(k, _)| *k == key)
        .and_then(|(_, v)| parse_color(v))
}

/// Composite a (possibly translucent) colour over an opaque one ("source over").
fn over(top: Rgba, below: Rgba) -> Rgba {
    let mix = |t: f64, b: f64| t * top.a + b * (1.0 - top.a);
    Rgba {
        r: mix(top.r, below.r),
        g: mix(top.g, below.g),
        b: mix(top.b, below.b),
        a: 1.0,
    }
}

/// WCAG 2.x relative luminance of an opaque sRGB colour.
fn relative_luminance(c: Rgba) -> f64 {
    let lin = |v: f64| {
        let s = v / 255.0;
        if s <= 0.04045 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * lin(c.r) + 0.7152 * lin(c.g) + 0.0722 * lin(c.b)
}

/// WCAG 2.x contrast ratio between two opaque colours (1.0 to 21.0).
fn contrast_ratio(a: Rgba, b: Rgba) -> f64 {
    let (la, lb) = (relative_luminance(a), relative_luminance(b));
    let (hi, lo) = if la > lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

/// Every (theme, text token, background) pair with its contrast ratio. Translucent
/// backgrounds are composited over the page background first. Panics if a token
/// is missing, so a rename can't make the test pass by checking nothing.
fn all_pairs() -> Vec<(&'static str, &'static str, &'static str, f64)> {
    let mut out = Vec::new();
    for theme in ["light", "dark"] {
        let vars = theme_vars(TOKENS_CSS, theme);
        let page = token(&vars, "bg").unwrap_or_else(|| panic!("{theme}: --color-bg missing"));
        for bg_name in BACKGROUNDS {
            let bg = token(&vars, bg_name)
                .unwrap_or_else(|| panic!("{theme}: --color-{bg_name} missing"));
            let bg = over(bg, page);
            for text_name in TEXT_TOKENS {
                let fg = token(&vars, text_name)
                    .unwrap_or_else(|| panic!("{theme}: --color-{text_name} missing"));
                out.push((
                    theme,
                    *text_name,
                    *bg_name,
                    contrast_ratio(over(fg, bg), bg),
                ));
            }
        }
    }
    out
}

/// Whether a pair is on the known-exception list.
fn is_exception(theme: &str, text: &str, bg: &str) -> bool {
    KNOWN_EXCEPTIONS
        .iter()
        .any(|(t, x, b)| *t == theme && *x == text && *b == bg)
}

/// The formula matches the WCAG reference points: black on white is 21:1, a colour
/// on itself is 1:1.
#[test]
fn contrast_formula_reference_points() {
    let white = Rgba {
        r: 255.0,
        g: 255.0,
        b: 255.0,
        a: 1.0,
    };
    let black = Rgba {
        r: 0.0,
        g: 0.0,
        b: 0.0,
        a: 1.0,
    };
    assert!((contrast_ratio(black, white) - 21.0).abs() < 1e-9);
    assert!((contrast_ratio(white, white) - 1.0).abs() < 1e-9);
    // #767676 on white is the well-known 4.54:1 "lightest AA grey".
    let grey = parse_color("#767676").expect("valid hex");
    let ratio = contrast_ratio(grey, white);
    assert!((ratio - 4.54).abs() < 0.01, "got {ratio}");
}

/// The parser handles the colour forms tokens.css uses, and compositing a
/// translucent white over black gives the expected grey.
#[test]
fn parse_and_composite_colours() {
    assert_eq!(
        parse_color("#fff"),
        Some(Rgba {
            r: 255.0,
            g: 255.0,
            b: 255.0,
            a: 1.0
        })
    );
    assert_eq!(
        parse_color("rgba(30, 41, 59, 0.6)"),
        Some(Rgba {
            r: 30.0,
            g: 41.0,
            b: 59.0,
            a: 0.6
        })
    );
    assert_eq!(parse_color("0 4px 12px"), None);
    let half_white = Rgba {
        r: 255.0,
        g: 255.0,
        b: 255.0,
        a: 0.5,
    };
    let black = Rgba {
        r: 0.0,
        g: 0.0,
        b: 0.0,
        a: 1.0,
    };
    assert_eq!(over(half_white, black).r, 127.5);
}

/// D11: the light-theme values were darkened to the agreed shades. This pins them
/// so the copy in cloudless-hosting can be checked against the same numbers.
#[test]
fn light_theme_uses_d11_values() {
    let vars = theme_vars(TOKENS_CSS, "light");
    for (name, hex) in [
        ("primary-light", "#4338ca"),
        ("accent", "#047857"),
        ("accent-light", "#059669"),
        ("warning", "#b45309"),
        ("success", "#15803d"),
        ("info", "#0e7490"),
    ] {
        assert_eq!(token(&vars, name), parse_color(hex), "light --color-{name}");
    }
}

/// UX-A11Y-03: every text token is at least 4.5:1 on every background, in both
/// themes, except the documented exceptions. Prints every failing pair.
#[test]
fn text_tokens_meet_wcag_aa() {
    let failures: Vec<String> = all_pairs()
        .into_iter()
        .filter(|(theme, text, bg, ratio)| {
            *ratio < MIN_TEXT_CONTRAST && !is_exception(theme, text, bg)
        })
        .map(|(theme, text, bg, ratio)| format!("{theme}: {text} on {bg} = {ratio:.2}:1"))
        .collect();
    assert!(
        failures.is_empty(),
        "text tokens below {MIN_TEXT_CONTRAST}:1:\n{}",
        failures.join("\n")
    );
}

/// Every known exception must still fail; once a pair is fixed, remove it from
/// [`KNOWN_EXCEPTIONS`] so it is checked again.
#[test]
fn known_exceptions_are_still_needed() {
    let pairs = all_pairs();
    for (theme, text, bg) in KNOWN_EXCEPTIONS {
        let ratio = pairs
            .iter()
            .find(|(t, x, b, _)| t == theme && x == text && b == bg)
            .map(|p| p.3)
            .unwrap_or_else(|| panic!("exception {theme}/{text}/{bg} is not a checked pair"));
        assert!(
            ratio < MIN_TEXT_CONTRAST,
            "{theme}: {text} on {bg} now passes ({ratio:.2}:1); remove it from KNOWN_EXCEPTIONS"
        );
    }
}

/// Form controls (`<select>`, text inputs) draw `text-primary` on `input`, and
/// `input` is translucent in the dark theme, so it is composited over each
/// backdrop a control sits on: the page, and a card (`surface` over the page).
/// Open select options use `surface-elevated`, covered by
/// [`text_tokens_meet_wcag_aa`]. Every pair must reach 4.5:1 in both themes.
#[test]
fn control_text_on_input_meets_wcag_aa() {
    for theme in ["light", "dark"] {
        let vars = theme_vars(TOKENS_CSS, theme);
        let get = |name: &str| {
            token(&vars, name).unwrap_or_else(|| panic!("{theme}: --color-{name} missing"))
        };
        let page = get("bg");
        let card = over(get("surface"), page);
        for (backdrop_name, backdrop) in [("bg", page), ("surface", card)] {
            let field = over(get("input"), backdrop);
            let ratio = contrast_ratio(over(get("text-primary"), field), field);
            assert!(
                ratio >= MIN_TEXT_CONTRAST,
                "{theme}: text-primary on input over {backdrop_name} = {ratio:.2}:1"
            );
        }
    }
}
