//! The color table that themes fill in. These are the CSS variables at the top of `app/src/styles.css`
//! (a test keeps the two identical); the phone app maps the same names to its own palette.
//!
//! A theme must set `bg`, `text` and `accent`. Everything else is optional: [`resolve`] derives it from those
//! three and the theme's `base` (light or dark), following each token's [`Rule`].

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

/// How a color is filled in when a theme doesn't set it (see [`resolve`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rule {
    /// `bg`, `text` and `accent` (`focus`): the three a theme sets.
    Input,
    /// A neutral between the background and the text: keeps its position between the two from the base palette.
    Neutral,
    /// Uses an explicitly configured parent color, otherwise scales its own base shade.
    Variant(&'static str),
    /// Moves with the accent by the same amount.
    Accent,
    /// Between the background and the accent, like a selection highlight.
    AccentMix,
    /// White on dark backgrounds, black on light ones.
    Tint,
    /// Status colors, terminal ANSI colors, the brand: taken from the base palette as they are.
    Fixed,
}

/// One color of the table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Token {
    pub name: &'static str,
    pub group: Group,
    pub rule: Rule,
    /// The value in the default dark theme (what Duolo looked like before themes).
    pub dark: &'static str,
    /// The value in the default light theme.
    pub light: &'static str,
    /// Written to CSS as `--<name>`. Some colors only exist in their `rgb` form.
    pub hex: bool,
    /// Also written as `--<name>-rgb: r, g, b`, for translucent uses (`rgba(var(--need-rgb), 0.1)`).
    pub rgb: bool,
}

const fn token(name: &'static str, group: Group, rule: Rule, dark: &'static str, light: &'static str) -> Token {
    Token { name, group, rule, dark, light, hex: true, rgb: false }
}

const fn with_rgb(name: &'static str, group: Group, rule: Rule, dark: &'static str, light: &'static str) -> Token {
    Token { name, group, rule, dark, light, hex: true, rgb: true }
}

const fn rgb_only(name: &'static str, group: Group, rule: Rule, dark: &'static str, light: &'static str) -> Token {
    Token { name, group, rule, dark, light, hex: false, rgb: true }
}

use Group::{Status, Surface, Terminal, Text};
use Rule::{Accent, AccentMix, Fixed, Input, Neutral, Tint};

