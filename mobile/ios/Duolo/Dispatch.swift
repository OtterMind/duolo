import DuoloKit
import SwiftUI

// Duolo Bot（见 docs/mobile.md）：首页置顶的一行、对话里的引导、方案卡、等你选的卡片和需求记录；
// 任务页的审阅逐条问题也在这里。和 Android 的 Dispatch.kt、电脑上的 Bot.tsx、PlanCard.tsx 一致。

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

/// 首页底部常驻的输入条：点一下打开和 Duolo Bot 的对话并弹出键盘；点麦克风或按住说话，说完直接发给 bot。
/// 黑白为主：和页面同色的底、淡淡的细边和阴影浮在列表上，麦克风是实心黑圆；贴近屏幕底部。
/// 等你拍板的事在首页顶上那一条，这里不重复。
struct BotDock: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        let t = model.t
        HStack(spacing: 4) {
            Button { Task { await model.openBot(AppModel.BotIntent(focus: true)) } } label: {
                HStack(spacing: 10) {
                    DuoloMark(size: 28, ring: Palette.bg)
                    Text(t("bot.dockPlaceholder")).font(.app(16)).foregroundStyle(Palette.text).lineLimit(1)
                    Spacer(minLength: 0)
                }
                .padding(.leading, 12).frame(minHeight: 52).contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(t("bot.name"))
            .accessibilityHint(t("bot.dockPlaceholder"))
            VoiceButton(prominent: true) { text, edit in Task { await model.tellBot(text, edit: edit) } }
                .frame(width: 44, height: 52)
        }
        .padding(.trailing, 4)
        .background(Palette.bg, in: .rect(cornerRadius: 26))
        .overlay(RoundedRectangle(cornerRadius: 26).stroke(Palette.text.opacity(0.14), lineWidth: 1))
        .shadow(color: .black.opacity(0.10), radius: 12, y: 4)
        // 往下压进底部安全区一点点（太多会贴着横条）；底色铺到屏幕底，列表不从下面露出来。
        .padding(.horizontal, 16).padding(.top, 8).padding(.bottom, -6)
        .background(Palette.bg.ignoresSafeArea(edges: .bottom))
    }
}

/// 第一次和 bot 说话之前：它是谁、能做什么，和几句点一下就能说的话。
struct BotWelcome: View {
    @Environment(AppModel.self) private var model
    let send: (String) -> Void
    let prefill: (String) -> Void

    var body: some View {
        let t = model.t
        VStack(alignment: .leading, spacing: 22) {
            VStack(alignment: .leading, spacing: 10) {
                DuoloMark(size: 52)
                Text(t("bot.welcomeTitle")).font(.app(22, .semibold, relativeTo: .title2))
                Text(t("bot.welcomeBody")).font(.app(15)).foregroundStyle(Palette.muted)
            }
            VStack(alignment: .leading, spacing: 14) {
                ForEach([("git-merge", "bot.canSplit"), ("sync", "bot.canFollow"), ("check", "bot.canAsk")], id: \.1) { icon, key in
                    HStack(alignment: .top, spacing: 12) {
                        Icon(icon, size: 16).foregroundStyle(Palette.greenText)
                            .frame(width: 32, height: 32).background(Palette.greenSoft, in: .rect(cornerRadius: 10))
                        VStack(alignment: .leading, spacing: 2) {
                            Text(t(key)).font(.app(15, .semibold))
                            Text(t(key + "Body")).font(.app(14, relativeTo: .subheadline)).foregroundStyle(Palette.muted)
                        }
                    }
                }
            }
            VStack(alignment: .leading, spacing: 8) {
                Text(t("bot.tryTitle")).font(.app(13, .medium, relativeTo: .footnote)).foregroundStyle(Palette.muted)
                tryButton(t("bot.trySplit")) { prefill(t("bot.trySplitPrefix")) }
                tryButton(t("bot.tryStatus")) { send(t("bot.tryStatus")) }
                tryButton(t("bot.tryArchive")) { send(t("bot.tryArchive")) }
            }
        }
        .padding(.top, 8)
    }

    private func tryButton(_ text: String, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            HStack(spacing: 10) {
                Text(text).font(.app(15)).foregroundStyle(Palette.text).multilineTextAlignment(.leading)
                Spacer(minLength: 0)
                Icon("chevron-right", size: 14).foregroundStyle(Palette.muted)
            }
            .padding(.horizontal, 14).padding(.vertical, 12).frame(minHeight: 48)
            .overlay(RoundedRectangle(cornerRadius: 14).stroke(Palette.line))
            .contentShape(Rectangle())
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

/// 等批准的方案下面几句常用的改法，点了就发给 bot。
struct PlanQuick: View {
    @Environment(AppModel.self) private var model
    let plan: PlanOverview
    let say: (String) -> Void

    var body: some View {
        let t = model.t
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 8) {
                ForEach([t("plan.quickNoReview"), t("plan.quickOneTask")], id: \.self) { q in
                    Button { say(t("plan.revisePrefix", ["plan": "\(plan.id)"]) + " " + q) } label: {
                        Text(q).font(.app(14)).foregroundStyle(Palette.text).padding(.horizontal, 14).frame(minHeight: 36)
                            .overlay(Capsule().stroke(Palette.line))
                    }
                    .buttonStyle(.plain)
                }
            }
        }
    }
}

