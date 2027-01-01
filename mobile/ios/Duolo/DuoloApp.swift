import DuoloKit
import OSLog
import SwiftUI
import UserNotifications

@main
struct DuoloApp: App {
    @UIApplicationDelegateAdaptor(AppDelegate.self) private var delegate
    @Environment(\.scenePhase) private var phase

    private var model: AppModel { delegate.model }

    var body: some Scene {
        WindowGroup {
            RootView()
                .environment(model)
                .environment(\.locale, model.t.locale)
                .preferredColorScheme(model.colorScheme)
                .tint(Palette.greenText)
                .onOpenURL { model.handle(url: $0) }
                .onChange(of: phase) { _, next in
                    switch next {
                    case .active: model.becameActive()
                    case .background: model.wentToBackground()
                    default: break
                    }
                }
        }
    }
}

/// 推送通知要经过应用的代理：拿到推送令牌、用户点了通知。
final class AppDelegate: NSObject, UIApplicationDelegate, UNUserNotificationCenterDelegate {
    let model = AppModel()

    func application(_ application: UIApplication, didFinishLaunchingWithOptions launchOptions: [UIApplication.LaunchOptionsKey: Any]? = nil) -> Bool {
        UNUserNotificationCenter.current().delegate = self
        return true
    }

    func application(_ application: UIApplication, didRegisterForRemoteNotificationsWithDeviceToken deviceToken: Data) {
        model.registered(deviceToken: deviceToken)
    }

    func application(_ application: UIApplication, didFailToRegisterForRemoteNotificationsWithError error: Error) {
        // 模拟器、没有推送权限的签名拿不到令牌：不发通知，别的照常。
        Logger(subsystem: "io.duolo.app", category: "push").error("no push token: \(error.localizedDescription, privacy: .public)")
    }

    /// A notification was tapped: the notification extension put the computer and the task in its userInfo.
    /// The completion handler is called on the main thread: UIKit asserts on it (the `async` form of this method
    /// called it from a background thread and the app was killed whenever a notification was tapped).
    nonisolated func userNotificationCenter(
        _ center: UNUserNotificationCenter, didReceive response: UNNotificationResponse,
        withCompletionHandler completionHandler: @escaping @Sendable () -> Void
    ) {
        let info = response.notification.request.content.userInfo
        let computer = info["computer"] as? String
        let task = (info["task"] as? NSNumber)?.int64Value
        let plan = (info["plan"] as? NSNumber)?.int64Value
        DispatchQueue.main.async {
            MainActor.assumeIsolated {
                if let computer, let task { self.model.openNotification(computer: computer, task: task, plan: plan) }
                completionHandler()
            }
        }
    }

    /// With the app open the connection has shown it already: no banner. Same main-thread completion as above.
    nonisolated func userNotificationCenter(
        _ center: UNUserNotificationCenter, willPresent notification: UNNotification,
        withCompletionHandler completionHandler: @escaping @Sendable (UNNotificationPresentationOptions) -> Void
    ) {
        DispatchQueue.main.async { completionHandler([]) }
    }
}

struct RootView: View {
    @AppStorage("seenAccessGuide") private var seenAccessGuide = false
    @State private var showSheet = false
    @Environment(AppModel.self) private var model

    var body: some View {
        ZStack {
            if let server = model.signInServer {
                SignInView(server: server).background(Palette.bg)
            } else if model.checkingSignIn {
                Palette.bg.ignoresSafeArea()
            } else if model.computers.isEmpty {
                PairView()
            } else {
                HomeView()
            }
        }
        .foregroundStyle(Palette.text)
        .font(.app(16))
        .overlay(alignment: .top) { ProblemBanner() }
        .onChange(of: model.pendingPairing?.code, initial: true) { _, _ in
            showSheet = nextSheet != .none
        }
        // The guide comes once signed in.
        .onChange(of: signedIn) { _, _ in
            showSheet = nextSheet != .none
        }
        // A link can arrive while the guide is visible. Use one sheet so the
        // pairing confirmation never competes with another presentation.
        .sheet(isPresented: $showSheet, onDismiss: {
            if model.pendingPairing != nil {
                model.pendingPairing = nil
            } else {
                seenAccessGuide = true
            }
        }) {
            if let link = model.pendingPairing {
                PairConfirmView(link: link).id(link.code).showsProblems().environment(model)
            } else {
                AccessGuide().environment(model)
            }
        }
        #if DEBUG
        .task { await DebugLaunch.run(model) }
        #endif
    }

