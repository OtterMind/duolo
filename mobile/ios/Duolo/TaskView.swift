import DuoloKit
import SwiftUI

struct TaskView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    let id: Int64

    @State private var draft = ""
    @State private var showSteps = false
    @State private var confirmClose = false
    @State private var answering = false
    @State private var pickLocalhost = false
    @State private var localhost: LocalhostTarget?
    @FocusState private var composing: Bool
    /// 显示最近多少段对话，更早的点了再加（见 `messages`）。
    @State private var shown = TaskView.page
    /// 正停在对话底部：有新内容时跟着滚到底；往上翻着看的时候不动。
    @State private var atBottom = true
    /// Duolo Bot：需求记录，和里面点了要跳到的方案。
    @State private var history = false
    @State private var jumpTo: Int64?

    /// 一次多显示多少段对话。
    private static let page = 60
    /// 对话最底下的位置。
    private static let end = "end"
    /// 对话框的坐标，量底部在哪用。
    private static let viewport = "conversation"

    private var row: TaskRow? { model.row(id) }
    private var isBot: Bool { id == model.overview?.bot }
    private var timeline: DuoloKit.Timeline { model.opened?.timeline ?? DuoloKit.Timeline() }
    /// 对话里出现过的本机地址，新的在前。
    private var localhostLinks: [String] {
        var links: [String] = []
        for item in timeline.items.reversed() {
            let text: String
            switch item {
            case .user(_, let said), .agent(_, let said): text = said
            default: continue
            }
            for link in LocalhostTarget.find(in: text) where !links.contains(link) { links.append(link) }
        }
        return links
    }

    var body: some View {
        let t = model.t
        VStack(spacing: 0) {
            header
            if let row {
                conversation(row)
                LinkNotice(answering: row.state == .needsYou)
                if let prompt = row.task.prompt, row.state == .needsYou {
                    PromptPanel(task: row.task, prompt: prompt, answering: $answering)
                } else {
                    // 认不出要选什么：有画面时照着画面按键，没有时（旧版电脑）只能去电脑上答。
                    if row.state == .needsYou, let screen = row.task.screen {
                        ScreenPanel(task: row.task, screen: screen)
                    } else if row.state == .needsYou {
                        unreadablePrompt
                    }
                    activity(row)
                    composer(row)
                }
            } else {
                Text(t("error.taskNotFound")).foregroundStyle(Palette.muted).frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .background(Palette.bg)
        .toolbar(.hidden, for: .navigationBar)
        .sheet(isPresented: $showSteps) {
            StepsSheet(task: row?.task, timeline: timeline).environment(model).presentationDetents([.medium, .large])
        }
        .alert(t("confirm.closeTitle", ["title": row.map { model.title($0.task) } ?? ""]), isPresented: $confirmClose) {
            Button(t("confirm.closeAction"), role: .destructive) {
                Task { if await model.submit(.closeTask(task: id)) { dismiss() } }
            }
            Button(t("common.cancel"), role: .cancel) {}
        } message: {
            Text(t("confirm.closeBody", ["branch": row?.task.branch ?? ""]))
        }
        .sheet(isPresented: $pickLocalhost) {
            LocalhostPicker(links: localhostLinks) { target in
                pickLocalhost = false
                localhost = target
            }
            .environment(model).presentationDetents([.medium, .large])
        }
        .fullScreenCover(item: $localhost) { LocalhostView(target: $0).environment(model) }
        .sheet(isPresented: $history) {
            BotHistorySheet { plan in
                history = false
                jumpTo = plan
            }
            .environment(model).presentationDetents([.medium, .large])
        }
        // 对话里的 http://localhost:端口 在应用里经电脑打开，别的链接照常交给系统。
        .environment(\.openURL, OpenURLAction { url in
            guard let target = LocalhostTarget(link: url.absoluteString) else { return .systemAction }
            localhost = target
            return .handled
        })
        .onAppear { model.open(id) }
        // 从首页打开 bot 时顺带要做的：写好输入框、弹出键盘、滚到那份方案。做完再清掉（清掉会取消这个 task）。
        .task(id: isBot ? model.botIntent : nil) {
            guard isBot, let intent = model.botIntent else { return }
            if !intent.draft.isEmpty { draft = intent.draft }
            if let plan = intent.plan { jumpTo = plan }
            if intent.focus {
                // 等推进来的动画走完再弹键盘，不然焦点会丢。
                try? await Task.sleep(for: .milliseconds(450))
                composing = true
            }
            model.botIntent = nil
        }
        #if DEBUG
        // 模拟器里截图走查：打开 bot 时直接弹出需求记录。
        .task { if isBot && DebugLaunch.value("duoloScreen") == "history" { history = true } }
        #endif
        .onDisappear { model.leave(id) }
    }

    private var header: some View {
        let t = model.t
        return HStack(spacing: 4) {
            IconButton(icon: "chevron-left", label: t("mobile.back")) { dismiss() }
            if isBot {
                // Duolo Bot：标志、名字和它现在的状态，右边是需求记录。
                DuoloMark(size: 32)
                VStack(alignment: .leading, spacing: 1) {
                    Text(t("bot.name")).font(.app(16, .semibold)).lineLimit(1)
                    Text(model.botStatus).font(.app(12, relativeTo: .caption)).foregroundStyle(Palette.muted).lineLimit(1)
                }
                .frame(maxWidth: .infinity, alignment: .leading).padding(.leading, 6)
                .accessibilityElement(children: .combine).accessibilityAddTraits(.isHeader)
                IconButton(icon: "clock", label: t("bot.history")) { history = true }
            } else {
                Text(row.map { model.title($0.task) } ?? "").font(.app(16, .semibold)).lineLimit(1).frame(maxWidth: .infinity)
                    .accessibilityAddTraits(.isHeader)
            }
            Menu {
                Button(t("mobile.steps.title")) { showSteps = true }
                Button(t("mobile.localhost.open")) { pickLocalhost = true }
                if let row, row.state != .reviewing, model.overview?.reviewsDisabled != true {
                    Button(t(row.task.review == nil ? "review.start" : "review.rerun")) { Task { await model.submit(.startReview(task: id)) } }
                }
                Button(t("sidebar.copyBranch")) { UIPasteboard.general.string = row?.task.branch }
                Button(t("confirm.closeAction"), role: .destructive) { confirmClose = true }
            } label: {
                Icon("kebab-horizontal").frame(width: 44, height: 44).contentShape(Rectangle())
            }
            .foregroundStyle(Palette.text)
            .accessibilityLabel(t("common.more"))
            .disabled(row == nil)
        }
        .padding(.horizontal, 8).padding(.vertical, 2)
    }

    private func conversation(_ row: TaskRow) -> some View {
        let sent = model.sent(for: id, in: timeline)
        // 最后一段、发出去还没到的、刚送到的变了：在底部时跟着滚下去。
        let tail = [
            timeline.items.count, Int(timeline.items.last?.id ?? 0), model.pending(for: id).count, sent.count,
            isBot ? model.botPlans.count : 0, isBot ? model.botWaiting.count : 0,
        ]
        return GeometryReader { box in
            ScrollViewReader { proxy in
                ScrollView {
                    messages(row, sent: sent, proxy: proxy).frame(minHeight: box.size.height, alignment: .top)
                }
                .coordinateSpace(name: Self.viewport)
                .defaultScrollAnchor(.bottom)
                .scrollDismissesKeyboard(.interactively)
                .onPreferenceChange(BottomEdge.self) { edge in atBottom = edge <= box.size.height + 80 }
                .onChange(of: tail) {
                    if atBottom { withAnimation(.easeOut(duration: 0.2)) { proxy.scrollTo(Self.end, anchor: .bottom) } }
                }
                // 需求记录里点了一份方案：没显示出来的先加载出来，再滚过去。
                .onChange(of: jumpTo) {
                    guard let plan = jumpTo else { return }
                    jumpTo = nil
                    let all = entries
                    if let at = all.firstIndex(where: { $0.id == "plan:\(plan)" }) { shown = max(shown, all.count - at) }
                    DispatchQueue.main.async { withAnimation { proxy.scrollTo("plan:\(plan)", anchor: .center) } }
                }
            }
        }
    }

    /// 只排最近的 `shown` 段，全部真的排出来（不是用到才排）：高度都是准的，停在底部时不会出现一片空白。
    /// 内容不满一屏时从顶部排。
    private func messages(_ row: TaskRow, sent: [AppModel.Echo], proxy: ScrollViewProxy) -> some View {
        let all = entries
        let items = all.suffix(shown)
        // 还没和 bot 说过话：显示它是谁、能做什么。
        let welcome = isBot && !timeline.items.contains { if case .steps = $0 { false } else if case .review = $0 { false } else { true } }
            && model.pending(for: id).isEmpty && sent.isEmpty
        // 最后一份等批准的方案下面给几句常用的改法。
        let quick = model.botPlans.last { $0.status == "proposed" }?.id
        return VStack(alignment: .leading, spacing: 18) {
            if all.count > shown {
                Button(model.t("mobile.earlier")) {
                    let first = items.first?.id
                    shown += Self.page
                    // 加上更早的以后，还停在刚才看的那一段。
                    DispatchQueue.main.async { if let first { proxy.scrollTo(first, anchor: .top) } }
                }
                .font(.app(14, .medium, relativeTo: .subheadline)).foregroundStyle(Palette.greenText)
                .frame(maxWidth: .infinity, minHeight: 44)
            }
            if welcome {
                BotWelcome(send: say) { text in
                    draft = text
                    composing = true
                }
            }
            if timeline.items.isEmpty && !welcome {
                ProgressView().frame(maxWidth: .infinity).padding(40).opacity(row.task.seq > 0 ? 1 : 0)
            }
            ForEach(items) { entry in
                Group {
                    switch entry {
                    case .said(.user(_, let text)): Bubble(text: text)
                    case .said(.agent(_, let text)): MarkdownText(text)
                    case .said(.steps(let steps)): stepsLine(steps)
                    case .said(.review(let seq, let reviewer, let ok, let verdict, let issues, _)):
                        // 最近一次的全文在下面，这里不重复。
                        if seq != expandedReview(row) {
                            ReviewLine(reviewer: reviewer, ok: ok, verdict: verdict, issues: issues)
                        }
                    case .plan(let plan):
                        VStack(alignment: .leading, spacing: 10) {
                            PlanCardView(plan: plan, open: { model.openFromPlan($0) }, revise: {
                                draft = model.t("plan.revisePrefix", ["plan": "\(plan.id)"]) + " "
                                composing = true
                            }, say: say)
                            if plan.id == quick { PlanQuick(plan: plan, say: say) }
                        }
                    }
                }
                .id(entry.id)
            }
            reviewSection(row)
            if isBot {
                ForEach(model.botWaiting) { BotWaitingCard(task: $0) }
            }
            // 已经送到、电脑还没把它记进对话推回来的话：先照样显示，免得发完一闪不见。
            ForEach(sent) { Bubble(text: $0.text) }
            ForEach(model.pending(for: id)) { PendingBubble(item: $0) }
            Color.clear.frame(height: 1).id(Self.end)
                .background(GeometryReader { g in Color.clear.preference(key: BottomEdge.self, value: g.frame(in: .named(Self.viewport)).maxY) })
        }
        .padding(.horizontal, 24).padding(.vertical, 12)
    }

    /// 下面展开了全文的那次审阅。
    private func expandedReview(_ row: TaskRow) -> Int64? {
        guard case .issues = row.state, model.opened?.review != nil else { return nil }
        return timeline.items.last { if case .review = $0 { true } else { false } }?.id
    }

    private func stepsLine(_ steps: [DuoloKit.Timeline.Step]) -> some View {
        let t = model.t
        let n = DuoloKit.Timeline.Counts(steps)
        let parts = [
            n.read > 0 ? t("mobile.steps.read", ["count": "\(n.read)"]) : nil, n.edit > 0 ? t("mobile.steps.edit", ["count": "\(n.edit)"]) : nil,
            n.run > 0 ? t("mobile.steps.run", ["count": "\(n.run)"]) : nil, n.other > 0 ? t("mobile.steps.other", ["count": "\(n.other)"]) : nil,
        ].compactMap { $0 }
        return Button { showSteps = true } label: {
            HStack(spacing: 4) {
                Text(parts.joined(separator: " · ")).font(.app(14, relativeTo: .subheadline)).multilineTextAlignment(.leading)
                Icon("chevron-right", size: 14)
            }
            .foregroundStyle(Palette.muted).frame(minHeight: 44).contentShape(Rectangle())
        }
        .padding(.vertical, -10)
    }

    /// 最近一次审阅的全文，以及交回修改。
    @ViewBuilder private func reviewSection(_ row: TaskRow) -> some View {
        let t = model.t
        if row.state != .reviewing, let review = row.task.review, !review.findings.isEmpty {
            FindingsSection(task: row.task, review: review)
        } else if case .issues = row.state, let output = model.opened?.review {
            let body = ReviewText.body(output)
            VStack(alignment: .leading, spacing: 14) {
                Palette.line.frame(height: 1)
                HStack(spacing: 10) {
                    Icon("issue-opened").foregroundStyle(Palette.bad)
                    Text(t("mobile.review.by", ["agent": row.task.reviewer.name])).font(.app(16, .semibold))
                }
                MarkdownText(body)
                Button(t("review.sendToWriter", ["agent": row.task.writer.name])) {
                    let text = t("review.handoff", ["agent": row.task.reviewer.name]) + "\n\n" + output
                    Task { await model.submit(.sendMessage(task: id, text: text)) }
                }
                .buttonStyle(PrimaryButtonStyle())
                .disabled(!model.pending(for: id).isEmpty)
            }
            .padding(.top, 6)
        }
    }

    private var unreadablePrompt: some View {
        HStack(spacing: 10) {
            StatusBadge(style: StatusStyle(.needsYou, model.t), size: 18)
            Text(model.t("mobile.prompt.unreadable")).font(.app(14, relativeTo: .subheadline)).foregroundStyle(Palette.wait)
            Spacer()
        }
        .padding(.horizontal, 24).padding(.vertical, 6)
    }

    /// 此刻在做什么，右边停止。
    @ViewBuilder private func activity(_ row: TaskRow) -> some View {
        let t = model.t
        if row.group == .active {
            HStack(spacing: 0) {
                Button { showSteps = true } label: {
                    HStack(spacing: 10) {
                        StatusBadge(style: StatusStyle(row.state, t), size: 18)
                        Text(activityText(row)).lineLimit(1)
                        Spacer(minLength: 4)
                        if let since = row.since {
                            TimelineView(.periodic(from: .now, by: 30)) { _ in Text(model.lasting(since: since)).monospacedDigit() }
                        }
                    }
                    .frame(minHeight: 44).contentShape(Rectangle())
                }
                if row.state == .writing {
                    Button { Task { await model.submit(.interrupt(task: id)) } } label: {
                        Icon("square-fill").frame(width: 44, height: 44).contentShape(Rectangle())
                    }
                    .accessibilityLabel(t("mobile.stop"))
                    .disabled(!model.computerOnline)
                }
            }
            .font(.app(14, relativeTo: .subheadline)).foregroundStyle(Palette.muted)
            .padding(.leading, 24).padding(.trailing, 12)
        }
    }

    private func activityText(_ row: TaskRow) -> String {
        let t = model.t
        if row.state == .reviewing { return "\(t("state.reviewing")) · \(row.task.reviewer.name)" }
        guard let step = timeline.activity, !step.target.isEmpty else { return t("mobile.working", ["agent": row.task.writer.name]) }
        return "\(StepsSheet.label(step.kind, t)) \(step.target)"
    }

    /// 对话里的一段：说的话、工具、审阅，或者 bot 的一份方案。
    enum Entry: Identifiable {
        case said(DuoloKit.Timeline.Item)
        case plan(PlanOverview)

        var id: String {
            switch self {
            case .said(let item): "seq:\(item.id)"
            case .plan(let plan): "plan:\(plan.id)"
            }
        }
    }

    /// 对话和方案按时间排在一起：方案在它提出之后的第一段之前。和电脑一样。
    private var entries: [Entry] {
        let plans = isBot ? model.botPlans : []
        var out: [Entry] = []
        var p = 0
        for item in timeline.items {
            let at = timeline.times[item.id] ?? 0
            while p < plans.count && plans[p].createdAt < at {
                out.append(.plan(plans[p]))
                p += 1
            }
            out.append(.said(item))
        }
        out += plans[p...].map(Entry.plan)
        return out
    }

    /// 替你给 bot 发一句话：引导里点的、方案卡上的合并、开 PR。
    private func say(_ text: String) {
        atBottom = true
        Task { await model.submit(.sendMessage(task: id, text: text)) }
    }

    private func composer(_ row: TaskRow) -> some View {
        Composer(text: $draft, focused: $composing, placeholder: isBot ? model.t("bot.placeholder") : model.t("mobile.composer")) { text in
            // 自己发的话一定要看到：回到底部。
            atBottom = true
            Task { await model.submit(.sendMessage(task: id, text: text)) }
        }
        .padding(.horizontal, 16).padding(.top, 4).padding(.bottom, 8)
    }
}

/// 输入框：有字时是发送，没字时按住说话。
struct Composer: View {
    @Environment(AppModel.self) private var model
    @Binding var text: String
    var focused: FocusState<Bool>.Binding
    let placeholder: String
    let send: (String) -> Void

    private var trimmed: String { text.trimmingCharacters(in: .whitespacesAndNewlines) }

    var body: some View {
        let t = model.t
        HStack(alignment: .bottom, spacing: 4) {
            TextField(placeholder, text: $text, axis: .vertical)
                .lineLimit(1...6).focused(focused).font(.app(16)).padding(.vertical, 14).padding(.leading, 20)
            if trimmed.isEmpty {
                VoiceButton { said, edit in
                    if edit {
                        text = said
                        focused.wrappedValue = true
                    } else {
                        send(said)
                    }
                }
                .frame(width: 44, height: 52)
            } else {
                Button {
                    send(trimmed)
                    text = ""
                } label: {
                    Icon("arrow-up").foregroundStyle(Palette.onGreen).frame(width: 36, height: 36).background(Palette.green, in: .circle)
                        .frame(width: 44, height: 52)
                }
                .accessibilityLabel(t("mobile.send"))
            }
        }
        .padding(.trailing, 4)
        .background(Palette.raised, in: .rect(cornerRadius: 26))
    }
}

struct Bubble: View {
    let text: String

    var body: some View {
        Text(text).textSelection(.enabled).padding(.horizontal, 16).padding(.vertical, 10)
            .background(Palette.bubble, in: .rect(cornerRadius: 20))
            .frame(maxWidth: .infinity, alignment: .trailing).padding(.leading, 48)
    }
}

/// 还没送到、或没成功的话。
/// 对话最底下那一点在对话框里的位置，用来判断是不是停在底部。
private struct BottomEdge: PreferenceKey {
    static let defaultValue: CGFloat = 0
    static func reduce(value: inout CGFloat, nextValue: () -> CGFloat) { value = nextValue() }
}

struct PendingBubble: View {
    @Environment(AppModel.self) private var model
    let item: OutboxItem

    var body: some View {
        let t = model.t
        let failed = item.state == .failed
        VStack(alignment: .trailing, spacing: 6) {
            if case .sendMessage(_, let text) = item.command {
                Text(text).foregroundStyle(Palette.muted).padding(.horizontal, 16).padding(.vertical, 10)
                    .overlay(RoundedRectangle(cornerRadius: 20).stroke(failed ? Palette.bad : Palette.dim, style: .init(lineWidth: 1, dash: [4, 3])))
            }
            Text(failed ? "\(t("mobile.notDelivered")) · \(t.error(item.error ?? "internal"))" : t("mobile.pending"))
                .font(.app(13, relativeTo: .footnote)).foregroundStyle(failed ? Palette.bad : Palette.muted).multilineTextAlignment(.trailing)
            if failed {
                HStack(spacing: 16) {
                    Button(t("common.cancel")) { model.discard(item) }
                    Button(t("mobile.retry")) { model.retry(item) }
                }
                .font(.app(14, .medium, relativeTo: .subheadline)).frame(minHeight: 44)
            }
        }
        .frame(maxWidth: .infinity, alignment: .trailing).padding(.leading, 48)
    }
}

struct ReviewLine: View {
    @Environment(AppModel.self) private var model
    let reviewer: String
    let ok: Bool
    let verdict: String
    let issues: Int

    var body: some View {
        let state: TaskRow.State = !ok ? .reviewFailed : verdict == "issues" ? .issues(issues) : verdict == "pass" ? .passed : .reviewed
        let style = StatusStyle(state, model.t)
        let name = model.overview?.agents.first { $0.kind == reviewer }?.name ?? reviewer.capitalized
        HStack(spacing: 8) {
            StatusBadge(style: style, size: 16).accessibilityHidden(true)
            Text("\(name) · \(style.label)")
        }
        .font(.app(14, .medium, relativeTo: .subheadline)).foregroundStyle(style.color)
        .accessibilityElement(children: .combine)
    }
}

/// Agent 在等你选：选项代替输入框，来自 Agent，原样显示。
/// 首页右滑回答：上面是任务名，下面和任务页底部一样的回答面板；答完（不再等你）就收起。
struct AnswerSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    let id: Int64
    @State private var answering = false

    var body: some View {
        Group {
            if let row = model.row(id), row.state == .needsYou, let prompt = row.task.prompt {
                VStack(alignment: .leading, spacing: 0) {
                    Text(model.title(row.task)).font(.app(17, .semibold)).lineLimit(2)
                        .padding(.horizontal, 20).padding(.top, 24)
                    LinkNotice(answering: true)
                    PromptPanel(task: row.task, prompt: prompt, answering: $answering)
                    Spacer(minLength: 0)
                }
            } else {
                Color.clear.onAppear { dismiss() }
            }
        }
        .presentationDetents([.medium, .large])
        .presentationBackground(Palette.raised)
    }
}

