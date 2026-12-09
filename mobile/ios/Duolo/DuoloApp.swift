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

    /// 点了通知：通知扩展把电脑和任务编号放在了 userInfo 里。
    nonisolated func userNotificationCenter(_ center: UNUserNotificationCenter, didReceive response: UNNotificationResponse) async {
        let info = response.notification.request.content.userInfo
        guard let computer = info["computer"] as? String, let task = (info["task"] as? NSNumber)?.int64Value else { return }
        let plan = (info["plan"] as? NSNumber)?.int64Value
        await MainActor.run { model.openNotification(computer: computer, task: task, plan: plan) }
    }

    /// 开着应用时连接上已经看到了，不再弹通知。
    nonisolated func userNotificationCenter(_ center: UNUserNotificationCenter, willPresent notification: UNNotification) async
        -> UNNotificationPresentationOptions
    {
        []
    }
}

struct RootView: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        @Bindable var model = model
        Group {
            if model.computers.isEmpty {
                PairView()
            } else {
                HomeView()
            }
        }
        .foregroundStyle(Palette.text)
        .font(.app(16))
        .overlay { VoiceOverlay() }
        .overlay(alignment: .top) { ProblemBanner() }
        .sheet(item: $model.pendingPairing) { link in
            PairConfirmView(link: link).presentationDetents([.medium]).showsProblems().environment(model)
        }
        #if DEBUG
        .task { await DebugLaunch.run(model) }
        #endif
    }
}

extension PairingLink: @retroactive Identifiable {
    public var id: String { code }
}

extension View {
    /// The error banner on a sheet too: the app's own is underneath it, so a failure there would go unseen.
    func showsProblems() -> some View { overlay(alignment: .top) { ProblemBanner().padding(.top, 8) } }
}

/// 出错时在顶部显示几秒。
struct ProblemBanner: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        if let problem = model.problem {
            Text(model.message(problem))
                .font(.app(14))
                .foregroundStyle(Palette.text)
                .padding(.horizontal, 16).padding(.vertical, 12)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(Palette.raised, in: .rect(cornerRadius: 16))
                .overlay(RoundedRectangle(cornerRadius: 16).stroke(Palette.line))
                .padding(.horizontal, 16)
                .transition(.move(edge: .top).combined(with: .opacity))
                .onTapGesture { model.problem = nil }
                .accessibilityAddTraits(.isStaticText)
                .task(id: problem) {
                    AccessibilityNotification.Announcement(model.message(problem)).post()
                    try? await Task.sleep(for: .seconds(5))
                    if !Task.isCancelled { model.problem = nil }
                }
        }
    }
}

#if DEBUG
/// For automated checks: `-duoloPair <link>` pairs, `-duoloOpen <task number>` opens a task, `-duoloScreen new|tasks|settings|pair|voice|accounts|automations|handoff|review`。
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
