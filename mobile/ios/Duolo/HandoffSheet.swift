import DuoloKit
import SwiftUI

/// Hand the task to another agent, like the desktop's HandoffDialog: who, what (continue or review), where (take over here
/// or a new task) and a note. Stopping a writer that works or waits for you is confirmed first, for the task as it was
/// when asked: a writer that moved on meanwhile isn't stopped (the computer answers `taskChanged`). Same as Android
/// (HandoffSheet.kt); what it says is worked out by `Handoff`.
struct HandoffSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    let task: TaskOverview

    @State private var to: String
    @State private var reviewing = false
    @State private var fork = false
    @State private var request = ""
    @State private var sending = false
    /// The task as it was when stopping its writer was asked about.
    @State private var confirming: TaskOverview?

    init(task: TaskOverview, agents: [AgentOption]) {
        self.task = task
        _to = State(initialValue: Handoff.defaultAgent(task, agents: agents))
    }

    private var agents: [AgentOption] { model.overview?.agents(for: task) ?? [task.writer, task.reviewer] }
    private var picked: AgentOption { agents.first { $0.kind == to } ?? task.reviewer }
    private var mode: HandoffMode { reviewing ? .review : fork ? .fork : .relay }
    private var check: Handoff.Check { Handoff.check(task, to: picked, mode: mode) }

    var body: some View {
        let t = model.t
        let names = ["agent": picked.name, "from": task.writer.name, "to": picked.name]
        ScrollView {
            VStack(alignment: .leading, spacing: 16) {
                HStack {
                    Text(t("handoff.title")).font(.app(17, .semibold)).accessibilityAddTraits(.isHeader)
                    Spacer()
                    IconButton(icon: "x", label: t("common.cancel")) { dismiss() }
                }
                section(t("handoff.who"))
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 8) {
                        ForEach(agents, id: \.kind) { agent in
                            chip(agent.name, chosen: agent.kind == to, dim: agent.kind == task.writer.kind) { to = agent.kind } mark: {
                                AgentMark(agent: agent, size: 16)
                            }
                        }
                    }
                }
                section(t("handoff.what"))
                HStack(spacing: 8) {
                    option(t("handoff.continue"), t("handoff.continueNote"), chosen: !reviewing) { reviewing = false }
                    option(t("handoff.review"), t("handoff.reviewNote"), chosen: reviewing) { reviewing = true }
                }
                if !reviewing {
                    section(t("handoff.where"))
                    HStack(spacing: 8) {
                        option(t("handoff.relay"), t("handoff.relayNote", ["agent": task.writer.name]), chosen: !fork) { fork = false }
                        option(t("handoff.fork"), t("handoff.forkNote", ["agent": task.writer.name]), chosen: fork) { fork = true }
                            .opacity(task.inPlace ? 0.45 : 1)
                    }
                }
                TextField(
                    t("handoff.request"), text: $request,
                    prompt: Text(t(reviewing ? "mobile.review.focusPlaceholder" : "handoff.requestPlaceholder")), axis: .vertical
                )
                .font(.app(16)).lineLimit(2...5)
                .padding(12).background(Palette.raised, in: .rect(cornerRadius: 12))
                .accessibilityLabel(t(reviewing ? "mobile.review.focus" : "handoff.request"))
                if !reviewing { Text(t("handoff.carries")).font(.app(13, relativeTo: .footnote)).foregroundStyle(Palette.muted) }
                Text(t(check.blocked ?? check.foot ?? "", names))
                    .font(.app(13, relativeTo: .footnote)).foregroundStyle(check.blocked == nil ? Palette.muted : Palette.wait)
                Button(t(check.action, names)) {
                    if check.confirm { confirming = task } else { send(task) }
                }
                .buttonStyle(PrimaryButtonStyle())
                .disabled(check.blocked != nil || sending)
            }
            .padding(.horizontal, 24).padding(.top, 12).padding(.bottom, 16)
        }
        .background(Palette.bg)
        .foregroundStyle(Palette.text)
        .alert(
            t("mobile.handoff.stopTitle", ["agent": confirming?.writer.name ?? ""]),
            isPresented: Binding(get: { confirming != nil }, set: { if !$0 { confirming = nil } }), presenting: confirming
        ) { seen in
            Button(t(check.action, names), role: .destructive) { send(seen) }
            Button(t("common.cancel"), role: .cancel) {}
        } message: { _ in
            Text(t(check.foot ?? "", names))
        }
    }

    /// Hands over `seen`: the task as the user saw it when they decided.
    private func send(_ seen: TaskOverview) {
        sending = true
        Task {
            let sent = await model.handoff(seen, to: to, mode: mode, request: request)
            sending = false
            if sent { dismiss() }
        }
    }

    private func section(_ text: String) -> some View {
        Text(text).font(.app(14, .medium)).foregroundStyle(Palette.muted)
    }

    private func chip(
        _ name: String, chosen: Bool, dim: Bool, action: @escaping () -> Void, @ViewBuilder mark: () -> some View
    ) -> some View {
        Button(action: action) {
            HStack(spacing: 6) {
                mark()
                Text(name).font(.app(15, .medium))
            }
            .padding(.horizontal, 12).frame(minHeight: 40)
            .background(chosen ? Palette.greenSoft : Palette.raised, in: .capsule)
            .overlay(Capsule().stroke(chosen ? Palette.green : .clear, lineWidth: 1.5))
            .opacity(dim && !chosen ? 0.6 : 1)
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(chosen ? .isSelected : [])
    }

    private func option(_ title: String, _ note: String, chosen: Bool, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            VStack(alignment: .leading, spacing: 2) {
                Text(title).font(.app(15, .semibold))
                Text(note).font(.app(12, relativeTo: .caption)).foregroundStyle(Palette.muted).lineLimit(2)
            }
            .frame(maxWidth: .infinity, minHeight: 56, alignment: .leading)
            .padding(.horizontal, 12).padding(.vertical, 8)
            .background(chosen ? Palette.greenSoft : Palette.raised, in: .rect(cornerRadius: 12))
            .overlay(RoundedRectangle(cornerRadius: 12).stroke(chosen ? Palette.green : .clear, lineWidth: 1.5))
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(chosen ? .isSelected : [])
    }
}
