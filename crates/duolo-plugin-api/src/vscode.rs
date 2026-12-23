//! Turning a VS Code color theme into a Duolo theme plugin (`duolo theme import`, docs/plugin-p0.md 五.5).
//!
//! VS Code themes are JSONC (comments and trailing commas allowed) with a `colors` map of workbench colors.
//! Only `colors` is used: syntax colors (`tokenColors`) have nothing to map to yet. Colors with transparency
//! are blended over the editor background, since Duolo's themes are opaque.

use std::collections::BTreeMap;

use serde_json::Value;

use crate::manifest::{Contributes, Engines, Execution, Manifest, ThemeSpec, SCHEMA};
use crate::theme::{Base, Rgb};

/// Duolo color ← VS Code colors, first one present wins.
const COLORS: &[(&str, &[&str])] = &[
    ("bg", &["editor.background"]),
    ("text", &["editor.foreground", "foreground"]),
    ("accent", &["focusBorder", "button.background", "textLink.foreground", "activityBarBadge.background"]),
    ("side", &["sideBar.background"]),
    ("hover", &["list.hoverBackground"]),
    ("active", &["list.activeSelectionBackground"]),
    ("line", &["panel.border", "sideBar.border", "editorGroup.border"]),
    ("ins", &["gitDecoration.addedResourceForeground"]),
    ("del", &["gitDecoration.deletedResourceForeground"]),
];

/// Keys of a theme's `[terminal]` table ← VS Code colors.
const TERMINAL: &[(&str, &str)] = &[
    ("foreground", "terminal.foreground"),
    ("cursor", "terminalCursor.foreground"),
    ("selection", "terminal.selectionBackground"),
    ("black", "terminal.ansiBlack"),
    ("red", "terminal.ansiRed"),
    ("green", "terminal.ansiGreen"),
    ("yellow", "terminal.ansiYellow"),
    ("blue", "terminal.ansiBlue"),
    ("magenta", "terminal.ansiMagenta"),
    ("cyan", "terminal.ansiCyan"),
    ("white", "terminal.ansiWhite"),
    ("bright-black", "terminal.ansiBrightBlack"),
    ("bright-red", "terminal.ansiBrightRed"),
    ("bright-green", "terminal.ansiBrightGreen"),
    ("bright-yellow", "terminal.ansiBrightYellow"),
    ("bright-blue", "terminal.ansiBrightBlue"),
    ("bright-magenta", "terminal.ansiBrightMagenta"),
    ("bright-cyan", "terminal.ansiBrightCyan"),
    ("bright-white", "terminal.ansiBrightWhite"),
];

/// Accent when the theme names none, per base (the built-in themes' accents).
const DEFAULT_ACCENT: [(Base, &str); 2] = [(Base::Dark, "#6e9bf5"), (Base::Light, "#0969da")];

/// Why a file could not be imported.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImportError {
    /// Not JSON (after removing comments), or not an object with `colors`. The detail is English.
    Invalid(String),
    /// A color Duolo needs is missing; the VS Code key that was looked for.
    Missing(&'static str),
}

/// The theme plugin made from a VS Code theme.
#[derive(Debug, Clone, PartialEq)]
pub struct Imported {
    /// `imported.<slug>`: the plugin id and folder name.
    pub id: String,
    pub name: String,
    pub manifest: Manifest,
    /// `duolo-plugin.toml`.
    pub text: String,
}

