//! An agent's icon as plain shapes for the phone apps ([`AgentIconOverview`]). The icons built into them are made this
//! way (`mobile/scripts/gen-agent-icons.mjs` runs the `phone-icon` example), and the icon of an agent added in Settings
//! is sent to phones the same way, so both draw alike.
//!
//! Only what draws the same on both phones is read: `path`, `line`, `circle`, `ellipse`, `rect`, `polygon` and
//! `polyline`, in groups, filled or stroked in one color, with `rotate()` on a line, circle or ellipse. Anything else
//! (text, gradients, other transforms, a view box not from 0, 0) gives none, and the phone shows the initial instead.

use std::collections::BTreeMap;

use duolo_core::wire::{AgentIconOverview, IconPath};
use sha2::{Digest, Sha256};

/// What a shape is painted with, as given on it or on a group around it.
const INHERITED: [&str; 5] = ["fill", "stroke", "stroke-width", "stroke-linecap", "fill-rule"];

/// The icon `svg` of agent `kind` as shapes; None when it has something the phones wouldn't draw alike.
pub fn shapes(kind: &str, svg: &str) -> Option<AgentIconOverview> {
    let mut groups: Vec<BTreeMap<String, String>> = vec![BTreeMap::new()];
    let mut size = None;
    let mut paths = Vec::new();
    // Inside a title or description: words, not drawing.
    let mut words = 0;
    for tag in tags(svg)? {
        match tag.name {
            "title" | "desc" | "metadata" => {
                if tag.close {
                    words -= 1;
                } else if !tag.empty {
                    words += 1;
                }
            }
            _ if words > 0 => {}
            // Empty definitions only: anything defined there would be used by what isn't read.
            "defs" => {}
            "svg" | "g" if tag.close => {
                groups.pop();
                if groups.is_empty() {
                    return None;
                }
            }
            "svg" | "g" => {
                if tag.attrs.contains_key("transform") {
                    return None;
                }
                if tag.name == "svg" {
                    size = Some(view_box(&tag.attrs)?);
                }
                if !tag.empty {
                    let mut style = groups.last()?.clone();
                    style.extend(tag.attrs.into_iter().filter(|(k, _)| INHERITED.contains(&k.as_str())));
                    groups.push(style);
                }
            }
            _ if tag.close => {}
            name => {
                let mut style = groups.last()?.clone();
                style.extend(tag.attrs.iter().map(|(k, v)| (k.clone(), v.clone())));
                let d = outline(name, &tag.attrs)?;
                paths.extend(painted(name, d, &style)?);
            }
        }
    }
    let (width, height) = size?;
    if paths.is_empty() {
        return None;
    }
    let digest = Sha256::digest(serde_json::to_vec(&(width, height, &paths)).ok()?);
    let icon = digest[..8].iter().map(|b| format!("{b:02x}")).collect();
    Some(AgentIconOverview { kind: kind.into(), icon, width, height, paths, request: None })
}

/// The box drawn in, from the view box (it must start at 0, 0), else the width and height, else 16 × 16.
fn view_box(attrs: &BTreeMap<String, String>) -> Option<(f64, f64)> {
    let (width, height) = match attrs.get("viewBox") {
        Some(view) => {
            let n: Vec<f64> =
                view.split([' ', ',', '\t', '\n']).filter(|s| !s.is_empty()).map(number).collect::<Option<_>>()?;
            if n.len() != 4 || n[0] != 0.0 || n[1] != 0.0 {
                return None;
            }
            (n[2], n[3])
        }
        None => match (attrs.get("width"), attrs.get("height")) {
            (Some(w), Some(h)) => (number(w)?, number(h)?),
            _ => (16.0, 16.0),
        },
    };
    (width > 0.0 && height > 0.0).then_some((width, height))
}