struct PromptPanel: View {
    @Environment(AppModel.self) private var model
    let task: TaskOverview
    let prompt: PromptOverview
    @Binding var answering: Bool

    var body: some View {
        let t = model.t
        VStack(alignment: .leading, spacing: 16) {
            HStack(spacing: 10) {
                StatusBadge(style: StatusStyle(.needsYou, t), size: 18)
                Text(t("mobile.prompt.title", ["agent": task.writer.name])).font(.app(14, .medium, relativeTo: .subheadline))
                    .foregroundStyle(Palette.wait)
            }
            VStack(alignment: .leading, spacing: 6) {
                if !prompt.detail.isEmpty {
                    ScrollView {
                        Text(prompt.detail).font(.code(15)).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading)
                    }
                    .frame(maxHeight: 180).fixedSize(horizontal: false, vertical: true)
                }
                Text(prompt.question).font(.app(prompt.detail.isEmpty ? 16 : 14)).foregroundStyle(prompt.detail.isEmpty ? Palette.text : Palette.muted)
            }
            VStack(spacing: 8) {
                ForEach(Array(prompt.options.enumerated()), id: \.offset) { i, option in
                    if i == 0 {
                        Button(option) { answer(i) }.buttonStyle(PrimaryButtonStyle())
                    } else {
                        Button(option) { answer(i) }.buttonStyle(SecondaryButtonStyle())
                    }
                }
            }
            .disabled(answering || !model.computerOnline)
        }
        .padding(.horizontal, 20).padding(.top, 20).padding(.bottom, 12)
        .background(Palette.raised, in: UnevenRoundedRectangle(topLeadingRadius: 24, topTrailingRadius: 24))
        .background(Palette.raised.ignoresSafeArea(edges: .bottom).padding(.top, 40))
    }

    private func answer(_ option: Int) {
        answering = true
        Task {
            await model.submit(.answer(task: task.id, option: option, prompt: prompt.seq))
            answering = false
        }
    }
}

