import DuoloKit
import SwiftUI

/// The home screen (docs/mobile.md): four tabs along the bottom, the chat with Duolo Bot, the task list, the scheduled tasks
/// and settings. A task opens over them, and back returns to the tab. With the bot turned off on the computer there is no
/// Bot tab, and with scheduled tasks turned off no tab for them.
struct HomeView: View {
    enum Route: Hashable {
        case task(Int64)
    }

    enum Tab: Hashable {
        case bot, tasks, automations, settings
    }

    /// The new task page; `text` is what was said, to edit before sending.
    struct NewTask: Identifiable {
        let id = UUID()
        var text = ""
    }

    @Environment(AppModel.self) private var model
    @State private var path: [Route] = []
    @State private var tab = Tab.bot
    @State private var newTask: NewTask?
    /// The keyboard is up: the tab bar steps aside so the input sits right on it.
    @State private var keyboard = false

    /// The chat with Duolo Bot is the first tab unless the bot is turned off on the computer.
    private var botHome: Bool { model.overview?.dispatchDisabled == false }
    private var tabs: [Tab] {
        // Scheduled tasks once the computer says they are on, as the bot's tab.
        (botHome ? [.bot] : []) + [.tasks] + (model.overview?.automationsDisabled == false ? [.automations] : []) + [.settings]
    }
    /// The tab shown: Bot's is the task list while the bot is off.
    private var shown: Tab { tabs.contains(tab) ? tab : .tasks }

    var body: some View {
        NavigationStack(path: $path) {
            VStack(spacing: 0) {
                // Every tab stays alive under the one shown, so a draft or a scroll position survives switching.
                ZStack {
                    ForEach(tabs, id: \.self) { item in
                        let on = item == shown
                        page(item).opacity(on ? 1 : 0).allowsHitTesting(on).accessibilityHidden(!on)
                    }
                }
                .frame(maxHeight: .infinity)
                // A little swipe down anywhere puts the keyboard away, also where nothing scrolls: the tab bar is away
                // while it is up.
                .simultaneousGesture(DragGesture(minimumDistance: 10).onChanged { drag in
                    let down = drag.translation.height
                    if keyboard && down > 24 && down > abs(drag.translation.width) { hideKeyboard() }
                })
                if !keyboard {
                    HomeTabBar(tabs: tabs, selected: Binding(get: { shown }, set: { tab = $0 }))
                }
            }
            .background(Palette.bg)
            .toolbar(.hidden, for: .navigationBar)
            .navigationDestination(for: Route.self) { route in
                switch route {
                case .task(let id): TaskView(id: id)
                }
            }
        }
        .fullScreenCover(item: $newTask) { NewTaskView(initial: $0.text).environment(model) }
        .onReceive(NotificationCenter.default.publisher(for: UIResponder.keyboardWillShowNotification)) { _ in keyboard = true }
        .onReceive(NotificationCenter.default.publisher(for: UIResponder.keyboardWillHideNotification)) { _ in keyboard = false }
        // Scheduled tasks turned off while their tab was open: on the task list, not back on them if they come back on.
        .onChange(of: model.overview?.automationsDisabled) { _, off in
            if off == true && tab == .automations { tab = .tasks }
        }
        // A fork from the open task: open the new one on top, so back returns to the first.
        .task(id: model.forkedTask) {
            guard let id = model.forkedTask else { return }
            model.forkedTask = nil
            path.append(.task(id))
        }
        // A notification was tapped: open its task, back on all projects if the list showed another one.
        .task(id: model.notificationTask) {
            guard let id = model.notificationTask else { return }
            model.notificationTask = nil
            show(id)
        }
        #if DEBUG
        .task(id: model.rows.isEmpty) {
            guard !model.rows.isEmpty else { return }
            if let id = DebugLaunch.value("duoloOpen").flatMap(Int64.init) { path = [.task(id)] }
            switch DebugLaunch.value("duoloScreen") {
            case "new": newTask = NewTask(text: DebugLaunch.value("duoloDraft") ?? "")
            case "tasks": tab = .tasks
            case "settings", "pair", "accounts": tab = .settings
            case "automations": tab = .automations
            case "voice":
                model.voice.begin(model) { _, _ in }
                model.voice.keepListening()
            default: break
            }
        }
        #endif
    }

    @ViewBuilder private func page(_ item: Tab) -> some View {
        switch item {
        case .settings:
            SettingsView()
        case .automations:
            AutomationsView(open: show)
        case _ where model.overview == nil:
            ProgressView().frame(maxWidth: .infinity, maxHeight: .infinity).background(Palette.bg)
        case .tasks:
            TaskListView(open: open, newTask: { newTask = NewTask() })
        case .bot:
            if let bot = model.botRow {
                // "All tasks" under the tasks at work means all of them, whatever project the list picked last.
                TaskView(id: bot.id, home: TaskView.Home(open: open) {
                    model.choose(project: nil)
                    tab = .tasks
                })
            } else {
                BotStartView()
            }
        }
    }

    /// Opens a task from the chat, the task list or the tasks at work.
    private func open(_ id: Int64) {
        if id == model.overview?.bot && botHome {
            tab = .bot
            path = []
        } else {
            path.append(.task(id))
        }
    }

    /// Opens a task from a notification or the scheduled tasks, over the home screen.
    private func show(_ id: Int64) {
        if id == model.overview?.bot && botHome {
            tab = .bot
            path = []
            return
        }
        if let row = model.row(id), let shown = model.currentProject?.id, shown != row.task.project { model.choose(project: nil) }
        path = [.task(id)]
    }
}

