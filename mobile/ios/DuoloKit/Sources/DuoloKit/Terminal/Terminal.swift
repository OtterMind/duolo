import Foundation

/// The terminal on the phone (docs/mobile.md, "Terminal on the phone"): the phone mirrors a task's terminal and types
/// into it. Messages and rules in mobile/contract/terminal.json and crates/duolo-link/src/terminal.rs; modeled on
/// Orca's mobile terminal stream. The page that draws it is mobile/terminal/ (xterm.js), shared with Android.
public enum TerminalLimits {
    /// A phone showing a terminal acknowledges at least this often, also when nothing came (its heartbeat).
    public static let heartbeat: Duration = .seconds(15)
    /// Input not acknowledged in this long goes again.
    public static let resend: Duration = .seconds(3)
    /// Bytes in one `terminal_input` at most.
    public static let maxInput = 32 * 1024
}

// MARK: Messages

public enum TerminalWire {
    public static func open(id: String, at: Int64, task: Int64) -> Data {
        encode(["v": wireVersion, "type": "terminal_open", "id": id, "at": at, "task": task])
    }

    /// `scroll`: what scrolling a program that scrolls itself sends, not typing (it doesn't take over its input box).
    public static func input(id: String, seq: Int64, data: String, scroll: Bool = false) -> Data {
        var message: [String: Any] = ["v": wireVersion, "type": "terminal_input", "id": id, "seq": seq, "data": data]
        if scroll { message["scroll"] = true }
        return encode(message)
    }

    public static func ack(id: String, seq: Int64, resync: Bool = false) -> Data {
        var message: [String: Any] = ["v": wireVersion, "type": "terminal_ack", "id": id, "seq": seq]
        if resync { message["resync"] = true }
        return encode(message)
    }

    public static func close(id: String) -> Data {
        encode(["v": wireVersion, "type": "terminal_close", "id": id])
    }

    /// The terminal at the phone's size (`cols` × `rows`); 0 × 0: at the desktop's.
    public static func fit(id: String, cols: Int, rows: Int) -> Data {
        encode(["v": wireVersion, "type": "terminal_fit", "id": id, "cols": cols, "rows": rows])
    }

    private static func encode(_ object: [String: Any]) -> Data {
        (try? JSONSerialization.data(withJSONObject: object, options: [.sortedKeys, .withoutEscapingSlashes])) ?? Data()
    }
}

/// A frame of the computer's output (`terminal_output`).
public struct TerminalOutput: Decodable, Hashable, Sendable {
    public var id: String
    public var seq: Int64
    public var reset: Bool
    public var cols: Int?
    public var rows: Int?
    /// base64 of the bytes.
    public var data: String
    /// The last `terminal_input` typed.
    public var input: Int64

    public init(id: String = "", seq: Int64, reset: Bool = false, cols: Int? = nil, rows: Int? = nil, data: String = "", input: Int64 = 0) {
        self.id = id
        self.seq = seq
        self.reset = reset
        self.cols = cols
        self.rows = rows
        self.data = data
        self.input = input
    }

    private enum Keys: String, CodingKey { case id, seq, reset, cols, rows, data, input }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: Keys.self)
        id = try c.decodeIfPresent(String.self, forKey: .id) ?? ""
        seq = try c.decode(Int64.self, forKey: .seq)
        reset = try c.decodeIfPresent(Bool.self, forKey: .reset) ?? false
        cols = try c.decodeIfPresent(Int.self, forKey: .cols)
        rows = try c.decodeIfPresent(Int.self, forKey: .rows)
        data = try c.decodeIfPresent(String.self, forKey: .data) ?? ""
        input = try c.decodeIfPresent(Int64.self, forKey: .input) ?? 0
    }
}

/// A terminal message from the computer.
public enum TerminalIncoming: Hashable, Sendable {
    case output(TerminalOutput)
    /// The stream is over; `error` is a code (`error.<code>`), nil when it just ended.
    case end(id: String, error: String?)

    public var id: String {
        switch self {
        case .output(let output): output.id
        case .end(let id, _): id
        }
    }

    /// Decodes it when it is one; other messages return nil (they are `DesktopMessage`s or the localhost tunnel's).
    public static func decode(_ plaintext: Data) -> TerminalIncoming? {
        guard let tagged = try? JSONDecoder().decode(Tagged.self, from: plaintext), tagged.v == wireVersion else { return nil }
        switch tagged.type {
        case "terminal_output":
            return (try? JSONDecoder().decode(TerminalOutput.self, from: plaintext)).map(TerminalIncoming.output)
        case "terminal_end":
            guard let id = tagged.id else { return nil }
            return .end(id: id, error: tagged.error)
        default:
            return nil
        }
    }

    private struct Tagged: Decodable {
        let v: Int
        let type: String
        let id: String?
        let error: String?
    }
}

// MARK: Frames

