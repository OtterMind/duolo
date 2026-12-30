//! 文本小工具：任务标题、分支 slug、时长显示。

use std::time::{SystemTime, UNIX_EPOCH};

const TITLE_MAX_CHARS: usize = 28;
const SLUG_MAX_CHARS: usize = 24;

/// 从需求原文取第一行作为任务标题，过长时截断。
pub fn derive_title(prompt: &str) -> String {
    let line = prompt.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("New task");
    truncate_chars(line, TITLE_MAX_CHARS)
}

/// 没有需求的任务的默认标题。早期版本写进数据的是中文"新任务"，也算默认标题。
pub fn is_default_title(title: &str) -> bool {
    title == derive_title("") || title == LEGACY_DEFAULT_TITLE
}

/// 早期版本的默认标题，只用来识别旧数据。
const LEGACY_DEFAULT_TITLE: &str = "\u{65b0}\u{4efb}\u{52a1}";

/// The title in full where it was cut from the request (see [`derive_title`]): the request's first line, for a
/// commit message or a pull request rather than the sidebar. Any other title as it is. A first line longer than
/// [`FULL_TITLE_MAX`] characters is cut at a word, where there is one near the end (GitHub refuses a pull request
/// title over 256 characters, and a commit's subject should fit a line).
pub fn full_title(title: &str, prompt: &str) -> String {
    let line = prompt.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or_default();
    match title.strip_suffix('…') {
        Some(cut) if !cut.is_empty() && line.starts_with(cut) => cut_at_word(line, FULL_TITLE_MAX),
        _ => title.to_string(),
    }
}

/// The longest title [`full_title`] gives, in characters, its `…` included.
pub const FULL_TITLE_MAX: usize = 120;

/// `text` cut to `max` characters with `…`: at the last space in the final quarter, or else mid-word (text without
/// spaces, such as Chinese).
fn cut_at_word(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let kept: String = text.chars().take(max - 1).collect();
    let at_word = kept.rfind(char::is_whitespace).filter(|&at| kept[..at].chars().count() >= max * 3 / 4);
    let kept = at_word.map_or(kept.as_str(), |at| &kept[..at]).trim_end();
    format!("{kept}…")
}

/// 按字符数截断，截断时加省略号。
pub fn truncate_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// 生成分支名用的 ASCII slug。中文标题没有可用字符时返回 `task`。
pub fn slug(text: &str) -> String {
    let mut out = String::new();
    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
        if out.len() >= SLUG_MAX_CHARS {
            break;
        }
    }
    let out = out.trim_matches('-').to_string();
    if out.is_empty() {
        "task".into()
    } else {
        out
    }
}

/// 把模型给的分支名整理成合法、简短的 git 分支名：取第一行，去掉引号和反引号，
/// 只留小写字母、数字、`/`、`-`、`.`；整理后没有字母数字时返回 None。
pub fn clean_branch_name(raw: &str) -> Option<String> {
    let line = raw.lines().map(str::trim).find(|l| !l.is_empty())?;
    let line = line.trim_matches(|c| matches!(c, '`' | '"' | '\'' | '*'));
    let mut out = String::new();
    for ch in line.chars() {
        let ch = ch.to_ascii_lowercase();
        if ch.is_ascii_alphanumeric() || matches!(ch, '/' | '.') {
            out.push(ch);
        } else if !out.ends_with('-') && !out.ends_with('/') {
            out.push('-');
        }
        if out.len() >= BRANCH_MAX_CHARS {
            break;
        }
    }
    let out = out.trim_matches(|c| matches!(c, '-' | '/' | '.')).replace("..", ".");
    out.chars().any(|c| c.is_ascii_alphanumeric()).then_some(out)
}

const BRANCH_MAX_CHARS: usize = 50;

