import DuoloKit
import SwiftUI

private extension AccountsOverview {
    func botAccounts(_ task: TaskOverview) -> [AccountOverview] {
        agents.first { $0.agent.kind == task.writer.kind }?.accounts ?? []
    }
}

/// Only the bot's writer changes. Read the host's account list on opening the sheet, never on a chat timer.
struct BotAccountPicker: View {
    @Environment(AppModel.self) private var model
    let task: TaskOverview
    let failed: Bool
    @State private var open = false

    var body: some View {
        if let current = task.account, task.host == nil,
           model.availability(Feature.accounts).isAvailable, model.availability(Feature.taskAccount, task: task).isAvailable {
            let list = model.accounts?.botAccounts(task) ?? []
            let name = list.firstIndex { $0.id == current }.map { model.accountName(list[$0], index: $0) }
            Button { open = true } label: {
                HStack(spacing: 6) {
                    AgentMark(agent: task.writer, size: 15)
                    Text(name == nil ? model.t("bot.account", ["agent": task.writer.name]) : task.writer.name)
                        .font(.app(14, .medium)).layoutPriority(1)
                    if let name {
                        Text(name).font(.app(13)).truncationMode(.middle)
                    } else if !task.accountPinned {
                        Text(model.t("accountPick.auto")).font(.app(13))
                    }
                    Spacer(minLength: 0)
                    if failed {
                        Text(model.t("bot.switchAccount")).font(.app(14, .medium)).foregroundStyle(Palette.greenText).layoutPriority(1)
                    }
                    Icon("chevron-down", size: 14)
                }
                .lineLimit(1).foregroundStyle(Palette.muted)
                .padding(.horizontal, 10).frame(minHeight: 44).contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityHint(model.t("bot.switchAccount"))
            .sheet(isPresented: $open) {
                BotAccountSheet(task: task)
                    .showsProblems().environment(model).presentationDetents([.fraction(0.75), .large])
            }
        }
    }
}

private struct BotAccountSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    let task: TaskOverview
    @State private var checked: [AccountOverview]?
    // nil follows the agent. The empty string is a real account (the system default).
    @State private var pick: String?
    @State private var touched = false
    @State private var submitting = false
    @State private var problem: AppError?
    @State private var retry = 0

    private var selected: String? { touched ? pick : Usage.savedAccount(task) }
    private var canApply: Bool {
        guard let checked, model.computerOnline, !submitting, touched else { return false }
        return Usage.canSwitch(task, to: selected, accounts: checked)
    }

    var body: some View {
        let t = model.t
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    Text(t("bot.accountHint")).font(.app(14)).foregroundStyle(Palette.muted)
                    if !model.computerOnline {
                        Text(t("error.computerOffline")).foregroundStyle(Palette.wait)
                    } else if let problem {
                        Text(model.message(problem)).foregroundStyle(Palette.wait)
                        Button(t("accountNote.tryAgain")) { retry += 1 }
                    } else if let accounts = checked, !accounts.isEmpty {
                        VStack(spacing: 0) {
                            let chosen = accounts.firstIndex(where: \.chosen)
                            option(nil, t("accountPick.auto"), chosen.map { model.accountName(accounts[$0], index: $0) })
                            ForEach(Array(accounts.enumerated()), id: \.element.id) { index, account in
                                Divider()
                                option(account.id, model.accountName(account, index: index), detail(account), account.signedIn == false)
                            }
                        }
                        .background(Palette.raised, in: .rect(cornerRadius: 14))
                        .disabled(submitting)
                    } else if checked == nil {
                        ProgressView().frame(maxWidth: .infinity)
                    }
                    Text(t("mobile.accounts.addOnComputer")).font(.app(13)).foregroundStyle(Palette.muted)
                }
                .frame(maxWidth: .infinity, alignment: .leading).padding(16)
            }
            .safeAreaInset(edge: .bottom) {
                VStack(spacing: 8) {
                    Text(t("bot.switchHint")).font(.app(13)).foregroundStyle(Palette.muted)
                    Button(t("accountPick.now"), action: apply).buttonStyle(PrimaryButtonStyle()).disabled(!canApply)
                }
                .padding(.horizontal, 16).padding(.vertical, 8).background(Palette.bg)
            }
            .background(Palette.bg)
            .navigationTitle(t("bot.account", ["agent": task.writer.name]))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .topBarLeading) {
                    IconButton(icon: "x", label: t("common.cancel")) { dismiss() }.disabled(submitting)
                }
            }
        }
        .interactiveDismissDisabled(submitting)
        .task(id: model.computerOnline ? retry : -1) {
            checked = nil
            problem = nil
            guard model.computerOnline else { return }
            do {
                let reply = try await model.checkedAccounts()
                if !Task.isCancelled { checked = reply.botAccounts(task) }
            } catch {
                if !Task.isCancelled { problem = error as? AppError ?? .server }
            }
        }
    }

    private func detail(_ account: AccountOverview) -> String? {
        if account.signedIn == false { return model.t("usage.signedOut") }
        let usage = account.windows.filter { $0.model == nil }.map {
            "\(Usage.windowName(model.t, minutes: $0.minutes, model: nil)) \(Int($0.percent.rounded()))%"
        }
        return usage.isEmpty ? account.plan : usage.joined(separator: " · ")
    }

    @ViewBuilder
    private func option(_ id: String?, _ name: String, _ detail: String?, _ unavailable: Bool = false) -> some View {
        let label = HStack(spacing: 8) {
            VStack(alignment: .leading, spacing: 3) {
                Text(name).font(.app(15, .medium)).foregroundStyle(unavailable ? Palette.muted : Palette.text)
                if let detail {
                    Text(detail).font(.app(13)).foregroundStyle(unavailable ? Palette.wait : Palette.muted)
                }
            }
            Spacer(minLength: 0)
            if id == task.account { Text(model.t("bot.accountInUse")).font(.app(12)).foregroundStyle(Palette.muted) }
            if id == selected { Icon("check", size: 16).foregroundStyle(Palette.greenText) }
        }
        .padding(14).contentShape(Rectangle())
        .accessibilityAddTraits(id == selected ? .isSelected : [])
        if unavailable {
            label.accessibilityElement(children: .combine)
        } else {
            Button {
                pick = id
                touched = true
            } label: { label }
            .buttonStyle(.plain)
        }
    }

    private func apply() {
        guard canApply else { return }
        submitting = true
        let command = Command.setTaskAccount(task: task.id, account: selected, restart: true)
        Task {
            if await model.submit(command) { dismiss() }
            submitting = false
        }
    }
}
