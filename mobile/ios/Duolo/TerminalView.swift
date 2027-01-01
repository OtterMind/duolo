import DuoloKit
import SwiftUI
import UIKit
import WebKit

/// A task's terminal on the phone (docs/mobile.md, "Terminal on the phone"): the computer's terminal as it shows it,
/// drawn by xterm.js (mobile/terminal/, shared with Android). As Orca's mobile terminal: at the phone's own size by
/// default (the computer's terminal takes it, so programs lay themselves out for the phone), or at the computer's,
/// fitted to the phone's width; the keyboard and the key bar always type into it.
struct TerminalView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    let task: Int64
    let title: String
    @State private var screen = TerminalScreen()
    @State private var moreKeys = false
    @State private var localhost: LocalhostTarget?

    var body: some View {
        let t = model.t
        VStack(spacing: 0) {
            HStack(spacing: 4) {
                IconButton(icon: "x", label: t("common.collapse")) { dismiss() }
                Text(title).font(.app(15, .semibold)).foregroundStyle(Palette.text).lineLimit(1).frame(maxWidth: .infinity)
                IconButton(icon: "copy", label: t("mobile.terminal.copy")) { screen.copyText() }
                // Shows the other way: the computer's width while at the phone's size, and back.
                IconButton(
                    icon: screen.phoneFit ? "device-desktop" : "device-mobile",
                    label: t(screen.phoneFit ? "mobile.terminal.desktopWidth" : "mobile.terminal.phoneSize")
                ) { screen.setPhoneFit(!screen.phoneFit) }
            }
            .padding(.horizontal, 8).padding(.vertical, 2)
            .clearsWindowControls()
            Palette.line.frame(height: 1)
            ZStack {
                TerminalWebView(view: screen.view)
                overlay
            }
            .background(Color(red: 0x16 / 255, green: 0x16 / 255, blue: 0x16 / 255))
            if screen.typing {
                TerminalKeyBar(screen: screen, moreKeys: $moreKeys)
            }
        }
        .background(Palette.bg)
        .sheet(isPresented: $moreKeys) {
            TerminalMoreKeys(screen: screen).environment(model).presentationDetents([.medium])
        }
        .fullScreenCover(item: $localhost) { LocalhostView(target: $0).showsProblems().environment(model) }
        .onAppear {
            screen.onLink = { url in
                if let target = LocalhostTarget(link: url.absoluteString) {
                    localhost = target
                } else {
                    UIApplication.shared.open(url)
                }
            }
            Task { await screen.start(model: model, task: task) }
        }
        .onDisappear { screen.stop() }
    }

    @ViewBuilder private var overlay: some View {
        let t = model.t
        if let ended = screen.ended {
            VStack(spacing: 16) {
                Icon("terminal", size: 24).foregroundStyle(Palette.muted)
                Text(ended.map { model.message($0) } ?? t("mobile.terminal.ended"))
                    .multilineTextAlignment(.center).foregroundStyle(Palette.text)
                if ended?.code == "terminalInChat" {
                    let switching = model.availability(Feature.setSurface, task: model.row(task)?.task)
                    Button(t("mobile.terminal.switch")) { Task { await screen.switchToTerminal(model: model) } }
                        .buttonStyle(PrimaryButtonStyle()).disabled(!switching.isAvailable || screen.switching)
                    if let why = switching.explanation(t) { Text(why).font(.app(13)).foregroundStyle(Palette.muted) }
                } else {
                    Button(t("mobile.retry")) { Task { await screen.reopen() } }.buttonStyle(PrimaryButtonStyle())
                }
            }
            .padding(32).frame(maxWidth: .infinity, maxHeight: .infinity).background(Palette.bg)
        } else if screen.state == .connecting {
            VStack(spacing: 12) {
                ProgressView()
                Text(t("mobile.terminal.connecting")).font(.app(13)).foregroundStyle(Palette.muted)
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity).allowsHitTesting(false)
        } else if screen.state == .offline {
            VStack {
                Text(t("mobile.terminal.offline")).font(.app(13)).foregroundStyle(Palette.text)
                    .padding(.horizontal, 12).padding(.vertical, 8).background(Palette.raised, in: RoundedRectangle(cornerRadius: 8))
                Spacer()
            }
            .padding(12).allowsHitTesting(false)
        }
    }
}

