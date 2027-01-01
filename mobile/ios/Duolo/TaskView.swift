import DuoloKit
import SwiftUI

struct TaskView: View {
    /// Duolo Bot's chat as the home screen (`HomeView`): opening a task and the task list.
    struct Home {
        let open: (Int64) -> Void
        let tasks: () -> Void
    }

    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    let id: Int64
    var home: Home? = nil
    /// Back leads somewhere: not for a task picked from the sidebar beside it (`HomeView`).
    var back = true

    @State private var draft = ""
    /// Images going with the next message.
    @State private var draftImages: [MessageImage] = []
    @State private var showSteps = false
    @State private var confirmClose = false
    @State private var reviewing = false
    /// The review on its own page (`ReviewPage`).
    @State private var reviewPage = false
    /// The folded notices opened to read (by their first seq).
    @State private var openNotices: Set<Int64> = []
    @State private var handingOff = false
    @State private var showChanges = false
    /// The task as it was when stopping its review was asked about: a stop confirmed later still names that run.
    @State private var stopReview: TaskOverview?
    @State private var answering = false
    @State private var pickLocalhost = false
    @State private var localhost: LocalhostTarget?
    @State private var terminalOpen = false
    @FocusState private var composing: Bool
    /// 显示最近多少段对话，更早的点了再加（见 `messages`）。
    @State private var shown = TaskView.page
    /// 正停在对话底部：有新内容时跟着滚到底；往上翻着看的时候不动。
    @State private var atBottom = true
    /// Right at the end, not just near it: only then is there no reading spot to keep (as on Android).
    @State private var atEnd = true
    /// Where this conversation was read up to when it was last left (`AppModel.readingAt`), until it's shown again.
    @State private var restoreTo: AppModel.ReadingAt?
    /// The computer the task was opened on.
    @State private var computer: String?
    /// Counts the times the page was shown, to go back to `restoreTo` each time.
    @State private var appearances = 0
    /// The line at the top of the screen, kept as it changes (not drawn, so not observed).
    @State private var topLine = TopLine()
    /// Duolo Bot: what waits for you (and which item to open first), and the apps button by its input.
    /// Duolo Bot's earlier conversations, shown when asked for (`Timeline.earlier`).
    @State private var showEarlier = false
    /// The tasks at work (`CrewSheet`), and what to do once it has gone.
    @State private var crewOpen = false
    @State private var afterCrew: (() -> Void)?
    @State private var pendingOpen = false
    @State private var pendingStart: String?
    @State private var moreOpen = false
    /// A task's panel behind the apps button, and what to open once it has gone (one sheet can't open while another closes).
    @State private var panelOpen = false
    @State private var afterPanel: TaskPanelPick?
    /// Delivering the changes: asked to confirm (a pull request or a merge), and under way.
    @State private var deliverAsk: TaskPanelPick?
    @State private var delivering: TaskPanelPick?
    /// Done: the pull request's address, or what the merge did.
    @State private var prOpened: String?
    @State private var mergedText: String?
    /// The base moved on: a merge commit is asked for (the error names the base), pushing too or not.
    @State private var mergeCommitAsk: MergeCommitAsk?

    /// 一次多显示多少段对话。
    private static let page = 60
    /// How long a task the phone doesn't know yet shows as loading before it's said to be gone.
    private static let rowWait: Duration = .seconds(10)
    /// 对话最底下的位置。
    private static let end = "end"
    /// 对话框的坐标，量底部在哪用。
    private static let viewport = "conversation"

    /// The task stayed unknown for `rowWait`: it's gone (or the computer can't say).
    @State private var rowGivenUp = false
    private var row: TaskRow? { model.row(id) }
    private var isBot: Bool { id == model.overview?.bot }
    /// This task's conversation; empty until it's opened (the one opened before may still be another task's for a moment).
    private var timeline: DuoloKit.Timeline { model.opened(id)?.timeline ?? DuoloKit.Timeline() }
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

    // The Select Text sheet hangs here, not on the message: a message can leave the shown window while it is open.
    var body: some View { screen.hostsSelectText() }

