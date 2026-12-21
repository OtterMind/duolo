import DuoloKit
import SwiftUI

// Duolo Bot on the phone (docs/mobile-bot.md): the chat stays a plain chat. What waits for you opens from the entry above
// its input into Apple-style sheets (a grouped list, then each item's form); the apps button by the input opens what it can do,
// its follow-ups and the request history. The same as the computer's side panel and Android's BotSheets.kt.

/// The entry above the bot's input: the kinds that wait, stacked, and how many.
struct PendingEntry: View {
    @Environment(AppModel.self) private var model
    let open: () -> Void

    var body: some View {
        let pending = model.botPending
        Button(action: open) {
            HStack(spacing: 9) {
                HStack(spacing: -6) {
                    ForEach(Array(pending.prefix(3).enumerated()), id: \.offset) { _, item in
                        PendingTile(item: item, size: 20).overlay(RoundedRectangle(cornerRadius: 6).stroke(Palette.bg, lineWidth: 2))
                    }
                }
                Text(model.t("bot.pendingCount", ["n": "\(pending.count)"])).font(.app(14, .medium)).foregroundStyle(Palette.text)
                Icon("chevron-right", size: 12).foregroundStyle(Palette.muted)
            }
            .padding(.leading, 8).padding(.trailing, 12).frame(minHeight: 40)
            .background(Palette.bg, in: .capsule)
            .overlay(Capsule().stroke(Palette.line))
            .shadow(color: .black.opacity(0.08), radius: 10, y: 3)
        }
        .buttonStyle(.plain)
        .frame(maxWidth: .infinity)
    }
}

/// One color per kind of thing, the same on every screen: plans blue, choices amber, reviews purple.
struct PendingTile: View {
    let item: Pending
    var size: CGFloat = 29

    var body: some View {
        let (icon, color): (String, Color) = switch item {
        case .plan: ("check-circle", Palette.write)
        case .ask, .choice: ("ask", Palette.wait)
        case .review: ("eye", Palette.review)
        }
        Icon(icon, size: size * 0.55).foregroundStyle(.white)
            .frame(width: size, height: size).background(color, in: .rect(cornerRadius: size * 0.24))
    }
}

/// What waits for you: a grouped list; each item opens into its form. `start` opens one item straight away (from a notification or the home).
struct PendingSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var path: [String]
    /// Fill the bot's input (to revise a plan), after the sheet closes.
    let prefill: (String) -> Void

    init(start: String? = nil, prefill: @escaping (String) -> Void) {
        _path = State(initialValue: start.map { [$0] } ?? [])
        self.prefill = prefill
    }

    var body: some View {
        let t = model.t
        let pending = model.botPending
        NavigationStack(path: $path) {
            List {
                if pending.isEmpty {
                    Text(t("bot.pendingNone")).foregroundStyle(Palette.muted)
                } else {
                    Section {
                        ForEach(pending) { item in
                            NavigationLink(value: item.id) { PendingListRow(item: item) }
                        }
                    } footer: {
                        Text(t("bot.pendingFooter"))
                    }
                }
            }
            .listStyle(.insetGrouped)
            .navigationTitle(t("bot.panelPending"))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .confirmationAction) { Button(t("mobile.done")) { dismiss() } } }
            .navigationDestination(for: String.self) { key in
                if let item = pending.first(where: { $0.id == key }) {
                    PendingForm(item: item, prefill: { text in
                        dismiss()
                        prefill(text)
                    }, openTask: { id in
                        dismiss()
                        model.openFromPlan(id)
                    }, openReview: { id in
                        dismiss()
                        model.openReview(id)
                    })
                } else {
                    // Handled here or elsewhere: nothing left to do on this one.
                    Text(t("bot.pendingHandled")).foregroundStyle(Palette.muted)
                }
            }
        }
        // An item handled while its form is open leaves the list: back to the list.
        .onChange(of: pending.map(\.id)) { _, keys in
            if let last = path.last, !keys.contains(last) { path.removeLast() }
        }
    }
}

private struct PendingListRow: View {
    @Environment(AppModel.self) private var model
    let item: Pending

