import DuoloKit
import SwiftUI

// Duolo Bot (docs/mobile.md, docs/mobile-bot.md): the home screen's header, introduction and row of avatars, and plan cards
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

/// The top of the home screen: the menu and Duolo Bot's name. Nothing else; the row of avatars under it says what's going on.
struct BotHomeHeader: View {
    @Environment(AppModel.self) private var model
    let menu: () -> Void

    var body: some View {
        let t = model.t
        HStack(spacing: 0) {
            IconButton(icon: "three-bars", label: t("mobile.menu.title"), action: menu)
            Text(t("bot.name")).font(.app(17, .semibold)).lineLimit(1).frame(maxWidth: .infinity).accessibilityAddTraits(.isHeader)
            Color.clear.frame(width: 44, height: 44)
        }
        .padding(.horizontal, 6).padding(.top, 2)
    }
}

/// What Duolo Bot says before the first message: a greeting for the time of day, who it is and four lines on what it does.
/// The rest of what it can do is under the + by the input.
struct BotIntro: View {
    @Environment(AppModel.self) private var model

    private var greeting: String {
        switch Calendar.current.component(.hour, from: .now) {
        case 5..<12: "bot.greetMorning"
        case 12..<18: "bot.greetAfternoon"
        default: "bot.greetEvening"
        }
    }

    var body: some View {
        let t = model.t
        VStack(alignment: .leading, spacing: 0) {
            DuoloMark(size: 60, dot: true)
            Text(t(greeting)).font(.app(30, .semibold, relativeTo: .largeTitle)).padding(.top, 22)
            Text(t("bot.introBody")).font(.app(16)).foregroundStyle(Palette.muted).padding(.top, 8)
            VStack(alignment: .leading, spacing: 16) {
                line("git-merge", t("bot.introSplit"))
                line("eye", t("bot.introFollow"))
                line("alert", t("bot.introAsk"))
                line("plus", t("bot.introMore")).foregroundStyle(Palette.muted)
            }
            .padding(.top, 28)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.horizontal, 32)
    }

    private func line(_ icon: String, _ text: String) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 12) {
            Icon(icon, size: 17).foregroundStyle(Palette.muted).alignmentGuide(.firstTextBaseline) { $0[VerticalAlignment.center] + 5 }
            Text(text).font(.app(15)).fixedSize(horizontal: false, vertical: true)
        }
    }
}

/// A few things to say, above the input until the first message: one is said straight away, splitting a request fills the input.
struct BotSuggestions: View {
    @Environment(AppModel.self) private var model
    let say: (String) -> Void
    let prefill: (String) -> Void

    var body: some View {
        let t = model.t
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 8) {
                chip(t("bot.tryStatus")) { say(t("bot.tryStatus")) }
                chip(t("bot.trySplit")) { prefill(t("bot.trySplitPrefix")) }
                chip(t("bot.tryArchive")) { say(t("bot.tryArchive")) }
            }
            .padding(.horizontal, 16)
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

/// Under the home screen's title: the tasks at work, one avatar each (the writer's icon) with a ring that says how it's going,
/// like the badges in the task list (contract `crew`). A tap opens the task, a long press says what it's doing, the last one
/// opens all tasks.
struct CrewStrip: View {
    @Environment(AppModel.self) private var model
    let open: (Int64) -> Void
    let all: () -> Void

    var body: some View {
        let t = model.t
        let crew = model.crew
        if !crew.isEmpty {
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(alignment: .top, spacing: 14) {
                    ForEach(crew) { row in CrewMember(row: row) { open(row.id) } }
                    Button(action: all) {
                        VStack(spacing: 5) {
                            Circle().strokeBorder(Palette.dim.opacity(0.6), style: StrokeStyle(lineWidth: 1, dash: [3, 3]))
                                .overlay { Icon("chevron-right", size: 16).foregroundStyle(Palette.muted) }
                                .frame(width: 52, height: 52)
                            Text(t("mobile.crew.all", ["count": "\(model.rows.count)"])).font(.app(12, relativeTo: .caption)).foregroundStyle(Palette.muted)
                                .lineLimit(1).fixedSize()
                        }
                        .frame(minWidth: 56).contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                }
                .padding(.horizontal, 16).padding(.top, 6).padding(.bottom, 10)
            }
            .overlay(alignment: .bottom) { Palette.line.frame(height: 0.5) }
            .accessibilityElement(children: .contain)
            .accessibilityLabel(t("mobile.crew.title"))
        }
    }
}

private struct CrewMember: View {
    @Environment(AppModel.self) private var model
    @Environment(\.accessibilityReduceMotion) private var still
    let row: TaskRow
    let open: () -> Void

