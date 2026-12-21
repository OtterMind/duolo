import Foundation

/// What an agent asks, read off the bottom of its terminal when Duolo can't tell (the overview has only its `screen`):
/// the question and its numbered options, for the phone to show and answer with a tap (it presses that number)
/// instead of the whole screen. Rules in mobile/contract/behavior.json (`screenChoices`), the same on Android.
public struct ScreenChoices: Equatable, Sendable {
    public struct Option: Equatable, Sendable {
        /// The digit to press.
        public let key: String
        public let text: String
        /// Its description, the lines under it.
        public var detail: [String]
        /// Marked as the one selected (❯).
        public let current: Bool
    }

    /// The lines before the options; with no options, the screen's lines.
    public let question: [String]
    public let options: [Option]
    /// What comes after the options (the agent's own hints for its keys).
    public let footer: [String]

    public init(screen: String) {
        let lines = screen.components(separatedBy: "\n").compactMap(Self.unboxed)
        // After the last rule that has options after it: the conversation above it isn't the question.
        var start = 0
        for (i, line) in lines.enumerated() where Self.isRule(line) {
            if lines[(i + 1)...].contains(where: { Self.option($0) != nil }) { start = i + 1 }
        }
        let part = Array(lines[start...])
        guard let first = part.firstIndex(where: { Self.option($0) != nil }) else {
            question = part.map(Self.trimmed).filter { !$0.isEmpty }
            options = []
            footer = []
            return
        }
        question = part[..<first].map(Self.trimmed).filter { !$0.isEmpty }
        var options: [Option] = []
        var footer: [String] = []
        var column = 0
        var ended = false
        for line in part[first...] {
            let text = Self.trimmed(line)
            if ended {
                if !text.isEmpty { footer.append(text) }
            } else if let found = Self.option(line) {
                column = found.column
                options.append(Option(key: found.key, text: found.text, detail: [], current: found.current))
            } else if text.isEmpty {
                continue
            } else if line.prefix(while: \.isWhitespace).count > column {
                options[options.count - 1].detail.append(text)
            } else {
                ended = true
                footer.append(text)
            }
        }
        self.options = options
        self.footer = footer
    }

    private static func trimmed(_ line: String) -> String {
        String(line.drop(while: \.isWhitespace).reversed().drop(while: \.isWhitespace).reversed())
    }

    private static func trailingTrimmed(_ line: Substring) -> String {
        String(line.reversed().drop(while: \.isWhitespace).reversed())
    }

    /// A line without a box's sides; nil for its top and bottom borders.
    private static func unboxed(_ raw: String) -> String? {
        if let first = trimmed(raw).first, "╭╰┌└┏┗╔╚".contains(first) { return nil }
        var line = trailingTrimmed(raw[...])
        let lead = line.prefix(while: \.isWhitespace)
        if let side = line.dropFirst(lead.count).first, sides.contains(side) {
            line = String(lead) + " " + line.dropFirst(lead.count + 1)
        }
        line = trailingTrimmed(line[...])
        if let side = line.last, sides.contains(side) { line = trailingTrimmed(line.dropLast()) }
        return line
    }

    /// A box's sides: light, heavy and double.
    private static let sides = "│┃║"

    private static func isRule(_ line: String) -> Bool {
        let text = trimmed(line)
        return text.count >= 8 && text.allSatisfy { "─━═".contains($0) }
    }

    /// `❯ 1. Yes`: the digit's column, the digit, its text, and whether it is marked.
    private static func option(_ line: String) -> (column: Int, key: String, text: String, current: Bool)? {
        let chars = Array(line)
        var i = 0
        while i < chars.count, chars[i].isWhitespace { i += 1 }
        var current = false
        if i < chars.count, "❯>›".contains(chars[i]) {
            current = true
            i += 1
            while i < chars.count, chars[i].isWhitespace { i += 1 }
        }
        guard i + 2 < chars.count, ("1"..."9").contains(chars[i]), chars[i + 1] == "." || chars[i + 1] == ")",
            chars[i + 2].isWhitespace
        else { return nil }
        let text = trimmed(String(chars[(i + 2)...]))
        return text.isEmpty ? nil : (i, String(chars[i]), text, current)
    }
}