/// Imports the JSONC text of a VS Code theme. `name` overrides the theme's own name; `source` (the file
/// name) goes into a comment at the top of the manifest so the user can tell where it came from.
pub fn import(jsonc: &str, name: Option<&str>, source: &str) -> Result<Imported, ImportError> {
    let json: Value = serde_json::from_str(&strip_jsonc(jsonc)).map_err(|e| ImportError::Invalid(e.to_string()))?;
    let colors = json
        .get("colors")
        .and_then(Value::as_object)
        .ok_or_else(|| ImportError::Invalid("there is no \"colors\" object".into()))?;
    let raw = |keys: &[&str]| keys.iter().find_map(|k| colors.get(*k).and_then(Value::as_str).and_then(parse));
    let (bg, _) = raw(&["editor.background"]).ok_or(ImportError::Missing("editor.background"))?;
    // Transparent colors are blended over the background.
    let color = |keys: &[&str]| raw(keys).map(|(rgb, alpha)| blend(rgb, alpha, bg));
    let base = match json.get("type").and_then(Value::as_str) {
        Some("light" | "hc-light") => Base::Light,
        Some("dark" | "hc-black" | "hc-dark" | "vs-dark") => Base::Dark,
        _ if bg.luminance() > 0.4 => Base::Light,
        _ => Base::Dark,
    };
    let mut theme_colors = BTreeMap::new();
    for (name, keys) in COLORS {
        let value = match (*name, color(keys)) {
            ("bg", _) => Some(bg),
            ("text", None) => return Err(ImportError::Missing("editor.foreground")),
            ("accent", None) => DEFAULT_ACCENT.iter().find(|(b, _)| *b == base).and_then(|(_, hex)| Rgb::parse(hex)),
            (_, found) => found,
        };
        if let Some(rgb) = value {
            theme_colors.insert(name.to_string(), rgb.hex());
        }
    }
    let terminal: BTreeMap<String, String> =
        TERMINAL.iter().filter_map(|(key, vscode)| color(&[vscode]).map(|rgb| (key.to_string(), rgb.hex()))).collect();

    // One line of plain text: a file name may hold anything, and a VS Code name may be a `%key%` of the
    // extension's own translations, which Duolo would take for one of the plugin's.
    let plain = |text: &str| -> String {
        let text: String = text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
        let text = text.trim();
        text.strip_prefix('%').and_then(|t| t.strip_suffix('%')).unwrap_or(text).trim().to_string()
    };
    let source = plain(source);
    let display = name
        .map(plain)
        .or_else(|| json.get("name").and_then(Value::as_str).map(plain))
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| source.trim_end_matches(".json").to_string());
    let slug = slug(&display);
    let manifest = Manifest {
        schema: SCHEMA,
        id: format!("imported.{slug}"),
        name: display.clone(),
        // Where it came from is in the comment at the top; a description would be stored in one language.
        description: None,
        version: "1.0.0".into(),
        engines: Engines::default(),
        execution: Execution::Data,
        default_enabled: None,
        capabilities: Vec::new(),
        activation: Vec::new(),
        main: None,
        contributes: Contributes {
            themes: vec![ThemeSpec {
                id: slug,
                label: display.clone(),
                base,
                family: None,
                colors: theme_colors,
                terminal,
                wallpaper: None,
            }],
            ..Default::default()
        },
    };
    let body = toml::to_string(&manifest).map_err(|e| ImportError::Invalid(e.to_string()))?;
    let text = format!("# Made by `duolo theme import` from {source}. Edit freely.\n{body}");
    Ok(Imported { id: manifest.id.clone(), name: display, manifest, text })
}

/// `#rgb`, `#rgba`, `#rrggbb` or `#rrggbbaa`: the color and its opacity (0–1).
fn parse(text: &str) -> Option<(Rgb, f64)> {
    let hex = text.trim().strip_prefix('#')?;
    if !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let full: String = match hex.len() {
        3 | 4 => hex.chars().flat_map(|c| [c, c]).collect(),
        6 | 8 => hex.to_string(),
        _ => return None,
    };
    let channel = |i: usize| u8::from_str_radix(&full[i..i + 2], 16).ok();
    let alpha = if full.len() == 8 { f64::from(channel(6)?) / 255.0 } else { 1.0 };
    Some((Rgb(channel(0)?, channel(2)?, channel(4)?), alpha))
}

/// `color` at `alpha` painted over `under`.
fn blend(color: Rgb, alpha: f64, under: Rgb) -> Rgb {
    let mix = |c: u8, u: u8| (f64::from(c) * alpha + f64::from(u) * (1.0 - alpha)).round() as u8;
    Rgb(mix(color.0, under.0), mix(color.1, under.1), mix(color.2, under.2))
}