/// 电脑认不出 Agent 要用户选什么：显示终端底部的画面，照着按键回答（数字是画面上出现的选项编号）。
/// 按的时候带上看到的画面，电脑上的已经变了就不按。
struct ScreenPanel: View {
    @Environment(AppModel.self) private var model
    let task: TaskOverview
    let screen: String
    @State private var pressing = false

    var body: some View {
        let t = model.t
        VStack(alignment: .leading, spacing: 12) {
            HStack(spacing: 10) {
                StatusBadge(style: StatusStyle(.needsYou, t), size: 18)
                Text(t("mobile.screen.title", ["agent": task.writer.name])).font(.app(14, .medium, relativeTo: .subheadline))
                    .foregroundStyle(Palette.wait)
            }
            ScrollView([.horizontal, .vertical]) {
                Text(screen).font(.code(12)).fixedSize().textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading)
            }
            .defaultScrollAnchor(.bottomLeading)
            .frame(maxHeight: 220).fixedSize(horizontal: false, vertical: true)
            .padding(10).background(Palette.bg, in: .rect(cornerRadius: 12))
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 8) {
                    ForEach(ScreenPanel.numbers(in: screen), id: \.self) { n in key(n, label: n, name: n) }
                    key("up", label: "↑", name: t("mobile.key.up"))
                    key("down", label: "↓", name: t("mobile.key.down"))
                    key("enter", label: "⏎", name: t("mobile.key.enter"))
                    key("esc", label: "Esc", name: t("mobile.key.esc"))
                }
            }
            .disabled(pressing || !model.computerOnline)
        }
        .padding(.horizontal, 20).padding(.top, 16).padding(.bottom, 8)
    }

    private func key(_ key: String, label: String, name: String) -> some View {
        Button {
            pressing = true
            Task {
                await model.submit(.pressKeys(task: task.id, keys: [key], screen: screen))
                pressing = false
            }
        } label: {
            Text(label).font(.code(16)).foregroundStyle(Palette.text).padding(.horizontal, 12)
                .frame(minWidth: 44, minHeight: 44).background(Palette.button, in: .rect(cornerRadius: 10))
        }
        .accessibilityLabel(name)
    }

    /// 画面上像选项编号的数字（行首的 `1.`、`❯ 2)` 这类），按顺序，最多 9 个。
    static func numbers(in screen: String) -> [String] {
        var found: [String] = []
        for line in screen.split(separator: "\n") {
            let rest = line.drop { " ❯>›│┃".contains($0) }
            guard let first = rest.first, first.isNumber, first != "0", let digit = first.wholeNumberValue, digit < 10 else { continue }
            let after = rest.dropFirst().first
            if after == "." || after == ")" || after == " ", !found.contains("\(digit)") { found.append("\(digit)") }
        }
        return found.sorted()
    }
}