    @ViewBuilder private var screen: some View {
        let t = model.t
        VStack(spacing: 0) {
            if isBot, let home {
                homeHeader(home)
            } else {
                header
            }
            if let row {
                if welcome { intro } else { conversation(row) }
                Group {
                    LinkNotice(answering: row.state == .needsYou)
                    if let prompt = row.task.prompt, row.state == .needsYou {
                        PromptPanel(task: row.task, prompt: prompt, answering: $answering).id(prompt.seq)
                    } else {
                        // What it asks can't be made out: press keys by its screen, or, without one (an older computer), answer
                        // on the computer.
                        if row.state == .needsYou, let screen = row.task.screen {
                            ScreenPanel(task: row.task, screen: screen)
                        } else if row.state == .needsYou {
                            unreadablePrompt
                        }
                        activity(row)
                        composer(row)
                    }
                }
                .readable()
            } else if !rowGivenUp && (model.link == .connecting || model.link == .connected(computerOnline: true)) {
                // Opened from a notification before the computer's overview came (a task new since the app last ran):
                // loading, not gone.
                ProgressView().frame(maxWidth: .infinity, maxHeight: .infinity)
            } else {
                Text(t("error.taskNotFound")).foregroundStyle(Palette.muted).frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .background(Palette.bg)
        .toolbar(.hidden, for: .navigationBar)
        .swipeDownHidesKeyboard(active: home == nil ? nil : false)
        .background { if home == nil { Color.clear.enablesInteractivePop(back) } }
        .sheet(isPresented: $showChanges) {
            if let task = row?.task { ChangesSheet(task: task).environment(model).presentationDetents([.large]) }
        }
        .sheet(isPresented: $showSteps) {
            StepsSheet(task: row?.task, timeline: timeline).showsProblems().environment(model).presentationDetents([.medium, .large])
        }
        .alert(t("confirm.closeTitle", ["title": row.map { model.title($0.task) } ?? ""]), isPresented: $confirmClose) {
            Button(t("confirm.closeAction"), role: .destructive) {
                Task { if await model.submit(.closeTask(task: id)) { dismiss() } }
            }
            Button(t("common.cancel"), role: .cancel) {}
        } message: {
            Text(t("confirm.closeBody", ["branch": row?.task.branch ?? ""]))
        }
        .sheet(isPresented: $reviewing) {
            if let row { ReviewSheet(task: row.task).hostsSelectText().showsProblems().environment(model).presentationDetents([.medium]) }
        }
        .sheet(isPresented: $reviewPage) { ReviewPage(id: id).hostsSelectText().showsProblems().environment(model) }
        .onChange(of: model.reviewIntent, initial: true) { _, next in
            guard next == id else { return }
            model.reviewIntent = nil
            // After the sheet it came from has gone: one sheet can't open while another is closing.
            Task {
                try? await Task.sleep(for: .milliseconds(500))
                reviewPage = true
            }
        }
        .sheet(isPresented: $handingOff) {
            if let row {
                HandoffSheet(task: row.task, agents: model.overview?.agents(for: row.task) ?? []).showsProblems().environment(model).presentationDetents([.large])
            }
        }
        .alert(
            t("mobile.review.stopTitle"), isPresented: Binding(get: { stopReview != nil }, set: { if !$0 { stopReview = nil } }),
            presenting: stopReview
        ) { seen in
            Button(t("review.stop"), role: .destructive) { Task { await model.cancelReview(seen) } }
            Button(t("common.cancel"), role: .cancel) {}
        } message: { _ in
            Text(stopReviewMessage)
        }
        .sheet(isPresented: $pickLocalhost) {
            LocalhostPicker(links: localhostLinks) { target in
                pickLocalhost = false
                localhost = target
            }
            .showsProblems()
            .environment(model).presentationDetents([.medium, .large])
        }
        .fullScreenCover(item: $localhost) { LocalhostView(target: $0).showsProblems().environment(model) }
        .fullScreenCover(isPresented: $terminalOpen) {
            TerminalView(task: id, title: row.map { model.title($0.task) } ?? "").showsProblems().environment(model)
        }
        .sheet(isPresented: $pendingOpen) {
            PendingSheet(start: pendingStart) { text in
                draft = text
                composing = true
            }
            .showsProblems()
            .environment(model).presentationDetents([.large])
        }
        .sheet(isPresented: $panelOpen, onDismiss: {
            switch afterPanel {
            case .handoff: handingOff = true
            case .terminal: terminalOpen = true
            case .changes: showChanges = true
            case .pullRequest, .merge: deliverAsk = afterPanel
            case nil: break
            }
            afterPanel = nil
        }) {
            if let row {
                TaskPanelSheet(task: row.task, changes: changesAvailability(row.task), images: model.takesImages(row.task) ? $draftImages : nil) {
                    afterPanel = $0
                }
                .showsProblems().environment(model).presentationDetents([.medium, .large])
            }
        }
        .sheet(isPresented: $moreOpen) {
            BotMoreSheet(images: model.takesImages(row?.task) ? $draftImages : nil) { entry in
                if entry.send {
                    say(entry.say)
                } else {
                    draft = entry.say
                    composing = true
                }
            }
            .showsProblems().environment(model).presentationDetents([.medium, .large])
        }
        .modifier(DeliverDialogs(
            task: row?.task, ask: $deliverAsk, prOpened: $prOpened, mergedText: $mergedText, mergeCommitAsk: $mergeCommitAsk,
            openPr: openPr, merge: merge))
        // Links in the conversation to http://localhost:<port> open through the computer, inside the app; others as usual.
        .environment(\.openURL, OpenURLAction { url in
            guard let target = LocalhostTarget(link: url.absoluteString) else { return .systemAction }
            localhost = target
            return .handled
        })
        .onAppear {
            // Also a page that stayed (Duolo Bot's, under a task): its conversation is read again, from empty.
            restoreTo = model.readingAt(id)
            if draft.isEmpty && draftImages.isEmpty {
                let kept = model.draft(id)
                draft = kept.text
                draftImages = kept.images
            }
            model.open(id)
            computer = model.current?.id
            appearances += 1
        }
        .task(id: row == nil) {
            guard row == nil else { return }
            try? await Task.sleep(for: Self.rowWait)
            if !Task.isCancelled { rowGivenUp = true }
        }
        // 从首页打开 bot 时顺带要做的：写好输入框、弹出键盘、打开那件待你确认的事。做完再清掉（清掉会取消这个 task）。
        .task(id: isBot ? model.botIntent : nil) {
            guard isBot, let intent = model.botIntent else { return }
            if !intent.draft.isEmpty { draft = intent.draft }
            if !intent.say.isEmpty { say(intent.say) }
            if let key = intent.pending {
                let pending = model.botPending
                pendingStart = key != AppModel.BotIntent.anyPending ? key : pending.count == 1 ? pending[0].id : nil
                pendingOpen = true
            }
            if intent.focus {
                // 等推进来的动画走完再弹键盘，不然焦点会丢。
                try? await Task.sleep(for: .milliseconds(450))
                composing = true
            }
            model.botIntent = nil
        }
        #if DEBUG
        // 模拟器里截图走查：打开 bot 时直接弹出待你确认、或者 + 里的内容。
        .task {
            if isBot && DebugLaunch.value("duoloScreen") == "pending" { pendingOpen = true }
            if isBot && DebugLaunch.value("duoloScreen") == "more" { moreOpen = true }
            if isBot && DebugLaunch.value("duoloScreen") == "crew" { crewOpen = true }
            if !isBot && DebugLaunch.value("duoloScreen") == "handoff" { handingOff = true }
            if !isBot && DebugLaunch.value("duoloScreen") == "changes" { showChanges = true }
            if !isBot && DebugLaunch.value("duoloScreen") == "terminal" { terminalOpen = true }
            if !isBot && DebugLaunch.value("duoloScreen") == "panel" { panelOpen = true }
            if !isBot && DebugLaunch.value("duoloScreen") == "review" { reviewPage = true }
            if !isBot, let file = DebugLaunch.value("duoloImage"), let data = FileManager.default.contents(atPath: file),
                let image = await model.addImage(data)
            {
                draftImages = [image]
                if DebugLaunch.value("duoloScreen") == "sendImage" {
                    draftImages = []
                    await model.submit(.sendMessage(task: id, text: "Why is this red?", images: [image]))
                }
            }
        }
        #endif
        .onChange(of: draft) { model.keepDraft(id, .init(text: draft, images: draftImages)) }
        .onChange(of: draftImages) { model.keepDraft(id, .init(text: draft, images: draftImages)) }
        .onDisappear { model.leave(id, on: computer) }
    }

    private var header: some View {
        let t = model.t
        return HStack(spacing: 4) {
            if back {
                IconButton(icon: "chevron-left", label: t("mobile.back")) { dismiss() }
            } else {
                // Keeps the title in the middle while the sidebar is shown.
                Color.clear.frame(width: 44, height: 44).overlay { ShowSidebarButton() }
            }
            Text(row.map { model.title($0.task) } ?? "").font(.app(16, .semibold)).lineLimit(1).frame(maxWidth: .infinity)
                .accessibilityAddTraits(.isHeader)
            if let row, !isBot { ReviewMark(row: row) { reviewPage = true } }
            Menu {
                Button(t("mobile.steps.title")) { showSteps = true }
                Button(t("mobile.localhost.open")) { pickLocalhost = true }
                if let row, !row.task.inPlace, row.task.reviewingSince == nil, model.overview?.reviewsDisabled != true {
                    Button(t(ReviewSheet.title(row.task))) { reviewing = true }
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
        .clearsWindowControls()
    }

    private func conversation(_ row: TaskRow) -> some View {
        let sent = model.sent(for: id, in: timeline)
        // 最后一段、发出去还没到的、刚送到的变了：在底部时跟着滚下去。
        let tail = [
            timeline.items.count, Int(timeline.items.last?.id ?? 0), model.pending(for: id).count, sent.count,
        ]
        return GeometryReader { box in
            ScrollViewReader { proxy in
                ScrollView {
                    messages(row, sent: sent, proxy: proxy, viewport: box.size.height).frame(minHeight: box.size.height, alignment: .top)
                }
                .coordinateSpace(name: Self.viewport)
                .defaultScrollAnchor(.bottom)
                .scrollDismissesKeyboard(.interactively)
                // A tap on the conversation puts the keyboard away (on the home screen, the tab bar comes back with it).
                .simultaneousGesture(TapGesture().onEnded { composing = false })
                .modifier(FollowsBottom(atBottom: $atBottom, atEnd: $atEnd, height: box.size.height))
                .onChange(of: tail) {
                    if atBottom && restoreTo == nil { withAnimation(.easeOut(duration: 0.2)) { proxy.scrollTo(Self.end, anchor: .bottom) } }
                }
                .onChange(of: entries.isEmpty, initial: true) { restore(proxy) }
                .onChange(of: appearances) { restore(proxy) }
                .onChange(of: atEnd) {
                    // Not while it's empty (left for another task): that isn't reading to the end.
                    if atEnd && restoreTo == nil && !entries.isEmpty { model.keepReadingAt(id, nil) } else { keepReadingAt() }
                }
            }
        }
    }

    /// Back to where it was read up to, once its lines are read: shows back to that line if it's further up than the lines
    /// shown. Gone from the conversation: the latest, as usual.
    private func restore(_ proxy: ScrollViewProxy) {
        let all = entries
        guard let at = restoreTo, !all.isEmpty else { return }
        guard let index = all.firstIndex(where: { $0.id == at.entry }) else {
            // Gone from the conversation: the latest, which following skipped while it waited.
            restoreTo = nil
            DispatchQueue.main.async { proxy.scrollTo(Self.end, anchor: .bottom) }
            return
        }
        shown = max(shown, all.count - index)
        // Once the lines added are laid out, as with the earlier ones.
        DispatchQueue.main.async {
            // Its point at `y` meets the screen's point at `y`: the one that puts its top `offset` above the screen's.
            let span = at.viewport - at.height
            proxy.scrollTo(at.entry, anchor: abs(span) < 1 ? .top : UnitPoint(x: 0.5, y: at.offset / span))
            restoreTo = nil
        }
    }

    /// Keeps the line at the top as where it's read up to: while reading further up, with its lines there.
    private func keepReadingAt() {
        guard !atEnd, restoreTo == nil, !entries.isEmpty, let line = topLine.entry else { return }
        model.keepReadingAt(id, .init(entry: line, offset: topLine.offset, height: topLine.height, viewport: topLine.viewport, shown: shown))
    }

    /// What you said must show: back to the bottom, not to where it was read up to.
    private func backToEnd() {
        atBottom = true
        atEnd = true
        restoreTo = nil
        model.keepReadingAt(id, nil)
    }

    /// 只排最近的 `shown` 段，全部真的排出来（不是用到才排）：高度都是准的，停在底部时不会出现一片空白。
    /// 内容不满一屏时从顶部排。
    private func messages(_ row: TaskRow, sent: [AppModel.Echo], proxy: ScrollViewProxy, viewport: CGFloat) -> some View {
        let all = entries
        let items = all.suffix(shown)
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
            if isBot && !showEarlier && !timeline.earlier.isEmpty && all.count <= shown {
                Button(model.t("bot.earlierConversations")) { showEarlier = true }
                    .font(.app(14, .medium, relativeTo: .subheadline)).foregroundStyle(Palette.muted)
                    .frame(maxWidth: .infinity, minHeight: 44)
            }
            if row.task.repliesUnseen && all.count <= shown { repliesUnseenLine(row) }
            if timeline.items.isEmpty && !showEarlier && !row.task.repliesUnseen {
                NoConversation(row: row, stored: model.opened(id)?.live.last ?? 0, sending: !row.task.unread.isEmpty || !sent.isEmpty || !model.pending(for: id).isEmpty)
            }
            ForEach(items) { entry in
                Group {
                    switch entry {
                    case .said(.user(let seq, let text)): Bubble(text: text, images: timeline.images[seq] ?? [])
                    // Duolo Bot's options line is dropped: its question waits above the input.
                    case .said(.agent(_, let text)): MarkdownText(isBot ? BotAsk.shown(text) : text)
                    case .said(.steps(let steps)): stepsLine(steps)
                    case .said(.review(_, let reviewer, let ok, let verdict, let issues, _)):
                        // One line per round; the review itself is on its own page.
                        Button { reviewPage = true } label: {
                            ReviewLine(reviewer: reviewer, ok: ok, verdict: verdict, issues: issues).contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                    case .said(.fresh(_, let tokens, let window, let current)):
                        FreshSessionLine(tokens: tokens, window: window, resume: current ? { resumeEarlierSession() } : nil)
                    case .said(.account(let seq, let note, let resetsAt)):
                        // Buttons only while the task still waits on it (its waiting key), and the computer knows how.
                        let waits = row.task.waiting.contains(note == "failed" ? "restart-\(seq)" : "quota-\(seq)")
                        let tryNow = waits && model.availability(Feature.restartAgent, task: row.task).isAvailable
                        let others = waits && note.hasPrefix("waiting") && row.task.accountPinned
                            && model.availability(Feature.taskAccount, task: row.task).isAvailable
                        AccountLine(
                            note: note, resetsAt: resetsAt,
                            tryNow: tryNow ? { Task { await model.submit(.restartAgent(task: id)) } } : nil,
                            useOthers: others ? { Task { await model.submit(.setTaskAccount(task: id, account: nil, restart: true)) } } : nil)
                    case .said(.notices(let group)): noticesLine(group)
                    case .said(.error(_, let text)): AgentErrorLine(agent: row.task.writer.name, text: text)
                    // Only inside a group.
                    case .said(.notice): EmptyView()
                    }
                }
                .id(entry.id)
                // The line at the top of the screen is where it's read up to, kept for opening it again.
                // Only the line at the top changes it as it scrolls; the others stay nil.
                .onGeometryChange(for: CGRect?.self) { g in
                    let frame = g.frame(in: .named(Self.viewport))
                    return frame.minY <= 0 && frame.maxY > 0 ? frame.integral : nil
                } action: { frame in
                    guard let frame else { return }
                    topLine.entry = entry.id
                    topLine.offset = frame.minY
                    topLine.height = frame.height
                    topLine.viewport = viewport
                    keepReadingAt()
                }
            }
            // Delivered, not in the conversation yet: shown anyway, so it doesn't flash away once sent.
            ForEach(row.task.unread) { UnreadBubble(message: $0, task: row.task) }
            ForEach(sent) { EchoBubble(echo: $0, agent: row.task.writer.name, asks: row.task.status == "needs_input") }
            ForEach(model.pending(for: id)) { PendingBubble(item: $0) }
            Color.clear.frame(height: 1).id(Self.end)
                .background {
                    if #unavailable(iOS 18) {
                        GeometryReader { g in Color.clear.preference(key: BottomEdge.self, value: g.frame(in: .named(Self.viewport)).maxY) }
                    }
                }
        }
        .padding(.horizontal, 24).padding(.vertical, 12)
        .readable()
    }

    /// The line above the input saying what comes next, once the agent is done with changes to deliver (`NextStep`).
    private func showsNextStep(_ row: TaskRow) -> Bool {
        NextStep.shows(
            changes: (row.task.diff?.files ?? 0) > 0, deliver: model.deliverUnavailable(row.task) == nil,
            working: row.state == .writing, reviewing: row.task.reviewingSince != nil,
            typing: composing || !draft.isEmpty, dismissed: model.nextStepDismissed(row.task))
    }


    private func openPr(_ task: TaskOverview, draft: Bool) {
        delivering = .pullRequest
        Task {
            if let url = await model.createPr(task, draft: draft) { prOpened = url }
            delivering = nil
        }
    }

    private func merge(_ task: TaskOverview, mergeCommit: Bool, push: Bool) {
        delivering = .merge
        Task {
            switch await model.mergeTask(task, mergeCommit: mergeCommit, push: push) {
            case .merged: mergedText = model.t(push ? "mobile.deliver.mergedPushed" : "mobile.deliver.merged")
            case .needsMergeCommit(let error): mergeCommitAsk = MergeCommitAsk(error: error, push: push)
            case .failed: break
            }
            delivering = nil
        }
    }

    /// Whether the task's changes can be read: the computer must know how, and a task run right in the project folder
    /// has no branch to compare.
    private func changesAvailability(_ task: TaskOverview) -> ChangesAvailability {
        if task.inPlace { return .needsGit }
        let availability = model.availability(Feature.changes, task: task)
        return availability.isAvailable ? .available : .feature(availability)
    }

    /// Duolo Bot's chat as the home screen: the tasks at work under its name, starting over once something has been
    /// said. A task picked from the tasks at work opens once their sheet has gone.
    private func homeHeader(_ home: Home) -> some View {
        let empty = timeline.items.isEmpty && model.pending(for: id).isEmpty
        let newConversation: (() -> Void)? = empty ? nil : { startOver() }
        return BotHomeHeader(newConversation: newConversation) { crewOpen = true }
            .sheet(isPresented: $crewOpen, onDismiss: {
                afterCrew?()
                afterCrew = nil
            }) {
                CrewSheet { id in
                    afterCrew = { home.open(id) }
                    crewOpen = false
                } all: {
                    afterCrew = home.tasks
                    crewOpen = false
                }
                .environment(model).presentationDetents([.medium, .large])
            }
    }

    /// The empty chat with Duolo Bot: its introduction, and its earlier conversations when there are some.
    private var intro: some View {
        ScrollView {
            VStack(spacing: 16) {
                BotIntro()
                if !timeline.earlier.isEmpty {
                    Button(model.t("bot.earlierConversations")) { showEarlier = true }
                        .font(.app(14, .medium, relativeTo: .subheadline)).foregroundStyle(Palette.muted).frame(minHeight: 44)
                }
            }
            .padding(.vertical, 24)
            .readable()
        }
        .defaultScrollAnchor(.center).scrollBounceBehavior(.basedOnSize)
    }

    /// Nothing said to Duolo Bot yet: its introduction instead of the chat, and a few things to say above the input. The
    /// overview's last line says so before the conversation is read, so a chat with history doesn't flash the introduction.
    private var welcome: Bool {
        guard isBot, !showEarlier, row?.task.last.isEmpty ?? false else { return false }
        return !timeline.items.contains { if case .steps = $0 { false } else if case .review = $0 { false } else { true } }
            && model.pending(for: id).isEmpty && model.sent(for: id, in: timeline).isEmpty
    }

    /// The computer can't read what the writer says: only what was sent to it is in the conversation.
    private func repliesUnseenLine(_ row: TaskRow) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            Icon("device-desktop", size: 13)
            Text(model.t("mobile.repliesUnseen", ["agent": row.task.writer.name])).font(.app(13, relativeTo: .footnote))
        }
        .foregroundStyle(Palette.muted)
    }

    /// What Duolo told the bot on its own, and the bot's answers, folded into one line; opened to read them.
    private func noticesLine(_ group: DuoloKit.Timeline.NoticeGroup) -> some View {
        let t = model.t
        let open = openNotices.contains(group.seq)
        let latest = group.notices.last?.split(separator: "\n").first.map(String.init) ?? ""
        return VStack(alignment: .leading, spacing: 12) {
            Button {
                withAnimation(.easeOut(duration: 0.15)) {
                    if open { openNotices.remove(group.seq) } else { openNotices.insert(group.seq) }
                }
            } label: {
                HStack(spacing: 8) {
                    Icon("sync", size: 13)
                    Text(t("bot.notices", ["n": "\(group.notices.count)"])).font(.app(13, .medium, relativeTo: .footnote)).fixedSize()
                    Text(latest).font(.app(13, relativeTo: .footnote)).lineLimit(1)
                    Spacer(minLength: 4)
                    Icon(open ? "chevron-down" : "chevron-right", size: 12)
                }
                .foregroundStyle(Palette.muted).frame(minHeight: 32).contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            if open {
                VStack(alignment: .leading, spacing: 12) {
                    ForEach(group.items) { item in
                        switch item {
                        case .notice(_, let text): Text(text).font(.app(14, relativeTo: .subheadline)).foregroundStyle(Palette.muted)
                        case .agent(_, let text): MarkdownText(BotAsk.shown(text))
                        case .steps(let steps): stepsLine(steps)
                        default: EmptyView()
                        }
                    }
                }
                .padding(.leading, 12)
                .overlay(alignment: .leading) { Palette.line.frame(width: 2) }
            }
        }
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
                    // What the agent has not read stays when it shows here.
                    let keep = model.availability(Feature.waitingMessages, task: row.task).isAvailable
                    Button { Task { await model.submit(.interrupt(task: id, keep: keep)) } } label: {
                        Icon("square-fill").frame(width: 44, height: 44).contentShape(Rectangle())
                    }
                    .accessibilityLabel(t("mobile.stop"))
                    .disabled(!model.computerOnline)
                } else if row.state == .reviewing, row.task.reviewRun != nil,
                    model.availability(Feature.cancelReview, task: row.task).isAvailable
                {
                    // Stopping a review loses what it found so far: asked first.
                    Button { stopReview = row.task } label: {
                        Icon("square-fill").frame(width: 44, height: 44).contentShape(Rectangle())
                    }
                    .accessibilityLabel(t("review.stop"))
                }
            }
            .font(.app(14, relativeTo: .subheadline)).foregroundStyle(Palette.muted)
            .padding(.leading, 24).padding(.trailing, 12)
        }
    }

