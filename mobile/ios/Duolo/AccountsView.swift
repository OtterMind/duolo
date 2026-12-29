import DuoloKit
import SwiftUI

/// The AI accounts on the computer (docs/design/mobile-notify-accounts-review.md, section 2): each agent's accounts with
/// their usage, which one new agents use, and whether to switch when one runs out. Adding and removing stay on the
/// computer (signing in needs its browser). Same as Android (AccountsScreen.kt).
struct AccountsView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    /// Scrolls to this agent's accounts, at `account` when given (from a task's usage ring).
    var agent: String?
    var account: String?
    @State private var focused = false
    /// The account whose reset is being confirmed.
    @State private var resetting: (agent: String, account: AccountOverview)?

    private var ready: Bool { model.computerOnline && model.availability(Feature.accounts).isAvailable }

    var body: some View {
        let t = model.t
        NavigationStack {
            ScrollViewReader { scroller in
                ScrollView {
                    VStack(alignment: .leading, spacing: 12) {
                        content(t)
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(16)
                }
                // Spins until every provider has answered, then says how it went (`refreshNotice`).
                .refreshable { await model.refreshAccounts() }
                // Once: with accounts already known, or when they first come.
                .onAppear { focus(scroller) }
                .onChange(of: model.accounts?.agents.count) { focus(scroller) }
            }
            .background(Palette.bg)
            .navigationTitle(t("account.title"))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .topBarLeading) {
                    IconButton(icon: "x", label: t("common.collapse")) { dismiss() }.foregroundStyle(Palette.text)
                }
            }
            .overlay(alignment: .bottom) { switched }
            .alert(
                t("usage.resetConfirm"), isPresented: Binding(get: { resetting != nil }, set: { if !$0 { resetting = nil } }),
                presenting: resetting
            ) { picked in
                Button(t("usage.reset")) { Task { await model.resetUsageLimit(picked.agent, picked.account) } }
                Button(t("common.cancel"), role: .cancel) {}
            } message: { picked in
                Text(t("usage.resetHint", ["n": "\(picked.account.resetCredits ?? 0)"]))
            }
        }
        // Asked again once the computer is there (the page can open before the phone has connected).
        .task(id: ready) { if ready { await model.loadAccounts() } }
        .onDisappear { model.accountSwitch = nil }
    }

    /// Scrolls to the task's account card (its agent's heading when that account isn't listed), the first time the
    /// accounts are there.
    private func focus(_ scroller: ScrollViewProxy) {
        guard !focused, let agent, let group = model.accounts?.agents.first(where: { $0.agent.kind == agent }) else { return }
        focused = true
        let target = account.flatMap { id in group.accounts.contains { $0.id == id } ? "\(agent)/\(id)" : nil } ?? agent
        DispatchQueue.main.async { withAnimation { scroller.scrollTo(target, anchor: .center) } }
    }

    /// What refreshing or resetting did, at the top of the page.
    private func refreshNotice(_ t: Localizer) -> String? {
        switch model.accountsRefresh {
        case .checking: t("usage.refreshing")
        case .done(let at, let failed):
            failed > 0 ? t("usage.refreshedSome", ["n": "\(failed)"]) : t("usage.refreshed", ["time": model.clock(Int64(at.timeIntervalSince1970 * 1000))])
        case .timedOut: t("mobile.accounts.refreshTimedOut")
        case .reset: t("usage.resetDone")
        case nil: nil
        }
    }

    @ViewBuilder private func content(_ t: Localizer) -> some View {
        if let notice = refreshNotice(t) {
            Text(notice).font(.app(13, relativeTo: .footnote)).foregroundStyle(Palette.muted)
                .accessibilityAddTraits(.updatesFrequently)
        }
        if let accounts = model.accounts {
            Toggle(isOn: Binding(get: { accounts.autoSwitch }, set: { on in Task { await model.setAutoSwitch(on) } })) {
                VStack(alignment: .leading, spacing: 2) {
                    Text(t("account.autoSwitch")).font(.app(16))
                    Text(t("account.addedBody")).font(.app(13, relativeTo: .footnote)).foregroundStyle(Palette.muted)
                }
            }
            .tint(Palette.green).padding(14).background(Palette.raised, in: .rect(cornerRadius: 14))
            if accounts.agents.isEmpty {
                Text(t("mobile.accounts.none")).font(.app(15)).foregroundStyle(Palette.muted)
            }
            ForEach(accounts.agents, id: \.agent.kind) { agent in
                HStack(spacing: 8) {
                    AgentMark(agent: agent.agent, size: 18)
                    Text(agent.agent.name).font(.app(15, .semibold)).accessibilityAddTraits(.isHeader)
                }
                .padding(.top, 8).id(agent.agent.kind)
                ForEach(Array(agent.accounts.enumerated()), id: \.element.id) { index, account in
                    card(agent, account, index: index).id("\(agent.agent.kind)/\(account.id)")
                }
            }
            Text(t("mobile.accounts.addOnComputer")).font(.app(13, relativeTo: .footnote)).foregroundStyle(Palette.muted).padding(.top, 4)
        } else if model.link == .connected(computerOnline: false) {
            Text(t("error.computerOffline")).font(.app(15)).foregroundStyle(Palette.muted)
        } else {
            ProgressView().frame(maxWidth: .infinity).padding(.top, 40)
        }
    }

    private func card(_ agent: AgentAccounts, _ account: AccountOverview, index: Int) -> some View {
        let t = model.t
        // The default account without an email is already named so: its source once, not twice (as on the computer).
        let named = account.name.isEmpty && account.email.isEmpty && account.source == "default"
        let email = account.name.isEmpty || account.email.isEmpty ? nil : account.email
        let details = [email, named ? nil : source(account), account.plan, account.paused ? t("account.paused") : nil,
                       account.inUse > 0 ? t("mobile.accounts.inUse", ["n": "\(account.inUse)"]) : nil]
            .compactMap { $0 }.joined(separator: " · ")
        return VStack(alignment: .leading, spacing: 10) {
            HStack(alignment: .top, spacing: 10) {
                VStack(alignment: .leading, spacing: 2) {
                    HStack(spacing: 6) {
                        Text(model.accountName(account, index: index)).font(.app(16, .semibold)).lineLimit(1)
                        if account.chosen { Icon("check", size: 14).foregroundStyle(Palette.greenText).accessibilityLabel(t("usage.chosen")) }
                    }
                    Text(details).font(.app(13, relativeTo: .footnote)).foregroundStyle(Palette.muted).lineLimit(2)
                }
                Spacer(minLength: 8)
                if !account.chosen {
                    Button(t("usage.switch")) { Task { await model.chooseAccount(agent.agent.kind, account) } }
                        .font(.app(15, .semibold)).foregroundStyle(Palette.greenText).frame(minHeight: 44)
                        .disabled(model.choosingAccount)
                }
            }
            if let problem = problem(agent, account) {
                Text(problem).font(.app(13, relativeTo: .footnote)).foregroundStyle(Palette.wait)
            }
            if let exhausted = account.exhaustedAt, exhausted / 1000 + 3600 > Int64(Date.now.timeIntervalSince1970) {
                let left = exhausted / 1000 + 3600 - Int64(Date.now.timeIntervalSince1970)
                Text(t("account.restoresIn", ["duration": Usage.duration(t, seconds: left)]))
                    .font(.app(13, relativeTo: .footnote)).foregroundStyle(Palette.muted)
            }
            ForEach(account.windows, id: \.self) { window in bar(window) }
            if let extra = extra(account.extra) {
                Text(extra).font(.app(13, relativeTo: .footnote)).foregroundStyle(Palette.muted)
            }
            if let credits = account.resetCredits, credits > 0 {
                HStack {
                    Text(t("usage.resetCredits", ["n": "\(credits)"])).font(.app(13, relativeTo: .footnote)).foregroundStyle(Palette.muted)
                    Spacer(minLength: 8)
                    // Spending one: asked first (`resetting`); a computer too old for it shows only the count.
                    if model.availability(Feature.resetLimits).isAvailable {
                        Button(t("usage.reset")) { resetting = (agent.agent.kind, account) }
                            .font(.app(15, .semibold)).foregroundStyle(Palette.greenText).frame(minHeight: 44)
                    }
                }
            }
            // After the resets left, as on the computer.
            if let renews = account.renewsAt {
                let date = Date(timeIntervalSince1970: Double(renews) / 1000).formatted(.dateTime.month(.abbreviated).day().locale(t.locale))
                Text(t("usage.renews", ["date": date])).font(.app(13, relativeTo: .footnote)).foregroundStyle(Palette.muted)
            }
            if agent.usage {
                Text(account.checkedAt.map { t("usage.updated", ["time": model.ago($0)]) } ?? t("usage.checking"))
                    .font(.app(12, relativeTo: .caption)).foregroundStyle(Palette.dim)
            }
        }
        .padding(14)
        .background(Palette.raised, in: .rect(cornerRadius: 14))
        .overlay(RoundedRectangle(cornerRadius: 14).stroke(account.chosen ? Palette.green : .clear, lineWidth: 1.5))
    }

    private func bar(_ window: UsageWindowOverview) -> some View {
        let t = model.t
        let now = Int64(Date.now.timeIntervalSince1970)
        // When it resets, how long until then and the day and time (the computer shows the time on hover); a window
        // not used yet has no reset time.
        let caption: String? =
            if let resets = window.resetsAt {
                "\(t("usage.resetsIn", ["duration": Usage.duration(t, seconds: resets / 1000 - now)])) · \(model.clock(resets))"
            } else {
                window.percent > 0 ? nil : t("usage.notStarted")
            }
        // Whether it lasts until then, as on the computer: only for the account's own windows once they're in use. Used up
        // says so whatever the pace: the computer has none early in a window or once its reset time has passed.
        let usedUp = window.percent >= 100
        let pace: String? =
            if window.model == nil, let resets = window.resetsAt, window.percent > 0 {
                if usedUp {
                    t("usage.paceUsedUp", ["time": model.clock(resets)])
                } else if let runsOut = window.runsOutAt {
                    t("usage.paceFast", ["time": model.clock(runsOut)])
                } else {
                    t("usage.paceSteady")
                }
            } else {
                nil
            }
        return VStack(alignment: .leading, spacing: 4) {
            HStack {
                Text(Usage.windowName(t, minutes: window.minutes, model: window.model)).font(.app(13, .medium))
                Spacer()
                Text("\(Int(window.percent.rounded()))%").font(.app(13, .semibold)).foregroundStyle(level(window.level))
            }
            GeometryReader { size in
                ZStack(alignment: .leading) {
                    Capsule().fill(Palette.line)
                    Capsule().fill(level(window.level)).frame(width: size.size.width * min(1, max(0, window.percent / 100)))
                }
            }
            .frame(height: 6)
            if let caption { Text(caption).font(.app(12, relativeTo: .caption)).foregroundStyle(Palette.muted) }
            if let pace {
                Text(pace).font(.app(12, relativeTo: .caption)).foregroundStyle(usedUp || window.runsOutAt != nil ? Palette.wait : Palette.muted)
            }
        }
        .accessibilityElement(children: .combine)
    }

    /// The overlay after a switch: what changed, with undo.
    @ViewBuilder private var switched: some View {
        if let last = model.accountSwitch {
            let t = model.t
            HStack(spacing: 12) {
                Text(t("mobile.accounts.switched", ["account": last.name])).font(.app(14)).foregroundStyle(Palette.text)
                Spacer(minLength: 4)
                Button(t("menu.undo")) { Task { await model.undoAccountSwitch() } }
                    .font(.app(15, .semibold)).foregroundStyle(Palette.greenText).frame(minHeight: 44)
                    .disabled(model.choosingAccount)
            }
            .padding(.horizontal, 16).padding(.vertical, 8)
            .background(Palette.raised, in: .rect(cornerRadius: 14))
            .shadow(color: .black.opacity(0.15), radius: 8, y: 2)
            .padding(16)
            .task(id: last) {
                try? await Task.sleep(for: .seconds(8))
                if model.accountSwitch == last { model.accountSwitch = nil }
            }
        }
    }

    private func source(_ account: AccountOverview) -> String {
        let t = model.t
        return switch account.source {
        case "default": t("account.default")
        case "duolo": t("account.sourceDuolo")
        default: t("account.sourceApp", ["app": account.source])
        }
    }

    private func problem(_ agent: AgentAccounts, _ account: AccountOverview) -> String? {
        let t = model.t
        if account.signedIn == false || account.problem == "signedOut" { return t("usage.signedOut") }
        // Updates by itself the next time the agent runs with this account: no need to sign in again.
        if account.problem == "expired" { return t("usage.expired", ["agent": agent.agent.name]) }
        return account.problem == "failed" ? t("usage.failed") : nil
    }

    private func extra(_ extra: ExtraUsageOverview?) -> String? {
        let t = model.t
        switch extra {
        case .spend(let currency, let spent, let limit):
            let money = { (n: Double) in n.formatted(.currency(code: currency).locale(t.locale)) }
            let text = limit.map { t("usage.spentOf", ["spent": money(spent), "limit": money($0)]) } ?? t("usage.spentNoLimit", ["spent": money(spent)])
            return "\(t("usage.extraSpend")): \(text)"
        case .credits(let balance, let unlimited):
            let text = unlimited ? t("usage.creditsUnlimited") : t("usage.creditsBalance", ["n": balance.formatted(.number.locale(t.locale))])
            return "\(t("usage.extraCredits")): \(text)"
        case .balance(let currency, let balance):
            return "\(t("usage.extraBalance")): \(balance.formatted(.currency(code: currency).locale(t.locale)))"
        case .unknown, nil: return nil
        }
    }

    private func level(_ level: String) -> Color {
        switch level {
        case "critical": Palette.bad
        case "warning": Palette.wait
        default: Palette.green
        }
    }
}