struct StepsSheet: View {
    @Environment(AppModel.self) private var model
    let task: TaskOverview?
    let timeline: DuoloKit.Timeline

    static func label(_ kind: DuoloKit.Timeline.StepKind, _ t: Localizer) -> String {
        switch kind {
        case .read: t("mobile.step.read")
        case .edit: t("mobile.step.edit")
        case .run: t("mobile.step.run")
        case .search: t("mobile.step.search")
        case .other: t("mobile.step.other")
        }
    }

    var body: some View {
        let t = model.t
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 0) {
                Text(t("mobile.steps.title")).font(.app(18, .semibold)).accessibilityAddTraits(.isHeader).padding(.bottom, 16)
                if let diff = timeline.diff ?? task?.diff {
                    HStack(spacing: 8) {
                        Text(t("mobile.steps.files", ["count": "\(diff.files)"]))
                        Text("+\(diff.insertions)").foregroundStyle(Palette.greenText)
                        Text("−\(diff.deletions)").foregroundStyle(Palette.bad)
                    }
                    .monospacedDigit()
                }
                if let branch = task?.branch, !branch.isEmpty {
                    Text(branch).font(.code(13)).foregroundStyle(Palette.muted).textSelection(.enabled).padding(.top, 4)
                }
                Spacer().frame(height: 12)
                ForEach(timeline.steps, id: \.seq) { step in
                    HStack(alignment: .firstTextBaseline, spacing: 12) {
                        Text(Self.label(step.kind, t)).foregroundStyle(Palette.muted).frame(width: 64, alignment: .leading).lineLimit(1)
                            .minimumScaleFactor(0.7)
                        Text(step.target.isEmpty || step.target.hasPrefix("***") ? step.tool : step.target).font(.code(14)).lineLimit(2)
                        Spacer(minLength: 0)
                    }
                    .font(.app(14, relativeTo: .subheadline)).frame(minHeight: 40)
                    .accessibilityElement(children: .combine)
                }
            }
            .padding(24)
        }
        .background(Palette.bg)
        .foregroundStyle(Palette.text)
    }
}

