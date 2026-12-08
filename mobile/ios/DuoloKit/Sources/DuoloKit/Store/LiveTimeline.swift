import Foundation

/// An open task's timeline, kept up to date by reading only the events stored since the last read
/// (docs/design/realtime-sync.md, D1). Same rules as Android's `LiveTimeline`.
public struct LiveTimeline: Sendable {
    public let task: Int64
    public private(set) var timeline = Timeline()
    /// The stored events read so far, by seq; empty before the first read.
    private var read: ClosedRange<Int64>?

    public init(task: Int64) { self.task = task }

    /// Reads what was stored since the last time. Reads it all again when the stored events no longer go on from what was
    /// read: the task started over on the computer, or earlier events came. Returns whether the timeline changed.
    @discardableResult
    public mutating func refresh(from store: LocalStore, computer: String) throws -> Bool {
        let stored = try store.eventRange(computer, task)
        guard let stored else {
            if read == nil { return false }
            self = LiveTimeline(task: task)
            return true
        }
        if let read, stored.lowerBound == read.lowerBound, stored.upperBound >= read.upperBound {
            if stored.upperBound == read.upperBound { return false }
            let events = try store.events(computer, task, after: read.upperBound)
            for event in events { timeline.add(event) }
            self.read = read.lowerBound...(events.last?.seq ?? read.upperBound)
            return !events.isEmpty
        }
        let events = try store.events(computer, task)
        timeline = Timeline(events)
        read = events.first.map { $0.seq...(events.last?.seq ?? $0.seq) }
        return true
    }
}