/// The page that draws the terminal and the session it mirrors.
@MainActor @Observable
final class TerminalScreen: NSObject, WKScriptMessageHandler {
    private(set) var state: TerminalSession.State = .connecting
    /// Set when the stream ended: the error, or nil inside when it just ended.
    private(set) var ended: AppError??
    private(set) var switching = false
    /// At the phone's own size (Orca's phone fit); off: at the computer's, fitted to the phone's width.
    private(set) var phoneFit = UserDefaults.standard.object(forKey: TerminalScreen.phoneFitKey) as? Bool ?? true
    private(set) var keyboardShown = false
    /// Typing goes in whenever the terminal is live, as Orca's.
    var typing: Bool { state == .live && ended == nil }
    /// Held on the key bar for the next key (Orca's sticky modifiers).
    var modifiers = TerminalModifiers()
    /// The program asked for application cursor keys: the arrows type their SS3 form.
    private(set) var appCursor = false
    @ObservationIgnored var onLink: ((URL) -> Void)?
    @ObservationIgnored let view: WKWebView
    @ObservationIgnored private var session: TerminalSession?
    @ObservationIgnored private var listener: Task<Void, Never>?
    @ObservationIgnored private var ready = false
    @ObservationIgnored private var pending: [String] = []
    @ObservationIgnored private var task: Int64 = 0
    /// The size the page last asked for: it asks once, maybe before the session is there, which gets it when attached.
    @ObservationIgnored private var wantedFit: (cols: Int, rows: Int)?
    @ObservationIgnored private weak var model: AppModel?

    private static let zoomKey = "terminal.zoom"
    private static let phoneFitKey = "terminal.phoneFit"
    @ObservationIgnored private var keyboardObservers: [NSObjectProtocol] = []

    override init() {
        let config = WKWebViewConfiguration()
        config.websiteDataStore = .nonPersistent()
        let controller = WKUserContentController()
        config.userContentController = controller
        view = WKWebView(frame: .zero, configuration: config)
        view.isOpaque = false
        view.backgroundColor = .clear
        view.scrollView.isScrollEnabled = false
        view.scrollView.bounces = false
        view.scrollView.contentInsetAdjustmentBehavior = .never
        super.init()
        controller.add(WeakHandler(self), name: "duolo")
        if let page = Bundle.main.url(forResource: "terminal", withExtension: "html", subdirectory: "terminal") {
            view.loadFileURL(page, allowingReadAccessTo: page.deletingLastPathComponent())
        }
        let center = NotificationCenter.default
        keyboardObservers = [
            center.addObserver(forName: UIResponder.keyboardWillShowNotification, object: nil, queue: .main) { [weak self] _ in
                MainActor.assumeIsolated { self?.keyboardShown = true }
            },
            center.addObserver(forName: UIResponder.keyboardWillHideNotification, object: nil, queue: .main) { [weak self] _ in
                MainActor.assumeIsolated { self?.keyboardShown = false }
            },
        ]
    }

    func start(model: AppModel, task: Int64) async {
        guard session == nil else { return }
        self.task = task
        self.model = model
        guard let session = await model.openTerminal(task) else {
            ended = .some(.computerOffline)
            return
        }
        attach(session)
    }

    private func attach(_ session: TerminalSession) {
        self.session = session
        if let wantedFit { Task { await session.fit(cols: wantedFit.cols, rows: wantedFit.rows) } }
        listener?.cancel()
        listener = Task { [weak self] in
            for await event in session.events {
                self?.handle(event)
            }
        }
    }

    func stop() {
        keyboardObservers.forEach(NotificationCenter.default.removeObserver)
        keyboardObservers = []
        listener?.cancel()
        if let session { Task { await session.close() } }
        session = nil
    }

