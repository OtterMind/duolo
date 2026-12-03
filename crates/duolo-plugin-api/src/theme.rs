//! The color table that themes fill in. These are the CSS variables at the top of `app/src/styles.css`
//! (a test keeps the two identical); the phone app maps the same names to its own palette.
//!
//! A theme must set `bg`, `text` and `accent`. Everything else is optional and, from step 3 of
//! docs/plugin-p0.md on, derived from those three and the theme's `base` (light or dark).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::problem::{Code, Problem};

/// Which built-in palette a theme starts from: decides the derived colors and the system controls.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Base {
    Light,
    #[default]
    Dark,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    Surface,
    Text,
    Status,
    Terminal,
}

/// One color of the table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Token {
    pub name: &'static str,
    pub group: Group,
    /// The value in the default dark theme (what Duolo looks like today).
    pub dark: &'static str,
    /// Written to CSS as `--<name>`. Some colors only exist in their `rgb` form.
    pub hex: bool,
    /// Also written as `--<name>-rgb: r, g, b`, for translucent uses (`rgba(var(--need-rgb), 0.1)`).
    pub rgb: bool,
}

const fn token(name: &'static str, group: Group, dark: &'static str) -> Token {
    Token { name, group, dark, hex: true, rgb: false }
}

const fn with_rgb(name: &'static str, group: Group, dark: &'static str) -> Token {
    Token { name, group, dark, hex: true, rgb: true }
}

const fn rgb_only(name: &'static str, group: Group, dark: &'static str) -> Token {
    Token { name, group, dark, hex: false, rgb: true }
}

use Group::{Status, Surface, Terminal, Text};

/// Every color, in the order of `styles.css`. Additive-only: themes and the phone app depend on the names.
pub const TOKENS: &[Token] = &[
    token("bg", Surface, "#161616"),
    token("side", Surface, "#1b1b1b"),
    token("sunken", Surface, "#1f1f1f"),
    token("raised", Surface, "#222222"),
    token("input", Surface, "#232323"),
    token("hover", Surface, "#262626"),
    token("popover", Surface, "#262626"),
    token("control", Surface, "#2a2a2a"),
    token("active", Surface, "#2e2e2e"),
    token("control-hover", Surface, "#343434"),
    token("line", Surface, "#2a2a2a"),
    token("border", Surface, "#343434"),
    token("line-strong", Surface, "#383838"),
    token("line-focus", Surface, "#4a4a4a"),
    token("selection", Surface, "#34507a"),
    token("text-strong", Text, "#f2f2f2"),
    token("text", Text, "#e4e4e4"),
    token("text-soft", Text, "#cfcfcf"),
    token("muted", Text, "#a3a3a3"),
    token("dim", Text, "#767676"),
    token("placeholder", Text, "#6f6f6f"),
    token("faint", Text, "#555555"),
    token("code", Text, "#e8c08a"),
    token("link", Text, "#8fb2f7"),
    token("link-strong", Text, "#c9d8fb"),
    with_rgb("focus", Text, "#6e9bf5"),
    token("accent-strong", Text, "#1f6feb"),
    token("inverse", Surface, "#e8e8e8"),
    token("inverse-hover", Surface, "#ffffff"),
    token("on-inverse", Text, "#141414"),
    token("on-accent", Text, "#ffffff"),
    token("on-status", Text, "#0d1117"),
    with_rgb("need", Status, "#d29922"),
    token("need-text", Status, "#e3b341"),
    with_rgb("need-deep", Status, "#bb8009"),
    with_rgb("danger", Status, "#f85149"),
    token("danger-text", Status, "#ffa198"),
    token("danger-strong", Status, "#b9504b"),
    token("danger-bg", Status, "#7a3a37"),
    with_rgb("pass", Status, "#3fb950"),
    token("write", Status, "#4493f8"),
    token("review", Status, "#ab7df8"),
    token("review-soft", Status, "#c9a7f5"),
    token("idle", Status, "#9198a1"),
    token("idle-dim", Status, "#656c76"),
    token("ins", Status, "#8fc286"),
    token("del", Status, "#f85149"),
    token("orange", Status, "#d97757"),
    with_rgb("brand", Status, "#07c160"),
    token("brand-hover", Status, "#19cf6f"),
    token("on-brand", Text, "#04210f"),
    rgb_only("diff-add", Status, "#2ea043"),
    rgb_only("diff-hunk", Status, "#388bfd"),
    rgb_only("tint", Surface, "#ffffff"),
    rgb_only("shadow", Surface, "#000000"),
    token("term-foreground", Terminal, "#d6d6d6"),
    token("term-cursor", Terminal, "#d6d6d6"),
    token("term-cursor-accent", Terminal, "#161616"),
    token("term-selection", Terminal, "#3a3a3a"),
    token("term-scrollbar", Terminal, "#333333"),
    token("term-scrollbar-hover", Terminal, "#444444"),
    token("term-scrollbar-active", Terminal, "#4d4d4d"),
    token("term-black", Terminal, "#1e1e1e"),
    token("term-red", Terminal, "#e0716c"),
    token("term-green", Terminal, "#8fc286"),
    token("term-yellow", Terminal, "#d9b45f"),
    token("term-blue", Terminal, "#7aa2d6"),
    token("term-magenta", Terminal, "#c493d1"),
    token("term-cyan", Terminal, "#71bcbc"),
    token("term-white", Terminal, "#d6d6d6"),
    token("term-bright-black", Terminal, "#6b6b6b"),
    token("term-bright-red", Terminal, "#ec8a85"),
    token("term-bright-green", Terminal, "#a6d49d"),
    token("term-bright-yellow", Terminal, "#e6c57a"),
    token("term-bright-blue", Terminal, "#94b8e6"),
    token("term-bright-magenta", Terminal, "#d4aade"),
    token("term-bright-cyan", Terminal, "#8dd0d0"),
    token("term-bright-white", Terminal, "#f2f2f2"),
];

