import DuoloKit
import SwiftUI

// Duolo Bot (docs/mobile.md, docs/mobile-bot.md): the home screen's header, introduction and tasks at work, and plan cards
// (opened from the request history); what waits for you and the + are in BotSheets.swift. A task's review findings are here
// too. The same as Android's Dispatch.kt and the computer's Bot.tsx, PlanCard.tsx.

/// Duolo 的标志（实心圆叠一个圆环，和应用图标同一个），Duolo Bot 的头像。`dot` 时右下角带个绿点，边框是 `ring` 色。
struct DuoloMark: View {
    var size: CGFloat
    var dot = false
    var ring: Color = Palette.bg

    var body: some View {
        let u = size / 100
        let black = Color(red: 0x0A / 255, green: 0x0A / 255, blue: 0x0A / 255)
        ZStack {
            RoundedRectangle(cornerRadius: 26 * u).fill(black)
                // 内侧一圈细亮边：深色背景上也看得出方块的边（和应用图标一样，见 mobile/scripts/gen-app-icon.swift）。
                .overlay(RoundedRectangle(cornerRadius: 26 * u).strokeBorder(Color.white.opacity(0.22), lineWidth: max(1, 2 * u)))
            Circle().fill(.white).frame(width: 47.84 * u, height: 47.84 * u).offset(x: 7.59 * u)
            Circle().fill(black).frame(width: 36.8 * u, height: 36.8 * u).offset(x: 7.59 * u)
            Circle().fill(.white).frame(width: 47.84 * u, height: 47.84 * u).offset(x: -7.59 * u)
        }
        .frame(width: size, height: size)
        .overlay(alignment: .bottomTrailing) {
            if dot {
                Circle().fill(Palette.green).padding(size * 0.05).background(ring, in: .circle)
                    .frame(width: size * 0.3, height: size * 0.3).offset(x: size * 0.04, y: size * 0.04)
            }
        }
        .accessibilityHidden(true)
    }
}

/// The Duolo mark in one color, without its square: the solid circle over the ring. The icon of Duolo Bot's tab.
struct DuoloGlyph: View {
    var size: CGFloat

    var body: some View {
        // The mark's proportions (`DuoloMark`), scaled so its width fills `size`.
        let u = size / 63.02
        ZStack {
            Circle().strokeBorder(lineWidth: 5.52 * u).frame(width: 47.84 * u, height: 47.84 * u).offset(x: 7.59 * u)
            Circle().frame(width: 47.84 * u, height: 47.84 * u).offset(x: -7.59 * u)
        }
        .frame(width: size, height: size)
        .accessibilityHidden(true)
    }
}

/// The top of the home screen: Duolo Bot's name with a line about the tasks at work under it (tap it for them), and, once
/// something has been said, starting a new conversation.
struct BotHomeHeader: View {
    @Environment(AppModel.self) private var model
    /// Starts Duolo Bot over in a new conversation; nil while the conversation is still empty.
    var newConversation: (() -> Void)? = nil
    /// Opens the tasks at work (`CrewSheet`).
    var crew: (() -> Void)? = nil
    /// The keyboard is up: back, on the left, puts it away (the tab bar is away meanwhile).
    @State private var keyboard = false

    var body: some View {
        let t = model.t
        HStack(spacing: 0) {
            // Keeps the name in the middle across from the pencil.
            if keyboard {
                IconButton(icon: "chevron-left", label: t("mobile.hideKeyboard")) { hideKeyboard() }
            } else {
                Color.clear.frame(width: 44, height: 44)
            }
            title.frame(maxWidth: .infinity)
            if let newConversation {
                IconButton(icon: "pencil", label: t("bot.newConversation"), action: newConversation)
            } else {
                Color.clear.frame(width: 44, height: 44)
            }
        }
        .padding(.horizontal, 6).padding(.top, 2).padding(.bottom, 4)
        .overlay(alignment: .bottom) { Palette.line.frame(height: 0.5) }
        .onReceive(NotificationCenter.default.publisher(for: UIResponder.keyboardWillShowNotification)) { _ in keyboard = true }
        .onReceive(NotificationCenter.default.publisher(for: UIResponder.keyboardWillHideNotification)) { _ in keyboard = false }
    }

