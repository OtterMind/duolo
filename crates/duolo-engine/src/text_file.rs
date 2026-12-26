//! Reads a file as text for the read-only viewer: which files are text is told by their content, not their name.

use std::io::Read;
use std::path::Path;

/// Larger files (huge logs) are left to other apps: finding the lines to show means reading all of it.
const MAX_FILE_BYTES: u64 = 32 * 1024 * 1024;
/// How much of a file is shown at once.
const MAX_BYTES: usize = 512 * 1024;
const MAX_LINES: usize = 2000;
/// Lines shown before the one asked for when the whole file is too long.
const LINES_BEFORE: usize = 200;
/// How much is looked at to tell whether a file is text.
const SAMPLE: usize = 8192;

/// The part of a text file to show: all of it, or a window around the line asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextFile {
    /// Lines joined with `\n`.
    pub content: String,
    /// The number (from 1) of the first line in `content`.
    pub first_line: usize,
    /// How many lines are in `content`.
    pub shown_lines: usize,
    pub total_lines: usize,
    /// Something is left out: lines, or the end of a very long one.
    pub truncated: bool,
}

/// `path` as text, `None` when it isn't text or is too large. `line` (from 1) is in the part returned.
pub fn read_text(path: &Path, line: Option<usize>) -> std::io::Result<Option<TextFile>> {
    // Before opening: opening a named pipe waits for a writer.
    let meta = path.metadata()?;
    if !meta.is_file() || meta.len() > MAX_FILE_BYTES {
        return Ok(None);
    }
    let mut file = std::fs::File::open(path)?;
    let mut bytes = Vec::new();
    // Most binary files end here, without reading the rest.
    (&mut file).take(SAMPLE as u64).read_to_end(&mut bytes)?;
    if is_binary(&bytes) {
        return Ok(None);
    }
    // The file can grow while it is read.
    file.take(MAX_FILE_BYTES + 1 - bytes.len() as u64).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Ok(None);
    }
    Ok(Some(window(&decode(&bytes), line)))
}

fn utf16(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0xff, 0xfe]) || bytes.starts_with(&[0xfe, 0xff])
}

pub(crate) fn is_binary(sample: &[u8]) -> bool {
    if utf16(sample) {
        return false;
    }
    // A PDF can go on without a zero byte for long.
    if sample.contains(&0) || sample.starts_with(b"%PDF-") {
        return true;
    }
    // Terminal logs have escapes and backspaces; other control characters are rare in text.
    let control = sample.iter().filter(|b| **b < 0x20 && !matches!(**b, 0x08..=0x0d | 0x1b)).count();
    control * 50 > sample.len()
}

/// UTF-8 or UTF-16 with a byte order mark; else GB18030 (GBK), common in older Chinese projects, when all of it is
/// valid; else UTF-8 with the invalid bytes replaced.
pub(crate) fn decode(bytes: &[u8]) -> String {
    if let Some((encoding, mark)) = encoding_rs::Encoding::for_bom(bytes) {
        return encoding.decode_without_bom_handling(&bytes[mark..]).0.into_owned();
    }
    if let Ok(text) = std::str::from_utf8(bytes) {
        return text.to_string();
    }
    match encoding_rs::GB18030.decode_without_bom_handling_and_without_replacement(bytes) {
        Some(text) => text.into_owned(),
        None => String::from_utf8_lossy(bytes).into_owned(),
    }
}