    private var stopReviewMessage: String {
        guard let row else { return "" }
        let since = row.task.reviewingSince ?? Int64(Date.now.timeIntervalSince1970 * 1000)
        return model.t("mobile.review.stopBody", ["agent": row.task.reviewer.name, "time": model.lasting(since: since)])
    }

    private func activityText(_ row: TaskRow) -> String {
        let t = model.t
        if row.state == .reviewing { return "\(t("state.reviewing")) · \(row.task.reviewer.name)" }
        guard let step = timeline.activity, !step.target.isEmpty else { return t("mobile.working", ["agent": row.task.writer.name]) }
        return "\(StepsSheet.label(step.kind, t)) \(step.target)"
    }

    /// 对话里的一段：说的话、工具、审阅。Duolo Bot's plans aren't in its chat: they wait in the entry above the input.
    enum Entry: Identifiable {
        case said(DuoloKit.Timeline.Item)

        var id: String {
            switch self {
            case .said(let item): "seq:\(item.id)"
            }
        }
    }

    private var entries: [Entry] { ((showEarlier ? timeline.earlier : []) + timeline.items).map(Entry.said) }

    /// 换账号时开了新会话后，改为接回原来的会话。
    private func resumeEarlierSession() {
        Task { await model.submit(.resumeSession(task: id)) }
    }