    @ViewBuilder private var title: some View {
        let t = model.t
        let name = Text(t("bot.name")).font(.app(17, .semibold)).lineLimit(1)
        if let crew, let summary = TaskRow.crewSummary(model.crew) {
            Button(action: crew) {
                VStack(spacing: 1) {
                    name
                    HStack(spacing: 5) {
                        CrewDot(summary: summary)
                        Text(CrewDot.label(summary, t)).lineLimit(1)
                        Icon("chevron-down", size: 10)
                    }
                    .font(.app(12, relativeTo: .caption)).foregroundStyle(Palette.muted)
                }
                .frame(minHeight: 44).contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityAddTraits(.isHeader)
        } else {
            name.accessibilityAddTraits(.isHeader)
        }
    }
}

/// The mark before the line about the tasks at work: a turning ring while something is at work, amber when something needs
/// you, gray when they've just finished.
private struct CrewDot: View {
    let summary: TaskRow.CrewSummary

    static func label(_ summary: TaskRow.CrewSummary, _ t: Localizer) -> String {
        switch summary {
        case .active(let n): t("mobile.crew.active", ["count": "\(n)"])
        case .attention(let n): t("mobile.crew.attention", ["count": "\(n)"])
        case .done(let n): t("mobile.crew.done", ["count": "\(n)"])
        }
    }

    var body: some View {
        Group {
            switch summary {
            case .active: StatusRing(color: Palette.write, lineWidth: 1.6)
            case .attention: Circle().fill(Palette.wait).padding(1.5)
            case .done: Circle().fill(Palette.gray).padding(1.5)
            }
        }
        .frame(width: 10, height: 10)
        .accessibilityHidden(true)
    }
}

/// The tasks at work (`AppModel.crew`), from the line under the home screen's title: by group like the task list, each with
/// the line that says how it's going; the last row opens all tasks.
struct CrewSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    let open: (Int64) -> Void
    let all: () -> Void
    @State private var answering: TaskListView.Answering?
    @State private var closing: TaskOverview?