/// The colors every theme must set. `accent` is the public name of `focus`.
pub const REQUIRED: &[&str] = &["bg", "text", "accent"];

/// Names a theme may use that are not token names.
const ALIASES: &[(&str, &str)] = &[("accent", "focus")];

/// Text on the background must reach WCAG AA for body text.
pub const TEXT_CONTRAST: f64 = 4.5;
/// Colors that carry meaning ("needs you", errors, added and removed lines) must stay visible.
pub const STATUS_CONTRAST: f64 = 3.0;
const STATUS_TOKENS: &[&str] = &["need", "danger", "ins", "del"];

pub fn token_named(name: &str) -> Option<&'static Token> {
    let name = ALIASES.iter().find(|(alias, _)| *alias == name).map_or(name, |(_, real)| real);
    TOKENS.iter().find(|t| t.name == name)
}

/// The token for a key of a theme's `[terminal]` table (`foreground`, `bright-red`, …).
pub fn terminal_token(key: &str) -> Option<&'static Token> {
    TOKENS.iter().find(|t| t.group == Terminal && t.name.strip_prefix("term-") == Some(key))
}

/// An opaque color.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    /// `#rgb` or `#rrggbb`. Themes don't use transparency: translucent uses are derived (`--x-rgb`).
    pub fn parse(text: &str) -> Option<Self> {
        let hex = text.trim().strip_prefix('#')?;
        if !hex.chars().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        let channel = |s: &str| u8::from_str_radix(s, 16).ok();
        match hex.len() {
            3 => {
                let d: Vec<u8> = hex.chars().filter_map(|c| channel(&format!("{c}{c}"))).collect();
                Some(Self(d[0], d[1], d[2]))
            }
            6 => Some(Self(channel(&hex[0..2])?, channel(&hex[2..4])?, channel(&hex[4..6])?)),
            _ => None,
        }
    }

    pub fn hex(self) -> String {
        format!("#{:02x}{:02x}{:02x}", self.0, self.1, self.2)
    }

    /// The `r, g, b` form used by the `--x-rgb` variables.
    pub fn triplet(self) -> String {
        format!("{}, {}, {}", self.0, self.1, self.2)
    }

    /// Relative luminance (WCAG 2).
    pub fn luminance(self) -> f64 {
        let linear = |c: u8| {
            let c = f64::from(c) / 255.0;
            if c <= 0.039_28 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * linear(self.0) + 0.7152 * linear(self.1) + 0.0722 * linear(self.2)
    }
}

