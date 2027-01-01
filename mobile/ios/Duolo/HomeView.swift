import DuoloKit
import SwiftUI

/// The home screen (docs/mobile.md): tabs along the bottom, the chat with Duolo Bot, the task list, the scheduled tasks, the
/// tokens used and settings. A task opens over them, and back returns to the tab. With the bot turned off on the computer
/// there is no Bot tab, with scheduled tasks turned off no tab for them, and with its token usage plugin off none for tokens.
///
/// Where the window is wide (an iPad), a sidebar takes the tab bar's place: the tabs and the task list, with what's picked
/// beside them. The pages are the same ones in both, so a draft or an open task survives the window changing width.
struct HomeView: View {
    enum Route: Hashable {
        case task(Int64)
        case automation(Int64)
    }

    enum Tab: Hashable {
        case bot, tasks, automations, tokens, settings
    }

    /// A task's page: the numbers of two computers' tasks can be the same.
    private struct PageID: Hashable {
        let computer: String?
        let task: Int64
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
    @State private var list = TaskListView.ListState()
    /// The keyboard is up: the tab bar steps aside so the input sits right on it.
    @State private var keyboard = false
    /// Scrolling down the task list slides the tab bar away, a little back up brings it back.
    @State private var barHidden = false
    @State private var overIndicator = true
    @AppStorage("sidebarHidden") private var sidebarHidden = false
    /// Half open, an iPhone Duo folds between the sidebar and the page, not through what is being read.
    @State private var fold: CGFloat?
    /// Too narrow for the sidebar's full width to leave the page enough (an open iPhone Duo held upright).
    @State private var tight = false
    @Environment(\.horizontalSizeClass) private var width
    @Environment(\.accessibilityVoiceOverEnabled) private var voiceOver
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    private var wide: Bool { width == .regular }

    /// The chat with Duolo Bot is the first tab unless the bot is turned off on the computer.
    private var botHome: Bool { model.overview?.dispatchDisabled == false }
    private var tabs: [Tab] {
        // Scheduled tasks once the computer says they are on, as the bot's tab.
        (botHome ? [.bot] : []) + [.tasks] + (model.overview?.automationsDisabled == false ? [.automations] : [])
            + (model.tokenUsageOn ? [.tokens] : []) + [.settings]
    }
    /// The tab shown: Bot's is the task list while the bot is off. Beside the sidebar, which has the task list, Bot's chat
    /// stands in for that tab.
    private var shown: Tab {
        let picked = tabs.contains(tab) ? tab : .tasks
        return wide && picked == .tasks && botHome ? .bot : picked
    }
    /// The task open on top.
    private var openTask: Int64? { if case .task(let id) = path.last { id } else { nil } }

