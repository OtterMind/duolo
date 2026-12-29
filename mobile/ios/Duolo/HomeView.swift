import DuoloKit
import SwiftUI

/// The home screen (docs/mobile.md): tabs along the bottom, the chat with Duolo Bot, the task list, the scheduled tasks, the
/// tokens used and settings. A task opens over them, and back returns to the tab. With the bot turned off on the computer
/// there is no Bot tab, with scheduled tasks turned off no tab for them, and with its token usage plugin off none for tokens.
struct HomeView: View {
    enum Route: Hashable {
        case task(Int64)
        case automation(Int64)
    }

    enum Tab: Hashable {
        case bot, tasks, automations, tokens, settings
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
    /// Scrolling down the task list slides the tab bar away, a little back up brings it back.
    @State private var barHidden = false
    @Environment(\.accessibilityVoiceOverEnabled) private var voiceOver
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    /// The chat with Duolo Bot is the first tab unless the bot is turned off on the computer.
    private var botHome: Bool { model.overview?.dispatchDisabled == false }
    private var tabs: [Tab] {
        // Scheduled tasks once the computer says they are on, as the bot's tab.
        (botHome ? [.bot] : []) + [.tasks] + (model.overview?.automationsDisabled == false ? [.automations] : [])
            + (model.tokenUsageOn ? [.tokens] : []) + [.settings]
    }
    /// The tab shown: Bot's is the task list while the bot is off.
    private var shown: Tab { tabs.contains(tab) ? tab : .tasks }

    var body: some View {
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
            .enablesInteractivePop()
            // The tab bar floats over the pages: what scrolls goes on under its glass.
            .safeAreaInset(edge: .bottom, spacing: 0) {
                if !keyboard {
                    let away = barHidden && !voiceOver
                    VStack(spacing: 0) {
                        if shown != .settings {
                            AppUpdateReminder()
                            NotificationReminder()
                        }
                        HomeTabBar(tabs: tabs, selected: Binding(get: { shown }, set: { tab = $0 }))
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
                // again), and what was typed for the other task stayed in its input.
                switch route {
                case .task(let id): TaskView(id: id).id(id)
                case .automation(let id):
                    AutomationDetailView(id: id) {
                        showAllProjects(for: $0)
                        path.append(.task($0))
                    }
                    .id(id)
                }
            }
        }
        .sheet(item: $newTask) { NewTaskView(initial: $0.text).environment(model) }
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
        case .tasks:
            // Only while it is the tab shown: kept alive under another, its list still moves (a sheet closing, rows coming
            // in), which would hide the bar on a tab with no way to bring it back.
            TaskListView(open: open, newTask: { newTask = NewTask() }, barHidden: shown == .tasks ? $barHidden : .constant(false))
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
        // A little into the home indicator's space, as the system's own tab bar sits.
        .padding(.horizontal, 16).padding(.top, 6).padding(.bottom, -20)
    }

    private func item(_ tab: HomeView.Tab) -> some View {
        let t = model.t
        let on = tab == selected
        let (label, count, note) = describe(tab, t)
        return Button { selected = tab } label: {
            icon(tab)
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

    @ViewBuilder private func icon(_ tab: HomeView.Tab) -> some View {
        switch tab {
        case .bot: DuoloGlyph(size: 26)
        case .tasks: Icon("check-circle", size: 22)
        case .automations: Icon("clock", size: 22)
        case .tokens: Icon("chart", size: 24)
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
        case .tokens:
            return (t("tokens.title"), 0, nil)
        case .settings:
            return (t("settings.title"), 0, nil)
        }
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
    func makeUIView(context: Context) -> ProbeView { ProbeView() }
    func updateUIView(_ view: ProbeView, context: Context) {
        view.install()
        // SwiftUI can re-hide the navigation bar asynchronously during a push; re-apply on the next runloop tick.
        DispatchQueue.main.async { [weak view] in view?.install() }
    }

    final class ProbeView: UIView {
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
                    InteractivePopHook.install(on: found)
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

    static func install(on nav: UINavigationController) {
        let hook: InteractivePopHook
        if let existing = objc_getAssociatedObject(nav, &assocKey) as? InteractivePopHook {
            hook = existing
        } else {
            hook = InteractivePopHook()
            hook.nav = nav
            objc_setAssociatedObject(nav, &assocKey, hook, .OBJC_ASSOCIATION_RETAIN_NONATOMIC)
        }
        var pops = [nav.interactivePopGestureRecognizer]
        if #available(iOS 26, *) { pops.append(nav.interactiveContentPopGestureRecognizer) }
        for case let pop? in pops {
            pop.isEnabled = true
            pop.delegate = hook
        }
    }

    func gestureRecognizerShouldBegin(_ gestureRecognizer: UIGestureRecognizer) -> Bool {
        guard let nav, nav.viewControllers.count > 1, nav.presentedViewController == nil, nav.transitionCoordinator == nil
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

    func enablesInteractivePop() -> some View {
        background(InteractivePopInstaller().frame(width: 0, height: 0).allowsHitTesting(false))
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
                Composer(text: $draft, focused: $composing, placeholder: t("bot.placeholder"), more: { moreOpen = true }, moreLabel: t("bot.panelCan")) { say($0) }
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