/// The tabs along the bottom of the home screen. Only the first carries a number: what waits for you (the "N to confirm"
/// above Duolo Bot's input, or the tasks that need you while the bot is off). Settings gets a dot when a scheduled task wants
/// a look.
private struct HomeTabBar: View {
    @Environment(AppModel.self) private var model
    let tabs: [HomeView.Tab]
    @Binding var selected: HomeView.Tab

    var body: some View {
        HStack(spacing: 0) {
            ForEach(tabs, id: \.self) { item($0) }
        }
        // The whole width in equal parts, as the system's own tab bar (WeChat's) has them.
        .padding(.top, 6).padding(.bottom, 2)
        .background(Palette.bg.ignoresSafeArea(edges: .bottom))
        .overlay(alignment: .top) { Palette.line.frame(height: 0.5) }
    }

    private func item(_ tab: HomeView.Tab) -> some View {
        let t = model.t
        let on = tab == selected
        let (label, count, note) = describe(tab, t)
        return Button { selected = tab } label: {
            VStack(spacing: 3) {
                icon(tab)
                    .frame(width: 24, height: 24)
                    .overlay(alignment: .topTrailing) {
                        if count > 0 {
                            Text(count > 99 ? "99+" : "\(count)").font(.app(11, .semibold, relativeTo: .caption2)).foregroundStyle(Palette.bg)
                                .padding(.horizontal, 5).frame(minWidth: 18, minHeight: 18).background(Palette.wait, in: .capsule)
                                .fixedSize().offset(x: 12, y: -6)
                        } else if note != nil {
                            Circle().fill(Palette.wait).frame(width: 8, height: 8).offset(x: 4, y: -1)
                        }
                    }
                Text(label).font(.app(10, .medium, relativeTo: .caption2)).lineLimit(1)
            }
            .foregroundStyle(on ? Palette.greenText : Palette.dim)
            .frame(maxWidth: .infinity, minHeight: 46)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(label)
        .accessibilityValue(note ?? "")
        .accessibilityAddTraits(on ? [.isButton, .isSelected] : .isButton)
    }

    @ViewBuilder private func icon(_ tab: HomeView.Tab) -> some View {
        switch tab {
        case .bot: DuoloGlyph(size: 22)
        case .tasks: Icon("check-circle", size: 22)
        case .automations: Icon("clock", size: 22)
        case .settings: Icon("gear", size: 22)
        }
    }

    /// The tab's name, its number and what that number or dot means for VoiceOver.
    private func describe(_ tab: HomeView.Tab, _ t: Localizer) -> (String, Int, String?) {
        let first = tab == tabs.first
        switch tab {
        case .bot:
            let n = model.botPending.count
            return (t("mobile.menu.bot"), n, n > 0 ? t("bot.pendingCount", ["n": "\(n)"]) : nil)
        case .tasks:
            let n = first ? model.rows.filter { $0.group == .attention }.count : 0
            return (t("mobile.menu.tasks"), n, n > 0 ? t("mobile.crew.attention", ["count": "\(n)"]) : nil)
        case .automations:
            let n = model.automationsNeedingLook
            return (t("automation.title"), 0, n > 0 ? t("sidebar.needsYou", ["count": "\(n)"]) : nil)
        case .settings:
            return (t("settings.title"), 0, nil)
        }
    }
}

/// Puts the keyboard away, whichever field has it.
@MainActor func hideKeyboard() {
    UIApplication.shared.sendAction(#selector(UIResponder.resignFirstResponder), to: nil, from: nil, for: nil)
}

/// The home screen before the computer has made Duolo Bot: its introduction and the input. What's said first asks the
/// computer for the bot and is said to it once it's there.
struct BotStartView: View {
    @Environment(AppModel.self) private var model
    @State private var draft = ""
    @State private var moreOpen = false
    @FocusState private var composing: Bool

    var body: some View {
        let t = model.t
        // Said before the bot was there: shown until the computer has made it and it's said to the bot.
        let saying = model.botIntent?.say ?? ""
        VStack(spacing: 0) {
            BotHomeHeader()
            ScrollView { BotIntro().padding(.vertical, 24) }.defaultScrollAnchor(.center).scrollBounceBehavior(.basedOnSize)
                .scrollDismissesKeyboard(.interactively)
                // The tab bar is away while the keyboard is up: a tap off the input brings it back.
                .simultaneousGesture(TapGesture().onEnded { composing = false })
            if !saying.isEmpty { Bubble(text: saying).opacity(0.6).padding(.horizontal, 24).padding(.bottom, 8) }
            LinkNotice()
            VStack(spacing: 10) {
                if saying.isEmpty {
                    BotSuggestions(say: say) { text in
                        draft = text
                        composing = true
                    }
                    .padding(.horizontal, -16)
                }
                Composer(text: $draft, focused: $composing, placeholder: t("bot.placeholder"), more: { moreOpen = true }) { say($0) }
            }
            .padding(.horizontal, 16).padding(.top, 4).padding(.bottom, 8)
        }
        .background(Palette.bg)
        .toolbar(.hidden, for: .navigationBar)
        // The computer couldn't make the bot: what was said comes back to the input (see `AppModel.openBot`).
        .task(id: model.botIntent?.draft) {
            guard let back = model.botIntent?.draft, !back.isEmpty else { return }
            draft = back
            model.botIntent = nil
        }
        .sheet(isPresented: $moreOpen) {
            BotMoreSheet { entry in
                if entry.send {
                    say(entry.say)
                } else {
                    draft = entry.say
                    composing = true
                }
            }
            .showsProblems().environment(model).presentationDetents([.medium, .large])
        }
    }

    private func say(_ text: String) {
        // Said: the keyboard goes, and with it back the tab bar.
        composing = false
        Task { await model.tellBot(text, edit: false) }
    }
}