    var body: some View {
        HStack(spacing: 0) {
            if wide && !sidebarHidden {
                HomeSidebar(
                    tabs: tabs, selected: openTask == nil ? shown : nil, task: openTask,
                    pick: { picked in
                        tab = picked
                        replace([])
                    },
                    list: list, open: open, newTask: { newTask = NewTask() },
                    hide: { toggleSidebar(hidden: true) })
                    .frame(width: fold ?? (tight ? 280 : 320))
                    .transition(.move(edge: .leading))
                Palette.line.frame(width: 1).ignoresSafeArea()
            }
            // Listening shows over the input it was started from, not over the sidebar.
            pages.overlay { VoiceOverlay() }
        }
        .background(Palette.bg)
        .background { if wide { shortcuts } }
        .onGeometryChange(for: Bool.self) { $0.safeAreaInsets.bottom >= 20 } action: { overIndicator = $0 }
        .onGeometryChange(for: Bool.self) { $0.size.width < 720 } action: { tight = $0 }
        .onFoldChange { fold = $0 }
        .animation(reduceMotion ? nil : .snappy(duration: 0.25), value: fold)
        .environment(\.showSidebar, wide && sidebarHidden ? { toggleSidebar(hidden: false) } : nil)
        .sheet(item: $newTask) { NewTaskView(initial: $0.text).environment(model) }
        .modifier(TaskListSheets(state: list) { if $0 == openTask { replace([]) } })
        .onReceive(NotificationCenter.default.publisher(for: UIResponder.keyboardWillShowNotification)) { _ in keyboard = true }
        .onReceive(NotificationCenter.default.publisher(for: UIResponder.keyboardWillHideNotification)) { _ in keyboard = false }
        // Another tab, or back from a task: the tab bar is there again.
        .onChange(of: shown) { barHidden = false }
        .onChange(of: path) { barHidden = false }
        // Scheduled tasks turned off while their tab was open: on the task list, not back on them if they come back on.
        .onChange(of: model.overview?.automationsDisabled) { _, off in
            if off == true && tab == .automations { tab = .tasks }
        }
        // The same for the tokens, when the computer's token usage plugin is turned off.
        .onChange(of: model.tokenUsageOn) { _, on in
            if !on && tab == .tokens { tab = .tasks }
        }
        // A fork from the open task: open the new one on top, so back returns to the first (beside the sidebar, in its place).
        .task(id: model.forkedTask) {
            guard let id = model.forkedTask else { return }
            model.forkedTask = nil
            if wide { replace([.task(id)]) } else { path.append(.task(id)) }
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
            case "automations":
                tab = .automations
                if let id = DebugLaunch.value("duoloAutomation").flatMap(Int64.init) { path = [.automation(id)] }
            case "tokens": tab = .tokens
            case "voice":
                model.voice.begin(model) { _, _ in }
                model.voice.keepListening()
            default: break
            }
        }
        #endif
    }

    /// With a keyboard attached, as on the desktop. Here, not on the buttons: they work with the sidebar hidden too.
    private var shortcuts: some View {
        Group {
            // Not over one being written: another would take its place, and what was typed with it. Nor over any other sheet
            // or question: it couldn't show then, and would come up once that one closes.
            Button(model.t("sidebar.newTask")) { if newTask == nil && !UIApplication.shared.isPresenting { newTask = NewTask() } }
                .keyboardShortcut("n").disabled(model.defaultProject == nil)
            Button(model.t(sidebarHidden ? "sidebar.show" : "sidebar.hide")) { toggleSidebar(hidden: !sidebarHidden) }.keyboardShortcut("b")
        }
        .opacity(0).accessibilityHidden(true)
    }

    /// The pages, and with the sidebar hidden the reminders it has while it's shown: under an open task too.
    private var pages: some View {
        VStack(spacing: 0) {
            stack
            if wide && sidebarHidden && !keyboard { VStack(spacing: 0) { reminders }.readable() }
        }
    }

    /// The tabs' pages, and what opens over them.
    private var stack: some View {
        NavigationStack(path: $path) {
            // Every tab stays alive under the one shown, so a draft or a scroll position survives switching.
            ZStack {
                ForEach(tabs, id: \.self) { item in
                    let on = item == shown
                    page(item).opacity(on ? 1 : 0).allowsHitTesting(on).accessibilityHidden(!on)
                }
            }
            .frame(maxHeight: .infinity)
            .swipeDownHidesKeyboard(active: keyboard)
            // A task picked from the sidebar has nothing to go back to.
            .enablesInteractivePop(!wide || path.count > 1 || openTask == nil)
            // The tab bar floats over the pages: what scrolls goes on under its glass.
            .safeAreaInset(edge: .bottom, spacing: 0) {
                if !keyboard && !wide {
                    let away = barHidden && !voiceOver
                    VStack(spacing: 0) {
                        reminders
                        HomeTabBar(tabs: tabs, selected: Binding(get: { shown }, set: { tab = $0 }), overIndicator: overIndicator)
                    }
                    .offset(y: away && !reduceMotion ? 160 : 0).opacity(away && reduceMotion ? 0 : 1)
                    .allowsHitTesting(!away)
                    .animation(.snappy(duration: 0.25), value: away)
                }
            }
            .background(Palette.bg)
            .toolbar(.hidden, for: .navigationBar)
            .navigationDestination(for: Route.self) { route in
                // `.id`: a notification tapped with another task open replaces the page at the same depth. SwiftUI would
                // keep that page and only change its id: no `onAppear`, so the task was never opened (it spun until opened
                // again), and what was typed for the other task stayed in its input. The same for another computer's task
                // with that number.
                switch route {
                case .task(let id): TaskView(id: id, back: !wide || path.first != route).id(PageID(computer: model.current?.id, task: id))
                case .automation(let id):
                    AutomationDetailView(id: id) {
                        showAllProjects(for: $0)
                        path.append(.task($0))
                    }
                    .id(id)
                }
            }
        }
    }