    var body: some View {
        let t = model.t
        let crew = model.crew
        NavigationStack {
            List {
                ForEach(TaskRow.Group.allCases, id: \.self) { group in
                    let rows = crew.filter { $0.group == group }
                    if !rows.isEmpty {
                        Section(t(group.heading)) {
                            ForEach(rows) { row in
                                member(row)
                                    .swipeActions(edge: .trailing, allowsFullSwipe: false) {
                                        Button(t("confirm.closeAction")) { closing = row.task }.tint(Palette.bad)
                                    }
                                    .swipeActions(edge: .leading, allowsFullSwipe: false) {
                                        if row.state == .needsYou && row.task.prompt != nil {
                                            Button(t("mobile.swipe.answer")) { answering = TaskListView.Answering(id: row.id) }.tint(Palette.wait)
                                        }
                                    }
                            }
                        }
                    }
                }
                Section {
                    Button(action: all) {
                        HStack {
                            Text(t("mobile.menu.allTasks")).foregroundStyle(Palette.text)
                            Spacer()
                            Text(verbatim: "\(model.rows.count)").foregroundStyle(Palette.muted)
                            Icon("chevron-right", size: 13).foregroundStyle(Palette.muted)
                        }
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                }
            }
            .listStyle(.insetGrouped)
            .navigationTitle(t("mobile.crew.title"))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .confirmationAction) { Button(t("mobile.done")) { dismiss() } } }
            .tint(Palette.text)
        }
        .sheet(item: $answering) { AnswerSheet(id: $0.id).showsProblems().environment(model) }
        .alert(
            t("confirm.closeTitle", ["title": closing.map { model.title($0) } ?? ""]),
            isPresented: Binding(get: { closing != nil }, set: { if !$0 { closing = nil } }), presenting: closing
        ) { task in
            Button(t("confirm.closeAction"), role: .destructive) {
                Task { await model.submit(.closeTask(task: task.id)) }
            }
            Button(t("common.cancel"), role: .cancel) {}
        } message: { task in
            Text(t("confirm.closeBody", ["branch": task.branch]))
        }
    }

    private func member(_ row: TaskRow) -> some View {
        let style = StatusStyle(row.state, model.t)
        return Button { open(row.id) } label: {
            HStack(spacing: 12) {
                AgentMark(agent: row.task.writer, size: 18)
                VStack(alignment: .leading, spacing: 2) {
                    Text(model.title(row.task)).font(.app(16)).foregroundStyle(Palette.text).lineLimit(1)
                    Text(row.detail.isEmpty ? style.label : row.detail).font(.app(13, relativeTo: .footnote)).foregroundStyle(Palette.muted)
                        .lineLimit(1)
                }
                Spacer(minLength: 8)
                StatusBadge(style: style, size: 22)
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
    }
}

extension TaskRow.Group {
    /// The heading of the group in the task list and the tasks at work.
    var heading: String {
        switch self {
        case .attention: "mobile.filter.attention"
        case .active: "mobile.filter.active"
        case .done: "mobile.filter.done"
        }
    }
}

/// What Duolo Bot says before the first message: a greeting for the time of day, who it is, and that what it can do is
/// under the apps button by the input. Kept short; the shortcuts above the input show the rest.
struct BotIntro: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        let t = model.t
        VStack(alignment: .leading, spacing: 0) {
            DuoloMark(size: 60, dot: true)
            Text(t(BotGreeting.key(hour: Calendar.current.component(.hour, from: .now)))).font(.app(30, .semibold, relativeTo: .largeTitle)).padding(.top, 22)
            Text(t("bot.introBody")).font(.app(16)).foregroundStyle(Palette.muted).padding(.top, 8)
            line("apps", appsText(t("bot.introMore", ["icon": appsMark]))).foregroundStyle(Palette.muted).padding(.top, 20)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.horizontal, 32)
    }

    private func line(_ icon: String, _ text: Text) -> some View {
        HStack(alignment: .top, spacing: 12) {
            Icon(icon, size: 17).foregroundStyle(Palette.muted).padding(.top, 2)
            text.font(.app(15)).fixedSize(horizontal: false, vertical: true)
        }
    }
}

/// Above the input until the first message: the shortcuts the computer sends (`botHome.quick`, translated there, plugins can
/// add some). One that's complete is said straight away, one that needs more fills the input.
struct BotSuggestions: View {
    @Environment(AppModel.self) private var model
    let say: (String) -> Void
    let prefill: (String) -> Void

    var body: some View {
        let shortcuts = model.overview?.botHome?.shortcuts ?? []
        if !shortcuts.isEmpty {
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 8) {
                    ForEach(shortcuts) { entry in
                        chip(entry.title) { entry.send ? say(entry.say) : prefill(entry.say) }
                    }
                }
                .padding(.horizontal, 16)
            }
        }
    }

    private func chip(_ text: String, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Text(text).font(.app(14)).foregroundStyle(Palette.text).lineLimit(1)
                .padding(.horizontal, 14).frame(minHeight: 38)
                .overlay(Capsule().stroke(Palette.line))
                .contentShape(Capsule())
        }
        .buttonStyle(.plain)
    }
}

/// bot 拆出来的方案：等批准时是几个任务、谁写谁审、接口约定和冲突，可以改一改、批准或取消；批准后原地变成进度，
/// 每个建好的任务一行，全部做完了可以直接让 bot 合并或开 PR。
struct PlanCardView: View {
    @Environment(AppModel.self) private var model
    let plan: PlanOverview
    /// 打开建好的任务。
    var open: (Int64) -> Void
    /// 要改方案：在输入框里写好开头。
    var revise: () -> Void = {}
    /// 替你给 bot 发一句话（合并、开 PR）。
    var say: (String) -> Void = { _ in }
    /// 点开看需求全文的几项；只有一项时一开始就展开。
    @State private var expanded: Set<Int> = []