    func reopen() async {
        ended = nil
        state = .connecting
        if let session {
            await session.reopen()
        } else if let model {
            // It has none yet (the computer wasn't there when it opened): open it now.
            await start(model: model, task: task)
        }
    }

    /// The writer runs in chat mode: run it in its terminal (the same conversation), then mirror that.
    func switchToTerminal(model: AppModel) async {
        switching = true
        defer { switching = false }
        guard await model.submit(.setSurface(task: task, surface: "terminal")) else { return }
        // The computer starts the terminal after answering; give it a moment before asking for it.
        try? await Task.sleep(for: .seconds(1.5))
        await reopen()
    }

    func setPhoneFit(_ on: Bool) {
        phoneFit = on
        UserDefaults.standard.set(on, forKey: Self.phoneFitKey)
        call(["t": "phoneFit", "on": on])
    }

    func showKeyboard() { call(["t": "focus"]) }

    func copyText() { call(["t": "text"]) }

    /// A key on the key bar (`TerminalKeys.plain`'s names), with the held modifiers.
    func key(_ name: String) {
        let held = modifiers
        modifiers = TerminalModifiers()
        call(["t": "clear"])
        Task { await session?.key(name, modifiers: held, app: appCursor) }
    }

    func paste() {
        guard let text = UIPasteboard.general.string, !text.isEmpty else { return }
        call(["t": "paste", "text": text])
    }

    func hideKeyboard() { call(["t": "blur"]) }

    // MARK: Session -> page

    private func handle(_ event: TerminalEvent) {
        switch event {
        case .state(let next):
            state = next
            if next == .live { ended = nil }
            call(["t": "input", "enabled": typing])
        case .ended(let error):
            ended = .some(error)
            call(["t": "input", "enabled": false])
        case .step(let step, let seq):
            switch step {
            case .reset(let cols, let rows, let data):
                call(["t": "reset", "seq": seq, "cols": cols, "rows": rows, "data": data.base64EncodedString()])
                if typing { call(["t": "input", "enabled": true]) }
            case .resize(let cols, let rows):
                call(["t": "resize", "cols": cols, "rows": rows])
            case .write(let data):
                call(["t": "write", "seq": seq, "data": data.base64EncodedString()])
            case .resync:
                break
            }
        }
    }

    private func call(_ message: [String: Any]) {
        guard let data = try? JSONSerialization.data(withJSONObject: message), let json = String(data: data, encoding: .utf8) else { return }
        let script = "window.duolo.receive(\(json))"
        if ready {
            view.evaluateJavaScript(script, completionHandler: nil)
        } else {
            pending.append(script)
        }
    }

    // MARK: Page -> session

    func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage) {
        guard let body = message.body as? String, let data = body.data(using: .utf8),
            let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any], let type = object["t"] as? String
        else { return }
        switch type {
        case "ready":
            ready = true
            let zoom = UserDefaults.standard.double(forKey: Self.zoomKey)
            let initial = #"{"t":"init","zoom":"# + "\(zoom > 0 ? zoom : 1),\"phoneFit\":\(phoneFit)}"
            view.evaluateJavaScript("window.duolo.receive(\(initial))", completionHandler: nil)
            for script in pending { view.evaluateJavaScript(script, completionHandler: nil) }
            pending.removeAll()
        case "written":
            if let seq = (object["seq"] as? NSNumber)?.int64Value { Task { await session?.drawn(seq) } }
        case "data":
            guard typing, let text = object["text"] as? String else { return }
            let held = modifiers
            modifiers = TerminalModifiers()
            // A chord ends the page's line: its field starts again, so what it sends next lines up with the terminal.
            if held.any { call(["t": "clear"]) }
            Task { await session?.type(text, modifiers: held) }
        case "scroll":
            // A full-screen program's own scrolling (wheel reports or arrows): looking around, so not only while typing.
            guard let text = object["text"] as? String else { return }
            Task { await session?.scroll(text) }
        case "modes":
            appCursor = object["appCursor"] as? Bool ?? false
        case "link":
            if let link = object["url"] as? String, let url = URL(string: link) { onLink?(url) }
        case "text":
            if let text = object["text"] as? String { UIPasteboard.general.string = text }
        case "zoom":
            if let zoom = object["value"] as? Double { UserDefaults.standard.set(zoom, forKey: Self.zoomKey) }
        case "fit":
            let cols = (object["cols"] as? NSNumber)?.intValue ?? 0
            let rows = (object["rows"] as? NSNumber)?.intValue ?? 0
            wantedFit = (cols, rows)
            Task { await session?.fit(cols: cols, rows: rows) }
        default:
            break
        }
    }
}