    @ViewBuilder private var reminders: some View {
        if shown != .settings || openTask != nil {
            AppUpdateReminder()
            NotificationReminder()
        }
    }

    @ViewBuilder private func page(_ item: Tab) -> some View {
        switch item {
        case .settings:
            SettingsView()
        case .automations:
            AutomationsView { path.append(.automation($0)) }
        case .tokens:
            TokensView(shown: shown == .tokens)
        case _ where model.overview == nil:
            ProgressView().frame(maxWidth: .infinity, maxHeight: .infinity).background(Palette.bg)
        case .tasks where wide:
            // The sidebar has the list: only shown with the bot off and no task open.
            VStack(spacing: 0) {
                HStack { ShowSidebarButton(); Spacer() }.frame(minHeight: 44).padding(.horizontal, 6).padding(.top, 4).clearsWindowControls()
                Button { newTask = NewTask() } label: {
                    VStack(spacing: 16) {
                        DuoloGlyph(size: 44).foregroundStyle(Palette.dim)
                        Text(model.t("sidebar.newTask")).font(.app(16, .medium)).foregroundStyle(Palette.greenText)
                    }
                    .padding(24).contentShape(Rectangle())
                }
                .buttonStyle(.plain).disabled(model.defaultProject == nil)
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
            .background(Palette.bg)
        case .tasks:
            // Only while it is the tab shown: kept alive under another, its list still moves (a sheet closing, rows coming
            // in), which would hide the bar on a tab with no way to bring it back.
            TaskListView(state: list, open: open, newTask: { newTask = NewTask() }, barHidden: shown == .tasks ? $barHidden : .constant(false))
        case .bot:
            if let bot = model.botRow {
                // "All tasks" under the tasks at work means all of them, whatever project the list picked last.
                TaskView(id: bot.id, home: TaskView.Home(open: open) {
                    model.choose(project: nil)
                    tab = .tasks
                    if wide { toggleSidebar(hidden: false) }
                })
                // It stays alive under Settings, where the computer is switched: what was typed for one isn't the other's.
                .id(PageID(computer: model.current?.id, task: bot.id))
            } else {
                BotStartView()
            }
        }
    }

    /// Opens a task from the chat, the task list or the tasks at work.
    private func open(_ id: Int64) {
        if id == model.overview?.bot && botHome {
            tab = .bot
            replace([])
        } else if wide {
            // In place of the one open. Should the window turn narrow, back leads to the list it was picked from.
            tab = .tasks
            if openTask != id || path.count > 1 { replace([.task(id)]) }
        } else {
            path.append(.task(id))
        }
    }

    /// Beside the sidebar the page changes in place, without sliding in.
    private func replace(_ next: [Route]) {
        var still = Transaction()
        still.disablesAnimations = wide
        withTransaction(still) { path = next }
    }

    private func toggleSidebar(hidden: Bool) {
        withAnimation(reduceMotion ? nil : .snappy(duration: 0.25)) { sidebarHidden = hidden }
    }

    /// Opens a task from a notification or the scheduled tasks, over the home screen.
    private func show(_ id: Int64) {
        if id == model.overview?.bot && botHome {
            tab = .bot
            path = []
            return
        }
        showAllProjects(for: id)
        path = [.task(id)]
    }

    /// Back on all projects if the task list shows another one than the task's, so it is there on coming back.
    private func showAllProjects(for id: Int64) {
        if let row = model.row(id), let shown = model.currentProject?.id, shown != row.task.project { model.choose(project: nil) }
    }
}

/// The tabs along the bottom of the home screen (docs/design/mobile-tabbar): Duolo Bot on its own on the left, the others
/// joined in one glass capsule, icons only, floating over the page. The one shown is green on a faint capsule. Only the
/// first carries a number: what waits for you (the "N to confirm" above Duolo Bot's input, or the tasks that need you while
/// the bot is off). Scheduled tasks get a dot when one wants a look.
private struct HomeTabBar: View {
    @Environment(AppModel.self) private var model
    let tabs: [HomeView.Tab]
    @Binding var selected: HomeView.Tab
    /// The system's own bar along the bottom (the home indicator) has its room there.
    let overIndicator: Bool

