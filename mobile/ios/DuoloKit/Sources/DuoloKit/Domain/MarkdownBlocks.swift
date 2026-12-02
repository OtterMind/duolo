import Foundation

/// Agent 的话分成的块：段落、标题、列表项、代码块、表格。只认常见的格式，其余当段落原样显示。
/// 规则和 Android 一致，样例在 mobile/contract/behavior.json 的 `markdown`。
public enum MarkdownBlock: Hashable, Sendable {
    case paragraph(String)
    case heading(String)
    case item(String, marker: String)
    case code(String)
    case table(MarkdownTable)
}

/// 表格（GitHub 的写法）：表头、每列的对齐、各行。每行的格数和表头一样（少的补空、多的去掉）。
public struct MarkdownTable: Hashable, Sendable {
    public enum Alignment: String, Sendable {
        case none, left, center, right
    }

    public var header: [String]
    public var alignments: [Alignment]
    public var rows: [[String]]
}

public enum MarkdownBlocks {
    public static func parse(_ markdown: String) -> [MarkdownBlock] {
        var blocks: [MarkdownBlock] = []
        var paragraph: [String] = []
        var code: [String]?
        var table: MarkdownTable?
        func flush() {
            if !paragraph.isEmpty { blocks.append(.paragraph(paragraph.joined(separator: "\n"))) }
            paragraph = []
            if let done = table { blocks.append(.table(done)) }
            table = nil
        }
        for line in markdown.components(separatedBy: .newlines) {
            let trimmed = line.trimmingCharacters(in: .whitespaces)
            if code != nil, !trimmed.hasPrefix("```") {
                code?.append(line)
                continue
            }
            // 表格里的行：带 `|` 的都算，别的行结束表格。
            if let open = table {
                if !trimmed.hasPrefix("```"), trimmed.contains("|") {
                    table?.rows.append(fitted(cells(trimmed), to: open.header.count))
                    continue
                }
                flush()
            }
            if trimmed.hasPrefix("```") {
                if let lines = code {
                    blocks.append(.code(lines.joined(separator: "\n")))
                    code = nil
                } else {
                    flush()
                    code = []
                }
            } else if trimmed.isEmpty {
                flush()
            } else if let alignments = delimiter(trimmed), let last = paragraph.last, last.contains("|"),
                      cells(last).count == alignments.count {
                // 分隔行（`| --- | :-: |`）：上一行是表头。
                paragraph.removeLast()
                flush()
                table = MarkdownTable(header: cells(last), alignments: alignments, rows: [])
            } else if let m = trimmed.wholeMatch(of: /#{1,6}\s+(.*)/) {
                flush()
                blocks.append(.heading(String(m.1)))
            } else if let m = trimmed.wholeMatch(of: /([-*+]|\d+[.)])\s+(.*)/) {
                flush()
                let marker = String(m.1)
                blocks.append(.item(String(m.2), marker: marker.first?.isNumber == true ? marker : "•"))
            } else {
                paragraph.append(trimmed)
            }
        }
        if let code { blocks.append(.code(code.joined(separator: "\n"))) }
        flush()
        return blocks
    }

    /// 一行表格的各格：两头的 `|` 可有可无，`\|` 是格子里的竖线。
    static func cells(_ line: String) -> [String] {
        var body = Substring(line)
        if body.hasPrefix("|") { body = body.dropFirst() }
        if body.hasSuffix("|"), !body.hasSuffix("\\|") { body = body.dropLast() }
        var cells: [String] = []
        var cell = ""
        var escaped = false
        for c in body {
            if escaped {
                cell += c == "|" ? "|" : "\\\(c)"
                escaped = false
            } else if c == "\\" {
                escaped = true
            } else if c == "|" {
                cells.append(cell.trimmingCharacters(in: .whitespaces))
                cell = ""
            } else {
                cell.append(c)
            }
        }
        if escaped { cell += "\\" }
        cells.append(cell.trimmingCharacters(in: .whitespaces))
        return cells
    }

    /// 表头下面的分隔行：每格是 `---`，两头可以带 `:` 表示对齐。不是分隔行时为空。
    static func delimiter(_ line: String) -> [MarkdownTable.Alignment]? {
        guard line.contains("|") else { return nil }
        var alignments: [MarkdownTable.Alignment] = []
        for cell in cells(line) {
            guard cell.wholeMatch(of: /:?-+:?/) != nil else { return nil }
            switch (cell.hasPrefix(":"), cell.hasSuffix(":")) {
            case (true, true): alignments.append(.center)
            case (true, false): alignments.append(.left)
            case (false, true): alignments.append(.right)
            case (false, false): alignments.append(.none)
            }
        }
        return alignments
    }

    private static func fitted(_ cells: [String], to count: Int) -> [String] {
        Array((cells + Array(repeating: "", count: max(0, count - cells.count))).prefix(count))
    }
}