    var body: some View {
        let t = model.t
        let (title, sub): (String, String) = switch item {
        case .plan(let plan): (plan.title, t("bot.pendingPlan", ["plan": "\(plan.id)", "n": "\(plan.items.count + plan.automations.count + plan.actions.count)"]))
        case .ask(let ask): (ask.question.isEmpty ? t("bot.askTitle") : ask.question, t("bot.askSub"))
        case .choice(let task): ("#\(task.id) \(model.title(task))", t("bot.pendingChoice"))
        case .review(let task): ("#\(task.id) \(model.title(task))", t("bot.pendingReview", ["n": "\(task.review?.waitingCount ?? 0)"]))
        }
        HStack(spacing: 14) {
            PendingTile(item: item)
            VStack(alignment: .leading, spacing: 2) {
                Text(title).font(.app(17)).lineLimit(1)
                Text(sub).font(.app(13, relativeTo: .footnote)).foregroundStyle(Palette.muted).lineLimit(1)
            }
        }
        .padding(.vertical, 2)
    }
}

/// One item's form: a plan to tick and approve, a choice to make, or a review to open.
private struct PendingForm: View {
    let item: Pending
    let prefill: (String) -> Void
    let openTask: (Int64) -> Void
    let openReview: (Int64) -> Void

    var body: some View {
        switch item {
        case .plan(let plan): PlanForm(plan: plan, prefill: prefill, openTask: openTask)
        case .ask(let ask): AskForm(ask: ask)
        case .choice(let task): ChoiceForm(task: task, openTask: openTask)
        case .review(let task): ReviewForm(task: task, openReview: openReview)
        }
    }
}

/// The big icon, kind, title and description at the top of a form, as in Apple's system sheets.
private struct FormHero: View {
    let item: Pending
    let kicker: String
    let title: String
    var detail: String = ""

    var body: some View {
        VStack(spacing: 6) {
            PendingTile(item: item, size: 52)
            Text(kicker).font(.app(13, relativeTo: .footnote)).foregroundStyle(Palette.muted).padding(.top, 6)
            Text(title).font(.app(22, .bold, relativeTo: .title2)).multilineTextAlignment(.center)
            if !detail.isEmpty {
                Text(detail).font(.app(15)).foregroundStyle(Palette.muted).multilineTextAlignment(.center)
            }
        }
        .frame(maxWidth: .infinity).padding(.vertical, 8)
        .listRowBackground(Color.clear)
    }
}

/// A plan waiting for approval: every task, automation and action can be unticked (numbered from 1 in that order, as on
/// the computer); approve what is ticked, revise it through the bot, or discard it.
private struct PlanForm: View {
    @Environment(AppModel.self) private var model
    let plan: PlanOverview
    let prefill: (String) -> Void
    let openTask: (Int64) -> Void
    @State private var unticked: Set<Int> = []
    @State private var busy = false

    private var count: Int { plan.items.count + plan.automations.count + plan.actions.count }