    var body: some View {
        HStack(spacing: 12) {
            if tabs.contains(.bot) {
                item(.bot)
                    .frame(width: 58, height: 58)
                    .glass(Circle())
            }
            HStack(spacing: 0) {
                ForEach(tabs.filter { $0 != .bot }, id: \.self) { item($0) }
            }
            .padding(.horizontal, 5)
            .frame(maxWidth: .infinity, minHeight: 58)
            .glass(Capsule())
        }
        // A little into the home indicator's space, as the system's own tab bar sits. Without one (a phone with a home
        // button, an iPad's window that isn't full screen) it would be cut off.
        .padding(.horizontal, 16).padding(.top, 6).padding(.bottom, overIndicator ? -20 : 8)
    }

    private func item(_ tab: HomeView.Tab) -> some View {
        let on = tab == selected
        let (label, count, note) = tab.describe(model, first: tab == tabs.first)
        return Button { selected = tab } label: {
            tab.icon
                .frame(width: 24, height: 24)
                .overlay(alignment: .topTrailing) {
                    if count > 0 {
                        Text(count > 99 ? "99+" : "\(count)").font(.app(11, .semibold, relativeTo: .caption2)).foregroundStyle(Palette.bg)
                            .padding(.horizontal, 5).frame(minWidth: 18, minHeight: 18).background(Palette.wait, in: .capsule)
                            .fixedSize().offset(x: 12, y: -8)
                    } else if note != nil {
                        Circle().fill(Palette.wait).frame(width: 8, height: 8).offset(x: 4, y: -1)
                    }
                }
                .foregroundStyle(on ? Palette.green : Palette.tabIcon)
                .frame(maxWidth: .infinity, minHeight: 48)
                .background { if on && tab != .bot { Capsule().fill(Palette.text.opacity(0.08)) } }
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(label)
        .accessibilityValue(note ?? "")
        .accessibilityAddTraits(on ? [.isButton, .isSelected] : .isButton)
    }
}

private extension HomeView.Tab {
    @ViewBuilder var icon: some View {
        switch self {
        case .bot: DuoloGlyph(size: 26)
        case .tasks: Icon("check-circle", size: 22)
        case .automations: Icon("clock", size: 22)
        case .tokens: Icon("chart", size: 24)
        case .settings: Icon("gear", size: 22)
        }
    }

