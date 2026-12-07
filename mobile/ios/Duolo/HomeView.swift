import DuoloKit
import SwiftUI

/// The home screen (docs/mobile.md): the chat with Duolo Bot, with the tasks at work in a row under its title, the task list
/// one level down and everything else in the menu. With the bot turned off on the computer the task list is the home screen.
struct HomeView: View {
    enum Route: Hashable {
        case task(Int64)
        case tasks
    }

    /// The new task page; `text` is what was said, to edit before sending.
    struct NewTask: Identifiable {
        let id = UUID()
        var text = ""
    }

    @Environment(AppModel.self) private var model
    @State private var path: [Route] = []
    @State private var showMenu = false
    @State private var showAutomations = false
    @State private var newTask: NewTask?

    /// The chat with Duolo Bot is the home screen unless the bot is turned off on the computer.
    private var botHome: Bool { model.overview?.dispatchDisabled == false }

    var body: some View {
        NavigationStack(path: $path) {
            root
                .navigationDestination(for: Route.self) { route in
                    switch route {
                    case .task(let id): TaskView(id: id)
                    case .tasks: TaskListView(menu: nil, open: open, newTask: { newTask = NewTask() })
                    }
                }
        }
        .fullScreenCover(item: $newTask) { NewTaskView(initial: $0.text).environment(model) }
        .overlay {
            MenuView(isPresented: $showMenu, filtering: !botHome) {
                showAutomations = true
            } tasks: { project in
                model.choose(project: project)
                if botHome { path = [.tasks] }
            }
        }
        .onChange(of: model.overview?.automationsDisabled) { _, disabled in
            if disabled == true { showAutomations = false }
        }
        .sheet(isPresented: $showAutomations) {
            AutomationsView { id in
                showAutomations = false
                show(id)
            }
            .environment(model)
        }
        // A fork from the open task: open the new one on top, so back returns to the first.
        .task(id: model.forkedTask) {
            guard let id = model.forkedTask else { return }
            model.forkedTask = nil
            path.append(.task(id))
        }
        // 点了通知：打开那个任务，只看别的项目时回到全部。Duolo Bot's is the home screen.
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
            case "tasks": path = [.tasks]
            case "menu", "settings", "pair", "accounts": showMenu = true
            case "automations": showAutomations = true
            case "voice":
                model.voice.begin(model) { _, _ in }
                model.voice.keepListening()
            default: break
            }
        }
        #endif
    }

    @ViewBuilder private var root: some View {
        if model.overview == nil {
            ProgressView().frame(maxWidth: .infinity, maxHeight: .infinity).background(Palette.bg).toolbar(.hidden, for: .navigationBar)
        } else if !botHome {
            TaskListView(menu: { showMenu = true }, open: open, newTask: { newTask = NewTask() })
        } else if let bot = model.botRow {
            // "All N" at the end of the row of avatars means all of them, whatever project the menu picked last.
            TaskView(id: bot.id, home: TaskView.Home(menu: { showMenu = true }, open: open) {
                model.choose(project: nil)
                path.append(.tasks)
            })
        } else {
            BotStartView { showMenu = true }
        }
    }

    /// Opens a task from the home screen, the task list or the row of avatars.
    private func open(_ id: Int64) {
        if id == model.overview?.bot { path = [] } else { path.append(.task(id)) }
    }

    /// Opens a task from a notification or the scheduled tasks, over the home screen.
    private func show(_ id: Int64) {
        if id == model.overview?.bot && botHome {
            path = []
            return
        }
        if let row = model.row(id), let shown = model.currentProject?.id, shown != row.task.project { model.choose(project: nil) }
        path = [.task(id)]
    }
}

/// The home screen before the computer has made Duolo Bot: its introduction and the input. What's said first asks the
/// computer for the bot and is said to it once it's there.
struct BotStartView: View {
    @Environment(AppModel.self) private var model
    let menu: () -> Void
    @State private var draft = ""
    @State private var moreOpen = false
    @FocusState private var composing: Bool

    var body: some View {
        let t = model.t
        // Said before the bot was there: shown until the computer has made it and it's said to the bot.
        let saying = model.botIntent?.say ?? ""
        VStack(spacing: 0) {
            BotHomeHeader(menu: menu)
            ScrollView { BotIntro().padding(.vertical, 24) }.defaultScrollAnchor(.center).scrollBounceBehavior(.basedOnSize)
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
            .environment(model).presentationDetents([.medium, .large])
        }
    }

    private func say(_ text: String) {
        Task { await model.tellBot(text, edit: false) }
    }
}