/// The version in a `--version` output, e.g. `codex-cli 0.169.1` → `0.169.1`, `2.1.311 (Claude Code)` → `2.1.311`,
/// `Hermes Agent v0.23.6 (2026.9.24)` → `0.23.6`, `GitHub Copilot CLI 1.0.121.` → `1.0.121` (the sentence's full
/// stop is not part of it).
///
/// Looked for in every line: some say something else first (a warning, that updates are out), whose first number
/// (`2 updates available`) would make a new one look old. The first that starts like `1.2` counts, whatever follows
/// (`0.21.0rc1`): passing over it would take a later line's (`Python 3.11.9`). Without any, the first line's number.
pub fn version_in(output: &str) -> Option<String> {
    let mut fallback = None;
    for (i, line) in output.lines().enumerate() {
        for word in line.split_whitespace() {
            let word = word.strip_prefix('v').unwrap_or(word);
            if !word.starts_with(|c: char| c.is_ascii_digit()) {
                continue;
            }
            let word = word.trim_end_matches(|c: char| !c.is_ascii_alphanumeric());
            if word.split_once('.').is_some_and(|(major, rest)| {
                major.chars().all(|c| c.is_ascii_digit()) && rest.starts_with(|c: char| c.is_ascii_digit())
            }) {
                return Some(word.to_owned());
            }
            if i == 0 {
                fallback.get_or_insert(word);
            }
        }
    }
    fallback.map(str::to_owned)
}

/// `2.1.311`、`v0.169.1`、`1.2.3-beta.1` 的数字部分；不像版本号时为 None。
pub fn parse_version(text: &str) -> Option<Vec<u64>> {
    let core = text.trim().trim_start_matches('v').split(['-', '+']).next()?;
    let parts: Option<Vec<u64>> = core.split('.').map(|p| p.parse().ok()).collect();
    parts.filter(|p| !p.is_empty())
}

/// `version` 比 `minimum` 旧。读不懂的版本号不算旧（照样让用）。
pub fn is_older(version: &str, minimum: &str) -> bool {
    match (parse_version(version), parse_version(minimum)) {
        (Some(v), Some(m)) => v < m,
        _ => false,
    }
}

/// `version` can be read and is `minimum` or newer: for what an older one would fail with.
pub fn reaches(version: &str, minimum: &str) -> bool {
    parse_version(version).zip(parse_version(minimum)).is_some_and(|(v, m)| v >= m)
}

/// Whether `version` is in an npm range such as `package.json`'s `engines.node` (`^24.22.3 || >=26.13.1`,
/// `>=18 <23`, `22.x`, `1.2 - 1.4`). Pre-release tags are ignored. A range it can't read lets anything through, as
/// [`is_older`] does: only a range that is understood keeps a version out.
pub fn satisfies(version: &str, range: &str) -> bool {
    let Some(version) = parse_version(version).map(|v| triple(&v)) else { return true };
    range.split("||").any(|set| match comparator_set(set) {
        Some(bounds) => bounds.iter().all(|(op, bound)| op(&version, bound)),
        None => true,
    })
}

type Bound = (fn(&[u64; 3], &[u64; 3]) -> bool, [u64; 3]);

fn triple(v: &[u64]) -> [u64; 3] {
    [v.first().copied().unwrap_or(0), v.get(1).copied().unwrap_or(0), v.get(2).copied().unwrap_or(0)]
}