    var body: some View {
        let t = model.t
        let proposed = plan.status == "proposed"
        let progress = PlanProgress(plan, tasks: model.botTasks, states: model.historyStates)
        let approved = plan.status == "approved" && progress.total > 0
        let left = progress.rows.filter { $0.state != "closed" }.map { "#\($0.id)" }.joined(separator: " ")
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 8) {
                VStack(alignment: .leading, spacing: 2) {
                    Text(plan.title).font(.app(16, .semibold)).lineLimit(2)
                    if plan.direct {
                        Text(t("plan.direct")).font(.app(13, relativeTo: .footnote)).foregroundStyle(Palette.muted)
                    } else if approved || !plan.items.isEmpty || !plan.actions.isEmpty {
                        Text(approved ? t("plan.progress", ["done": "\(progress.done)", "n": "\(progress.total)"])
                            : plan.items.isEmpty ? t("plan.actionCount", ["n": "\(plan.actions.count)"]) : t("plan.count", ["n": "\(plan.items.count)"]))
                            .font(.app(13, relativeTo: .footnote)).foregroundStyle(Palette.muted)
                    }
                }
                Spacer(minLength: 8)
                let soft = proposed || progress.finished
                Text(t(proposed ? "plan.statusProposed" : plan.status == "discarded" ? "plan.statusDiscarded" : progress.finished ? "plan.statusDone" : "plan.statusApproved"))
                    .font(.app(12, .medium)).foregroundStyle(soft ? Palette.greenText : Palette.muted)
                    .padding(.horizontal, 8).padding(.vertical, 2)
                    .background(soft ? Palette.greenSoft : Palette.button, in: .capsule)
                if proposed {
                    IconButton(icon: "x", label: t("plan.discard")) { Task { await model.submit(.discardPlan(plan: plan.id)) } }
                        .foregroundStyle(Palette.muted).padding(.trailing, -8)
                }
            }
            .padding(.leading, 14).padding(.trailing, 6).padding(.vertical, 10)
            if approved {
                ForEach(progress.rows) { row in
                    Palette.line.frame(height: 1)
                    Button { open(row.id) } label: {
                        HStack(spacing: 10) {
                            Text("#\(row.id)").font(.app(13, .medium)).foregroundStyle(Palette.muted)
                            Text(row.title).font(.app(15, .medium)).foregroundStyle(Palette.text).lineLimit(1)
                            Spacer(minLength: 4)
                            // A task the plan history gave only the state of shows that state.
                            if let state = row.task.map({ TaskRow($0).state }) ?? (row.state == "closed" ? nil : TaskRow.State(code: row.state, issues: row.issues)) {
                                let style = StatusStyle(state, t)
                                StatusBadge(style: style, size: 16)
                                Text(style.label).font(.app(13)).foregroundStyle(style.color).lineLimit(1)
                            } else {
                                Text(t("plan.closed")).font(.app(13)).foregroundStyle(Palette.muted)
                            }
                        }
                        .padding(.horizontal, 14).padding(.vertical, 10).frame(minHeight: 48).contentShape(Rectangle())
                    }
                    .buttonStyle(.plain).disabled(row.task == nil)
                }
            } else {
                ForEach(Array(plan.items.enumerated()), id: \.offset) { i, item in
                    Palette.line.frame(height: 1)
                    let open = expanded.contains(i) || plan.items.count == 1
                    let canOpen = item.prompt != nil && plan.items.count > 1
                    Button { if canOpen { expanded.formSymmetricDifference([i]) } } label: {
                        HStack(alignment: .top, spacing: 10) {
                            Text("\(i + 1)").font(.app(13)).foregroundStyle(Palette.muted)
                            VStack(alignment: .leading, spacing: 4) {
                                Text(item.title).font(.app(15, .semibold)).lineLimit(2)
                                HStack(spacing: 8) {
                                    Text(item.task.map { t("plan.continues", ["id": "\($0)"]) } ?? item.project ?? "")
                                        .font(.app(12, .medium)).foregroundStyle(Palette.muted)
                                        .padding(.horizontal, 6).background(Palette.bg, in: .rect(cornerRadius: 6))
                                    HStack(spacing: 4) { AgentMark(agent: item.writer, size: 12); Text(t("plan.writes", ["agent": item.writer.name])) }
                                    if item.review {
                                        HStack(spacing: 4) { AgentMark(agent: item.reviewer, size: 12); Text(t("plan.reviews", ["agent": item.reviewer.name])) }
                                    } else {
                                        Text(t("plan.noReview")).foregroundStyle(Palette.muted)
                                    }
                                }
                                .font(.app(13, relativeTo: .footnote)).lineLimit(1)
                                if !item.files.isEmpty {
                                    Text(item.files.joined(separator: " · ")).font(.system(size: 12, design: .monospaced))
                                        .foregroundStyle(Palette.muted).lineLimit(open ? nil : 1)
                                }
                                // 交给写代码的 Agent 的需求和不审阅的理由：批准前看清楚要做什么。
                                if open, let prompt = item.prompt {
                                    Text(prompt).font(.app(14, relativeTo: .subheadline)).foregroundStyle(Palette.text)
                                        .multilineTextAlignment(.leading)
                                        .frame(maxWidth: .infinity, alignment: .leading)
                                        .padding(.horizontal, 10).padding(.vertical, 8).background(Palette.bg, in: .rect(cornerRadius: 8))
                                        .padding(.top, 4)
                                    if let note = item.reviewNote, !note.isEmpty {
                                        Text(note).font(.app(13, relativeTo: .footnote)).foregroundStyle(Palette.muted)
                                    }
                                }
                            }
                            Spacer(minLength: 0)
                            if canOpen {
                                Icon(open ? "chevron-down" : "chevron-right", size: 14).foregroundStyle(Palette.muted).padding(.top, 2)
                            }
                        }
                        .padding(14).contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityAddTraits(canOpen ? .isButton : [])
                }
            }
            ForEach(Array(plan.automations.enumerated()), id: \.offset) { _, automation in
                Palette.line.frame(height: 1)
                PlanAutomationRow(automation: automation)
            }
            ForEach(Array(plan.actions.enumerated()), id: \.offset) { _, action in
                Palette.line.frame(height: 1)
                PlanActionRow(action: action, open: open)
            }
            if let agreement = plan.agreement {
                PlanNote(icon: "link", title: t("plan.agreement"), text: agreement, warn: false)
            }
            ForEach(plan.conflicts, id: \.self) { PlanNote(icon: "git-merge", title: t("plan.conflict"), text: $0, warn: true) }
            if proposed {
                Palette.line.frame(height: 1)
                HStack(spacing: 10) {
                    // 改一改按字的宽度，批准占满剩下的。
                    Button(t("plan.revise"), action: revise).buttonStyle(SecondaryButtonStyle()).fixedSize(horizontal: true, vertical: false)
                    Button(t("plan.approve")) { Task { await model.submit(.approvePlan(plan: plan.id)) } }
                        .buttonStyle(PrimaryButtonStyle())
                }
                .padding(14)
            }
            if progress.finished && !left.isEmpty {
                Palette.line.frame(height: 1)
                HStack(spacing: 10) {
                    Button(t("plan.openPr")) { say(t("plan.askPr", ["tasks": left])) }.buttonStyle(SecondaryButtonStyle())
                    Button(t("plan.merge")) { say(t("plan.askMerge", ["tasks": left])) }.buttonStyle(PrimaryButtonStyle())
                }
                .padding(14)
            }
        }
        .background(Palette.raised, in: .rect(cornerRadius: 16))
        .opacity(plan.status == "discarded" ? 0.55 : 1)
    }
}