/// What to do with the next frame (contract `frames`).
public enum TerminalStep: Hashable, Sendable {
    /// Clear the terminal, size it, then write.
    case reset(cols: Int, rows: Int, data: Data)
    case resize(cols: Int, rows: Int)
    case write(Data)
    /// A frame was missed: ask for a fresh snapshot (`terminal_ack` with `resync`), ignore frames until a reset.
    case resync
}

/// Applies frames in order: numbered from 1 with no gaps; a gap means one was missed (a reconnect), so the phone asks
/// for a fresh snapshot and waits for its reset.
public struct TerminalFrames: Sendable {
    /// The last frame applied.
    public private(set) var seq: Int64 = 0
    /// Waiting for a reset (at the start, and after a gap).
    public private(set) var waiting = true

    public init() {}

    /// The steps for `frame`, in order; empty when it is ignored.
    public mutating func apply(_ frame: TerminalOutput) -> [TerminalStep] {
        let data = Data(base64Encoded: frame.data) ?? Data()
        if frame.reset, let cols = frame.cols, let rows = frame.rows {
            seq = frame.seq
            waiting = false
            return [.reset(cols: cols, rows: rows, data: data)]
        }
        if waiting { return [] }
        guard frame.seq == seq + 1 else {
            waiting = true
            return [.resync]
        }
        seq = frame.seq
        var steps: [TerminalStep] = []
        if let cols = frame.cols, let rows = frame.rows { steps.append(.resize(cols: cols, rows: rows)) }
        steps.append(.write(data))
        return steps
    }
}

// MARK: Keys

/// Modifiers held on the toolbar, used up by the next key (Orca's sticky modifiers).
public struct TerminalModifiers: Hashable, Sendable {
    public var ctrl = false
    public var alt = false
    public var shift = false

    public init(ctrl: Bool = false, alt: Bool = false, shift: Bool = false) {
        self.ctrl = ctrl
        self.alt = alt
        self.shift = shift
    }

    public var any: Bool { ctrl || alt || shift }

    /// The xterm modifier parameter: 1 + Shift 1 + Alt 2 + Ctrl 4.
    var parameter: Int { 1 + (shift ? 1 : 0) + (alt ? 2 : 0) + (ctrl ? 4 : 0) }
}

/// What the toolbar's keys type (contract `keys`, as Orca's terminal-key-definitions).
public enum TerminalKeys {
    static let esc = "\u{1b}"

    /// The keys with a fixed text, by name.
    public static let plain: [String: String] = [
        "escape": esc, "tab": "\t", "shiftTab": esc + "[Z", "enter": "\r", "backspace": "\u{7f}", "delete": esc + "[3~", "space": " ",
        "arrowUp": esc + "[A", "arrowDown": esc + "[B", "arrowRight": esc + "[C", "arrowLeft": esc + "[D",
        "home": esc + "[H", "end": esc + "[F", "pageUp": esc + "[5~", "pageDown": esc + "[6~", "insert": esc + "[2~",
        "f1": esc + "OP", "f2": esc + "OQ", "f3": esc + "OR", "f4": esc + "OS", "f5": esc + "[15~", "f6": esc + "[17~",
        "f7": esc + "[18~", "f8": esc + "[19~", "f9": esc + "[20~", "f10": esc + "[21~", "f11": esc + "[23~", "f12": esc + "[24~",
        "ctrlC": "\u{03}", "ctrlD": "\u{04}", "ctrlZ": "\u{1a}", "ctrlL": "\u{0c}", "ctrlR": "\u{12}", "ctrlA": "\u{01}",
        "ctrlE": "\u{05}", "ctrlW": "\u{17}", "ctrlU": "\u{15}", "ctrlK": "\u{0b}", "ctrlO": "\u{0f}", "ctrlB": "\u{02}",
    ]

    /// In application cursor mode (DECCKM) the arrows, Home and End type their SS3 form.
    static let app: [String: String] = [
        "arrowUp": esc + "OA", "arrowDown": esc + "OB", "arrowRight": esc + "OC", "arrowLeft": esc + "OD", "home": esc + "OH", "end": esc + "OF",
    ]

    /// The final byte of keys whose CSI form takes a modifier parameter as `ESC [ 1 ; m X`.
    static let letters: [String: String] = [
        "arrowUp": "A", "arrowDown": "B", "arrowRight": "C", "arrowLeft": "D", "home": "H", "end": "F",
        "f1": "P", "f2": "Q", "f3": "R", "f4": "S",
    ]

    /// Keys of the form `ESC [ n ~`, by their number (modified as `ESC [ n ; m ~`).
    static let tildes: [String: Int] = [
        "delete": 3, "insert": 2, "pageUp": 5, "pageDown": 6, "f5": 15, "f6": 17, "f7": 18, "f8": 19, "f9": 20, "f10": 21, "f11": 23, "f12": 24,
    ]