/// Holds the screen weakly: the content controller would keep it alive otherwise.
private final class WeakHandler: NSObject, WKScriptMessageHandler {
    weak var target: TerminalScreen?
    init(_ target: TerminalScreen) { self.target = target }

    func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage) {
        MainActor.assumeIsolated { target?.userContentController(controller, didReceive: message) }
    }
}

private struct TerminalWebView: UIViewRepresentable {
    let view: WKWebView
    func makeUIView(context: Context) -> WKWebView { view }
    func updateUIView(_ uiView: WKWebView, context: Context) {}
}

/// The keys a phone keyboard lacks, above it: two rows that fit the width, so every key is in sight (none scrolled off).
/// Enter, which sends what was typed, is green at the end of the first row; the rest of the keys are under ⋯.
struct TerminalKeyBar: View {
    @Environment(AppModel.self) private var model
    let screen: TerminalScreen
    @Binding var moreKeys: Bool

    var body: some View {
        let t = model.t
        VStack(spacing: 6) {
            HStack(spacing: 5) {
                KeyCap("Esc", wide: true) { screen.key("escape") }
                KeyCap("Tab", wide: true) { screen.key("tab") }
                KeyCap("⇧Tab", wide: true) { screen.key("shiftTab") }
                KeyCap("←", repeats: true, wide: true) { screen.key("arrowLeft") }
                KeyCap("↑", repeats: true, wide: true) { screen.key("arrowUp") }
                KeyCap("↓", repeats: true, wide: true) { screen.key("arrowDown") }
                KeyCap("→", repeats: true, wide: true) { screen.key("arrowRight") }
                KeyCap("⏎", wide: true, primary: true, label: t("mobile.terminal.enter")) { screen.key("enter") }
            }
            HStack(spacing: 5) {
                KeyCap("Ctrl", held: screen.modifiers.ctrl, wide: true) { screen.modifiers.ctrl.toggle() }
                KeyCap("Alt", held: screen.modifiers.alt, wide: true) { screen.modifiers.alt.toggle() }
                KeyCap("^C", wide: true) { screen.key("ctrlC") }
                KeyCap("^D", wide: true) { screen.key("ctrlD") }
                KeyCap("^Z", wide: true) { screen.key("ctrlZ") }
                KeyCap("^R", wide: true) { screen.key("ctrlR") }
                IconKey(icon: "paste", label: t("mobile.terminal.paste")) { screen.paste() }
                IconKey(icon: "kebab-horizontal", label: t("mobile.terminal.moreKeys")) { moreKeys = true }
                if screen.keyboardShown {
                    IconKey(icon: "chevron-down", label: t("mobile.terminal.hideKeyboard")) { screen.hideKeyboard() }
                } else {
                    IconKey(icon: "keyboard", label: t("mobile.terminal.showKeyboard")) { screen.showKeyboard() }
                }
            }
        }
        .padding(.horizontal, 6).padding(.vertical, 6)
        .readable()
        .background(Palette.raised)
    }
}

/// A key of the key bar drawn as an icon (paste, more keys, the keyboard).
private struct IconKey: View {
    let icon: String
    let label: String
    let action: () -> Void

    var body: some View {
        Button {
            UIImpactFeedbackGenerator(style: .light).impactOccurred()
            action()
        } label: {
            Icon(icon).frame(maxWidth: .infinity, minHeight: 36)
                .background(Palette.button, in: RoundedRectangle(cornerRadius: 6))
                .contentShape(Rectangle())
        }
        .foregroundStyle(Palette.text)
        .accessibilityLabel(label)
    }
}