/// One `||` part as lower and upper bounds; None when it can't be read.
fn comparator_set(set: &str) -> Option<Vec<Bound>> {
    let ge: fn(&[u64; 3], &[u64; 3]) -> bool = |v, b| v >= b;
    let lt: fn(&[u64; 3], &[u64; 3]) -> bool = |v, b| v < b;
    let le: fn(&[u64; 3], &[u64; 3]) -> bool = |v, b| v <= b;
    let gt: fn(&[u64; 3], &[u64; 3]) -> bool = |v, b| v > b;
    let words: Vec<&str> = set.split_whitespace().collect();
    // `1.2 - 1.4`: from the first, up to and including the whole of the second.
    if let [from, "-", to] = words[..] {
        let (from, _) = partial(from)?;
        let (to, given) = partial(to)?;
        return Some(vec![(ge, from), upper_of(to, given).map_or((le, to), |end| (lt, end))]);
    }
    let mut bounds = Vec::new();
    // `>= 1.2` is the same as `>=1.2`.
    let mut words = words.into_iter().peekable();
    while let Some(word) = words.next() {
        let word = match word {
            ">=" | "<=" | ">" | "<" | "=" | "^" | "~" => format!("{word}{}", words.next()?),
            _ => word.to_string(),
        };
        let (op, rest) = word.split_at(word.find(|c: char| c.is_ascii_digit() || matches!(c, 'x' | 'X' | '*' | 'v'))?);
        let (v, given) = partial(rest)?;
        // `*`, `>=x`: any version.
        if given == 0 {
            continue;
        }
        match op {
            ">=" => bounds.push((ge, v)),
            ">" => bounds.push(upper_of(v, given).map_or((gt, v), |end| (ge, end))),
            "<" => bounds.push((lt, v)),
            "<=" => bounds.push(upper_of(v, given).map_or((le, v), |end| (lt, end))),
            "" | "=" => {
                bounds.push((ge, v));
                bounds.push(upper_of(v, given).map_or((le, v), |end| (lt, end)));
            }
            "^" => {
                // The first non-zero part given stays the same.
                let end = match (v, given) {
                    ([0, 0, p], 3) => [0, 0, p + 1],
                    ([0, m, _], g) if g >= 2 && (m > 0 || g == 2) => [0, m + 1, 0],
                    ([0, _, _], _) => [1, 0, 0],
                    ([major, ..], _) => [major + 1, 0, 0],
                };
                bounds.extend([(ge, v), (lt, end)]);
            }
            "~" => {
                let end = if given >= 2 { [v[0], v[1] + 1, 0] } else { [v[0] + 1, 0, 0] };
                bounds.extend([(ge, v), (lt, end)]);
            }
            _ => return None,
        }
    }
    Some(bounds)
}

/// `24`, `24.1`, `24.x`, `*` as a version and how many parts were given (wildcards end it).
fn partial(text: &str) -> Option<([u64; 3], usize)> {
    let core = text.trim_start_matches(['v', '=']).split(['-', '+']).next()?;
    let mut parts = Vec::new();
    for part in core.split('.') {
        if matches!(part, "x" | "X" | "*") {
            break;
        }
        parts.push(part.parse().ok()?);
    }
    (parts.len() <= 3).then(|| (triple(&parts), parts.len()))
}

/// The first version after a partial one (`24` → `25.0.0`, `24.1` → `24.2.0`); None for a full one.
fn upper_of(v: [u64; 3], given: usize) -> Option<[u64; 3]> {
    match given {
        0 => Some([u64::MAX, 0, 0]),
        1 => Some([v[0] + 1, 0, 0]),
        2 => Some([v[0], v[1] + 1, 0]),
        _ => None,
    }
}

pub fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// 把秒数显示成 `12s`、`5m`、`3h`、`2d`。
pub fn format_elapsed(secs: u64) -> String {
    match secs {
        0..=59 => format!("{secs}s"),
        60..=3599 => format!("{}m", secs / 60),
        3600..=86_399 => format!("{}h", secs / 3600),
        _ => format!("{}d", secs / 86_400),
    }
}

/// Bytes shown as `812 KB`, `1.5 GB` (powers of 1024, one decimal, none from 10 up).
pub fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 || value >= 10.0 {
        format!("{} {}", value.round() as u64, UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// Text from a file or a program in the encoding it was written in: line by line, UTF-8 when it is, otherwise (old
/// files on Windows, often GBK or Shift JIS) the system's ANSI code page there; elsewhere the bytes that are not
/// UTF-8 become U+FFFD.
pub fn decode_local(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(text) => text.to_string(),
        Err(_) => bytes.split_inclusive(|&b| b == b'\n').map(decode_line).collect(),
    }
}

fn decode_line(line: &[u8]) -> std::borrow::Cow<'_, str> {
    match std::str::from_utf8(line) {
        Ok(text) => text.into(),
        Err(_) => ansi_code_page(line).map_or_else(|| String::from_utf8_lossy(line), Into::into),
    }
}