fn window(text: &str, line: Option<usize>) -> TextFile {
    let total_lines = text.lines().count();
    let fits = total_lines <= MAX_LINES && text.len() <= MAX_BYTES;
    let target = line.unwrap_or(1).clamp(1, total_lines.max(1));
    let start = if fits {
        0
    } else {
        // Long lines before it must not use up the room for the target.
        let first = (target - 1).saturating_sub(LINES_BEFORE);
        let before: Vec<usize> = text.lines().skip(first).take(target - 1 - first).map(|l| l.len() + 1).collect();
        let mut bytes = 0;
        let near = before.iter().rev().take_while(|len| {
            bytes += **len;
            bytes <= MAX_BYTES / 4
        });
        target - 1 - near.count()
    };
    let mut content = String::new();
    let mut shown_lines = 0;
    let mut cut = false;
    for text in text.lines().skip(start).take(MAX_LINES) {
        let room = MAX_BYTES.saturating_sub(content.len() + 1);
        if text.len() > room && shown_lines > 0 {
            break;
        }
        if shown_lines > 0 {
            content.push('\n');
        }
        // A single huge line (minified code): its beginning.
        let mut end = text.len().min(room);
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        cut |= end < text.len();
        content.push_str(&text[..end]);
        shown_lines += 1;
    }
    TextFile { content, first_line: start + 1, shown_lines, total_lines, truncated: cut || shown_lines < total_lines }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(bytes: &[u8], line: Option<usize>) -> Option<TextFile> {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("file");
        std::fs::write(&file, bytes).unwrap();
        read_text(&file, line).unwrap()
    }

    #[test]
    fn text_is_told_by_content_and_decoded() {
        let utf16le: Vec<u8> =
            [0xff, 0xfe].into_iter().chain("a樱\n".encode_utf16().flat_map(u16::to_le_bytes)).collect();
        let gbk = encoding_rs::GB18030.encode("// 中文注释\nint a;").0;
        for (bytes, text) in [
            (&b"fn main() {}\r\nend\n"[..], "fn main() {}\nend"),
            (b"", ""),
            (b"\xef\xbb\xbfhello", "hello"),
            (&utf16le, "a樱"),
            (&gbk, "// 中文注释\nint a;"),
            (b"caf\xe9 ok", "caf\u{fffd} ok"),
            (b"\x1b[31mred\x1b[0m", "\x1b[31mred\x1b[0m"),
        ] {
            assert_eq!(read(bytes, None).unwrap().content, text);
        }
        for binary in [&[0u8, 1, 2, 3][..], b"%PDF-1.7\n%text", b"\x01\x02\x03\x04abc", b"PK\x03\x04\x00\x00"] {
            assert_eq!(read(binary, None), None);
        }
    }

    #[test]
    fn long_files_are_shown_around_the_line_asked_for() {
        let text: String = (1..=10_000).map(|n| format!("line {n}\n")).collect();
        let top = read(text.as_bytes(), None).unwrap();
        assert_eq!((top.first_line, top.shown_lines, top.total_lines, top.truncated), (1, MAX_LINES, 10_000, true));
        let middle = read(text.as_bytes(), Some(5000)).unwrap();
        assert_eq!((middle.first_line, middle.shown_lines), (4800, MAX_LINES));
        assert!(middle.content.starts_with("line 4800\n"));
        let past = read(text.as_bytes(), Some(99_999)).unwrap();
        assert!(past.content.ends_with("line 10000"));
        let wide: String = (1..=6000).map(|n| format!("{n} {}\n", "x".repeat(4096))).collect();
        let wide = read(wide.as_bytes(), Some(5000)).unwrap();
        assert!(wide.first_line > 4800 && wide.first_line + wide.shown_lines > 5000, "{}", wide.first_line);
        let short = read(b"a\nb\nc", Some(3)).unwrap();
        assert_eq!((short.first_line, short.shown_lines, short.truncated), (1, 3, false));
    }

    #[test]
    fn one_huge_line_is_cut_and_huge_files_are_refused() {
        let cut = read("é".repeat(MAX_BYTES).as_bytes(), None).unwrap();
        assert!(cut.truncated && cut.content.len() <= MAX_BYTES && cut.shown_lines == 1);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("huge.log");
        std::fs::File::create(&file).unwrap().set_len(MAX_FILE_BYTES + 1).unwrap();
        assert_eq!(read_text(&file, None).unwrap(), None);
        assert_eq!(read_text(dir.path(), None).unwrap(), None, "a folder");
    }
}
