import DuoloKit
import SwiftUI

/// Review the task, or review it again: who reviews, and what it should look at. An older computer reviews with the task's own
/// reviewer only, so the choice is greyed out with why.
struct ReviewSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    let task: TaskOverview

    @State private var reviewer: String
    @State private var focus = ""
    @State private var sending = false

    init(task: TaskOverview) {
        self.task = task
        _reviewer = State(initialValue: task.reviewer.kind)
    }

    private var availability: Availability { model.availability(Feature.reviewWith, task: task) }
    /// The agents that can review first; the writer last (it reviews its own work less well).
    private var agents: [AgentOption] {
        let all = model.overview?.agents(for: task) ?? [task.reviewer]
        return all.filter { $0.kind != task.writer.kind } + all.filter { $0.kind == task.writer.kind }
    }
    private var picked: AgentOption { agents.first { $0.kind == reviewer } ?? task.reviewer }
    private var canReview: Bool { picked.reviews != false }

    var body: some View {
        let t = model.t
        VStack(alignment: .leading, spacing: 16) {
            HStack {
                Text(t(ReviewSheet.title(task))).font(.app(17, .semibold)).accessibilityAddTraits(.isHeader)
                Spacer()
                IconButton(icon: "x", label: t("common.cancel")) { dismiss() }
            }
            Text(t("handoff.who")).font(.app(14, .medium)).foregroundStyle(Palette.muted)
            ScrollViewReader { proxy in
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 8) {
                        ForEach(agents, id: \.kind) { agent in chip(agent) }
                    }
                }
                // The reviewer picked by default may be far down the row: shown, so it's clear who reviews.
                .onAppear { proxy.scrollTo(reviewer, anchor: .center) }
            }
            if availability.isAvailable {
                TextField(t("mobile.review.focus"), text: $focus, prompt: Text(t("mobile.review.focusPlaceholder")), axis: .vertical)
                    .font(.app(16)).lineLimit(1...4)
                    .padding(12).background(Palette.raised, in: .rect(cornerRadius: 12))
                    .accessibilityLabel(t("mobile.review.focus"))
            } else if let why = availability.explanation(t) {
                Text(why).font(.app(13, relativeTo: .footnote)).foregroundStyle(Palette.muted)
            }
            Text(canReview ? t("handoff.reviewFoot", ["agent": picked.name]) : t("handoff.cantReview", ["agent": picked.name]))
                .font(.app(13, relativeTo: .footnote)).foregroundStyle(canReview ? Palette.muted : Palette.wait)
            Spacer(minLength: 0)
            Button(t("handoff.startReview")) {
                sending = true
                Task {
                    let sent = await model.review(task, reviewer: reviewer, focus: focus)
                    sending = false
                    if sent { dismiss() }
                }
            }
            .buttonStyle(PrimaryButtonStyle())
            .disabled(!canReview || sending)
        }
        .padding(.horizontal, 24).padding(.top, 12).padding(.bottom, 16)
        .background(Palette.bg)
        .foregroundStyle(Palette.text)
    }

    private func chip(_ agent: AgentOption) -> some View {
        let chosen = agent.kind == reviewer
        return Button { reviewer = agent.kind } label: {
            HStack(spacing: 6) {
                AgentMark(agent: agent, size: 16)
                Text(agent.name).font(.app(15, .medium))
            }
            .padding(.horizontal, 12).frame(minHeight: 40)
            .background(chosen ? Palette.greenSoft : Palette.raised, in: .capsule)
            .overlay(Capsule().stroke(chosen ? Palette.green : .clear, lineWidth: 1.5))
            .opacity(agent.reviews == false ? 0.45 : 1)
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(chosen ? .isSelected : [])
    }

    /// "Start Review", "Review Again", or "Re-review" once the writer answered some findings (the desktop's wording).
    static func title(_ task: TaskOverview) -> String {
        guard let review = task.review else { return "review.start" }
        return review.answered ? "review.recheck" : "review.rerun"
    }
}

/// The earlier rounds of a task's review, each fetched from the computer the first time it is opened.
struct EarlierRounds: View {
    @Environment(AppModel.self) private var model
    let task: TaskOverview
    let rounds: [Int]

    @State private var open = false
    @State private var shown: Int?

    var body: some View {
        let t = model.t
        VStack(alignment: .leading, spacing: 8) {
            Button { withAnimation { open.toggle() } } label: {
                HStack(spacing: 4) {
                    Icon(open ? "chevron-down" : "chevron-right", size: 14)
                    Text(t("review.earlier", ["n": "\(rounds.count)"]))
                }
                .font(.app(14, relativeTo: .subheadline)).foregroundStyle(Palette.muted).frame(minHeight: 44).contentShape(Rectangle())
            }
            if open {
                ForEach(rounds.reversed(), id: \.self) { round in
                    VStack(alignment: .leading, spacing: 8) {
                        Button { withAnimation { shown = shown == round ? nil : round } } label: {
                            HStack(spacing: 4) {
                                Icon(shown == round ? "chevron-down" : "chevron-right", size: 12)
                                Text(t("review.round", ["n": "\(round)"]))
                            }
                            .font(.app(14, .medium)).frame(minHeight: 40).contentShape(Rectangle())
                        }
                        if shown == round { content(round) }
                    }
                }
            }
        }
    }

    @ViewBuilder private func content(_ round: Int) -> some View {
        let t = model.t
        switch model.opened?.rounds[round] {
        case nil where model.opened?.unavailable.contains(round) == true:
            VStack(alignment: .leading, spacing: 4) {
                Text(t("mobile.review.roundUnavailable")).font(.app(14)).foregroundStyle(Palette.muted)
                Button(t("mobile.retry")) { Task { await model.fetchRound(task: task.id, round: round) } }
                    .font(.app(14, .medium)).frame(minHeight: 44)
            }
        case nil:
            // Asked for once; while the computer is away it is asked for again when it is back.
            Group {
                if model.link == .connected(computerOnline: true) {
                    ProgressView().frame(maxWidth: .infinity, minHeight: 44)
                } else {
                    Text(t.error("offlineToView")).font(.app(14)).foregroundStyle(Palette.muted)
                }
            }
            .task(id: round) { await model.fetchRound(task: task.id, round: round) }
        case .some((nil, _)):
            Text(t("mobile.review.roundGone")).font(.app(14)).foregroundStyle(Palette.muted)
        case .some((let review?, let output)):
            if review.truncated { Text(t("mobile.review.shortened")).font(.app(14)).foregroundStyle(Palette.muted) }
            if review.findings.isEmpty {
                MarkdownText(ReviewText.body(output))
            } else {
                ForEach(review.findings) { finding in FindingRow(finding: finding, decide: nil) }
            }
        }
    }
}