/// A shape's outline as path data.
fn outline(name: &str, a: &BTreeMap<String, String>) -> Option<String> {
    let get = |key: &str| a.get(key).map_or(Some(0.0), |v| number(v));
    let turn = match a.get("transform") {
        None => None,
        Some(t) if matches!(name, "line" | "circle" | "ellipse") => Some(rotation(t)?),
        Some(_) => return None,
    };
    Some(match name {
        "path" => {
            let d = a.get("d")?.trim();
            let ok = d
                .chars()
                .all(|c| c.is_ascii_digit() || " \t\r\n,.-+eE".contains(c) || "MmLlHhVvCcSsQqTtAaZz".contains(c));
            if !ok || d.is_empty() {
                return None;
            }
            d.to_string()
        }
        "line" => {
            let (x1, y1) = rotate(turn, get("x1")?, get("y1")?);
            let (x2, y2) = rotate(turn, get("x2")?, get("y2")?);
            format!("M{} {}L{} {}", fmt(x1), fmt(y1), fmt(x2), fmt(y2))
        }
        "circle" | "ellipse" => {
            // Turned about another point, the center moves too; the ellipse itself turns by the angle.
            let (cx, cy) = rotate(turn, get("cx")?, get("cy")?);
            let (rx, ry) = if name == "circle" { (get("r")?, get("r")?) } else { (get("rx")?, get("ry")?) };
            let degrees = turn.map_or(0.0, |(a, _, _)| a);
            let (ux, uy) = (degrees.to_radians().cos() * rx, degrees.to_radians().sin() * rx);
            let p1 = format!("{} {}", fmt(cx + ux), fmt(cy + uy));
            let p2 = format!("{} {}", fmt(cx - ux), fmt(cy - uy));
            let arc = format!("A{} {} {} 1 0", fmt(rx), fmt(ry), fmt(degrees));
            format!("M{p1}{arc} {p2}{arc} {p1}Z")
        }
        "rect" => {
            let (x, y, w, h) = (get("x")?, get("y")?, get("width")?, get("height")?);
            let (rx, ry) = match (a.get("rx").map(|v| number(v)), a.get("ry").map(|v| number(v))) {
                (Some(rx), Some(ry)) => (rx?, ry?),
                (Some(r), None) | (None, Some(r)) => (r?, r?),
                (None, None) => (0.0, 0.0),
            };
            let (rx, ry) = (rx.min(w / 2.0), ry.min(h / 2.0));
            if rx <= 0.0 || ry <= 0.0 {
                format!("M{} {}H{}V{}H{}Z", fmt(x), fmt(y), fmt(x + w), fmt(y + h), fmt(x))
            } else {
                let arc = format!("A{} {} 0 0 1", fmt(rx), fmt(ry));
                format!(
                    "M{} {}H{}{arc} {} {}V{}{arc} {} {}H{}{arc} {} {}V{}{arc} {} {}Z",
                    fmt(x + rx),
                    fmt(y),
                    fmt(x + w - rx),
                    fmt(x + w),
                    fmt(y + ry),
                    fmt(y + h - ry),
                    fmt(x + w - rx),
                    fmt(y + h),
                    fmt(x + rx),
                    fmt(x),
                    fmt(y + h - ry),
                    fmt(y + ry),
                    fmt(x + rx),
                    fmt(y),
                )
            }
        }
        "polygon" | "polyline" => {
            let n: Vec<f64> = a
                .get("points")?
                .split([' ', ',', '\t', '\n'])
                .filter(|s| !s.is_empty())
                .map(number)
                .collect::<Option<_>>()?;
            if n.len() < 4 || !n.len().is_multiple_of(2) {
                return None;
            }
            let points: Vec<String> = n.chunks(2).map(|p| format!("{} {}", fmt(p[0]), fmt(p[1]))).collect();
            format!("M{}{}", points.join("L"), if name == "polygon" { "Z" } else { "" })
        }
        _ => return None,
    })
}

/// How a shape is painted: filled, stroked, or both (the fill first). None for paint the phones don't have.
fn painted(name: &str, d: String, style: &BTreeMap<String, String>) -> Option<Vec<IconPath>> {
    let paint = |key: &str, default: &str| {
        let value = style.get(key).map_or(default, |v| v.trim());
        match value {
            "none" | "transparent" => Some(false),
            v if v.starts_with("url(") => None,
            _ => Some(true),
        }
    };
    let mut out = Vec::new();
    // A line has nothing inside to fill.
    if paint("fill", "black")? && name != "line" {
        let even_odd = style.get("fill-rule").is_some_and(|r| r.trim() == "evenodd");
        out.push(IconPath { d: d.clone(), stroke: None, cap: None, even_odd });
    }
    if paint("stroke", "none")? {
        let width = style.get("stroke-width").map_or(Some(1.0), |w| number(w))?;
        let cap = style.get("stroke-linecap").map(|c| c.trim()).filter(|c| matches!(*c, "round" | "square"));
        out.push(IconPath { d, stroke: Some(width), cap: Some(cap.unwrap_or("butt").into()), even_odd: false });
    }
    Some(out)
}