    /// Starts Duolo Bot over in a new conversation; plans, tasks, follow-ups and its notes carry on.
    private func startOver() {
        showEarlier = false
        draft = ""
        Task { await model.submit(.newBotConversation) }
    }

    /// Says something to the bot for you: picked from the guide or the +.
    private func say(_ text: String) {
        backToEnd()
        if home != nil { composing = false }
        Task { await model.submit(.sendMessage(task: id, text: text)) }
    }

    private func accountAttention(_ task: TaskOverview) -> Bool {
        if case .error = timeline.items.last { return true }
        return task.waiting.contains { $0.hasPrefix("quota-") || $0.hasPrefix("restart-") }
    }

    private func composer(_ row: TaskRow) -> some View {
        VStack(spacing: 10) {
            // The one entry to what waits for you.
            if isBot && !model.botPending.isEmpty {
                PendingEntry {
                    pendingStart = nil
                    pendingOpen = true
                }
            }
            if welcome {
                BotSuggestions(say: say) { text in
                    draft = text
                    composing = true
                }
                .padding(.horizontal, -16)
            }
            if !isBot, delivering != nil || showsNextStep(row) {
                NextStepBar(task: row.task, delivering: delivering, openChanges: { showChanges = true }) { deliverAsk = .pullRequest }
            }
            if isBot {
                BotAccountPicker(task: row.task, failed: accountAttention(row.task))
                    .id(row.task.writer.kind)
                    .padding(.bottom, -10)
            }
            Composer(text: $draft, focused: $composing, placeholder: isBot ? model.t("bot.placeholder") : model.t("mobile.composer"),
                     more: { if isBot { moreOpen = true } else { panelOpen = true } },
                     moreLabel: model.t(isBot ? "bot.panelCan" : "mobile.taskPanel"),
                     moreDot: !isBot && delivering == nil && model.nextStepWaiting(row.task),
                     images: model.takesImages(row.task) ? $draftImages : nil,
                     hint: isBot ? nil : appsText(model.t("mobile.hint.more", ["icon": appsMark]))) { text in
                // What you said must show: back to the bottom.
                backToEnd()
                // The keyboard goes once said: that ends a dictation still at work, and brings the home screen's tab bar back.
                composing = false
                let images = draftImages
                draftImages = []
                Task { await model.submit(.sendMessage(task: id, text: text, images: images)) }
            }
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
    /// The apps button before the input: Duolo Bot's panel (what it can do, follow-ups, history), or a task's.
    var more: (() -> Void)? = nil
    /// The apps button's spoken name.
    var moreLabel = ""
    /// A dot on the apps button: something in its panel waits (the changes to deliver, once the next step was closed).
    var moreDot = false
    /// The images going with the message; nil where none can go (the computer doesn't take them).
    var images: Binding<[MessageImage]>? = nil
    /// Said by the empty input instead of `placeholder` until it is tapped: what the apps button before it is for.
    var hint: Text? = nil
    let send: (String) -> Void
    @Environment(\.accessibilityVoiceOverEnabled) private var voiceOver

    private var trimmed: String { text.trimmingCharacters(in: .whitespacesAndNewlines) }
    private var hasImages: Bool { images?.wrappedValue.isEmpty == false || (images != nil && model.preparingImages > 0) }

    var body: some View {
        VStack(spacing: 0) {
            if let images, hasImages { DraftImages(images: images) }
            input
        }
        .background(Palette.raised, in: .rect(cornerRadius: 26))
    }

    /// Photos still being made ready go with this message, not the next.
    private var canSend: Bool { (!trimmed.isEmpty || hasImages) && model.preparingImages == 0 }

    private func sendWords() {
        send(trimmed)
        text = ""
    }

    private var input: some View {
        let t = model.t
        return HStack(alignment: .bottom, spacing: 4) {
            if let more {
                Button(action: more) {
                    Icon("apps", size: 18).foregroundStyle(Palette.muted)
                        .overlay(alignment: .topTrailing) {
                            if moreDot { Circle().fill(Palette.green).frame(width: 7, height: 7).offset(x: 3, y: -3) }
                        }
                        .frame(width: 44, height: 52).contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(moreLabel)
            }
            // The panel behind the apps button has the photos first.
            if let images, more == nil { ImageButton(images: images) }
            // The field's own prompt, not a text laid over it: it shows by what the field holds, never on top of words.
            TextField(placeholder, text: $text, prompt: prompt, axis: .vertical)
                .lineLimit(1...6).focused(focused).font(.app(16)).padding(.vertical, 14).padding(.leading, more == nil && images == nil ? 20 : 0)
                // Return on an attached keyboard sends, with Shift it starts a new line, as on the desktop.
                .onReturn(startsLineWith: .shift, focused: focused) { if canSend { sendWords() } }
            if trimmed.isEmpty && !hasImages {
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
                Button(action: sendWords) {
                    Icon("arrow-up").foregroundStyle(Palette.onGreen).frame(width: 36, height: 36).background(Palette.green, in: .circle)
                        .frame(width: 44, height: 52)
                }
                .accessibilityLabel(t("mobile.send"))
                .disabled(!canSend).opacity(canSend ? 1 : 0.45)
            }
        }
        .padding(.trailing, 4)
    }

    private var prompt: Text {
        // VoiceOver reads the prompt: it says what the input is for, and the apps button names itself.
        let said = focused.wrappedValue || voiceOver ? nil : hint
        return (said ?? Text(placeholder)).foregroundStyle(Palette.muted)
    }
}

struct Bubble: View {
    let text: String
    var images: [MessageImage] = []

    var body: some View {
        VStack(alignment: .trailing, spacing: 6) {
            if !images.isEmpty { MessageImages(images: images) }
            if !text.isEmpty {
                Text(text).padding(.horizontal, 16).padding(.vertical, 10)
                    .background(Palette.bubble, in: .rect(cornerRadius: 20))
                    .contentShape(.contextMenuPreview, .rect(cornerRadius: 20))
                    .copyMenu(text)
                    .frame(maxWidth: .infinity, alignment: .trailing).padding(.leading, 48)
            }
        }
    }
}

/// A delivered message the conversation doesn't have yet. Past a few seconds the agent hasn't taken it (busy with
/// a turn, it gets it once the turn ends), and it says so; while the agent `asks` the user something, the computer
/// keeps it until they answer (an Enter would answer for them), which it says instead.
/// A message the writer has not read yet, with what can be done about it. As on Android.
private struct UnreadBubble: View {
    @Environment(AppModel.self) private var model
    let message: UnreadMessage
    let task: TaskOverview

    var body: some View {
        let t = model.t
        let agent = ["agent": task.writer.name]
        let works = task.status == "running" || task.status == "needs_input"
        VStack(alignment: .trailing, spacing: 2) {
            if !message.text.isEmpty { Bubble(text: message.text).opacity(0.6) }
            HStack(spacing: 0) {
                if message.images > 0 { Icon("image", size: 13).padding(.trailing, 6) }
                Text(t(message.held ? "chat.held" : "chat.waiting", agent)).font(.app(13, relativeTo: .footnote))
                    .multilineTextAlignment(.trailing)
                Button { Task { await model.submit(.sendMessageNow(task: task.id, message: message.id)) } } label: {
                    Icon("arrow-up", size: 14).frame(width: 44, height: 44).contentShape(Rectangle())
                }
                .accessibilityLabel(works ? t("chat.sendNow", agent) : t("chat.send"))
                if message.removable {
                    Button { Task { await model.submit(.withdrawMessage(task: task.id, message: message.id)) } } label: {
                        Icon("x", size: 14).frame(width: 44, height: 44).contentShape(Rectangle())
                    }
                    .accessibilityLabel(t("chat.removeWaiting"))
                }
            }
            .foregroundStyle(Palette.muted)
            .disabled(!model.computerOnline)
        }
        .frame(maxWidth: .infinity, alignment: .trailing)
    }
}

private struct EchoBubble: View {
    @Environment(AppModel.self) private var model
    let echo: AppModel.Echo
    let agent: String
    let asks: Bool

    var body: some View {
        VStack(alignment: .trailing, spacing: 6) {
            Bubble(text: echo.text, images: echo.images)
            TimelineView(.periodic(from: .now, by: 1)) { context in
                if context.date.timeIntervalSince(echo.at) >= 5 {
                    Text(model.t(asks ? "mobile.sentAfterAnswer" : "mobile.sentWaiting", ["agent": agent])).font(.app(13, relativeTo: .footnote)).foregroundStyle(Palette.muted)
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .trailing)
    }
}

/// Whether the conversation is scrolled to (near) its end. From the scroll view's geometry, told only when that
/// changes (iOS 18); before, from where the end is laid out ([`BottomEdge`]), which changes many times a frame while
/// scrolling.
private struct FollowsBottom: ViewModifier {
    @Binding var atBottom: Bool
    /// Right at the end (within a couple of points).
    @Binding var atEnd: Bool
    let height: CGFloat

    private struct Ends: Equatable {
        var near: Bool
        var at: Bool
    }

    func body(content: Content) -> some View {
        if #available(iOS 18, *) {
            content.onScrollGeometryChange(for: Ends.self) { g in
                let left = g.contentSize.height - g.visibleRect.maxY
                return Ends(near: left <= 80, at: left <= 2)
            } action: { _, now in
                atBottom = now.near
                atEnd = now.at
            }
        } else {
            content.onPreferenceChange(BottomEdge.self) { edge in
                atBottom = edge <= height + 80
                atEnd = edge <= height + 2
            }
        }
    }
}

/// Where the very end of the conversation is in its viewport, to tell whether it is scrolled to the bottom (iOS 17).
private struct BottomEdge: PreferenceKey {
    static let defaultValue: CGFloat = 0
    static func reduce(value: inout CGFloat, nextValue: () -> CGFloat) { value = nextValue() }
}

/// The line at the top of a conversation's screen (`TaskView.topLine`).
private final class TopLine {
    var entry: String?
    var offset: CGFloat = 0
    var height: CGFloat = 0
    var viewport: CGFloat = 0
}

/// A message not delivered yet, or that didn't go through.
struct PendingBubble: View {
    @Environment(AppModel.self) private var model
    let item: OutboxItem

    var body: some View {
        let t = model.t
        let failed = item.state == .failed
        let images = item.command.images
        let uploaded = model.uploading[item.id]
        VStack(alignment: .trailing, spacing: 6) {
            if case .sendMessage(_, let text, _) = item.command {
                if !images.isEmpty { MessageImages(images: images).opacity(0.6) }
                if !text.isEmpty {
                    Text(text).foregroundStyle(Palette.muted).padding(.horizontal, 16).padding(.vertical, 10)
                        .overlay(RoundedRectangle(cornerRadius: 20).stroke(failed ? Palette.bad : Palette.dim, style: .init(lineWidth: 1, dash: [4, 3])))
                        .contentShape(.contextMenuPreview, .rect(cornerRadius: 20))
                        // Not delivered yet, or failed: copy it to change and send again.
                        .copyMenu(text)
                }
            }
            // Looked at again every few seconds: past a while it says the network is slow.
            TimelineView(.periodic(from: .now, by: 5)) { context in
                Text(failed ? "\(t("mobile.notDelivered")) · \(t.error(item.error ?? "internal"))"
                    : uploaded.map { t("mobile.image.uploading", ["done": "\($0)", "total": "\(images.count)"]) } ?? model.waiting(item, at: context.date))
                    .font(.app(13, relativeTo: .footnote)).foregroundStyle(failed ? Palette.bad : Palette.muted).multilineTextAlignment(.trailing)
            }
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

/// 换账号时上下文太大、开了新会话接着做：说一句，还能接回原会话时下面是按钮。和电脑任务顶部的提示同一份文案。
struct FreshSessionLine: View {
    @Environment(AppModel.self) private var model
    let tokens: Int64
    let window: Int64
    /// 改为接回原会话；之后又换过写代码的 Agent 时为 nil。
    let resume: (() -> Void)?

    var body: some View {
        let t = model.t
        let percent = window > 0 ? Int((Double(tokens) * 100 / Double(window)).rounded()) : 0
        let count = tokens.formatted(.number.notation(.compactName).locale(Locale(identifier: t.code)))
        VStack(alignment: .leading, spacing: 4) {
            HStack(alignment: .firstTextBaseline, spacing: 6) {
                Icon("sync", size: 14).accessibilityHidden(true)
                Text(t("freshSession.notice", ["tokens": count, "percent": "\(percent)"])).multilineTextAlignment(.leading)
            }
            if let resume {
                Button(t("freshSession.resume"), action: resume)
                    .font(.app(14, .medium, relativeTo: .subheadline)).foregroundStyle(Palette.greenText).frame(minHeight: 44)
            }
        }
        .font(.app(14, relativeTo: .subheadline)).foregroundStyle(Palette.muted)
    }
}

/// How the agent went on after running out of usage (docs/design/task-accounts.md); the same words as Android's.
struct AccountLine: View {
    @Environment(AppModel.self) private var model
    let note: String
    let resetsAt: Int64?
    /// Go on now: while it waits for usage or failed to start.
    let tryNow: (() -> Void)?
    /// A task with its own account goes on with the others this time.
    let useOthers: (() -> Void)?

    var body: some View {
        let t = model.t
        let text = switch note {
        case "back": t("accountNote.lineBack")
        case "failed": t("accountNote.lineFailed")
        case "waiting": resetsAt.map { t("accountNote.lineWaitingUntil", ["time": model.clock($0)]) } ?? t("accountNote.lineWaiting")
        case "waitingSignedOut": t("accountNote.lineWaitingSignedOut")
        case "signedOut": t("accountNote.lineSignedOut")
        default: t("accountNote.lineSwitched")
        }
        VStack(alignment: .leading, spacing: 4) {
            HStack(alignment: .firstTextBaseline, spacing: 6) {
                Icon(note == "failed" ? "alert" : note.hasPrefix("waiting") ? "clock" : "sync", size: 14).accessibilityHidden(true)
                Text(text).multilineTextAlignment(.leading)
            }
            HStack(spacing: 20) {
                if let tryNow {
                    Button(t(note == "failed" ? "accountNote.tryAgain" : "accountNote.tryNow"), action: tryNow)
                        .font(.app(14, .medium, relativeTo: .subheadline)).foregroundStyle(Palette.greenText).frame(minHeight: 44)
                }
                if let useOthers {
                    Button(t("accountNote.useOthers"), action: useOthers)
                        .font(.app(14, .medium, relativeTo: .subheadline)).foregroundStyle(Palette.greenText).frame(minHeight: 44)
                }
            }
        }
        .font(.app(14, relativeTo: .subheadline)).foregroundStyle(Palette.muted)
    }
}

/// The agent couldn't do the user's turn: who, then why in its own words (not translated), selectable to copy.
struct AgentErrorLine: View {
    @Environment(AppModel.self) private var model
    let agent: String
    let text: String

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack(alignment: .firstTextBaseline, spacing: 6) {
                Icon("alert", size: 14).accessibilityHidden(true)
                Text(model.t("mobile.agentError", ["agent": agent])).font(.app(14, .medium, relativeTo: .subheadline))
            }
            .foregroundStyle(Palette.bad)
            Text(text).font(.app(14, relativeTo: .subheadline)).foregroundStyle(Palette.text).textSelection(.enabled)
                .multilineTextAlignment(.leading)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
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
                    PromptPanel(task: row.task, prompt: prompt, answering: $answering).id(prompt.seq)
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
    /// The computer took the answer: waiting for the agent to move on.
    @State private var answered = false
    /// A form's answers as filled in so far, one for each question.
    @State private var answers: [FormAnswer] = []

    /// Still asked this long after the computer took the answer: the agent didn't, so it can be answered again.
    private static let answerWait: Duration = .seconds(20)

    var body: some View {
        let t = model.t
        VStack(alignment: .leading, spacing: 16) {
            HStack(spacing: 10) {
                StatusBadge(style: StatusStyle(.needsYou, t), size: 18)
                Text(t("mobile.prompt.title", ["agent": task.writer.name])).font(.app(14, .medium, relativeTo: .subheadline))
                    .foregroundStyle(Palette.wait)
            }
            if !prompt.questions.isEmpty {
                FormFields(questions: prompt.questions, answers: $answers)
                    .disabled(answering || answered)
                let ready = answers.count == prompt.questions.count && zip(answers, prompt.questions).allSatisfy { $0.fits($1) }
                Button(t("chat.form.send")) { sendForm() }.buttonStyle(PrimaryButtonStyle())
                    .disabled(!ready || answering || answered || !model.computerOnline)
            } else {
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
                .disabled(answering || answered || !model.computerOnline)
            }
            if answering || answered {
                HStack(spacing: 8) {
                    ProgressView().controlSize(.small)
                    Text(answered ? t("mobile.prompt.answered", ["agent": task.writer.name]) : t("mobile.prompt.sending"))
                }
                .font(.app(14, relativeTo: .subheadline)).foregroundStyle(Palette.muted)
            }
        }
        .onChange(of: prompt.seq, initial: true) {
            answered = false
            answers = prompt.questions.map { FormAnswer(text: $0.textInput?.prefill ?? "") }
        }
        .padding(.horizontal, 20).padding(.top, 20).padding(.bottom, 12)
        .background(Palette.raised, in: UnevenRoundedRectangle(topLeadingRadius: 24, topTrailingRadius: 24))
        .background(Palette.raised.ignoresSafeArea(edges: .bottom).padding(.top, 40))
    }

    private func answer(_ option: Int) {
        submit(.answer(task: task.id, option: option, prompt: prompt.seq))
    }

    private func sendForm() {
        submit(.answerForm(task: task.id, prompt: prompt.seq, answers: zip(answers, prompt.questions).map { $0.sent(for: $1) }))
    }

    private func submit(_ command: Command) {
        answering = true
        let seq = prompt.seq
        Task {
            let sent = await model.submit(command)
            answering = false
            guard sent else { return }
            answered = true
            try? await Task.sleep(for: Self.answerWait)
            if prompt.seq == seq { answered = false }
        }
    }
}

/// A form the agent asks in chat mode: each question with its options (ticks for a multi-select) and a field for the
/// user's own words where it takes them. The rules are DuoloKit's `FormAnswer` (the contract's `forms`).
struct FormFields: View {
    @Environment(AppModel.self) private var model
    let questions: [FormQuestion]
    @Binding var answers: [FormAnswer]

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 20) {
                ForEach(Array(questions.enumerated()), id: \.offset) { n, question in
                    if n < answers.count { field(n, question) }
                }
            }
        }
        .frame(maxHeight: 420)
    }

    private func field(_ n: Int, _ q: FormQuestion) -> some View {
        let t = model.t
        return VStack(alignment: .leading, spacing: 8) {
            if !q.header.isEmpty {
                Text(q.header).font(.app(12, .medium, relativeTo: .caption)).foregroundStyle(Palette.muted)
            }
            Text(q.question).font(.app(16)).foregroundStyle(Palette.text).fixedSize(horizontal: false, vertical: true)
            if q.multi {
                Text(t("chat.form.pickAny")).font(.app(13, relativeTo: .footnote)).foregroundStyle(Palette.muted)
            }
            ForEach(Array(q.options.enumerated()), id: \.offset) { i, option in
                let on = answers[n].picked.contains(i)
                Button {
                    answers[n] = answers[n].toggled(i, in: q)
                } label: {
                    HStack(alignment: .top, spacing: 10) {
                        Image(systemName: q.multi ? (on ? "checkmark.square.fill" : "square") : (on ? "largecircle.fill.circle" : "circle"))
                            .foregroundStyle(on ? Palette.wait : Palette.muted).font(.app(17))
                        VStack(alignment: .leading, spacing: 2) {
                            Text(option.label).font(.app(15)).foregroundStyle(Palette.text)
                            if !option.description.isEmpty {
                                Text(option.description).font(.app(13, relativeTo: .footnote)).foregroundStyle(Palette.muted)
                            }
                        }
                        Spacer(minLength: 0)
                    }
                    .padding(.vertical, 10).padding(.horizontal, 12).frame(minHeight: 44)
                    .background(Palette.button, in: .rect(cornerRadius: 12)).contentShape(.rect)
                }
                .buttonStyle(.plain)
                .accessibilityAddTraits(on ? .isSelected : [])
            }
            if q.takesWords {
                let words = Binding(get: { answers[n].text }, set: { answers[n] = answers[n].written($0, in: q) })
                let placeholder = q.textInput?.placeholder ?? ""
                let hint = placeholder.isEmpty ? t(q.options.isEmpty ? "chat.form.answer" : "chat.form.other") : placeholder
                Group {
                    if q.secret {
                        SecureField(hint, text: words)
                    } else if q.textInput?.multiline == false {
                        TextField(hint, text: words)
                    } else {
                        LinesField(label: hint, text: words).lineLimit(1...6)
                    }
                }
                .font(.app(15)).padding(12).background(Palette.button, in: .rect(cornerRadius: 12))
            }
        }
    }
}

/// Duolo can't tell what the agent asks: the question and its numbered options read off the bottom of its terminal
/// (`ScreenChoices`), each answered with a tap that presses its number; the keys under them for anything else, and the
/// screen itself one tap away. Keys go with the screen they answer: if the computer's has changed, nothing is pressed.
struct ScreenPanel: View {
    @Environment(AppModel.self) private var model
    let task: TaskOverview
    let screen: String
    @State private var pressing = false
    @State private var showsScreen = false

    var body: some View {
        let t = model.t
        let choices = ScreenChoices(screen: screen)
        VStack(alignment: .leading, spacing: 12) {
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                VStack(alignment: .leading, spacing: 2) {
                    Text(t("mobile.screen.title", ["agent": task.writer.name])).font(.app(15, .semibold, relativeTo: .subheadline))
                        .foregroundStyle(Palette.text)
                    Text(t("mobile.screen.hint")).font(.app(13, relativeTo: .footnote)).foregroundStyle(Palette.muted)
                }
                Spacer(minLength: 8)
                Button(t(showsScreen ? "mobile.screen.hideScreen" : "mobile.screen.showScreen")) { showsScreen.toggle() }
                    .font(.app(13, .medium, relativeTo: .footnote)).foregroundStyle(Palette.greenText)
            }
            if showsScreen || choices.options.isEmpty {
                ScrollView {
                    Text(showsScreen ? screen : choices.question.joined(separator: "\n")).font(.code(12))
                        .foregroundStyle(Palette.text).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading)
                }
                .defaultScrollAnchor(.bottom)
                .frame(maxHeight: 220).fixedSize(horizontal: false, vertical: true)
                .padding(10).background(Palette.bg, in: .rect(cornerRadius: 10))
            } else if !choices.question.isEmpty {
                Text(choices.question.joined(separator: "\n")).font(.app(15, relativeTo: .body)).foregroundStyle(Palette.text)
                    .fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
            }
            if !choices.options.isEmpty {
                VStack(spacing: 8) {
                    ForEach(choices.options, id: \.key) { option in optionRow(option) }
                }
            }
            HStack(spacing: 6) {
                key("up", label: "↑", name: t("mobile.key.up"))
                key("down", label: "↓", name: t("mobile.key.down"))
                key("left", label: "←", name: t("mobile.key.left"))
                key("right", label: "→", name: t("mobile.key.right"))
                // Space ticks a box and Tab moves on in a multi-select form.
                key("space", label: "␣", name: t("mobile.key.space"))
                key("tab", label: "⇥", name: t("mobile.key.tab"))
                key("esc", label: "Esc", name: t("mobile.key.esc"))
            }
            Button { press("enter") } label: {
                Text(t("mobile.screen.enter")).font(.app(15, .semibold)).foregroundStyle(Palette.onGreen)
                    .frame(maxWidth: .infinity, minHeight: 44).background(Palette.green, in: .rect(cornerRadius: 10))
            }
            .accessibilityLabel(t("mobile.key.enter"))
        }
        .disabled(pressing || !model.computerOnline)
        .padding(14)
        .background(Palette.raised, in: .rect(cornerRadius: 16))
        .padding(.horizontal, 12).padding(.top, 8).padding(.bottom, 4)
    }

    private func optionRow(_ option: ScreenChoices.Option) -> some View {
        Button { press(option.key) } label: {
            HStack(alignment: .firstTextBaseline, spacing: 10) {
                Text(option.key).font(.app(13, .semibold)).monospacedDigit()
                    .foregroundStyle(option.current ? Palette.onGreen : Palette.muted)
                    .frame(width: 22, height: 22).background(option.current ? Palette.green : Palette.bg, in: Circle())
                VStack(alignment: .leading, spacing: 2) {
                    Text(option.text).font(.app(15, relativeTo: .body)).foregroundStyle(Palette.text)
                    if !option.detail.isEmpty {
                        Text(option.detail.joined(separator: " ")).font(.app(13, relativeTo: .footnote)).foregroundStyle(Palette.muted)
                    }
                }
                .multilineTextAlignment(.leading).fixedSize(horizontal: false, vertical: true)
                Spacer(minLength: 0)
            }
            .padding(.vertical, 10).padding(.horizontal, 12).frame(minHeight: 44)
            .background(Palette.button, in: .rect(cornerRadius: 12))
            .overlay { if option.current { RoundedRectangle(cornerRadius: 12).strokeBorder(Palette.green, lineWidth: 1.5) } }
            .contentShape(.rect)
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(option.current ? .isSelected : [])
    }

    private func key(_ key: String, label: String, name: String) -> some View {
        Button { press(key) } label: {
            Text(label).font(.code(15)).foregroundStyle(Palette.text).lineLimit(1).minimumScaleFactor(0.7)
                .frame(maxWidth: .infinity, minHeight: 40).background(Palette.button, in: .rect(cornerRadius: 10))
        }
        .accessibilityLabel(name)
    }

    private func press(_ key: String) {
        pressing = true
        Task {
            await model.submit(.pressKeys(task: task.id, keys: [key], screen: screen))
            pressing = false
        }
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
/// Parsed Markdown by its text. A task at work redraws its conversation about once a second as events arrive, and parsing
/// every message again each time held the main thread long enough to stutter scrolling and the swipe back to the list.
private enum ParsedMarkdown {
    private final class Box<Value>: NSObject {
        let value: Value
        init(_ value: Value) { self.value = value }
    }

    // NSCache is thread-safe and lets go of entries under memory pressure.
    nonisolated(unsafe) private static let parsedBlocks = cache(Box<[MarkdownBlock]>.self)
    nonisolated(unsafe) private static let inlines = cache(Box<AttributedString>.self)
    nonisolated(unsafe) private static let codes = cache(Box<AttributedString>.self)

    private static func cache<Value>(_: Value.Type) -> NSCache<NSString, Value> {
        let cache = NSCache<NSString, Value>()
        cache.countLimit = 1000
        return cache
    }

    static func blocks(_ markdown: String) -> [MarkdownBlock] {
        if let hit = parsedBlocks.object(forKey: markdown as NSString) { return hit.value }
        let blocks = MarkdownBlocks.parse(markdown)
        parsedBlocks.setObject(Box(blocks), forKey: markdown as NSString)
        return blocks
    }

    static func inline(_ text: String, make: () -> AttributedString) -> AttributedString { cached(inlines, text, make) }
    static func code(_ text: String, make: () -> AttributedString) -> AttributedString { cached(codes, text, make) }

    private static func cached(_ cache: NSCache<NSString, Box<AttributedString>>, _ text: String, _ make: () -> AttributedString) -> AttributedString {
        if let hit = cache.object(forKey: text as NSString) { return hit.value }
        let made = make()
        cache.setObject(Box(made), forKey: text as NSString)
        return made
    }
}

struct MarkdownText: View {
    private let markdown: String
    private let blocks: [MarkdownBlock]

    init(_ markdown: String) {
        self.markdown = markdown
        blocks = ParsedMarkdown.blocks(markdown)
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
                    ScrollView(.horizontal, showsIndicators: false) {
                        Text(ParsedMarkdown.code(text) { Self.linked(AttributedString(text)) }).font(.code(13)).padding(12)
                    }
                        .background(Palette.raised, in: .rect(cornerRadius: 10))
                case .table(let table): tableView(table)
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .copyMenu(markdown)
    }

    private static func inline(_ text: String) -> AttributedString {
        ParsedMarkdown.inline(text) {
            linked((try? AttributedString(markdown: text, options: .init(interpretedSyntax: .inlineOnlyPreservingWhitespace))) ?? AttributedString(text))
        }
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

extension View {
    /// Long press: copy the whole message, or open it where any part of it can be selected. SwiftUI's own text
    /// selection only copies a `Text` whole, and a message is many of them.
    func copyMenu(_ text: String) -> some View { modifier(CopyMenu(text: text)) }
}

extension View {
    /// Shows the Select Text sheet for the messages inside, with the text as it was when asked: a message that scrolls out
    /// of the shown window, or grows as the agent writes, neither closes it nor clears the selection. Every sheet with
    /// messages hosts its own: one inherits its presenter's, which can't present over it.
    func hostsSelectText() -> some View { modifier(SelectTextHost()) }
}

private struct SelectedText: Identifiable {
    let id = UUID()
    let text: String
}

private struct SelectTextKey: EnvironmentKey {
    static let defaultValue: (@MainActor @Sendable (String) -> Void)? = nil
}

extension EnvironmentValues {
    fileprivate var selectText: (@MainActor @Sendable (String) -> Void)? {
        get { self[SelectTextKey.self] }
        set { self[SelectTextKey.self] = newValue }
    }
}

private struct SelectTextHost: ViewModifier {
    @Environment(AppModel.self) private var model
    @State private var selected: SelectedText?

    func body(content: Content) -> some View {
        content
            .environment(\.selectText) { selected = SelectedText(text: $0) }
            .sheet(item: $selected) { SelectTextSheet(text: $0.text).environment(model) }
    }
}

private struct CopyMenu: ViewModifier {
    @Environment(AppModel.self) private var model
    @Environment(\.selectText) private var hosted
    let text: String
    /// Outside a host (review pages): the sheet hangs on the message itself, which stays put there.
    @State private var selecting: SelectedText?

    func body(content: Content) -> some View {
        content
            .contextMenu {
                Button { UIPasteboard.general.string = text } label: { Label(model.t("menu.copy"), systemImage: "doc.on.doc") }
                Button {
                    if let hosted { hosted(text) } else { selecting = SelectedText(text: text) }
                } label: { Label(model.t("mobile.selectText"), systemImage: "selection.pin.in.out") }
            }
            .sheet(item: $selecting) { SelectTextSheet(text: $0.text).environment(model) }
    }
}

/// A message on its own, as plain text: drag the handles to select any part of it and copy that.
private struct SelectTextSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    let text: String

    var body: some View {
        let t = model.t
        NavigationStack {
            SelectableText(text: text)
                .background(Palette.bg)
                .navigationTitle(t("mobile.selectText"))
                .navigationBarTitleDisplayMode(.inline)
                // No copy button: the selection's own menu copies what is selected, the long press copied the whole.
                .toolbar { ToolbarItem(placement: .confirmationAction) { Button(t("common.done")) { dismiss() } } }
        }
        .presentationDetents([.medium, .large])
    }
}

/// UITextView, because a SwiftUI `Text` can't select part of itself.
private struct SelectableText: UIViewRepresentable {
    let text: String

    func makeUIView(context: Context) -> UITextView {
        let view = UITextView()
        view.isEditable = false
        view.isSelectable = true
        view.backgroundColor = .clear
        view.textColor = .label
        let font = UIFont(name: "Mona Sans", size: 16) ?? .systemFont(ofSize: 16)
        view.font = UIFontMetrics(forTextStyle: .body).scaledFont(for: font)
        view.adjustsFontForContentSizeCategory = true
        view.textContainerInset = UIEdgeInsets(top: 16, left: 12, bottom: 32, right: 12)
        view.alwaysBounceVertical = true
        return view
    }

    func updateUIView(_ view: UITextView, context: Context) {
        if view.text != text { view.text = text }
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

/// Why a task's changes can't be read, if they can't.
enum ChangesAvailability {
    case available
    case needsGit
    case feature(Availability)

    var isAvailable: Bool { if case .available = self { true } else { false } }

    func explanation(_ t: Localizer) -> String? {
        switch self {
        case .available: nil
        case .needsGit: t("mobile.changes.inPlace")
        case .feature(let availability): availability.explanation(t)
        }
    }
}

/// In place of a conversation with nothing in it (`EmptyConversation`): it spins only while its events are on their way.
private struct NoConversation: View {
    @Environment(AppModel.self) private var model
    let row: TaskRow
    /// The last of its events on the phone.
    let stored: Int64
    let sending: Bool
    @State private var waited = false
    /// Counts the times it was asked for again: each waits anew.
    @State private var tries = 0

    private var missing: Bool { stored < row.task.seq }

    private struct Wait: Hashable {
        let missing, online: Bool
        let tries: Int
    }

    var body: some View {
        let t = model.t
        // A container of its own, not a Group: the wait below must outlive the change of what is shown.
        ZStack {
            switch EmptyConversation.of(seq: row.task.seq, stored: stored, state: row.state, waited: waited, sending: sending) {
            case .none: EmptyView()
            case .loading: ProgressView().padding(40)
            case .notLoaded:
                VStack(spacing: 12) {
                    note(t(model.computerOnline ? "mobile.conversation.notLoaded" : "error.offlineToView"))
                    if model.computerOnline {
                        Button(t("mobile.retry")) {
                            tries += 1
                            model.reloadConversation(row.id)
                        }
                        .font(.app(15, .medium)).foregroundStyle(Palette.greenText).frame(minHeight: 44)
                    }
                }
                .padding(.vertical, 24)
            case .crashed: note(t("mobile.conversation.crashed", ["agent": row.task.writer.name])).padding(.vertical, 24)
            case .nothing: note(t("mobile.conversation.empty")).padding(.vertical, 24)
            }
        }
        .frame(maxWidth: .infinity)
        // Waited for anew once the computer is back: it is asked again then.
        .task(id: Wait(missing: missing, online: model.computerOnline, tries: tries)) {
            waited = false
            guard missing else { return }
            try? await Task.sleep(for: EmptyConversation.wait)
            guard !Task.isCancelled else { return }
            waited = true
            model.conversationLate(row.id)
        }
    }

    private func note(_ text: String) -> some View {
        Text(text).font(.app(15)).foregroundStyle(Palette.muted).multilineTextAlignment(.center)
    }
}