    /// The tab's name, its number and what that number or dot means for VoiceOver. `first`: it's the first tab, the one with
    /// a number.
    @MainActor func describe(_ model: AppModel, first: Bool) -> (label: String, count: Int, note: String?) {
        let t = model.t
        switch self {
        case .bot:
            let n = model.botPending.count
            return (t("mobile.menu.bot"), n, n > 0 ? t("bot.pendingCount", ["n": "\(n)"]) : nil)
        case .tasks:
            let n = first ? model.rows.filter { $0.group == .attention }.count : 0
            return (t("mobile.menu.tasks"), n, n > 0 ? t("mobile.crew.attention", ["count": "\(n)"]) : nil)
        case .automations:
            let n = model.automationsNeedingLook
            return (t("automation.title"), 0, n > 0 ? t("sidebar.needsYou", ["count": "\(n)"]) : nil)
        case .tokens:
            return (t("tokens.title"), 0, nil)
        case .settings:
            return (t("settings.title"), 0, nil)
        }
    }
}

/// The home screen's left side in a wide window: the tabs by name, then the task list, as the desktop's sidebar.
private struct HomeSidebar: View {
    @Environment(AppModel.self) private var model
    let tabs: [HomeView.Tab]
    /// The tab shown beside it; nil while a task is.
    let selected: HomeView.Tab?
    let task: Int64?
    let pick: (HomeView.Tab) -> Void
    let list: TaskListView.ListState
    let open: (Int64) -> Void
    let newTask: () -> Void
    let hide: () -> Void

    var body: some View {
        let rows = tabs.filter { $0 != .tasks }
        VStack(spacing: 0) {
            VStack(spacing: 2) {
                if let first = rows.first {
                    HStack(spacing: 4) {
                        row(first)
                        IconButton(icon: "sidebar-collapse", label: model.t("sidebar.hide"), action: hide)
                    }
                    .padding(.horizontal, 8)
                    .clearsWindowControls()
                }
                ForEach(rows.dropFirst(), id: \.self) { row($0).padding(.horizontal, 8) }
            }
            .padding(.top, 4).padding(.bottom, 8)
            Palette.line.frame(height: 1)
            TaskListView(state: list, open: open, newTask: newTask, inSidebar: true, selected: task)
            AppUpdateReminder()
            NotificationReminder()
        }
        .background(Palette.bg)
    }

    private func row(_ tab: HomeView.Tab) -> some View {
        let on = tab == selected
        let (label, count, note) = tab.describe(model, first: tab == tabs.first)
        return Button { pick(tab) } label: {
            HStack(spacing: 12) {
                tab.icon.frame(width: 24, height: 24).foregroundStyle(on ? Palette.green : Palette.muted)
                Text(tab == .bot ? model.t("bot.name") : label).font(.app(16, on ? .semibold : .medium)).foregroundStyle(Palette.text).lineLimit(1)
                Spacer(minLength: 4)
                if count > 0 {
                    Text(count > 99 ? "99+" : "\(count)").font(.app(12, .semibold, relativeTo: .caption)).foregroundStyle(Palette.bg)
                        .padding(.horizontal, 6).frame(minWidth: 20, minHeight: 20).background(Palette.wait, in: .capsule)
                } else if note != nil {
                    Circle().fill(Palette.wait).frame(width: 8, height: 8)
                }
            }
            .padding(.horizontal, 10).frame(minHeight: 44)
            .background(on ? Palette.raised : .clear, in: .rect(cornerRadius: 10))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(label)
        .accessibilityValue(note ?? "")
        .accessibilityAddTraits(on ? [.isButton, .isSelected] : .isButton)
    }
}

/// Scrolling a list down slides the tab bar away, scrolling a little back up (or reaching the top) brings it back. Reads
/// the scroll position, which iOS 17 doesn't offer: there the tab bar stays.
struct HidesTabBarOnScroll: ViewModifier {
    @Binding var hidden: Bool
    /// How far it went the same way since it last turned.
    @State private var run: CGFloat = 0

    private struct Spot: Equatable {
        var y: CGFloat
        var end: CGFloat
    }

