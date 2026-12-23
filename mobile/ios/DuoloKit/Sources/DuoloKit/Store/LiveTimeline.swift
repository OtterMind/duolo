import Foundation

/// An open task's timeline, kept up to date by reading only the events stored since the last read
/// (docs/design/realtime-sync.md, D1). Same rules as Android's `LiveTimeline`.
public struct LiveTimeline: Sendable {
    public let task: Int64
    public private(set) var timeline = Timeline()
    /// The stored events read so far, by seq; empty before the first read.
    private var read: ClosedRange<Int64>?
    /// `LocalStore.restarts` when they were read.
    private var restarts: Int64 = 0

    /// The last event read, whether or not it shows in the conversation; 0 when there is none.
    public var last: Int64 { read?.upperBound ?? 0 }

    public init(task: Int64) { self.task = task }

    /// Reads what was stored since the last time. Reads it all again when the stored events no longer go on from what was
    /// read: the task started over on the computer, or earlier events came. Returns whether the timeline changed.
    @discardableResult
    public mutating func refresh(from store: LocalStore, computer: String) throws -> Bool {
        // Read first: a start-over after it shows at the next refresh.
        let restarted = store.restarts(computer, task)
        let stored = try store.eventRange(computer, task)
        guard let stored else {
            if read == nil { return false }
            self = LiveTimeline(task: task)
            return true
        }
        if let read, restarted == restarts, stored.lowerBound == read.lowerBound, stored.upperBound >= read.upperBound {
            if stored.upperBound == read.upperBound { return false }
            let events = try store.events(computer, task, after: read.upperBound)
            for event in events { timeline.add(event) }
            self.read = read.lowerBound...(events.last?.seq ?? read.upperBound)
            return !events.isEmpty
        }
        let events = try store.events(computer, task)
        timeline = Timeline(events)
        read = events.first.map { $0.seq...(events.last?.seq ?? $0.seq) }
        restarts = restarted
        return true
    }
}