enum ReviewText {
    /// 审阅全文去掉第一行的判断标记（`[ISSUES 2] …`）。
    static func body(_ output: String) -> String {
        let text = output.trimmingCharacters(in: .whitespacesAndNewlines)
        guard text.hasPrefix("["), let end = text.firstIndex(of: "]") else { return text }
        return text[text.index(after: end)...].trimmingCharacters(in: .whitespacesAndNewlines)
    }
}

/// Agent 的话：段落、标题、列表、代码块、表格（分块见 [`MarkdownBlocks`]）。只做常见的格式，其余原样显示。
struct MarkdownText: View {
    private let blocks: [MarkdownBlock]

    init(_ markdown: String) {
        blocks = MarkdownBlocks.parse(markdown)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            ForEach(Array(blocks.enumerated()), id: \.offset) { _, block in
                switch block {
                case .paragraph(let text): Text(Self.inline(text)).lineSpacing(4)
                case .heading(let text): Text(Self.inline(text)).font(.app(16, .semibold))
                case .item(let text, let marker):
                    HStack(alignment: .firstTextBaseline, spacing: 8) {
                        Text(marker).foregroundStyle(Palette.muted)
                        Text(Self.inline(text)).lineSpacing(4)
                    }
                case .code(let text):
                    ScrollView(.horizontal, showsIndicators: false) { Text(Self.linked(AttributedString(text))).font(.code(13)).padding(12) }
                        .background(Palette.raised, in: .rect(cornerRadius: 10))
                case .table(let table): tableView(table)
                }
            }
        }
        .textSelection(.enabled)
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private static func inline(_ text: String) -> AttributedString {
        linked((try? AttributedString(markdown: text, options: .init(interpretedSyntax: .inlineOnlyPreservingWhitespace))) ?? AttributedString(text))
    }