/// One action in a plan (clean, archive…): the title and detail the desktop wrote, its risk level, Duolo Bot's reason, and the outcome once run.
/// Phones approve a whole plan; items can't be unticked.
private struct PlanActionRow: View {
    @Environment(AppModel.self) private var model
    let action: PlanActionOverview
    var open: (Int64) -> Void

    var body: some View {
        let t = model.t
        let a = action
        let icon = switch a.status { case "done": "check"; case "failed": "x"; case "skipped": "skip"; default: "gear" }
        let risky = a.risk == "hard" || a.risk == "external"
        HStack(alignment: .top, spacing: 10) {
            Icon(icon, size: 14).foregroundStyle(a.status == "failed" ? Palette.bad : a.status == "done" ? Palette.greenText : Palette.muted)
                .padding(.top, 2)
            VStack(alignment: .leading, spacing: 4) {
                Text(a.title).font(.app(15, .semibold)).lineLimit(2)
                HStack(spacing: 8) {
                    if let risk = a.risk {
                        Text(t(riskKey(risk))).font(.app(12, .medium)).foregroundStyle(risky ? Palette.wait : Palette.muted)
                            .padding(.horizontal, 6).background(Palette.bg, in: .rect(cornerRadius: 6))
                    }
                    if !a.detail.isEmpty { Text(a.detail).foregroundStyle(Palette.muted) }
                }
                .font(.app(13, relativeTo: .footnote)).lineLimit(1)
                if let reason = a.reason, !reason.isEmpty {
                    Text(reason).font(.app(13, relativeTo: .footnote)).foregroundStyle(Palette.muted)
                }
                if a.status == "skipped" {
                    Text(t("plan.skipped")).font(.app(13, relativeTo: .footnote)).foregroundStyle(Palette.muted)
                } else if !a.note.isEmpty {
                    Text(a.note).font(.app(13, relativeTo: .footnote)).foregroundStyle(a.status == "failed" ? Palette.bad : Palette.text)
                }
            }
            Spacer(minLength: 0)
            if let task = a.task {
                Button("#\(task)") { open(task) }.font(.app(13, .medium)).foregroundStyle(Palette.greenText).buttonStyle(.plain)
            }
        }
        .padding(14)
        .opacity(a.status == "skipped" ? 0.5 : 1)
    }