/// `bytes` in the system's ANSI code page (Windows only; None elsewhere, or when they are not valid in it).
#[cfg(windows)]
#[allow(unsafe_code)]
fn ansi_code_page(bytes: &[u8]) -> Option<String> {
    use windows_sys::Win32::Globalization::{MultiByteToWideChar, CP_ACP, MB_ERR_INVALID_CHARS};
    let len = i32::try_from(bytes.len()).ok()?;
    // SAFETY: the buffers are as long as the lengths given; the first call only measures.
    let wide = unsafe {
        let need = MultiByteToWideChar(CP_ACP, MB_ERR_INVALID_CHARS, bytes.as_ptr(), len, std::ptr::null_mut(), 0);
        if need <= 0 {
            return None;
        }
        let mut wide = vec![0u16; need as usize];
        let wrote = MultiByteToWideChar(CP_ACP, MB_ERR_INVALID_CHARS, bytes.as_ptr(), len, wide.as_mut_ptr(), need);
        wide.truncate(usize::try_from(wrote).ok()?);
        wide
    };
    String::from_utf16(&wide).ok()
}

#[cfg(not(windows))]
fn ansi_code_page(_bytes: &[u8]) -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_in_version_outputs() {
        assert_eq!(version_in("codex-cli 0.169.1").as_deref(), Some("0.169.1"));
        assert_eq!(version_in("2.1.311 (Claude Code)").as_deref(), Some("2.1.311"));
        assert_eq!(version_in("Hermes Agent v0.23.6 (2026.9.24)").as_deref(), Some("0.23.6"));
        assert_eq!(version_in("GitHub Copilot CLI 1.0.121.\nRun 'copilot update'").as_deref(), Some("1.0.121"));
        assert_eq!(version_in("tool 1.2.3-beta.1,").as_deref(), Some("1.2.3-beta.1"));
        assert!(is_older(&version_in("GitHub Copilot CLI 1.0.21.").unwrap(), "1.0.22"));
    }

    #[test]
    fn bytes() {
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(1536), "1.5 KB");
        assert_eq!(format_bytes(46 * 1024 * 1024 * 1024 + 300 * 1024 * 1024), "46 GB");
    }

    #[test]
    fn npm_ranges() {
        let dsh = "^24.22.3 || >=26.13.1";
        assert!(!satisfies("22.12.0", dsh) && !satisfies("24.9.0", dsh) && !satisfies("26.0.0", dsh));
        assert!(satisfies("v24.22.3", dsh) && satisfies("24.24.0", dsh) && satisfies("26.14.0", dsh));
        assert!(!satisfies("25.1.0", dsh));
        let tui = "^22.19 || >=24";
        assert!(satisfies("22.19.0", tui) && !satisfies("22.18.9", tui) && !satisfies("23.0.0", tui));
        assert!(satisfies("24.0.0", tui));
        assert!(satisfies("20.1.0", ">=18 <23") && !satisfies("23.0.0", ">=18 <23"));
        assert!(satisfies("20.1.0", ">= 18") && !satisfies("17.9.9", ">= 18"));
        assert!(satisfies("22.9.1", "22.x") && !satisfies("23.0.0", "22.x") && satisfies("22.0.0", "22"));
        assert!(satisfies("1.4.9", "1.2 - 1.4") && !satisfies("1.5.0", "1.2 - 1.4"));
        assert!(satisfies("0.2.9", "^0.2.3") && !satisfies("0.3.0", "^0.2.3"));
        assert!(satisfies("0.0.3", "^0.0.3") && !satisfies("0.0.4", "^0.0.3"));
        assert!(satisfies("1.2.9", "~1.2.3") && !satisfies("1.3.0", "~1.2.3"));
        assert!(satisfies("24.9.9", "<=24") && !satisfies("25.0.0", "<=24") && satisfies("25.0.0", ">24.9"));
        assert!(satisfies("3.0.0", "*") && satisfies("3.0.0", "") && satisfies("3.0.0", ">=x"));
        assert!(satisfies("3.0.0", "what"), "a range it can't read lets it through");
    }

    #[test]
    fn versions() {
        assert!(is_older("0.135.9", "0.136.0") && !is_older("0.169.1", "0.136.0"));
        assert!(is_older("2.1.9", "2.1.10"), "按数字比，不按字符串");
        assert!(!is_older("v2.1.311", "2.1.311") && !is_older("2.1.311-beta.1", "2.1.300"));
        assert!(!is_older("unknown", "1.0.0"), "读不懂的不拦");
        assert_eq!(parse_version("1.x"), None);
    }

    #[test]
    fn titles() {
        assert_eq!(derive_title("\n  接入 Stripe 订阅\n细节"), "接入 Stripe 订阅");
        assert_eq!(derive_title(""), "New task");
        assert!(is_default_title("New task"));
        assert!(is_default_title(LEGACY_DEFAULT_TITLE));
        assert!(!is_default_title("Export CSV"));
        assert_eq!(truncate_chars("一二三四五", 3), "一二…");
    }

    #[test]
    fn slugs() {
        assert_eq!(slug("Add Stripe subscriptions!"), "add-stripe-subscriptions");
        assert_eq!(slug("接入 Stripe 订阅"), "stripe");
        assert_eq!(slug("订单导出"), "task");
    }

    #[test]
    fn branch_names_from_model_output() {
        assert_eq!(clean_branch_name("`feat/order-csv-export`\n").as_deref(), Some("feat/order-csv-export"));
        assert_eq!(clean_branch_name("Feat/Order CSV Export").as_deref(), Some("feat/order-csv-export"));
        assert_eq!(clean_branch_name("\"fix/login..loop\"").as_deref(), Some("fix/login.loop"));
        assert_eq!(clean_branch_name("  ").as_deref(), None);
        assert_eq!(clean_branch_name("订单").as_deref(), None);
    }

    #[test]
    fn elapsed() {
        assert_eq!(format_elapsed(5), "5s");
        assert_eq!(format_elapsed(125), "2m");
        assert_eq!(format_elapsed(7200), "2h");
        assert_eq!(format_elapsed(200_000), "2d");
    }

    #[test]
    fn local_text_keeps_utf8_and_decodes_the_rest_line_by_line() {
        assert_eq!(decode_local("a\n中文\n".as_bytes()), "a\n中文\n");
        // "中文" in GBK, after a UTF-8 line.
        let mixed = [b"ok\n".as_slice(), &[0xd6, 0xd0, 0xce, 0xc4, b'\n']].concat();
        let text = decode_local(&mixed);
        assert!(text.starts_with("ok\n") && text.ends_with('\n'));
        if !cfg!(windows) {
            assert_eq!(text, "ok\n\u{fffd}\u{fffd}\u{fffd}\u{fffd}\n");
        }
    }

    #[test]
    fn full_title_undoes_the_cut() {
        let prompt = "在 src/main.js 里加一个 toCsv(items) 函数，把订单导出成 CSV\n细节……";
        assert_eq!(
            full_title(&derive_title(prompt), prompt),
            "在 src/main.js 里加一个 toCsv(items) 函数，把订单导出成 CSV"
        );
        assert_eq!(full_title("Renamed…", prompt), "Renamed…");
        assert_eq!(full_title("Short", "Short"), "Short");
        // A long first line is cut at a word, within the limit; a line with no spaces mid-word.
        let long = "Add ".to_string() + &"retry ".repeat(40);
        let title = full_title(&derive_title(&long), &long);
        assert!(title.chars().count() <= FULL_TITLE_MAX && title.ends_with("retry…"), "{title}");
        let chinese = "加".repeat(300);
        let title = full_title(&derive_title(&chinese), &chinese);
        assert_eq!(title.chars().count(), FULL_TITLE_MAX);
    }
}