    /// 没写成链接的本机地址（`http://localhost:3000`）也能点，点了在应用里打开。
    private static func linked(_ text: AttributedString) -> AttributedString {
        var text = text
        let plain = String(text.characters)
        for range in LocalhostTarget.ranges(in: plain) {
            let start = text.index(text.startIndex, offsetByCharacters: plain.distance(from: plain.startIndex, to: range.lowerBound))
            let end = text.index(start, offsetByCharacters: plain.distance(from: range.lowerBound, to: range.upperBound))
            if text[start..<end].link == nil { text[start..<end].link = URL(string: String(plain[range])) }
        }
        return text
    }

    /// 表格：宽了可以横着滑；格子之间 1pt 的缝露出底下的线色，当作表格线。
    private func tableView(_ table: MarkdownTable) -> some View {
        ScrollView(.horizontal, showsIndicators: false) {
            TableLayout(columns: table.header.count) {
                ForEach(Array(table.header.enumerated()), id: \.offset) { column, text in
                    cell(text, table.alignments[column], header: true)
                }
                ForEach(Array(table.rows.enumerated()), id: \.offset) { _, row in
                    ForEach(Array(row.enumerated()), id: \.offset) { column, text in
                        cell(text, table.alignments[column], header: false)
                    }
                }
            }
            .padding(1)
            .background(Palette.line)
            .clipShape(.rect(cornerRadius: 8))
        }
    }