/// Every color, in the order of `styles.css`. Additive-only: themes and the phone app depend on the names.
pub const TOKENS: &[Token] = &[
    token("bg", Surface, Input, "#0a0a0c", "#ffffff"),
    token("side", Surface, Neutral, "#0e0e11", "#f6f8fa"),
    token("sunken", Surface, Neutral, "#111114", "#f6f8fa"),
    token("code-block", Surface, Rule::Variant("sunken"), "#101013", "#f6f8fa"),
    token("composer", Surface, Rule::Variant("sunken"), "#121215", "#f6f8fa"),
    token("raised", Surface, Neutral, "#151518", "#ffffff"),
    token("input", Surface, Neutral, "#161619", "#f6f8fa"),
    token("hover", Surface, Neutral, "#1a1a1e", "#eff2f5"),
    token("popover", Surface, Neutral, "#1a1a1e", "#ffffff"),
    token("dropdown", Surface, Rule::Variant("popover"), "#19191d", "#ffffff"),
    token("control", Surface, Neutral, "#1e1e22", "#eff2f5"),
    token("active", Surface, Neutral, "#222227", "#e6eaef"),
    token("control-hover", Surface, Neutral, "#28282d", "#e1e5ea"),
    token("scroll-thumb", Surface, Rule::Variant("control-hover"), "#27272c", "#e1e5ea"),
    token("chip-hover", Surface, Rule::Variant("control-hover"), "#26262b", "#e1e5ea"),
    token("button-hover", Surface, Rule::Variant("control-hover"), "#29292e", "#e1e5ea"),
    token("line", Surface, Neutral, "#1c1c21", "#e7eaee"),
    token("border", Surface, Neutral, "#26262c", "#d8dee4"),
    token("picker-border", Surface, Rule::Variant("border"), "#242429", "#d8dee4"),
    token("menu-divider", Surface, Rule::Variant("border"), "#25252b", "#d8dee4"),
    token("chip-border", Surface, Rule::Variant("border"), "#28282e", "#d8dee4"),
    token("line-strong", Surface, Neutral, "#2e2e35", "#d0d7de"),
    token("control-track", Surface, Rule::Variant("line-strong"), "#303038", "#d0d7de"),
    token("line-focus", Surface, Neutral, "#3d3d47", "#afb8c1"),
    token("selection", Surface, AccentMix, "#22365c", "#ddf4ff"),
    token("text-strong", Text, Neutral, "#f6f7f9", "#0d1117"),
    token("text", Text, Input, "#e9eaee", "#1f2328"),
    token("chip-text", Text, Neutral, "#dfe0e5", "#1f2328"),
    token("text-soft", Text, Neutral, "#cfd0d6", "#31363c"),
    token("muted", Text, Neutral, "#9a9ba3", "#59636e"),
    token("dim", Text, Neutral, "#6c6d76", "#6e7781"),
    token("placeholder", Text, Neutral, "#63646c", "#8c959f"),
    token("voice-hint", Text, Rule::Variant("placeholder"), "#606169", "#8c959f"),
    token("faint", Text, Neutral, "#4b4c54", "#afb8c1"),
    token("code", Text, Fixed, "#e8c08a", "#953800"),
    token("link", Text, Accent, "#8fb2f7", "#0969da"),
    token("link-strong", Text, Accent, "#c9d8fb", "#0550ae"),
    with_rgb("focus", Text, Input, "#6e9bf5", "#0969da"),
    token("accent-strong", Text, Accent, "#1f6feb", "#0969da"),
    token("inverse", Surface, Neutral, "#e9eaee", "#1f2328"),
    token("primary-button", Surface, Rule::Variant("inverse"), "#e5e6ea", "#1f2328"),
    token("inverse-hover", Surface, Neutral, "#ffffff", "#0d1117"),
    token("on-inverse", Text, Neutral, "#0b0b0d", "#ffffff"),
    token("on-primary-button", Text, Rule::Variant("on-inverse"), "#0d0d10", "#ffffff"),
    token("on-accent", Text, Fixed, "#ffffff", "#ffffff"),
    token("on-status", Text, Fixed, "#0d1117", "#ffffff"),
    with_rgb("need", Status, Fixed, "#d29922", "#9a6700"),
    token("need-text", Status, Fixed, "#e3b341", "#9a6700"),
    with_rgb("need-deep", Status, Fixed, "#bb8009", "#7d4e00"),
    with_rgb("danger", Status, Fixed, "#f85149", "#d1242f"),
    token("danger-text", Status, Fixed, "#ffa198", "#d1242f"),
    token("danger-strong", Status, Fixed, "#b9504b", "#cf222e"),
    token("danger-bg", Status, Fixed, "#7a3a37", "#ffebe9"),
    with_rgb("pass", Status, Fixed, "#3fb950", "#1a7f37"),
    token("write", Status, Fixed, "#4493f8", "#0969da"),
    token("review", Status, Fixed, "#ab7df8", "#8250df"),
    token("review-soft", Status, Fixed, "#c9a7f5", "#a475f9"),
    token("idle", Status, Fixed, "#9198a1", "#59636e"),
    token("idle-dim", Status, Fixed, "#656c76", "#818b98"),
    token("diff-line-number", Status, Rule::Variant("idle-dim"), "#6e7681", "#818b98"),
    token("ins", Status, Fixed, "#8fc286", "#1a7f37"),
    token("del", Status, Fixed, "#f85149", "#d1242f"),
    token("orange", Status, Fixed, "#d97757", "#bc4c00"),
    with_rgb("brand", Status, Fixed, "#07c160", "#07c160"),
    token("brand-hover", Status, Fixed, "#19cf6f", "#06ad56"),
    token("on-brand", Text, Fixed, "#04210f", "#04210f"),
    rgb_only("diff-add", Status, Fixed, "#2ea043", "#2da44e"),
    rgb_only("diff-hunk", Status, Fixed, "#388bfd", "#0969da"),
    rgb_only("tint", Surface, Tint, "#ffffff", "#000000"),
    rgb_only("shadow", Surface, Fixed, "#000000", "#000000"),
    token("term-foreground", Terminal, Neutral, "#d9dbe0", "#1f2328"),
    token("term-cursor", Terminal, Neutral, "#d9dbe0", "#1f2328"),
    token("term-cursor-accent", Terminal, Neutral, "#0a0a0c", "#ffffff"),
    token("term-selection", Terminal, Neutral, "#2a2b31", "#c8e1ff"),
    token("term-scrollbar", Terminal, Neutral, "#26262c", "#d0d7de"),
    token("term-scrollbar-hover", Terminal, Neutral, "#33343b", "#afb8c1"),
    token("term-scrollbar-active", Terminal, Neutral, "#3c3d45", "#8c959f"),
    token("term-black", Terminal, Fixed, "#1e1e1e", "#24292f"),
    token("term-red", Terminal, Fixed, "#e0716c", "#cf222e"),
    token("term-green", Terminal, Fixed, "#8fc286", "#116329"),
    token("term-yellow", Terminal, Fixed, "#d9b45f", "#4d2d00"),
    token("term-blue", Terminal, Fixed, "#7aa2d6", "#0969da"),
    token("term-magenta", Terminal, Fixed, "#c493d1", "#8250df"),
    token("term-cyan", Terminal, Fixed, "#71bcbc", "#1b7c83"),
    token("term-white", Terminal, Fixed, "#d6d6d6", "#6e7781"),
    token("term-bright-black", Terminal, Fixed, "#6b6b6b", "#57606a"),
    token("term-bright-red", Terminal, Fixed, "#ec8a85", "#a40e26"),
    token("term-bright-green", Terminal, Fixed, "#a6d49d", "#1a7f37"),
    token("term-bright-yellow", Terminal, Fixed, "#e6c57a", "#633c01"),
    token("term-bright-blue", Terminal, Fixed, "#94b8e6", "#218bff"),
    token("term-bright-magenta", Terminal, Fixed, "#d4aade", "#a475f9"),
    token("term-bright-cyan", Terminal, Fixed, "#8dd0d0", "#3192aa"),
    token("term-bright-white", Terminal, Fixed, "#f2f2f2", "#8c959f"),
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

impl Base {
    pub fn name(self) -> &'static str {
        match self {
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }

    fn other(self) -> Self {
        match self {
            Self::Light => Self::Dark,
            Self::Dark => Self::Light,
        }
    }

    /// A token's value in this base palette.
    fn value(self, token: &Token) -> Rgb {
        let hex = match self {
            Self::Light => token.light,
            Self::Dark => token.dark,
        };
        Rgb::parse(hex).unwrap_or(Rgb(0, 0, 0))
    }

    fn named(self, name: &str) -> Rgb {
        token_named(name).map_or(Rgb(0, 0, 0), |t| self.value(t))
    }
}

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

/// A theme with every color filled in.
#[derive(Debug, Clone, PartialEq)]
pub struct Resolved {
    pub base: Base,
    /// CSS variable name (without `--`) → value: `#rrggbb`, or `r, g, b` for the `-rgb` forms.
    pub vars: BTreeMap<String, String>,
    /// Colors replaced because they were hard to read (warnings).
    pub problems: Vec<Problem>,
}

/// Fills in every color of a theme. Colors the theme sets are used as they are; the rest follow their
/// [`Rule`] from `bg`, `text` and `accent`, so a theme that only sets those three still looks coherent, and
/// the built-in themes reproduce their palettes exactly. Text and status colors that end up hard to read on
/// the background are replaced with the base palette's (or, if that fails too, the other palette's) color.
/// Invalid or unknown entries are ignored here; [`check_colors`] reports them.
pub fn resolve(
    theme: &str,
    base: Base,
    colors: &BTreeMap<String, String>,
    terminal: &BTreeMap<String, String>,
) -> Resolved {
    let mut given: BTreeMap<&str, Rgb> = BTreeMap::new();
    for (key, value) in colors {
        if let (Some(token), Some(rgb)) = (token_named(key), Rgb::parse(value)) {
            if token.group != Terminal {
                given.insert(token.name, rgb);
            }
        }
    }
    for (key, value) in terminal {
        if let (Some(token), Some(rgb)) = (terminal_token(key), Rgb::parse(value)) {
            given.insert(token.name, rgb);
        }
    }
    let mut problems = Vec::new();
    let mut low = |name: &'static str, color: Rgb, bg: Rgb, minimum: f64| -> Option<Rgb> {
        let ratio = contrast(color, bg);
        if ratio >= minimum {
            return None;
        }
        problems.push(Problem::warning(
            Code::Contrast,
            &[("theme", &theme), ("token", &name), ("ratio", &format!("{ratio:.1}")), ("minimum", &minimum)],
        ));
        let readable = [base, base.other()].into_iter().map(|b| b.named(name)).find(|c| contrast(*c, bg) >= minimum);
        Some(readable.unwrap_or_else(|| base.named(name)))
    };
    // Text is made readable before anything is derived from it: the neutral colors (strong text, muted text,
    // the terminal's foreground…) sit between the background and the text, so an unreadable text color
    // would make all of them unreadable too.
    let bg = given.get("bg").copied().unwrap_or_else(|| base.named("bg"));
    let text = given.get("text").copied().unwrap_or_else(|| base.named("text"));
    if let Some(readable) = low("text", text, bg, TEXT_CONTRAST) {
        given.insert("text", readable);
    }
    let input = |name: &str| given.get(name).copied().unwrap_or_else(|| base.named(name));
    let (text, accent) = (input("text"), input("focus"));
    let mut values: BTreeMap<&str, Rgb> = BTreeMap::new();
    for token in TOKENS {
        let value = match given.get(token.name) {
            Some(&rgb) => rgb,
            None => match token.rule {
                Rule::Input => input(token.name),
                Rule::Variant(parent) if given.contains_key(parent) => given[parent],
                Rule::Neutral | Rule::Variant(_) => {
                    between(base.value(token), base.named("bg"), base.named("text"), bg, text)
                }
                Rule::AccentMix => between(base.value(token), base.named("bg"), base.named("focus"), bg, accent),
                Rule::Accent => shift(base.value(token), base.named("focus"), accent),
                Rule::Tint if text.luminance() > bg.luminance() => Rgb(255, 255, 255),
                Rule::Tint => Rgb(0, 0, 0),
                Rule::Fixed => base.value(token),
            },
        };
        values.insert(token.name, value);
    }
    // Status colors, and the terminal's text (a terminal theme may set it on its own), as they came out.
    let checked = STATUS_TOKENS.iter().map(|t| (*t, STATUS_CONTRAST)).chain([("term-foreground", TEXT_CONTRAST)]);
    for (name, minimum) in checked {
        if let Some(readable) = low(name, values[name], bg, minimum) {
            values.insert(name, readable);
        }
    }
    let mut vars = BTreeMap::new();
    for token in TOKENS {
        let rgb = values[token.name];
        if token.hex {
            vars.insert(token.name.to_string(), rgb.hex());
        }
        if token.rgb {
            vars.insert(format!("{}-rgb", token.name), rgb.triplet());
        }
    }
    Resolved { base, vars, problems }
}