    var body: some View {
        let style = StatusStyle(row.state, model.t)
        Button(action: open) {
            VStack(spacing: 5) {
                ZStack(alignment: .topTrailing) {
                    ZStack {
                        ring(style)
                        AgentMark(agent: row.task.writer, size: 22).frame(width: 42, height: 42).background(Palette.raised, in: .circle)
                    }
                    .frame(width: 52, height: 52)
                    if row.group == .attention {
                        StatusBadge(style: style, size: 18).background(Circle().fill(Palette.bg).padding(-2)).offset(x: 3, y: -3)
                    }
                }
                Text(verbatim: "#\(row.id)").font(.app(12, .medium, relativeTo: .caption)).monospacedDigit()
                    .foregroundStyle(row.group == .attention ? Palette.text : Palette.muted)
            }
            .frame(minWidth: 56).contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .contextMenu {
            Button(action: open) {
                Text(model.title(row.task))
                Text(row.detail.isEmpty ? style.label : row.detail)
            }
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(model.t("mobile.crew.label", ["title": model.title(row.task), "state": style.label]))
        .accessibilityAddTraits(.isButton)
    }

    /// Spins while it writes or reviews, like the badges in the task list; a full ring in the state's color otherwise.
    @ViewBuilder private func ring(_ style: StatusStyle) -> some View {
        if style.active {
            TimelineView(.animation(minimumInterval: 1 / 30, paused: still)) { context in
                let turn = context.date.timeIntervalSinceReferenceDate.truncatingRemainder(dividingBy: 1.6) / 1.6
                ZStack {
                    Circle().stroke(style.fill.opacity(0.25), lineWidth: 2.5)
                    Circle().trim(from: 0, to: 0.3).stroke(style.fill, style: StrokeStyle(lineWidth: 2.5, lineCap: .round))
                        .rotationEffect(.degrees(still ? -90 : turn * 360 - 90))
                }
                .padding(1.25)
            }
        } else {
            Circle().strokeBorder(style.fill, lineWidth: 2.5)
        }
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
        let progress = PlanProgress(plan, tasks: model.botTasks)
        let approved = plan.status == "approved" && progress.total > 0
        let left = progress.rows.filter { $0.task != nil }.map { "#\($0.id)" }.joined(separator: " ")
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
                            if let task = row.task {
                                let style = StatusStyle(TaskRow(task).state, t)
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

/// 最近一次审阅的逐条问题：写代码的 Agent 的回应；它说不改的由你定；还没处理的交回去。
struct FindingsSection: View {
    @Environment(AppModel.self) private var model
    let task: TaskOverview
    let review: ReviewOverview

    var body: some View {
        let t = model.t
        // 你说还是要改的那条电脑已经交回去了，不再发。
        let todo = review.findings.filter { $0.open && $0.fixed == nil && $0.decision != "must_fix" }
        VStack(alignment: .leading, spacing: 12) {
            Palette.line.frame(height: 1)
            HStack(spacing: 8) {
                AgentMark(agent: reviewer, size: 16)
                Text(t("mobile.review.by", ["agent": reviewer.name])).font(.app(16, .semibold))
                Text(t("review.round", ["n": "\(review.round)"])).font(.app(14)).foregroundStyle(Palette.muted)
            }
            if let reason = review.reason { Text(t("review.reason", ["reason": reason])).font(.app(14)).foregroundStyle(Palette.muted) }
            ForEach(review.findings) { finding in
                FindingRow(finding: finding) { decision in
                    Task { await model.submit(.decideFinding(task: task.id, item: finding.id, decision: decision)) }
                }
            }
            if !todo.isEmpty, model.overview?.reviewsDisabled != true {
                Button(t("review.sendItems", ["n": "\(todo.count)", "agent": task.writer.name])) {
                    let lines = todo.map { f in "\(f.id). [\(f.severity)] \(f.location.map { "\($0) — " } ?? "")\(f.text)" }
                    let text = t("review.handoffItems", ["agent": reviewer.name]) + "\n\n" + lines.joined(separator: "\n")
                    Task { await model.submit(.sendMessage(task: task.id, text: text)) }
                }
                .buttonStyle(PrimaryButtonStyle())
                .disabled(!model.pending(for: task.id).isEmpty)
            }
        }
        .padding(.top, 6)
    }

    private var reviewer: AgentOption {
        review.reviewer.flatMap { kind in model.overview?.agents.first { $0.kind == kind } } ?? task.reviewer
    }
}

struct FindingRow: View {
    @Environment(AppModel.self) private var model
    let finding: FindingOverview
    var decide: (String) -> Void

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
            if f.decision == "must_fix" && f.fixed == nil { Text(t("review.sentBack")).font(.app(13)).foregroundStyle(Palette.muted) }
            if f.awaitsYou, model.overview?.reviewsDisabled != true {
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