/// Lowercase letters, digits and single dashes, for ids. A name with none of those (`夜`) gets a short hash
/// of itself, so two such themes don't end up with the same id.
fn slug(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars().flat_map(char::to_lowercase) {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
        if out.len() >= 40 {
            break;
        }
    }
    let out = out.trim_matches('-').to_string();
    if out.is_empty() {
        // FNV-1a: stable across versions and platforms, unlike the standard library's hasher.
        let hash =
            name.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3));
        format!("theme-{:08x}", hash as u32)
    } else {
        out
    }
}

/// Removes `//` and `/* */` comments outside strings, and commas right before `}` or `]`. Comments go first,
/// so a comma followed by a comment and then `}` is still a trailing comma.
pub fn strip_jsonc(text: &str) -> String {
    let no_comments = pass(text.strip_prefix('\u{feff}').unwrap_or(text), true, false);
    pass(&no_comments, false, true)
}

/// One string-aware pass over JSONC that drops comments, trailing commas, or both.
fn pass(text: &str, comments: bool, commas: bool) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    let mut in_string = false;
    while i < chars.len() {
        let c = chars[i];
        if in_string {
            out.push(c);
            if c == '\\' && i + 1 < chars.len() {
                out.push(chars[i + 1]);
                i += 1;
            } else if c == '"' {
                in_string = false;
            }
            i += 1;
            continue;
        }
        match (c, chars.get(i + 1)) {
            ('"', _) => {
                in_string = true;
                out.push(c);
                i += 1;
            }
            ('/', Some('/')) if comments => {
                while i < chars.len() && !matches!(chars[i], '\n' | '\r') {
                    i += 1;
                }
            }
            ('/', Some('*')) if comments => {
                i += 2;
                while i < chars.len() && !(chars[i] == '*' && chars.get(i + 1) == Some(&'/')) {
                    i += 1;
                }
                if i == chars.len() {
                    // Keep an invalid token so the JSON parser reports an unfinished comment.
                    out.push('/');
                } else {
                    out.push(' ');
                }
                i += 2;
            }
            (',', _) if commas => {
                let next = chars[i + 1..].iter().find(|c| !c.is_whitespace());
                if !matches!(next, Some('}' | ']')) {
                    out.push(c);
                }
                i += 1;
            }
            _ => {
                out.push(c);
                i += 1;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::{check, MANIFEST_FILE};

    /// A small theme in the shape VS Code extensions ship, written for this test.
    const HARBOR: &str = r##"{
  // A calm dark theme.
  "name": "Harbor Night",
  "type": "dark",
  "colors": {
    "editor.background": "#14202b",
    "editor.foreground": "#d8e1ea",
    "focusBorder": "#4fa3d1",
    "sideBar.background": "#101a23",
    "list.hoverBackground": "#ffffff14", /* 8% white */
    "panel.border": "#24323f",
    "gitDecoration.addedResourceForeground": "#7cc88a",
    "terminal.foreground": "#c8d3dd",
    "terminal.ansiRed": "#e57373",
    "terminal.ansiBrightBlue": "#82b1ff",
    "editorLink.activeForeground": "http://example.com/not//a/comment",
  },
  "tokenColors": [],
}"##;

    #[test]
    fn imports_a_dark_theme() {
        let imported = import(HARBOR, None, "harbor-night-color-theme.json").unwrap();
        assert_eq!((imported.id.as_str(), imported.name.as_str()), ("imported.harbor-night", "Harbor Night"));
        let theme = &imported.manifest.contributes.themes[0];
        assert_eq!((theme.id.as_str(), theme.base), ("harbor-night", Base::Dark));
        assert_eq!(theme.colors["bg"], "#14202b");
        assert_eq!(theme.colors["accent"], "#4fa3d1");
        assert_eq!(theme.colors["line"], "#24323f");
        // #ffffff at 0x14/255 (about 8%) over #14202b.
        assert_eq!(theme.colors["hover"], "#26313c");
        assert!(!theme.colors.contains_key("del"), "colors the theme lacks are derived later");
        assert_eq!(theme.terminal["red"], "#e57373");
        assert_eq!(theme.terminal["bright-blue"], "#82b1ff");
        assert!(imported.text.starts_with("# Made by `duolo theme import`"));
    }

    #[test]
    fn the_result_is_a_valid_installed_plugin() {
        let imported = import(HARBOR, Some("Harbor"), "x.json").unwrap();
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join(&imported.id);
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join(MANIFEST_FILE), &imported.text).unwrap();
        let checked = check(&dir, true);
        assert!(checked.ok(), "{:?}", checked.problems);
        assert_eq!(checked.manifest.unwrap(), imported.manifest);
        assert_eq!(imported.id, "imported.harbor");
    }

    #[test]
    fn light_themes_and_missing_colors() {
        let light = r##"{"colors": {"editor.background": "#fafafa", "foreground": "#333333"}}"##;
        let imported = import(light, None, "paper.json").unwrap();
        let theme = &imported.manifest.contributes.themes[0];
        assert_eq!(theme.base, Base::Light, "no type: decided by the background");
        assert_eq!(theme.colors["accent"], "#0969da", "no accent: the light default");
        assert_eq!(imported.name, "paper");
        assert_eq!(import(r##"{"colors": {}}"##, None, "x.json"), Err(ImportError::Missing("editor.background")));
        assert_eq!(
            import(r##"{"colors": {"editor.background": "#000"}}"##, None, "x.json"),
            Err(ImportError::Missing("editor.foreground"))
        );
        assert!(matches!(import("not json", None, "x.json"), Err(ImportError::Invalid(_))));
        assert!(matches!(import("[]", None, "x.json"), Err(ImportError::Invalid(_))));
    }

    #[test]
    fn strips_comments_and_trailing_commas_but_not_strings() {
        let text = "{\"a\": \"// keep /* this */\", // drop\n \"b\": [1, 2, /* x */], /* drop */ \"c\": \"q\\\"//\", // last\n}";
        let value: Value = serde_json::from_str(&strip_jsonc(text)).unwrap();
        assert_eq!(value["a"], "// keep /* this */");
        assert_eq!(value["b"], serde_json::json!([1, 2]));
        assert_eq!(value["c"], "q\"//");
    }

    #[test]
    fn imports_bom_and_carriage_return_comments() {
        let input = format!("\u{feff}// Theme metadata\r{}", HARBOR.replace('\n', "\r"));
        assert_eq!(import(&input, None, "theme.json").unwrap().id, "imported.harbor-night");
    }

    #[test]
    fn comments_do_not_join_json_tokens_or_hide_unfinished_input() {
        for invalid in [format!("{HARBOR} /* unfinished"), HARBOR.replace("[]", "[1/* between */2]")] {
            assert!(matches!(import(&invalid, None, "theme.json"), Err(ImportError::Invalid(_))));
        }
    }

    #[test]
    fn slugs_and_colors() {
        assert_eq!(slug("Harbor Night (Pro)"), "harbor-night-pro");
        assert!(slug("夜").starts_with("theme-"));
        assert_ne!(slug("夜"), slug("昼"), "names without letters still get different ids");
        assert_eq!(slug("夜"), slug("夜"));
        assert_eq!(parse("#fff8"), Some((Rgb(255, 255, 255), f64::from(0x88u8) / 255.0)));
        assert_eq!(parse("#12345"), None);
        assert_eq!(blend(Rgb(255, 255, 255), 0.0, Rgb(1, 2, 3)), Rgb(1, 2, 3));
    }

    #[test]
    fn file_names_and_translated_names_stay_plain_text() {
        let theme = r##"{ "name": "%themeLabel%", "type": "dark", "colors": { "editor.background": "#101010", "editor.foreground": "#e0e0e0" } }"##;
        let imported = import(theme, None, "evil\n[contributes]\nx = 1.json").unwrap();
        assert_eq!(imported.name, "themeLabel");
        assert_eq!(imported.manifest.description, None);
        let first = imported.text.lines().next().unwrap();
        assert!(first.starts_with("# ") && first.contains("evil [contributes] x = 1"), "{first}");
        let reparsed: Manifest = toml::from_str(&imported.text).unwrap();
        assert_eq!(reparsed, imported.manifest, "nothing was injected into the manifest");
    }
}