    /// What the key named `key` types with `modifiers` held, `app` when the terminal is in application cursor mode.
    public static func key(_ key: String, modifiers: TerminalModifiers = .init(), app: Bool = false) -> String? {
        guard let plainText = plain[key] else { return nil }
        if !modifiers.any { return app ? (Self.app[key] ?? plainText) : plainText }
        if let letter = letters[key] { return "\(esc)[1;\(modifiers.parameter)\(letter)" }
        if let number = tildes[key] { return "\(esc)[\(number);\(modifiers.parameter)~" }
        switch key {
        case "tab" where modifiers.shift: return esc + "[Z"
        case "backspace" where modifiers.ctrl && !modifiers.alt: return "\u{08}"
        default: return (modifiers.alt ? esc : "") + plainText
        }
    }

    /// What typed `text` types with `modifiers` held: Ctrl turns its first character into a control character (when it
    /// has one), Alt prefixes ESC.
    public static func text(_ text: String, modifiers: TerminalModifiers) -> String {
        guard modifiers.ctrl || modifiers.alt, let first = text.unicodeScalars.first else { return text }
        var head = String(first)
        if modifiers.ctrl, let control = control(first) { head = String(control) }
        let rest = String(String.UnicodeScalarView(text.unicodeScalars.dropFirst()))
        return (modifiers.alt ? esc : "") + head + rest
    }

    private static func control(_ scalar: Unicode.Scalar) -> Character? {
        let v = scalar.value
        switch v {
        case 0x61...0x7a: return Character(Unicode.Scalar(v - 0x60)!)
        case 0x40...0x5f: return Character(Unicode.Scalar(v - 0x40)!)
        case 0x20: return Character(Unicode.Scalar(0)!)
        case 0x2f: return Character(Unicode.Scalar(0x1f)!)
        case 0x3f: return Character(Unicode.Scalar(0x7f)!)
        default: return nil
        }
    }
}

/// What the phone's terminal says by itself (answers to the program's queries, focus reports): not typed, the
/// computer's own terminal answers (contract `replies`; Orca routes these with a query-reply flag).
public enum TerminalReplies {
    public static func isReply(_ text: String) -> Bool {
        let esc = "\u{1b}"
        guard text.hasPrefix(esc) else { return false }
        // OSC (colors and the like) and DCS (DECRQSS) answers.
        if text.hasPrefix(esc + "]") || text.hasPrefix(esc + "P") { return true }
        guard text.hasPrefix(esc + "["), let last = text.unicodeScalars.last else { return false }
        let body = String(String.UnicodeScalarView(text.unicodeScalars.dropFirst(2).dropLast()))
        switch last {
        // Focus in and out.
        case "I", "O": return body.isEmpty
        // Device attributes, cursor position, device status.
        case "c", "R", "n": return body.unicodeScalars.allSatisfy { "?>0123456789;".unicodeScalars.contains($0) }
        // DECRPM (mode reports) and window reports.
        case "y": return body.hasSuffix("$") || body.contains("$")
        case "t": return body.unicodeScalars.allSatisfy { "0123456789;".unicodeScalars.contains($0) } && !body.isEmpty
        default: return false
        }
    }
}

// MARK: Input

/// Typed text in order, numbered from 1; what the computer hasn't said it typed goes again (contract `limits.resendMs`).
public struct TerminalInputQueue: Sendable {
    public private(set) var next: Int64 = 1
    public private(set) var unacked: [(seq: Int64, data: String, sentAt: ContinuousClock.Instant, scroll: Bool)] = []

    public init() {}

    /// Numbers `data` (split into pieces the computer takes); the pieces to send now.
    public mutating func add(_ data: String, now: ContinuousClock.Instant, scroll: Bool = false) -> [(seq: Int64, data: String, scroll: Bool)] {
        var pieces: [(Int64, String, Bool)] = []
        for piece in Self.split(data) {
            pieces.append((next, piece, scroll))
            unacked.append((next, piece, now, scroll))
            next += 1
        }
        return pieces
    }

    /// The computer typed everything up to `seq`.
    public mutating func acknowledge(_ seq: Int64) {
        unacked.removeAll { $0.seq <= seq }
    }

    /// What to send again now.
    public mutating func due(now: ContinuousClock.Instant) -> [(seq: Int64, data: String, scroll: Bool)] {
        var due: [(Int64, String, Bool)] = []
        for i in unacked.indices where now - unacked[i].sentAt >= TerminalLimits.resend {
            unacked[i].sentAt = now
            due.append((unacked[i].seq, unacked[i].data, unacked[i].scroll))
        }
        return due
    }

    /// A new stream (after a reconnect): what was sent may or may not have been typed, so none of it goes again.
    public mutating func restart() {
        next = 1
        unacked.removeAll()
    }

    /// Pieces of at most `TerminalLimits.maxInput` bytes, not splitting a character.
    static func split(_ text: String) -> [String] {
        guard text.utf8.count > TerminalLimits.maxInput else { return text.isEmpty ? [] : [text] }
        var pieces: [String] = []
        var current = ""
        var size = 0
        for ch in text {
            let n = String(ch).utf8.count
            if size + n > TerminalLimits.maxInput, !current.isEmpty {
                pieces.append(current)
                current = ""
                size = 0
            }
            current.append(ch)
            size += n
        }
        if !current.isEmpty { pieces.append(current) }
        return pieces
    }
}
