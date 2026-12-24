/// What an open task shows when there is nothing in its conversation. An agent that fails to start leaves only its state
/// behind, so having no items doesn't mean they are still coming. Same rules as Android's `EmptyConversation`, with the
/// cases in mobile/contract/behavior.json.
public enum EmptyConversation: String, Sendable {
    /// Nothing to say: a task just made, or what is below the conversation says it.
    case none
    /// Its events are on their way.
    case loading
    /// They didn't come within `wait`.
    case notLoaded
    /// The agent stopped before it said anything.
    case crashed
    /// Nobody said anything.
    case nothing

    /// How long the events may take before the page says they didn't come (they are still asked for meanwhile).
    public static let wait: Duration = .seconds(15)

    /// `seq`: the overview's last event of the task. `stored`: the last one on the phone (0: none); behind `seq`, the rest is
    /// still to come and may hold the conversation. `waited`: it was waited for `wait`. `sending`: a message of the user's
    /// shows below.
    public static func of(seq: Int64, stored: Int64, state: TaskRow.State, waited: Bool, sending: Bool) -> EmptyConversation {
        if stored < seq { return waited ? .notLoaded : .loading }
        if stored == 0 { return .none }
        switch state {
        case .crashed: return .crashed
        case .needsYou, .writing, .reviewing: return .none
        default: return sending ? .none : .nothing
        }
    }
}
