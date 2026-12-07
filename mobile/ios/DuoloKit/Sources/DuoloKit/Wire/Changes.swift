import Foundation

/// The files a task changed against where it branched off, uncommitted changes and new files included
/// (`PhoneMessage.changes`, crates/duolo-core/src/wire.rs `ChangesOverview`).
public struct ChangesOverview: Codable, Hashable, Sendable {
    /// Where it's counted from and to; passed back to read a file's diff.
    public var from: String
    public var to: String
    public var files: [FileChangeOverview]
    /// Files changed but not listed (too many for one message).
    public var more: Int
    public var uncommitted: Bool
    /// Commits on the task's branch since it branched off.
    public var commits: Int

    public init(from: String, to: String, files: [FileChangeOverview], more: Int = 0, uncommitted: Bool = false, commits: Int = 0) {
        self.from = from
        self.to = to
        self.files = files
        self.more = more
        self.uncommitted = uncommitted
        self.commits = commits
    }

    private enum Keys: String, CodingKey { case from, to, files, more, uncommitted, commits }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: Keys.self)
        from = try c.decode(String.self, forKey: .from)
        to = try c.decode(String.self, forKey: .to)
        files = try c.decodeIfPresent([FileChangeOverview].self, forKey: .files) ?? []
        more = try c.decodeIfPresent(Int.self, forKey: .more) ?? 0
        uncommitted = try c.decodeIfPresent(Bool.self, forKey: .uncommitted) ?? false
        commits = try c.decodeIfPresent(Int.self, forKey: .commits) ?? 0
    }
}

public struct FileChangeOverview: Codable, Hashable, Sendable {
    /// From the repository's root, with `/`.
    public var path: String
    /// The path before it was renamed.
    public var oldPath: String?
    /// `added`, `modified`, `deleted` or `renamed`.
    public var kind: String
    public var insertions: Int
    public var deletions: Int
    public var binary: Bool

    public init(path: String, oldPath: String? = nil, kind: String, insertions: Int = 0, deletions: Int = 0, binary: Bool = false) {
        self.path = path
        self.oldPath = oldPath
        self.kind = kind
        self.insertions = insertions
        self.deletions = deletions
        self.binary = binary
    }

    private enum Keys: String, CodingKey { case path, oldPath, kind, insertions, deletions, binary }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: Keys.self)
        path = try c.decode(String.self, forKey: .path)
        oldPath = try c.decodeIfPresent(String.self, forKey: .oldPath)
        kind = try c.decodeIfPresent(String.self, forKey: .kind) ?? "modified"
        insertions = try c.decodeIfPresent(Int.self, forKey: .insertions) ?? 0
        deletions = try c.decodeIfPresent(Int.self, forKey: .deletions) ?? 0
        binary = try c.decodeIfPresent(Bool.self, forKey: .binary) ?? false
    }

    /// The file's name, and the folder it's in (empty at the root).
    public var name: String { path.split(separator: "/").last.map(String.init) ?? path }
    public var folder: String {
        guard let slash = path.lastIndex(of: "/") else { return "" }
        return String(path[..<slash])
    }
}

/// One file's diff (`PhoneMessage.fileDiff`).
public struct FileDiffOverview: Codable, Hashable, Sendable {
    public var hunks: [HunkOverview]
    public var binary: Bool
    /// The file is too big to diff.
    public var tooLarge: Bool
    /// Lines past what was sent are left out.
    public var truncated: Bool

    public init(hunks: [HunkOverview], binary: Bool = false, tooLarge: Bool = false, truncated: Bool = false) {
        self.hunks = hunks
        self.binary = binary
        self.tooLarge = tooLarge
        self.truncated = truncated
    }

    private enum Keys: String, CodingKey { case hunks, binary, tooLarge, truncated }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: Keys.self)
        hunks = try c.decodeIfPresent([HunkOverview].self, forKey: .hunks) ?? []
        binary = try c.decodeIfPresent(Bool.self, forKey: .binary) ?? false
        tooLarge = try c.decodeIfPresent(Bool.self, forKey: .tooLarge) ?? false
        truncated = try c.decodeIfPresent(Bool.self, forKey: .truncated) ?? false
    }
}

public struct HunkOverview: Codable, Hashable, Sendable {
    /// What git shows after the `@@` (the function it's in), maybe empty.
    public var section: String
    public var oldStart: Int
    public var newStart: Int
    public var lines: [DiffLineOverview]

    public init(section: String = "", oldStart: Int, newStart: Int, lines: [DiffLineOverview]) {
        self.section = section
        self.oldStart = oldStart
        self.newStart = newStart
        self.lines = lines
    }

    private enum Keys: String, CodingKey { case section, oldStart, newStart, lines }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: Keys.self)
        section = try c.decodeIfPresent(String.self, forKey: .section) ?? ""
        oldStart = try c.decodeIfPresent(Int.self, forKey: .oldStart) ?? 0
        newStart = try c.decodeIfPresent(Int.self, forKey: .newStart) ?? 0
        lines = try c.decodeIfPresent([DiffLineOverview].self, forKey: .lines) ?? []
    }
}

public struct DiffLineOverview: Codable, Hashable, Sendable {
    /// `context`, `added` or `deleted`.
    public var kind: String
    /// The line's number in the old file and in the new one; nil on the side it isn't on.
    public var old: Int?
    public var new: Int?
    public var text: String

    public init(kind: String, old: Int? = nil, new: Int? = nil, text: String) {
        self.kind = kind
        self.old = old
        self.new = new
        self.text = text
    }

    private enum Keys: String, CodingKey { case kind, old, new, text }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: Keys.self)
        kind = try c.decodeIfPresent(String.self, forKey: .kind) ?? "context"
        old = try c.decodeIfPresent(Int.self, forKey: .old)
        new = try c.decodeIfPresent(Int.self, forKey: .new)
        text = try c.decodeIfPresent(String.self, forKey: .text) ?? ""
    }
}