    var body: some View {
        let t = model.t
        let chosen = count - unticked.count
        List {
            FormHero(item: .plan(plan), kicker: t("bot.pendingPlan", ["plan": "\(plan.id)", "n": "\(count)"]), title: plan.title)
            Section(t("plan.items")) {
                ForEach(Array(plan.items.enumerated()), id: \.offset) { i, item in
                    tickRow(i + 1) {
                        VStack(alignment: .leading, spacing: 3) {
                            Text(item.title).font(.app(17))
                            Text([item.task.map { t("plan.continues", ["id": "\($0)"]) } ?? item.project ?? "",
                                  t("plan.writes", ["agent": item.writer.name]),
                                  item.review ? t("plan.reviews", ["agent": item.reviewer.name]) : t("plan.noReview")]
                                .filter { !$0.isEmpty }.joined(separator: " · "))
                                .font(.app(13, relativeTo: .footnote)).foregroundStyle(Palette.muted)
                            if let prompt = item.prompt {
                                Text(prompt).font(.app(14, relativeTo: .subheadline)).foregroundStyle(Palette.text).lineLimit(6).padding(.top, 2)
                            }
                        }
                    }
                }
                ForEach(Array(plan.automations.enumerated()), id: \.offset) { i, a in
                    tickRow(plan.items.count + i + 1) {
                        VStack(alignment: .leading, spacing: 3) {
                            Text("\(t(a.remove ? "plan.automationRemove" : "plan.automationAdd")) · \(a.name)").font(.app(17))
                            Text(a.cron).font(.system(size: 13, design: .monospaced)).foregroundStyle(Palette.muted)
                        }
                    }
                }
                ForEach(Array(plan.actions.enumerated()), id: \.offset) { i, a in
                    tickRow(plan.items.count + plan.automations.count + i + 1) {
                        VStack(alignment: .leading, spacing: 3) {
                            Text(a.title).font(.app(17))
                            let risky = a.risk == "hard" || a.risk == "external"
                            HStack(spacing: 6) {
                                if let risk = a.risk { Text(t(riskKey(risk))).foregroundStyle(risky ? Palette.wait : Palette.muted) }
                                if !a.detail.isEmpty { Text(a.detail).foregroundStyle(Palette.muted) }
                            }
                            .font(.app(13, relativeTo: .footnote))
                            if let reason = a.reason, !reason.isEmpty {
                                Text(reason).font(.app(13, relativeTo: .footnote)).foregroundStyle(Palette.muted)
                            }
                        }
                    }
                }
            }
            if let agreement = plan.agreement {
                Section(t("plan.agreement")) { Text(agreement).font(.app(15)) }
            }
            if !plan.conflicts.isEmpty {
                Section(t("plan.conflict")) { ForEach(plan.conflicts, id: \.self) { Text($0).font(.app(15)) } }
            }
            Section {
                Button(t("plan.revise")) { prefill(t("plan.revisePrefix", ["plan": "\(plan.id)"]) + " ") }
                Button(t("plan.discardPlan"), role: .destructive) {
                    busy = true
                    Task {
                        if await model.submit(.discardPlan(plan: plan.id)) { model.markHandled(.plan(plan)) }
                        busy = false
                    }
                }
            }
        }
        .listStyle(.insetGrouped)
        .navigationTitle(t("bot.planTitle", ["plan": "\(plan.id)"]))
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .confirmationAction) {
                Button(chosen < count ? t("plan.approveSome", ["n": "\(chosen)"]) : t("plan.approve")) {
                    busy = true
                    let items = unticked.isEmpty ? nil : (1...count).filter { !unticked.contains($0) }
                    Task {
                        if await model.submit(.approvePlan(plan: plan.id, items: items)) { model.markHandled(.plan(plan)) }
                        busy = false
                    }
                }
                .fontWeight(.semibold)
                .disabled(busy || chosen == 0)
            }
        }
        .tint(Palette.text)
    }

    /// A row with a tick on the left when there is more than one item, as in Reminders.
    private func tickRow(_ n: Int, @ViewBuilder content: () -> some View) -> some View {
        let on = !unticked.contains(n)
        return Button {
            if count > 1 { unticked.formSymmetricDifference([n]) }
        } label: {
            HStack(alignment: .top, spacing: 12) {
                if count > 1 {
                    Image(systemName: on ? "checkmark.circle.fill" : "circle").font(.system(size: 22))
                        .foregroundStyle(on ? Palette.green : Palette.dim).padding(.top, 1)
                }
                content().opacity(on ? 1 : 0.45)
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(on ? .isSelected : [])
    }

    private func riskKey(_ risk: String) -> String {
        switch risk {
        case "read": "bot.risk.read"
        case "reversible": "bot.risk.reversible"
        case "hard": "bot.risk.hard"
        default: "bot.risk.external"
        }
    }
}

/// Duolo Bot asks you to pick one: the option you tap is said to it (it can also be answered in the chat).
private struct AskForm: View {
    @Environment(AppModel.self) private var model
    let ask: BotAskOverview
    @State private var busy = false

    var body: some View {
        let t = model.t
        List {
            FormHero(item: .ask(ask), kicker: t("bot.askTitle"), title: ask.question.isEmpty ? t("bot.askTitle") : ask.question)
            Section {
                ForEach(Array(ask.options.enumerated()), id: \.offset) { _, option in
                    Button {
                        guard let bot = model.overview?.bot else { return }
                        busy = true
                        Task {
                            if await model.submit(.sendMessage(task: bot, text: option)) { model.markHandled(.ask(ask)) }
                            busy = false
                        }
                    } label: {
                        Text(option).font(.app(17)).foregroundStyle(Palette.text).frame(maxWidth: .infinity, alignment: .leading).contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .disabled(busy)
                }
            } header: {
                Text(t("bot.pickOne"))
            } footer: {
                Text(t("bot.askHint"))
            }
        }
        .listStyle(.insetGrouped)
        .navigationTitle(t("bot.name"))
        .navigationBarTitleDisplayMode(.inline)
        .tint(Palette.text)
    }
}

/// A task the bot dispatched waits for your choice: pick one option and send it.
private struct ChoiceForm: View {
    @Environment(AppModel.self) private var model
    let task: TaskOverview
    let openTask: (Int64) -> Void
    @State private var picked: Int?
    @State private var busy = false

    /// What it waits on when it has no question: its usage, a start that failed, or a choice (the same as Android's).
    private var waitsFor: String {
        if task.waiting.contains(where: { $0.hasPrefix("quota-") }) { return model.t("accountNote.lineWaiting") }
        if task.waiting.contains(where: { $0.hasPrefix("restart-") }) { return model.t("accountNote.lineFailed") }
        return model.t("bot.pendingChoice")
    }

    var body: some View {
        let t = model.t
        List {
            if let prompt = task.prompt {
                FormHero(item: .choice(task), kicker: "#\(task.id) \(model.title(task)) · \(task.writer.name)",
                         title: prompt.question.isEmpty ? t("bot.pendingChoice") : prompt.question)
                if !prompt.detail.isEmpty {
                    Section { Text(prompt.detail).font(.system(size: 13, design: .monospaced)).lineLimit(10) }
                }
                Section(t("bot.pickOne")) {
                    ForEach(Array(prompt.options.enumerated()), id: \.offset) { i, option in
                        Button { picked = i } label: {
                            HStack {
                                Text(option).font(.app(17)).foregroundStyle(Palette.text)
                                Spacer()
                                if picked == i { Image(systemName: "checkmark").foregroundStyle(Palette.green).fontWeight(.semibold) }
                            }
                            .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .accessibilityAddTraits(picked == i ? .isSelected : [])
                    }
                }
            } else {
                // No question to answer here (its screen, or its usage it waits for): what it waits on.
                FormHero(item: .choice(task), kicker: "#\(task.id) \(model.title(task)) · \(task.writer.name)", title: waitsFor)
            }
            Section { Button(t("bot.openTask")) { openTask(task.id) } }
        }
        .listStyle(.insetGrouped)
        .navigationTitle("#\(task.id)")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .confirmationAction) {
                Button(t("mobile.send")) {
                    guard let picked, let prompt = task.prompt else { return }
                    busy = true
                    Task {
                        if await model.submit(.answer(task: task.id, option: picked, prompt: prompt.seq)) { model.markHandled(.choice(task)) }
                        busy = false
                    }
                }
                .fontWeight(.semibold)
                .disabled(busy || picked == nil)
            }
        }
        .tint(Palette.text)
    }
}

/// A review waiting for your decision: the review's page has the findings and their buttons.
private struct ReviewForm: View {
    @Environment(AppModel.self) private var model
    let task: TaskOverview
    let openReview: (Int64) -> Void

    var body: some View {
        let t = model.t
        List {
            FormHero(item: .review(task), kicker: "#\(task.id) \(model.title(task))", title: t("bot.pendingReview", ["n": "\(task.review?.waitingCount ?? 0)"]),
                     detail: t("mobile.review.pendingBody"))
            Section { Button(t("mobile.review.open")) { openReview(task.id) } }
        }
        .listStyle(.insetGrouped)
        .navigationTitle("#\(task.id)")
        .navigationBarTitleDisplayMode(.inline)
        .tint(Palette.text)
    }
}

/// The + by the bot's input: what it can do (from the computer, already translated), its follow-ups, and the request history.
struct BotMoreSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    /// The message's images: photos are added first in here, nil where the message can't take them.
    var images: Binding<[MessageImage]>? = nil
    @State private var picking = false
    @State private var shooting = false
    /// Picking a capability: `send` ones go to the bot, the others fill the input.
    let pick: (BotEntryOverview) -> Void

    var body: some View {
        let t = model.t
        let home = model.overview?.botHome
        NavigationStack {
            List {
                if let images, ImagePicking.room(images.wrappedValue, model) > 0 {
                    Section {
                        photo("image", t("mobile.image.library")) { picking = true }
                        if ImagePicking.hasCamera { photo("camera", t("mobile.image.camera")) { shooting = true } }
                    }
                }
                ForEach(home?.groups ?? []) { group in
                    Section(group.title) {
                        ForEach(group.entries) { entry in
                            Button {
                                dismiss()
                                pick(entry)
                            } label: {
                                HStack(spacing: 14) {
                                    Icon(BotIcon.phone(entry.icon), size: 16).foregroundStyle(.white)
                                        .frame(width: 29, height: 29).background(Palette.gray, in: .rect(cornerRadius: 7))
                                    VStack(alignment: .leading, spacing: 2) {
                                        Text(entry.title).font(.app(17)).foregroundStyle(Palette.text)
                                        if !entry.body.isEmpty {
                                            Text(entry.body).font(.app(13, relativeTo: .footnote)).foregroundStyle(Palette.muted).lineLimit(2)
                                        }
                                    }
                                }
                                .contentShape(Rectangle())
                            }
                            .buttonStyle(.plain)
                        }
                    }
                }
                if let wakes = home?.wakes, !wakes.isEmpty {
                    Section(t("home.wakes")) {
                        ForEach(wakes) { wake in
                            HStack(spacing: 12) {
                                Icon("clock", size: 16).foregroundStyle(Palette.muted)
                                VStack(alignment: .leading, spacing: 2) {
                                    Text(wake.message).font(.app(16))
                                    Text(wake.when).font(.app(13, relativeTo: .footnote)).foregroundStyle(Palette.muted)
                                }
                                Spacer(minLength: 8)
                                Button(t("home.wakeCancel")) { Task { await model.submit(.cancelWake(wake: wake.id)) } }
                                    .font(.app(15)).foregroundStyle(Palette.bad).buttonStyle(.plain)
                            }
                            .swipeActions(edge: .trailing, allowsFullSwipe: true) {
                                Button(t("home.wakeCancel"), role: .destructive) {
                                    Task { await model.submit(.cancelWake(wake: wake.id)) }
                                }
                            }
                        }
                    }
                }
                Section {
                    NavigationLink(t("bot.history")) { BotRecords() }
                }
            }
            .listStyle(.insetGrouped)
            .navigationTitle(t("bot.panelCan"))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .confirmationAction) { Button(t("mobile.done")) { dismiss() } } }
            .tint(Palette.text)
        }
        // The library and the camera open over this sheet; it closes once some are picked.
        .modifier(ImagePicking(images: images ?? .constant([]), picking: $picking, shooting: $shooting) { dismiss() })
    }

    private func photo(_ icon: String, _ title: String, _ action: @escaping () -> Void) -> some View {
        Button(action: action) {
            HStack(spacing: 14) {
                Icon(icon, size: 16).foregroundStyle(.white).frame(width: 29, height: 29).background(Palette.green, in: .rect(cornerRadius: 7))
                Text(title).font(.app(17)).foregroundStyle(Palette.text)
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
    }
}

/// The request history: plans newest first, in progress then done; each opens its card (progress, merge, open a PR).
private struct BotRecords: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        let t = model.t
        let rows = model.allBotPlans.reversed().map { ($0, PlanProgress($0, tasks: model.botTasks, states: model.historyStates)) }
        List {
            if rows.isEmpty { Text(t("bot.historyEmpty")).foregroundStyle(Palette.muted) }
            ForEach([(PlanProgress.Group.active, "bot.historyActive"), (.done, "bot.historyDone")], id: \.1) { group, key in
                let list = rows.filter { $0.1.group == group }
                if !list.isEmpty {
                    Section(t(key)) {
                        ForEach(list, id: \.0.id) { plan, progress in
                            NavigationLink {
                                ScrollView {
                                    PlanCardView(plan: plan, open: { id in
                                        dismiss()
                                        model.openFromPlan(id)
                                    }, say: { text in
                                        if let bot = model.overview?.bot { Task { await model.submit(.sendMessage(task: bot, text: text)) } }
                                    })
                                    .padding(16)
                                }
                                .background(Palette.bg)
                            } label: {
                                VStack(alignment: .leading, spacing: 2) {
                                    Text(plan.direct ? t("plan.direct") : plan.title).font(.app(17)).lineLimit(1)
                                    Text(meta(plan, progress)).font(.app(13, relativeTo: .footnote)).foregroundStyle(Palette.muted)
                                }
                            }
                        }
                    }
                }
            }
        }
        .listStyle(.insetGrouped)
        .navigationTitle(t("bot.history"))
        .navigationBarTitleDisplayMode(.inline)
        // The overview's window holds the latest plans only: the rest are read for this list.
        .task { await model.loadPlanHistory() }
    }

    private func meta(_ plan: PlanOverview, _ progress: PlanProgress) -> String {
        let t = model.t
        if plan.status == "proposed" { return t("plan.statusProposed") }
        if plan.status == "discarded" { return t("plan.statusDiscarded") }
        if progress.finished { return t("plan.statusDone") }
        return plan.auto ? "\(t("plan.auto")) · \(t("plan.progress", ["done": "\(progress.done)", "n": "\(progress.total)"]))"
            : t("plan.progress", ["done": "\(progress.done)", "n": "\(progress.total)"])
    }
}