    /// The risk level's name, as on the desktop.
    private func riskKey(_ risk: String) -> String {
        switch risk {
        case "read": "bot.risk.read"
        case "reversible": "bot.risk.reversible"
        case "hard": "bot.risk.hard"
        default: "bot.risk.external"
        }
    }
}

/// 方案里的一个定时任务：新建的写清楚在哪里做、接下来几次的时间和每次的需求，批准前看得出时间表写得对不对。
private struct PlanAutomationRow: View {
    @Environment(AppModel.self) private var model
    let automation: PlanAutomationOverview

    var body: some View {
        let t = model.t
        let a = automation
        HStack(alignment: .top, spacing: 10) {
            Icon(a.remove ? "x" : "clock", size: 14).foregroundStyle(Palette.muted).padding(.top, 2)
            VStack(alignment: .leading, spacing: 4) {
                Text("\(t(a.remove ? "plan.automationRemove" : "plan.automationAdd")) · \(a.name)").font(.app(15, .semibold)).lineLimit(2)
                HStack(spacing: 8) {
                    Text(a.task.map { t("plan.continues", ["id": "\($0)"]) } ?? a.project ?? t("automation.noProject"))
                        .font(.app(12, .medium)).foregroundStyle(Palette.muted)
                        .padding(.horizontal, 6).background(Palette.bg, in: .rect(cornerRadius: 6))
                    Text(a.cron).font(.system(size: 12, design: .monospaced)).foregroundStyle(Palette.muted)
                }
                .lineLimit(1)
                if !a.remove, !a.nextRuns.isEmpty {
                    Text(t("automation.next", ["when": a.nextRuns.map(model.when).joined(separator: " · ")]))
                        .font(.app(13, relativeTo: .footnote)).foregroundStyle(Palette.text)
                }
                if let prompt = a.prompt, !prompt.isEmpty {
                    Text(prompt).font(.app(14, relativeTo: .subheadline)).foregroundStyle(Palette.text)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(.horizontal, 10).padding(.vertical, 8).background(Palette.bg, in: .rect(cornerRadius: 8))
                        .padding(.top, 4)
                }
            }
            Spacer(minLength: 0)
        }
        .padding(14)
        .accessibilityElement(children: .combine)
    }
}

/// 接口约定、冲突：一行带过，点开看全文。
private struct PlanNote: View {
    let icon: String
    let title: String
    let text: String
    let warn: Bool
    @State private var open = false