/// `rotate(a)` or `rotate(a cx cy)`: degrees and the center.
fn rotation(transform: &str) -> Option<(f64, f64, f64)> {
    let inner = transform.trim().strip_prefix("rotate(")?.strip_suffix(')')?;
    let n: Vec<f64> = inner.split([' ', ',']).filter(|s| !s.is_empty()).map(number).collect::<Option<_>>()?;
    match n[..] {
        [a] => Some((a, 0.0, 0.0)),
        [a, cx, cy] => Some((a, cx, cy)),
        _ => None,
    }
}

fn rotate(turn: Option<(f64, f64, f64)>, x: f64, y: f64) -> (f64, f64) {
    let Some((degrees, cx, cy)) = turn else { return (x, y) };
    let (sin, cos) = degrees.to_radians().sin_cos();
    (cx + (x - cx) * cos - (y - cy) * sin, cy + (x - cx) * sin + (y - cy) * cos)
}

/// A length in user units (`px` allowed); None for percentages and other units.
fn number(text: &str) -> Option<f64> {
    let text = text.trim();
    text.strip_suffix("px").unwrap_or(text).parse().ok().filter(|n: &f64| n.is_finite())
}

/// At most three decimals, without trailing zeros (as the phone apps' built-in icons were written).
fn fmt(n: f64) -> String {
    let text = format!("{n:.3}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text == "-0" {
        "0".into()
    } else {
        text.into()
    }
}

struct Tag<'a> {
    name: &'a str,
    close: bool,
    /// Closes itself (`<path … />`).
    empty: bool,
    attrs: BTreeMap<String, String>,
}

/// The tags of an SVG file in order, with their attributes (a `style` attribute's declarations among them); None
/// when it can't be read.
fn tags(svg: &str) -> Option<Vec<Tag<'_>>> {
    let mut out = Vec::new();
    let mut rest = svg;
    while let Some(at) = rest.find('<') {
        rest = &rest[at + 1..];
        if let Some(comment) = rest.strip_prefix("!--") {
            rest = &comment[comment.find("-->")? + 3..];
            continue;
        }
        let end = rest.find('>')?;
        let inner = &rest[..end];
        rest = &rest[end + 1..];
        if inner.starts_with(['?', '!']) {
            continue;
        }
        let close = inner.starts_with('/');
        let inner = inner.trim_start_matches('/');
        let empty = inner.trim_end().ends_with('/');
        let inner = inner.trim_end().trim_end_matches('/');
        let name_end = inner.find(char::is_whitespace).unwrap_or(inner.len());
        let mut attrs = attributes(&inner[name_end..])?;
        if let Some(style) = attrs.remove("style") {
            for declaration in style.split(';') {
                if let Some((key, value)) = declaration.split_once(':') {
                    attrs.insert(key.trim().into(), value.trim().into());
                }
            }
        }
        out.push(Tag { name: &inner[..name_end], close, empty, attrs });
    }
    Some(out)
}