/// 方案派出去的任务在等你选：问题、说明和选项直接在对话里，点了就回答。
struct BotWaitingCard: View {
    @Environment(AppModel.self) private var model
    let task: TaskOverview

    var body: some View {
        let t = model.t
        if let prompt = task.prompt {
            VStack(alignment: .leading, spacing: 8) {
                HStack(spacing: 8) {
                    StatusBadge(style: StatusStyle(.needsYou, t), size: 20)
                    Text(t("bot.waiting", ["id": "\(task.id)"])).font(.app(15, .semibold)).lineLimit(1)
                    Spacer(minLength: 8)
                    Button(t("bot.openTask")) { model.openFromPlan(task.id) }
                        .font(.app(14, .medium)).foregroundStyle(Palette.greenText).frame(minHeight: 44)
                }
                if !prompt.question.isEmpty { Text(prompt.question).font(.app(15)) }
                if !prompt.detail.isEmpty {
                    Text(prompt.detail).font(.system(size: 13, design: .monospaced)).lineLimit(6)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(.horizontal, 10).padding(.vertical, 8).background(Palette.raised, in: .rect(cornerRadius: 8))
                }
                ForEach(Array(prompt.options.enumerated()), id: \.offset) { i, option in
                    Button(option) { Task { await model.submit(.answer(task: task.id, option: i, prompt: prompt.seq)) } }
                        .buttonStyle(i == 0 ? AnyButtonStyle(PrimaryButtonStyle()) : AnyButtonStyle(SecondaryButtonStyle()))
                }
            }
            .padding(14)
            .overlay(RoundedRectangle(cornerRadius: 16).stroke(Palette.line, lineWidth: 1.5))
        }
    }
}

/// 两种按钮样式里选一个。
struct AnyButtonStyle: ButtonStyle {
    private let make: (Configuration) -> AnyView
    init<S: ButtonStyle>(_ style: S) { make = { AnyView(style.makeBody(configuration: $0)) } }
    func makeBody(configuration: Configuration) -> some View { make(configuration) }
}

/// 需求记录：每份方案一行，分进行中、已完成；点一条跳到对话里那张卡。
struct BotHistorySheet: View {
    @Environment(AppModel.self) private var model
    let jump: (Int64) -> Void

    var body: some View {
        let t = model.t
        let rows = model.botPlans.reversed().map { ($0, PlanProgress($0, tasks: model.botTasks)) }
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                HStack {
                    Text(t("bot.history")).font(.app(18, .semibold))
                    Spacer()
                    Text(t("bot.historyHint")).font(.app(13, relativeTo: .footnote)).foregroundStyle(Palette.muted)
                }
                .padding(.horizontal, 20).padding(.top, 20).padding(.bottom, 4)
                if rows.isEmpty {
                    Text(t("bot.historyEmpty")).foregroundStyle(Palette.muted).padding(20)
                }
                ForEach([(PlanProgress.Group.active, "bot.historyActive"), (.done, "bot.historyDone")], id: \.1) { group, key in
                    let list = rows.filter { $0.1.group == group }
                    if !list.isEmpty {
                        Text("\(t(key)) · \(list.count)").font(.app(13, .medium, relativeTo: .footnote)).foregroundStyle(Palette.muted)
                            .padding(.horizontal, 20).padding(.top, 12).padding(.bottom, 4)
                        ForEach(list, id: \.0.id) { plan, progress in
                            Button { jump(plan.id) } label: {
                                HStack(spacing: 12) {
                                    mark(plan, progress)
                                    VStack(alignment: .leading, spacing: 2) {
                                        Text(plan.title).font(.app(15, .semibold)).foregroundStyle(Palette.text).lineLimit(1)
                                        Text(meta(plan, progress)).font(.app(13, relativeTo: .footnote)).foregroundStyle(Palette.muted).lineLimit(1)
                                    }
                                    Spacer(minLength: 0)
                                }
                                .padding(.horizontal, 20).padding(.vertical, 10).frame(minHeight: 60).contentShape(Rectangle())
                            }
                            .buttonStyle(.plain)
                        }
                    }
                }
            }
        }
        .background(Palette.bg)
    }

    private func meta(_ plan: PlanOverview, _ progress: PlanProgress) -> String {
        let t = model.t
        if plan.status == "proposed" { return t("plan.statusProposed") }
        if plan.status == "discarded" { return t("plan.statusDiscarded") }
        return progress.finished ? t("plan.statusDone") : t("plan.progress", ["done": "\(progress.done)", "n": "\(progress.total)"])
    }

    /// 等批准是绿点，进行中转圈，做完打勾，取消是叉。
    @ViewBuilder private func mark(_ plan: PlanOverview, _ progress: PlanProgress) -> some View {
        let t = model.t
        if plan.status == "proposed" {
            Circle().fill(Palette.green).frame(width: 8, height: 8).frame(width: 22, height: 22).background(Palette.greenSoft, in: .circle)
        } else if plan.status == "discarded" {
            Icon("x", size: 12).foregroundStyle(Palette.muted).frame(width: 22, height: 22).background(Palette.button, in: .circle)
        } else {
            StatusBadge(style: StatusStyle(progress.finished ? .passed : .writing, t), size: 22)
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
