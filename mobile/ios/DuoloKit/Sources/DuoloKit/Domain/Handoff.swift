import Foundation

/// The phone's handoff sheet, worked out like the desktop's HandoffDialog (mobile/contract/behavior.json `handoff`).
public enum Handoff {
    /// Who a task goes to by default: its reviewer, unless that is the one writing or this computer lacks it; then the
    /// first other agent.
    public static func defaultAgent(_ task: TaskOverview, agents: [AgentOption]) -> String {
        let writer = task.writer.kind
        if task.reviewer.kind != writer, agents.contains(where: { $0.kind == task.reviewer.kind }) { return task.reviewer.kind }
        return agents.first { $0.kind != writer }?.kind ?? writer
    }

    /// What the sheet says for handing `task` to `to` this way. Every text is a localization key.
    public struct Check: Hashable, Sendable {
        /// Why it can't be done; nil when it can.
        public var blocked: String?
        /// What will happen, when it can.
        public var foot: String?
        public var action: String
        /// The writer itself is working or waiting for the user (its status: a task under review can still be written):
        /// ask before stopping it.
        public var confirm: Bool
    }

    public static func check(_ task: TaskOverview, to: AgentOption, mode: HandoffMode) -> Check {
        switch mode {
        case .review:
            let blocked = task.inPlace ? "error.needsGit" : to.reviews == false ? "handoff.cantReview" : nil
            return Check(blocked: blocked, foot: blocked == nil ? "handoff.reviewFoot" : nil, action: "handoff.startReview", confirm: false)
        case .fork:
            let blocked = task.inPlace ? "error.needsGit" : nil
            return Check(blocked: blocked, foot: blocked == nil ? "handoff.forkFoot" : nil, action: "handoff.forkAction", confirm: false)
        case .relay:
            if to.kind == task.writer.kind {
                return Check(blocked: "handoff.alreadyWriting", foot: nil, action: "handoff.relayAction", confirm: false)
            }
            let foot = task.resumable.contains(to.kind) ? "handoff.relayBackFoot" : "handoff.relayFoot"
            return Check(blocked: nil, foot: foot, action: "handoff.relayAction", confirm: ["running", "needs_input"].contains(task.status))
        }
    }
}

/// How usage reads, like the desktop's (app/src/lib/usage.ts; contract `usage`).
public enum Usage {
    /// "5 hours", "Weekly", "Opus · Weekly".
    public static func windowName(_ t: Localizer, minutes: Int, model: String?) -> String {
        let span =
            minutes == 10080
            ? t("usage.windowWeek")
            : minutes % 1440 == 0
                ? t("usage.windowDays", ["n": "\(minutes / 1440)"]) : t("usage.windowHours", ["n": "\(Int((Double(minutes) / 60).rounded()))"])
        guard let model else { return span }
        return t("usage.windowModel", ["model": model, "window": span])
    }

    /// "3d 4h", "2h 14m", "9 min".
    public static func duration(_ t: Localizer, seconds: Int64) -> String {
        let s = max(0, seconds)
        let (minute, hour, day): (Int64, Int64, Int64) = (60, 3600, 86400)
        if s >= day { return t("usage.durationDays", ["d": "\(s / day)", "h": "\(s % day / hour)"]) }
        if s >= hour { return t("usage.durationHours", ["h": "\(s / hour)", "m": "\(s % hour / minute)"]) }
        return t("usage.durationMinutes", ["m": "\(max(1, (s + minute - 1) / minute))"])
    }
}