fn attributes(mut text: &str) -> Option<BTreeMap<String, String>> {
    let mut attrs = BTreeMap::new();
    loop {
        text = text.trim_start();
        if text.is_empty() {
            return Some(attrs);
        }
        let (name, after) = text.split_once('=')?;
        let after = after.trim_start();
        let quote = after.chars().next().filter(|c| *c == '"' || *c == '\'')?;
        let value_end = after[1..].find(quote)?;
        attrs.insert(name.trim().into(), after[1..1 + value_end].into());
        text = &after[value_end + 2..];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stroked(d: &str, width: f64, cap: &str) -> IconPath {
        IconPath { d: d.into(), stroke: Some(width), cap: Some(cap.into()), even_odd: false }
    }

    fn filled(d: &str, even_odd: bool) -> IconPath {
        IconPath { d: d.into(), stroke: None, cap: None, even_odd }
    }

    fn paths(body: &str) -> Option<Vec<IconPath>> {
        shapes("toy", &format!(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24">{body}</svg>"#))
            .map(|icon| icon.paths)
    }

    #[test]
    fn shapes_are_painted_as_the_svg_and_its_groups_say() {
        let svg = r#"<?xml version="1.0"?><!-- made by hand --><svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none">
            <title>Toy</title>
            <g stroke="currentColor" stroke-width="2" stroke-linecap="round"><line x1="1" y1="2" x2="3" y2="4"/></g>
            <path d="M0 0h4v4z" fill="currentColor" fill-rule="evenodd"/>
            <rect x="1" y="1" width="4" height="2"/>
            <circle cx="12" cy="12" r="3" style="fill: black; stroke: none"/>
        </svg>"#;
        let icon = shapes("toy", svg).unwrap();
        assert_eq!((icon.kind.as_str(), icon.width, icon.height), ("toy", 24.0, 24.0));
        assert_eq!(icon.icon.len(), 16);
        // The rect takes the svg's `fill="none"` and has no stroke: nothing to draw.
        assert_eq!(
            icon.paths,
            [
                stroked("M1 2L3 4", 2.0, "round"),
                filled("M0 0h4v4z", true),
                filled("M15 12A3 3 0 1 0 9 12A3 3 0 1 0 15 12Z", false),
            ]
        );
        // The same drawing, the same hash; another, another.
        assert_eq!(shapes("other", svg).unwrap().icon, icon.icon);
        assert_ne!(shapes("toy", &svg.replace("r=\"3\"", "r=\"4\"")).unwrap().icon, icon.icon);
    }

    #[test]
    fn each_shape_becomes_path_data() {
        assert_eq!(paths(r#"<rect x="1" y="2" width="4" height="2"/>"#).unwrap(), [filled("M1 2H5V4H1Z", false)]);
        let rounded = paths(r#"<rect width="4" height="2" rx="1"/>"#).unwrap();
        assert_eq!(rounded[0].d, "M1 0H3A1 1 0 0 1 4 1V1A1 1 0 0 1 3 2H1A1 1 0 0 1 0 1V1A1 1 0 0 1 1 0Z");
        let both = paths(r##"<polyline points="0,0 4,0 4,4" stroke="#000" stroke-linecap="bevel"/>"##).unwrap();
        assert_eq!(both, [filled("M0 0L4 0L4 4", false), stroked("M0 0L4 0L4 4", 1.0, "butt")]);
        let turned = paths(r#"<ellipse cx="0" cy="0" rx="2" ry="1" transform="rotate(90)"/>"#).unwrap();
        assert_eq!(turned[0].d, "M0 2A2 1 90 1 0 0 -2A2 1 90 1 0 0 2Z");
        let moved = paths(r#"<ellipse cx="5" cy="0" rx="2" ry="1" transform="rotate(90)"/>"#).unwrap();
        assert_eq!(moved[0].d, "M0 7A2 1 90 1 0 0 3A2 1 90 1 0 0 7Z", "the center turns about the origin");
        let pivot = paths(r#"<circle cx="12" cy="4" r="1" transform="rotate(180 12 12)"/>"#).unwrap();
        assert!(pivot[0].d.starts_with("M11 20A1 1 180"), "{}", pivot[0].d);
        assert_eq!(fmt(1.23456), "1.235");
        assert_eq!(fmt(-0.0001), "0");
        assert_eq!(fmt(2.0), "2");
    }

    #[test]
    fn what_phones_would_not_draw_alike_gives_none() {
        assert!(paths(r#"<text x="0" y="10">A</text>"#).is_none());
        assert!(paths(r#"<path d="M0 0h4v4z" fill="url(#g)"/>"#).is_none());
        assert!(paths(r#"<g transform="scale(2)"><path d="M0 0h4v4z"/></g>"#).is_none());
        assert!(paths(r#"<path d="M0 0h4v4z" transform="rotate(4)"/>"#).is_none());
        assert!(paths(r#"<path d="M0 0 &amp; 4"/>"#).is_none());
        assert!(paths(r#"<rect width="50%" height="2"/>"#).is_none());
        assert!(paths(r#"<path d="M0 0h4v4z" fill="none"/>"#).is_none(), "nothing drawn");
        assert!(shapes("toy", r#"<svg viewBox="2 0 24 24"><path d="M0 0h4v4z"/></svg>"#).is_none());
        assert!(shapes("toy", "<svg><path d=\"M0 0\"").is_none(), "cut off");
        // Without a view box: its size, else 16 × 16.
        let sized = shapes("toy", r#"<svg width="20px" height="10"><path d="M0 0h4v4z"/></svg>"#).unwrap();
        assert_eq!((sized.width, sized.height), (20.0, 10.0));
    }
}
