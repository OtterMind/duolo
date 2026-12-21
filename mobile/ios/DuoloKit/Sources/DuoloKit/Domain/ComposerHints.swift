import Foundation

/// What the task page's empty input says, one line at a time: first what the input is for, then one thing the task
/// panel behind its apps button can do, the most useful now first. Same as Android's, cases in
/// mobile/contract/behavior.json `composerHints`.
public enum ComposerHint: String, Hashable, Sendable {
    case say, terminal, handoff, changes, deliver, images

    /// Opened this many times, the panel is known: the input only says what it is for.
    public static let learnedAfter = 3

    /// `working`: the agent is at work; `changes`: the task has changes; `deliver`: they can be put in a pull request or
    /// merged from here; `learned`: the user knows the panel; the others: the panel offers them now.
    public static func order(
        working: Bool, changes: Bool, terminal: Bool, handoff: Bool, images: Bool, deliver: Bool = false, learned: Bool = false
    ) -> [ComposerHint] {
        if learned { return [.say] }
        let first: [ComposerHint] =
            if working { [.terminal, .handoff, .changes] } else if changes { [.changes, .terminal, .handoff] } else { [.handoff, .terminal, .changes] }
        let offered: [ComposerHint: Bool] = [.terminal: terminal, .handoff: handoff, .changes: changes, .images: images]
        return [.say] + (first + [.images]).filter { offered[$0] == true }.map { $0 == .changes && deliver ? .deliver : $0 }
    }
}

/// The line above a task's input saying what comes next once the agent is done (its changes, and a pull request). Same as
/// Android's, cases in mobile/contract/behavior.json `nextStep`.
public enum NextStep {
    /// `dismissed`: closed by the user for the changes as they are now, or delivered from this phone since.
    public static func shows(changes: Bool, deliver: Bool, working: Bool, reviewing: Bool, typing: Bool, dismissed: Bool) -> Bool {
        changes && deliver && !working && !reviewing && !typing && !dismissed
    }
}