    var body: some View {
        VStack(spacing: 0) {
            Palette.line.frame(height: 1)
            Button { open.toggle() } label: {
                HStack(alignment: .top, spacing: 8) {
                    Icon(icon, size: 14).foregroundStyle(warn ? Palette.wait : Palette.muted).padding(.top, 2)
                    (Text(title + "  ").font(.app(14, .medium)).foregroundColor(warn ? Palette.wait : Palette.text)
                        + Text(text).font(.app(14)).foregroundColor(Palette.muted))
                        .lineLimit(open ? nil : 1).multilineTextAlignment(.leading)
                    Spacer(minLength: 0)
                    Icon(open ? "chevron-down" : "chevron-right", size: 14).foregroundStyle(Palette.muted).padding(.top, 2)
                }
                .padding(.horizontal, 14).padding(.vertical, 12).frame(minHeight: 44).contentShape(Rectangle())
            }
            .buttonStyle(.plain)
        }
    }
}

/// The latest review's findings: the writer's replies; those it declined are yours to decide; the ticked ones go back to
/// be fixed (P0 by default), to the writer or to another agent that takes the task over.
struct FindingsSection: View {
    @Environment(AppModel.self) private var model
    let task: TaskOverview
    let review: ReviewOverview

    /// The findings ticked by hand in this round; nil while the defaults stand (`ReviewOverview.defaultPicks`).
    @State private var ticked: (round: Int, ids: Set<Int>)?
    /// Who fixes them, when not the writer.
    @State private var fixer: (round: Int, agent: AgentOption)?

    var body: some View {
        let t = model.t
        // 你说还是要改的那条电脑已经交回去了，不再发。
        let todo = review.findings.filter(\.toSend)
        let picks = picks
        let picked = todo.filter { picks.contains($0.id) }
        let fixedBy = fixer.flatMap { $0.round == review.round ? $0.agent : nil } ?? task.writer
        VStack(alignment: .leading, spacing: 12) {
            Palette.line.frame(height: 1)
            HStack(spacing: 8) {
                AgentMark(agent: reviewer, size: 16)
                Text(t("mobile.review.by", ["agent": reviewer.name])).font(.app(16, .semibold))
                Text(t("review.round", ["n": "\(review.round)"])).font(.app(14)).foregroundStyle(Palette.muted)
            }
            if let reason = review.reason { Text(t("review.reason", ["reason": reason])).font(.app(14)).foregroundStyle(Palette.muted) }
            if let focus = review.focus { Text(t("review.focus", ["focus": focus])).font(.app(14)).foregroundStyle(Palette.muted) }
            if review.verdict == "rework" {
                Text(t("review.rework", ["agent": reviewer.name])).font(.app(14)).foregroundStyle(Palette.wait)
            }
            ForEach(review.findings) { finding in
                HStack(alignment: .top, spacing: 6) {
                    if finding.toSend { pick(finding, on: picks.contains(finding.id)) }
                    FindingRow(finding: finding) { decision in
                        Task { await model.decideFinding(task, review: review, finding: finding, decision: decision) }
                    }
                }
            }
            if !todo.isEmpty, model.overview?.reviewsDisabled != true {
                HStack(spacing: 8) {
                    Button(t("review.sendItems", ["n": "\(picked.count)", "agent": fixedBy.name])) {
                        // Always named: with none, the computer sends only the P0 ones.
                        let to = fixedBy.kind == task.writer.kind ? nil : fixedBy.kind
                        Task { await model.sendFindings(task, review: review, items: picked.map(\.id), fixer: to) }
                    }
                    .buttonStyle(PrimaryButtonStyle())
                    .disabled(picked.isEmpty || !model.pending(for: task.id).isEmpty)
                    if model.availability(Feature.sendFindingsTo, task: task).isAvailable { fixerMenu(fixedBy) }
                }
                if fixedBy.kind != task.writer.kind {
                    Text(t("review.fixerNote", ["agent": task.writer.name])).font(.app(13)).foregroundStyle(Palette.muted)
                }
            }
            if !review.earlier.isEmpty, model.availability(Feature.reviewRounds, task: task).isAvailable {
                EarlierRounds(task: task, rounds: review.earlier)
            }
        }
        .padding(.top, 6)
    }

    /// The findings that go when sending: those ticked in this round, else the defaults.
    private var picks: Set<Int> {
        if let ticked, ticked.round == review.round { return ticked.ids }
        return review.defaultPicks
    }