/// The rest of the keys (Orca's more-keys sheet).
struct TerminalMoreKeys: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    let screen: TerminalScreen

    private static let rows: [[(String, String)]] = [
        [("Home", "home"), ("End", "end"), ("PgUp", "pageUp"), ("PgDn", "pageDown"), ("Ins", "insert"), ("Del", "delete")],
        [("F1", "f1"), ("F2", "f2"), ("F3", "f3"), ("F4", "f4"), ("F5", "f5"), ("F6", "f6")],
        [("F7", "f7"), ("F8", "f8"), ("F9", "f9"), ("F10", "f10"), ("F11", "f11"), ("F12", "f12")],
        [("^A", "ctrlA"), ("^E", "ctrlE"), ("^W", "ctrlW"), ("^U", "ctrlU"), ("^K", "ctrlK"), ("^O", "ctrlO")],
        [("^B", "ctrlB"), ("^C", "ctrlC"), ("^D", "ctrlD"), ("^Z", "ctrlZ"), ("^L", "ctrlL"), ("^R", "ctrlR")],
    ]

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(model.t("mobile.terminal.moreKeys")).font(.app(16, .semibold)).foregroundStyle(Palette.text)
            ForEach(Self.rows.indices, id: \.self) { row in
                HStack(spacing: 6) {
                    ForEach(Self.rows[row], id: \.1) { key in
                        KeyCap(key.0, wide: true) {
                            screen.key(key.1)
                            dismiss()
                        }
                    }
                }
            }
            Spacer()
        }
        .padding(16)
        .background(Palette.bg)
    }
}

/// One key on the key bar; `repeats` keeps typing while held, like a keyboard's arrows.
private struct KeyCap: View {
    let label: String
    var held = false
    var repeats = false
    var wide = false
    /// Green, as the main key (Enter).
    var primary = false
    /// What VoiceOver says, when the key's text alone doesn't say it.
    var spoken: String?
    let action: () -> Void
    @State private var repeater: Task<Void, Never>?

    init(
        _ label: String, held: Bool = false, repeats: Bool = false, wide: Bool = false, primary: Bool = false,
        label spoken: String? = nil, action: @escaping () -> Void
    ) {
        self.label = label
        self.held = held
        self.repeats = repeats
        self.wide = wide
        self.primary = primary
        self.spoken = spoken
        self.action = action
    }

    var body: some View {
        let green = held || primary
        Text(label).font(.code(14)).foregroundStyle(green ? Palette.onGreen : Palette.text)
            .lineLimit(1).minimumScaleFactor(0.7)
            .frame(minWidth: 30, maxWidth: wide ? .infinity : nil, minHeight: 36).padding(.horizontal, wide ? 0 : 6)
            .background(green ? Palette.green : Palette.button, in: RoundedRectangle(cornerRadius: 6))
            .contentShape(Rectangle())
            .onTapGesture { if !repeats { tap() } }
            .simultaneousGesture(repeats ? hold : nil)
            .accessibilityAddTraits(.isButton)
            .accessibilityLabel(spoken ?? label)
            .accessibilityAction { action() }
            // Repeating ends with the key: also when the key bar goes away while it is held (offline, the page closed).
            .onDisappear {
                repeater?.cancel()
                repeater = nil
            }
    }

    private var hold: some Gesture {
        DragGesture(minimumDistance: 0)
            .onChanged { _ in
                guard repeater == nil else { return }
                tap()
                repeater = Task {
                    try? await Task.sleep(for: .milliseconds(400))
                    while !Task.isCancelled {
                        action()
                        try? await Task.sleep(for: .milliseconds(60))
                    }
                }
            }
            .onEnded { _ in
                repeater?.cancel()
                repeater = nil
            }
    }

    private func tap() {
        UIImpactFeedbackGenerator(style: .light).impactOccurred()
        action()
    }
}