/// WCAG contrast ratio, from 1 (none) to 21 (black on white).
pub fn contrast(a: Rgb, b: Rgb) -> f64 {
    let (a, b) = (a.luminance(), b.luminance());
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// Checks the colors of one theme: known names, valid values, the required three, and contrast.
/// Contrast problems are warnings: the host puts the base theme's color back instead.
pub fn check_colors(
    theme: &str,
    colors: &BTreeMap<String, String>,
    terminal: &BTreeMap<String, String>,
) -> Vec<Problem> {
    let mut problems = Vec::new();
    let mut parsed: BTreeMap<&str, Rgb> = BTreeMap::new();
    for (key, value) in colors {
        match token_named(key) {
            Some(token) if token.group != Terminal => match Rgb::parse(value) {
                Some(rgb) => {
                    parsed.insert(token.name, rgb);
                }
                None => {
                    problems.push(Problem::error(Code::Color, &[("theme", &theme), ("token", key), ("value", value)]))
                }
            },
            _ => problems.push(Problem::error(Code::ColorUnknown, &[("theme", &theme), ("token", key)])),
        }
    }
    for (key, value) in terminal {
        match terminal_token(key) {
            Some(_) if Rgb::parse(value).is_none() => {
                let token = format!("terminal.{key}");
                problems.push(Problem::error(Code::Color, &[("theme", &theme), ("token", &token), ("value", value)]));
            }
            Some(_) => {}
            None => {
                let token = format!("terminal.{key}");
                problems.push(Problem::error(Code::ColorUnknown, &[("theme", &theme), ("token", &token)]));
            }
        }
    }
    for required in REQUIRED {
        let real = token_named(required).map_or(*required, |t| t.name);
        if !colors.keys().any(|k| token_named(k).is_some_and(|t| t.name == real)) {
            problems.push(Problem::error(Code::ColorRequired, &[("theme", &theme), ("token", required)]));
        }
    }
    let Some(&bg) = parsed.get("bg") else { return problems };
    let mut low = |token: &str, minimum: f64| {
        if let Some(&color) = parsed.get(token) {
            let ratio = contrast(color, bg);
            if ratio < minimum {
                problems.push(Problem::warning(
                    Code::Contrast,
                    &[("theme", &theme), ("token", &token), ("ratio", &format!("{ratio:.1}")), ("minimum", &minimum)],
                ));
            }
        }
    };
    low("text", TEXT_CONTRAST);
    for token in STATUS_TOKENS {
        low(token, STATUS_CONTRAST);
    }
    problems
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    /// The `:root` block of styles.css and [`TOKENS`] must agree exactly, both ways.
    #[test]
    fn tokens_match_styles_css() {
        let css = include_str!("../../../app/src/styles.css");
        let start = css.find(":root {").expect(":root block");
        let block = &css[start..start + css[start..].find("\n}").expect("end of :root")];
        let mut in_css: BTreeMap<String, String> = BTreeMap::new();
        for line in block.lines().map(str::trim) {
            if let Some((name, value)) = line.strip_prefix("--").and_then(|l| l.split_once(':')) {
                if !matches!(name, "radius" | "sans" | "mono") {
                    in_css.insert(name.to_string(), value.trim().trim_end_matches(';').to_string());
                }
            }
        }
        let mut expected = BTreeMap::new();
        for token in TOKENS {
            let rgb = Rgb::parse(token.dark).unwrap_or_else(|| panic!("{} is not a color", token.name));
            assert_eq!(rgb.hex(), token.dark, "{} must be written as lowercase #rrggbb", token.name);
            if token.hex {
                expected.insert(token.name.to_string(), token.dark.to_string());
            }
            if token.rgb {
                expected.insert(format!("{}-rgb", token.name), rgb.triplet());
            }
        }
        assert_eq!(in_css, expected);
    }

    #[test]
    fn token_names_are_unique() {
        let mut names: Vec<&str> = TOKENS.iter().map(|t| t.name).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), TOKENS.len());
    }

    #[test]
    fn parses_colors() {
        assert_eq!(Rgb::parse("#fff"), Some(Rgb(255, 255, 255)));
        assert_eq!(Rgb::parse(" #07C160 "), Some(Rgb(7, 193, 96)));
        for bad in ["fff", "#ffff", "#12345", "#gggggg", "red", "rgb(0,0,0)", "#ffffff80"] {
            assert_eq!(Rgb::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn contrast_ratios() {
        assert!((contrast(Rgb(0, 0, 0), Rgb(255, 255, 255)) - 21.0).abs() < 0.01);
        assert!((contrast(Rgb(1, 2, 3), Rgb(1, 2, 3)) - 1.0).abs() < 1e-9);
        // The default dark theme passes its own checks.
        let dark: BTreeMap<String, String> = TOKENS
            .iter()
            .filter(|t| t.group != Terminal)
            .map(|t| (t.name.to_string(), t.dark.to_string()))
            .chain([("accent".to_string(), "#6e9bf5".to_string())])
            .filter(|(k, _)| k != "focus")
            .collect();
        assert_eq!(check_colors("dark", &dark, &BTreeMap::new()), []);
    }

    #[test]
    fn reports_bad_themes() {
        let problems = check_colors(
            "x",
            &map(&[("bg", "#ffffff"), ("text", "#eeeeee"), ("need", "#ffff00"), ("sparkle", "#123456")]),
            &map(&[("foreground", "blue"), ("background", "#000")]),
        );
        let codes: Vec<(Code, Option<&str>)> = problems.iter().map(|p| (p.code, p.param("token"))).collect();
        assert_eq!(
            codes,
            [
                (Code::ColorUnknown, Some("sparkle")),
                (Code::ColorUnknown, Some("terminal.background")),
                (Code::Color, Some("terminal.foreground")),
                (Code::ColorRequired, Some("accent")),
                (Code::Contrast, Some("text")),
                (Code::Contrast, Some("need")),
            ]
        );
        assert!(!problems.last().unwrap().is_error(), "contrast is a warning");
    }

    #[test]
    fn accent_and_focus_are_the_same_color() {
        let problems =
            check_colors("x", &map(&[("bg", "#000"), ("text", "#fff"), ("focus", "#36f")]), &BTreeMap::new());
        assert_eq!(problems, []);
    }
}