    /// Whether this finding goes to be fixed with the others.
    private func pick(_ finding: FindingOverview, on: Bool) -> some View {
        Button {
            var ids = picks
            if on { ids.remove(finding.id) } else { ids.insert(finding.id) }
            ticked = (review.round, ids)
        } label: {
            Icon(on ? "check-circle-fill" : "circle", size: 20).foregroundStyle(on ? Palette.green : Palette.dim)
                .frame(width: 32, height: 44).contentShape(Rectangle())
        }
        .accessibilityLabel(finding.text)
        .accessibilityAddTraits(on ? .isSelected : [])
    }

    /// Who fixes the ticked findings: the writer, or another agent that takes the task over.
    private func fixerMenu(_ current: AgentOption) -> some View {
        Menu {
            Section(model.t("review.fixerTitle")) {
                ForEach(model.overview?.agents(for: task) ?? [task.writer], id: \.kind) { agent in
                    Button {
                        fixer = (review.round, agent)
                    } label: {
                        if agent.kind == current.kind { Label(agent.name, systemImage: "checkmark") } else { Text(agent.name) }
                    }
                }
            }
        } label: {
            Icon("chevron-down", size: 14).foregroundStyle(Palette.text)
                .frame(width: 44, height: 44).background(Palette.raised, in: .rect(cornerRadius: 10)).contentShape(Rectangle())
        }
        .accessibilityLabel(model.t("review.fixerTitle"))
    }

    private var reviewer: AgentOption {
        review.reviewer.flatMap { kind in model.overview?.agents.first { $0.kind == kind } } ?? task.reviewer
    }
}

struct FindingRow: View {
    @Environment(AppModel.self) private var model
    let finding: FindingOverview
    /// Your decision on one the writer declined; nil where it can't be decided any more (an earlier round).
    var decide: ((String) -> Void)?

    var body: some View {
        let t = model.t
        let f = finding
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 6) {
                Text("\(f.id)").font(.app(13)).foregroundStyle(Palette.muted)
                Text(t(f.severity == "critical" ? "review.severity.critical" : f.severity == "style" ? "review.severity.style" : "review.severity.suggestion"))
                    .font(.app(12, .medium)).foregroundStyle(severityColor)
                    .padding(.horizontal, 6).padding(.vertical, 1).background(severityColor.opacity(0.14), in: .rect(cornerRadius: 4))
                if let location = f.location {
                    Text(location).font(.system(size: 12, design: .monospaced)).foregroundStyle(Palette.muted).lineLimit(1)
                }
            }
            Text(f.text).font(.app(15))
            if let fixed = f.fixed {
                HStack(alignment: .top, spacing: 5) {
                    Icon(fixed ? "check" : "skip", size: 14).foregroundStyle(fixed ? StateFill.pass : Palette.wait).padding(.top, 2)
                    (Text(t(fixed ? "review.replyFixed" : "review.replyDeclined")).font(.app(14, .medium))
                        .foregroundColor(fixed ? StateFill.pass : Palette.wait)
                        + Text(f.note.isEmpty ? "" : " · \(f.note)").font(.app(14)).foregroundColor(Palette.muted))
                }
            }
            if f.decision == "accepted" { Text(t("review.accepted")).font(.app(13)).foregroundStyle(Palette.muted) }
            if f.decision == "must_fix" || f.sent, f.fixed == nil { Text(t("review.sentBack")).font(.app(13)).foregroundStyle(Palette.muted) }
            else if f.queued, f.fixed == nil { Text(t("review.queued")).font(.app(13)).foregroundStyle(Palette.muted) }
            if f.awaitsYou, let decide, model.overview?.reviewsDisabled != true {
                HStack(spacing: 10) {
                    Button(t("review.accept")) { decide("accepted") }.buttonStyle(SecondaryButtonStyle())
                    Button(t("review.insist")) { decide("must_fix") }.buttonStyle(SecondaryButtonStyle())
                }
            }
        }
        .padding(12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Palette.raised, in: .rect(cornerRadius: 12))
        .opacity(f.open ? 1 : 0.6)
    }

    private var severityColor: Color {
        switch finding.severity {
        case "critical": Palette.bad
        case "style": Palette.gray
        default: Palette.wait
        }
    }
}