/// `value` sits somewhere between `from` and `to` in the base palette; put it at the same place between
/// `new_from` and `new_to`, channel by channel (it may lie a little beyond either end, like `text-strong`).
fn between(value: Rgb, from: Rgb, to: Rgb, new_from: Rgb, new_to: Rgb) -> Rgb {
    let channel = |v: u8, a: u8, b: u8, na: u8, nb: u8| {
        if a == b {
            return v;
        }
        let t = (f64::from(v) - f64::from(a)) / (f64::from(b) - f64::from(a));
        (f64::from(na) + t * (f64::from(nb) - f64::from(na))).round().clamp(0.0, 255.0) as u8
    };
    Rgb(
        channel(value.0, from.0, to.0, new_from.0, new_to.0),
        channel(value.1, from.1, to.1, new_from.1, new_to.1),
        channel(value.2, from.2, to.2, new_from.2, new_to.2),
    )
}

/// `value` moved by the same amount as `from` → `to`.
fn shift(value: Rgb, from: Rgb, to: Rgb) -> Rgb {
    let channel = |v: u8, a: u8, b: u8| (i16::from(v) + i16::from(b) - i16::from(a)).clamp(0, 255) as u8;
    Rgb(channel(value.0, from.0, to.0), channel(value.1, from.1, to.1), channel(value.2, from.2, to.2))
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
    let Some(&bg) = parsed.get("bg") else {
        // A terminal theme alone goes over whichever app theme is picked, so its text must read on both
        // built-in backgrounds. No color reaches 4.5:1 on both white and near-black, so it needs 3:1 there.
        if let Some(fg) = terminal.get("foreground").and_then(|v| Rgb::parse(v)) {
            let ratio =
                [Base::Dark, Base::Light].map(|b| contrast(fg, b.named("bg"))).into_iter().fold(f64::MAX, f64::min);
            if ratio < STATUS_CONTRAST {
                problems.push(Problem::warning(
                    Code::Contrast,
                    &[
                        ("theme", &theme),
                        ("token", &"terminal.foreground"),
                        ("ratio", &format!("{ratio:.1}")),
                        ("minimum", &STATUS_CONTRAST),
                    ],
                ));
            }
        }
        return problems;
    };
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
    if let Some(fg) = terminal.get("foreground").and_then(|v| Rgb::parse(v)) {
        let ratio = contrast(fg, bg);
        if ratio < TEXT_CONTRAST {
            problems.push(Problem::warning(
                Code::Contrast,
                &[
                    ("theme", &theme),
                    ("token", &"terminal.foreground"),
                    ("ratio", &format!("{ratio:.1}")),
                    ("minimum", &TEXT_CONTRAST),
                ],
            ));
        }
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
        // Sizes, fonts and the glass settings, not theme colors.
        const NOT_COLORS: &[&str] =
            &["radius", "foot-h", "sans", "mono", "glass-opacity", "glass-blur", "glass-saturation"];
        let mut in_css: BTreeMap<String, String> = BTreeMap::new();
        for line in block.lines().map(str::trim) {
            if let Some((name, value)) = line.strip_prefix("--").and_then(|l| l.split_once(':')) {
                if !NOT_COLORS.contains(&name) {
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

    fn palette(base: Base) -> BTreeMap<String, String> {
        let mut vars = BTreeMap::new();
        for token in TOKENS {
            let rgb = base.value(token);
            if token.hex {
                vars.insert(token.name.to_string(), rgb.hex());
            }
            if token.rgb {
                vars.insert(format!("{}-rgb", token.name), rgb.triplet());
            }
        }
        vars
    }

    fn colors_of(base: Base) -> BTreeMap<String, String> {
        let named = |n: &str| base.named(n).hex();
        map(&[("bg", &named("bg")), ("text", &named("text")), ("accent", &named("focus"))])
    }

    /// Setting only `bg`, `text` and `accent` of a built-in palette gives back the whole palette, exactly.
    #[test]
    fn built_in_palettes_are_reproduced_from_three_colors() {
        for base in [Base::Dark, Base::Light] {
            let resolved = resolve("x", base, &colors_of(base), &BTreeMap::new());
            assert_eq!(resolved.vars, palette(base), "{base:?}");
            assert_eq!(resolved.problems, [], "{base:?}");
        }
    }

    #[test]
    fn light_values_are_valid_and_readable() {
        for token in TOKENS {
            let rgb = Rgb::parse(token.light).unwrap_or_else(|| panic!("{} light is not a color", token.name));
            assert_eq!(rgb.hex(), token.light, "{} must be written as lowercase #rrggbb", token.name);
        }
        let light: BTreeMap<String, String> = TOKENS
            .iter()
            .filter(|t| t.group != Terminal && t.name != "focus")
            .map(|t| (t.name.to_string(), t.light.to_string()))
            .chain([("accent".to_string(), "#0969da".to_string())])
            .collect();
        assert_eq!(check_colors("light", &light, &BTreeMap::new()), []);
    }

    #[test]
    fn default_task_surface_shades_and_custom_parent_overrides() {
        let mut colors = colors_of(Base::Dark);
        let resolved = resolve("dark", Base::Dark, &colors, &BTreeMap::new()).vars;
        assert_eq!(resolved["composer"], Base::Dark.named("composer").hex());
        assert_eq!(resolved["code-block"], Base::Dark.named("code-block").hex());
        assert_eq!(resolved["chip-text"], Base::Dark.named("chip-text").hex());
        colors.insert("sunken".into(), "#292939".into());
        colors.insert("code-block".into(), "#303040".into());
        let custom = resolve("custom", Base::Dark, &colors, &BTreeMap::new()).vars;
        assert_eq!(custom["composer"], "#292939");
        assert_eq!(custom["code-block"], "#303040");
    }

    #[test]
    fn a_three_color_theme_gets_a_coherent_palette() {
        let theme = map(&[("bg", "#1e1e2e"), ("text", "#cdd6f4"), ("accent", "#89b4fa")]);
        let vars = resolve("mocha", Base::Dark, &theme, &BTreeMap::new()).vars;
        let rgb = |name: &str| Rgb::parse(&vars[name]).unwrap();
        let (bg, text) = (rgb("bg").luminance(), rgb("text").luminance());
        // Neutrals keep their order between the background and the text.
        let order = ["bg", "side", "raised", "line-strong", "dim", "muted", "text-soft", "text", "text-strong"];
        let lum: Vec<f64> = order.iter().map(|n| rgb(n).luminance()).collect();
        assert!(lum.windows(2).all(|w| w[0] <= w[1] + 1e-9), "{order:?} {lum:?}");
        assert!(bg < rgb("side").luminance() && rgb("muted").luminance() < text);
        // The blue tint of the background carries over to derived surfaces.
        assert!(rgb("raised").2 > rgb("raised").0);
        // Accent-relative colors move with the accent; status colors stay.
        assert_eq!(vars["focus"], "#89b4fa");
        assert_ne!(vars["link"], "#8fb2f7");
        assert_eq!(vars["need"], "#d29922");
        assert_eq!(vars["tint-rgb"], "255, 255, 255");
    }

    #[test]
    fn colors_the_theme_sets_win_and_terminal_keys_map_to_tokens() {
        let mut theme = colors_of(Base::Dark);
        theme.insert("side".into(), "#101010".into());
        let terminal = map(&[("foreground", "#aaaaaa"), ("bright-red", "#ff0000")]);
        let vars = resolve("x", Base::Dark, &theme, &terminal).vars;
        assert_eq!((vars["side"].as_str(), vars["term-foreground"].as_str()), ("#101010", "#aaaaaa"));
        assert_eq!(vars["term-bright-red"], "#ff0000");
        assert_eq!(vars["raised"], Base::Dark.named("raised").hex(), "others are unaffected");
    }

    #[test]
    fn unreadable_colors_are_replaced() {
        // A dark-based theme on a white background: dark status colors would be too faint, the light ones work.
        let theme = map(&[("bg", "#ffffff"), ("text", "#222222"), ("accent", "#0969da"), ("del", "#ffeeee")]);
        let resolved = resolve("x", Base::Dark, &theme, &BTreeMap::new());
        assert_eq!(resolved.vars["need"], Base::Light.named("need").hex());
        assert_eq!(resolved.vars["ins"], Base::Light.named("ins").hex());
        // The base palette comes first: its red still reads on white (3.4:1), so it replaces the faint one.
        assert_eq!(resolved.vars["del"], Base::Dark.named("del").hex());
        assert_eq!(resolved.vars["danger"], Base::Dark.named("danger").hex(), "readable, so not replaced");
        assert_eq!(resolved.vars["tint-rgb"], "0, 0, 0", "overlays darken on a light background");
        let replaced: Vec<Option<&str>> = resolved.problems.iter().map(|p| p.param("token")).collect();
        assert_eq!(replaced, [Some("need"), Some("ins"), Some("del")]);
        assert!(resolved.problems.iter().all(|p| !p.is_error()));
    }

    /// Unreadable text used to be replaced only after everything else was derived from it, leaving muted
    /// text, strong text and the terminal's text all but invisible.
    #[test]
    fn colors_derived_from_unreadable_text_stay_readable() {
        let theme = map(&[("bg", "#ffffff"), ("text", "#eeeeee"), ("accent", "#0969da")]);
        let resolved = resolve("x", Base::Light, &theme, &BTreeMap::new());
        let bg = Rgb(255, 255, 255);
        let on_bg = |name: &str| contrast(Rgb::parse(&resolved.vars[name]).unwrap(), bg);
        assert!(on_bg("text") >= TEXT_CONTRAST);
        for name in ["text-strong", "term-foreground"] {
            assert!(on_bg(name) >= TEXT_CONTRAST, "{name} {:.2}", on_bg(name));
        }
        assert!(on_bg("muted") >= STATUS_CONTRAST, "muted {:.2}", on_bg("muted"));
        let tokens: Vec<Option<&str>> = resolved.problems.iter().map(|p| p.param("token")).collect();
        assert_eq!(tokens, [Some("text")]);
    }

    #[test]
    fn terminal_text_must_read_on_the_background() {
        let theme = map(&[("bg", "#161616"), ("text", "#d6d6d6"), ("accent", "#0969da")]);
        let dark_text = map(&[("foreground", "#1a1a1a")]);
        let resolved = resolve("x", Base::Dark, &theme, &dark_text);
        assert_eq!(resolved.vars["term-foreground"], Base::Dark.named("term-foreground").hex());
        let warned = |p: &[Problem]| p.iter().any(|p| p.code == Code::Contrast);
        assert!(warned(&check_colors("x", &theme, &dark_text)));
        // A terminal theme on its own must read on both built-in backgrounds.
        assert!(warned(&check_colors("x", &BTreeMap::new(), &dark_text)));
        assert!(!warned(&check_colors("x", &BTreeMap::new(), &map(&[("foreground", "#808080")]))));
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