    private var signedIn: Bool { model.signInServer == nil && !model.checkingSignIn }

    private var nextSheet: AccessFlow {
        if model.pendingPairing == nil && !signedIn { return .none }
        #if DEBUG
        if model.pendingPairing == nil && (DebugLaunch.value("duoloScreen") != nil || DebugLaunch.value("duoloPair") != nil) {
            return .none
        }
        #endif
        return .next(pairing: model.pendingPairing != nil, seen: seenAccessGuide)
    }
}

extension PairingLink: @retroactive Identifiable {
    public var id: String { code }
}

extension View {
    /// The error banner on a sheet too: the app's own is underneath it, so a failure there would go unseen.
    func showsProblems() -> some View { overlay(alignment: .top) { ProblemBanner().padding(.top, 8) } }
}

/// Brief error banner shown at the top; tap or swipe up to dismiss early.
struct ProblemBanner: View {
    @Environment(AppModel.self) private var model
    @State private var dragY: CGFloat = 0

    var body: some View {
        if let problem = model.problem {
            HStack {
                Text(model.message(problem))
                if problem.code == "voicePermission" {
                    Spacer()
                    Button(model.t("mobile.openSettings")) {
                        model.problem = nil
                        openAppSettings()
                    }
                    .foregroundStyle(Palette.greenText)
                }
            }
                .font(.app(14))
                .foregroundStyle(Palette.text)
                .padding(.horizontal, 16).padding(.vertical, 12)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(Palette.raised, in: .rect(cornerRadius: 16))
                .overlay(RoundedRectangle(cornerRadius: 16).stroke(Palette.line))
                .frame(maxWidth: 560)
                .padding(.horizontal, 16)
                .offset(y: min(0, dragY))
                .transition(.move(edge: .top).combined(with: .opacity))
                .onTapGesture { model.problem = nil }
                .gesture(
                    DragGesture(minimumDistance: 8)
                        .onChanged { value in
                            if value.translation.height < 0 { dragY = value.translation.height }
                        }
                        .onEnded { value in
                            if value.translation.height < -24 || value.predictedEndTranslation.height < -60 {
                                withAnimation(.snappy(duration: 0.2)) { model.problem = nil }
                            } else {
                                withAnimation(.snappy(duration: 0.2)) { dragY = 0 }
                            }
                        }
                )
                .task(id: problem) {
                    dragY = 0
                    AccessibilityNotification.Announcement(model.message(problem)).post()
                    try? await Task.sleep(for: .seconds(5))
                    if !Task.isCancelled { model.problem = nil }
                }
        }
    }
}

#if DEBUG
/// For automated checks: `-duoloPair <link>` pairs, `-duoloOpen <task number>` opens a task, `-duoloScreen new|tasks|settings|pair|voice|accounts|automations|handoff|review` (with `-duoloAutomation <number>`, that scheduled task's page)。
/// `-duoloImage <file>` puts that image above the opened task's input; with `-duoloScreen sendImage` it's sent too.
enum DebugLaunch {
    static func value(_ name: String) -> String? { UserDefaults.standard.string(forKey: name) }

    @MainActor static func run(_ model: AppModel) async {
        if let text = value("duoloPair"), model.computers.isEmpty, let link = PairingLink(text) {
            do { try await model.pair(link) } catch { model.problem = error as? AppError }
        }
    }
}
#endif