    private func cell(_ text: String, _ alignment: MarkdownTable.Alignment, header: Bool) -> some View {
        let (frame, line): (Alignment, TextAlignment) = switch alignment {
        case .center: (.top, .center)
        case .right: (.topTrailing, .trailing)
        case .none, .left: (.topLeading, .leading)
        }
        return Text(Self.inline(text))
            .fontWeight(header ? .semibold : nil)
            .multilineTextAlignment(line)
            .padding(.horizontal, 10)
            .padding(.vertical, 6)
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: frame)
            .background(header ? Palette.raised : Palette.bg)
    }

}

/// 表格的格子按行依次排：每列和这一列最宽的格子一样宽（最宽 240pt，再长折行），每行和这一行最高的格子一样高。
private struct TableLayout: Layout {
    let columns: Int
    var spacing: CGFloat = 1
    var maxColumn: CGFloat = 240

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let (widths, heights) = grid(subviews)
        return CGSize(width: total(widths), height: total(heights))
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        let (widths, heights) = grid(subviews)
        var y = bounds.minY
        for (row, height) in heights.enumerated() {
            var x = bounds.minX
            for (column, width) in widths.enumerated() {
                let index = row * columns + column
                if index < subviews.count {
                    subviews[index].place(at: CGPoint(x: x, y: y), proposal: ProposedViewSize(width: width, height: height))
                }
                x += width + spacing
            }
            y += height + spacing
        }
    }

    private func grid(_ subviews: Subviews) -> (widths: [CGFloat], heights: [CGFloat]) {
        guard columns > 0 else { return ([], []) }
        var widths = Array(repeating: CGFloat(0), count: columns)
        for (index, cell) in subviews.enumerated() {
            widths[index % columns] = max(widths[index % columns], min(cell.sizeThatFits(.unspecified).width.rounded(.up), maxColumn))
        }
        var heights = Array(repeating: CGFloat(0), count: (subviews.count + columns - 1) / columns)
        for (index, cell) in subviews.enumerated() {
            let height = cell.sizeThatFits(ProposedViewSize(width: widths[index % columns], height: nil)).height
            heights[index / columns] = max(heights[index / columns], height.rounded(.up))
        }
        return (widths, heights)
    }

    private func total(_ sizes: [CGFloat]) -> CGFloat {
        sizes.reduce(0, +) + spacing * CGFloat(max(0, sizes.count - 1))
    }
}