    func body(content: Content) -> some View {
        if #available(iOS 18, *) {
            content.onScrollGeometryChange(for: Spot.self) { geometry in
                Spot(y: geometry.contentOffset.y + geometry.contentInsets.top,
                     end: geometry.contentSize.height + geometry.contentInsets.top + geometry.contentInsets.bottom - geometry.containerSize.height)
            } action: { old, new in
                // Near the top it shows; the bounce past either end isn't the reader turning back.
                if new.y < 24 {
                    run = 0
                    hidden = false
                    return
                }
                guard new.y <= new.end, old.y <= old.end else { return }
                let step = new.y - old.y
                if step == 0 { return }
                if (step > 0) != (run > 0) { run = 0 }
                run += step
                if run > 24 { hidden = true } else if run < -24 { hidden = false }
            }
        } else {
            content
        }
    }
}

private extension View {
    /// The tab bar's glass: the system's Liquid Glass on iOS 26, else its thinnest material with a hairline and a shadow.
    @ViewBuilder func glass<S: Shape>(_ shape: S) -> some View {
        if #available(iOS 26, *) {
            glassEffect(.regular.interactive(), in: shape)
        } else {
            background(.ultraThinMaterial, in: shape)
                .overlay(shape.stroke(Palette.line, lineWidth: 0.5))
                .shadow(color: .black.opacity(0.14), radius: 14, y: 8)
        }
    }
}

/// Puts the keyboard away, whichever field has it.
@MainActor func hideKeyboard() {
    UIApplication.shared.sendAction(#selector(UIResponder.resignFirstResponder), to: nil, from: nil, for: nil)
}

/// A little swipe down anywhere puts the keyboard away, also where nothing scrolls.
/// When `active` is nil it tracks the system keyboard notifications itself.
struct SwipeDownHidesKeyboard: ViewModifier {
    var active: Bool?
    @State private var shown = false

    private var keyboard: Bool { active ?? shown }

    func body(content: Content) -> some View {
        content
            .simultaneousGesture(DragGesture(minimumDistance: 10).onChanged { drag in
                let down = drag.translation.height
                if keyboard && down > 24 && down > abs(drag.translation.width) { hideKeyboard() }
            })
            .onReceive(NotificationCenter.default.publisher(for: UIResponder.keyboardWillShowNotification)) { _ in
                if active == nil { shown = true }
            }
            .onReceive(NotificationCenter.default.publisher(for: UIResponder.keyboardWillHideNotification)) { _ in
                if active == nil { shown = false }
            }
    }
}

/// Locates the enclosing `UINavigationController` via the `UIView` responder chain once attached to a window and
/// installs `InteractivePopHook` on it.
private struct InteractivePopInstaller: UIViewRepresentable {
    /// Whether the page on top has one to go back to.
    let allowed: Bool

    func makeUIView(context: Context) -> ProbeView { ProbeView() }
    func updateUIView(_ view: ProbeView, context: Context) {
        view.allowed = allowed
        view.install()
        // SwiftUI can re-hide the navigation bar asynchronously during a push; re-apply on the next runloop tick.
        DispatchQueue.main.async { [weak view] in view?.install() }
    }

    final class ProbeView: UIView {
        var allowed = true

        override func didMoveToWindow() {
            super.didMoveToWindow()
            if window != nil {
                install()
                DispatchQueue.main.async { [weak self] in self?.install() }
            }
        }

        func install() {
            var responder: UIResponder? = next
            while let current = responder {
                let found = (current as? UINavigationController) ?? (current as? UIViewController)?.navigationController
                if let found {
                    InteractivePopHook.install(on: found, allowed: allowed)
                    return
                }
                responder = current.next
            }
        }
    }
}

/// Persistent `UIGestureRecognizerDelegate` retained on the `UINavigationController` itself via associated object,
/// so interactive pop works even with `.toolbar(.hidden, for: .navigationBar)` and never leaves a dangling delegate
/// when child screens pop back to the root.
@MainActor
private final class InteractivePopHook: NSObject, UIGestureRecognizerDelegate {
    private static var assocKey: UInt8 = 0
    private weak var nav: UINavigationController?
    private var allowed = true

    static func install(on nav: UINavigationController, allowed: Bool) {
        let hook: InteractivePopHook
        if let existing = objc_getAssociatedObject(nav, &assocKey) as? InteractivePopHook {
            hook = existing
        } else {
            hook = InteractivePopHook()
            hook.nav = nav
            objc_setAssociatedObject(nav, &assocKey, hook, .OBJC_ASSOCIATION_RETAIN_NONATOMIC)
        }
        hook.allowed = allowed
        var pops = [nav.interactivePopGestureRecognizer]
        if #available(iOS 26, *) { pops.append(nav.interactiveContentPopGestureRecognizer) }
        for case let pop? in pops {
            pop.isEnabled = true
            pop.delegate = hook
        }
    }

    func gestureRecognizerShouldBegin(_ gestureRecognizer: UIGestureRecognizer) -> Bool {
        guard allowed, let nav, nav.viewControllers.count > 1, nav.presentedViewController == nil, nav.transitionCoordinator == nil
        else { return false }
        // For iOS 26's full-screen content pop gesture, only begin on clear rightward drags so vertical scroll wins cleanly.
        if let pan = gestureRecognizer as? UIPanGestureRecognizer, !(gestureRecognizer is UIScreenEdgePanGestureRecognizer) {
            let v = pan.velocity(in: nav.view)
            return v.x > 0 && abs(v.x) > abs(v.y) * 1.4
        }
        return true
    }

    func gestureRecognizer(_ gestureRecognizer: UIGestureRecognizer, shouldRecognizeSimultaneouslyWith other: UIGestureRecognizer) -> Bool {
        // SwiftUI gestures on the screen (the swipe down that hides the keyboard, taps) would otherwise keep the pop from
        // starting at all; scroll views still take their own drags. A press held down (the microphone while it listens)
        // keeps the finger too: moving it right then isn't going back.
        if let press = other as? UILongPressGestureRecognizer, press.minimumPressDuration > 0 { return false }
        return !(other.view is UIScrollView)
    }

    func gestureRecognizer(_ gestureRecognizer: UIGestureRecognizer, shouldRequireFailureOf other: UIGestureRecognizer) -> Bool {
        // Defer full-screen content pop to horizontally scrollable views (code blocks, tables, terminal panes).
        guard !(gestureRecognizer is UIScreenEdgePanGestureRecognizer),
              let scroll = other.view as? UIScrollView,
              other === scroll.panGestureRecognizer
        else { return false }
        return scroll.contentSize.width > scroll.bounds.width + 1
    }
}

extension View {
    func swipeDownHidesKeyboard(active: Bool? = nil) -> some View {
        modifier(SwipeDownHidesKeyboard(active: active))
    }

    func enablesInteractivePop(_ allowed: Bool = true) -> some View {
        background(InteractivePopInstaller(allowed: allowed).frame(width: 0, height: 0).allowsHitTesting(false))
    }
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
            ScrollView { BotIntro().padding(.vertical, 24).readable() }.defaultScrollAnchor(.center).scrollBounceBehavior(.basedOnSize)
                .scrollDismissesKeyboard(.interactively)
                // The tab bar is away while the keyboard is up: a tap off the input brings it back.
                .simultaneousGesture(TapGesture().onEnded { composing = false })
            if !saying.isEmpty { Bubble(text: saying).opacity(0.6).padding(.horizontal, 24).padding(.bottom, 8).readable() }
            LinkNotice().readable()
            VStack(spacing: 10) {
                if saying.isEmpty {
                    BotSuggestions(say: say) { text in
                        draft = text
                        composing = true
                    }
                    .padding(.horizontal, -16)
                }
                Composer(text: $draft, focused: $composing, placeholder: t("bot.placeholder"), more: { moreOpen = true }, moreLabel: t("bot.panelCan")) { say($0) }
            }
            .padding(.horizontal, 16).padding(.top, 4).padding(.bottom, 8)
            .readable()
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

private extension UIApplication {
    /// A sheet, a full screen page or a question is up, whichever page it came from.
    var isPresenting: Bool {
        connectedScenes.compactMap { ($0 as? UIWindowScene)?.keyWindow?.rootViewController }.contains { $0.presentedViewController != nil }
    }
}
