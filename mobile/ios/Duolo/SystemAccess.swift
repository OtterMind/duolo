import AVFoundation
import DuoloKit
import SwiftUI

/// The same controls before pairing and in Settings. A granted permission stays
/// actionable so the user can change it in the system's settings.
struct SystemAccess: View {
    var showTitle = true
    @Environment(AppModel.self) private var model
    @Environment(\.scenePhase) private var phase
    @State private var microphone = AVCaptureDevice.authorizationStatus(for: .audio)
    @State private var camera = AVCaptureDevice.authorizationStatus(for: .video)

    var body: some View {
        let t = model.t
        Section {
            if model.notificationStatus != .unknown {
                let allowed = model.notificationStatus == .on || model.notificationStatus == .onWithoutTimeSensitive
                accessRow(t("mobile.settings.notifications"), requestTitle: t("mobile.notify.turnOn"), hint: t(model.notificationStatus == .notAsked ? "mobile.notify.nudge" : "access.alerts"),
                          status: allowed ? .authorized : model.notificationStatus == .notAsked ? .notDetermined : .denied) {
                    Task { await model.turnOnNotifications() }
                }
                if model.notificationStatus == .onWithoutTimeSensitive {
                    Text(t("mobile.notify.timeSensitiveOff")).font(.footnote).foregroundStyle(Color.secondary)
                }
            }
            accessRow(t("access.camera"), hint: t("mobile.perm.camera"), status: camera) { manage(.video) }
            accessRow(t("access.microphone"), hint: t("mobile.perm.microphone"), status: microphone) { manage(.audio) }
        } header: {
            if showTitle { Text(t("access.title")) }
        }
        .task(id: phase) {
            guard phase == .active else { return }
            refresh()
            await model.refreshNotificationStatus()
        }
    }

    private func refresh() {
        microphone = AVCaptureDevice.authorizationStatus(for: .audio)
        camera = AVCaptureDevice.authorizationStatus(for: .video)
    }

    private func manage(_ type: AVMediaType) {
        let status = AVCaptureDevice.authorizationStatus(for: type)
        if PermissionAction.resolve(granted: status == .authorized, canRequest: status == .notDetermined) == .request {
            Task {
                _ = await AVCaptureDevice.requestAccess(for: type)
                refresh()
            }
        } else {
            openAppSettings()
        }
    }

    private func accessRow(_ name: String, requestTitle: String? = nil, hint: String, status: AVAuthorizationStatus, action: @escaping () -> Void) -> some View {
        let t = model.t
        let mode = PermissionAction.resolve(granted: status == .authorized, canRequest: status == .notDetermined)
        return VStack(alignment: .leading, spacing: 6) {
            HStack {
                Text(name).font(.headline).foregroundStyle(Color.primary)
                Spacer()
                if mode != .request {
                    Text(t(mode == .granted ? "mobile.notify.on" : "access.off")).foregroundStyle(Color.secondary)
                }
            }
            Text(hint).font(.subheadline).foregroundStyle(Color.secondary)
            Button(mode == .request ? requestTitle ?? t("settings.notifyTurnOn") : t("mobile.notify.openSettings"), action: action)
                .buttonStyle(.borderless).padding(.vertical, 4)
        }
        .padding(.vertical, 4)
    }
}

@MainActor func openAppSettings() {
    if let url = URL(string: UIApplication.openSettingsURLString) { UIApplication.shared.open(url) }
}

struct AccessGuide: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        let t = model.t
        NavigationStack {
            Form {
                Section { Text(t("onboard.skipNote")).foregroundStyle(Color.secondary) }
                SystemAccess(showTitle: false)
            }
            .navigationTitle(t("access.title"))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) { Button(t("onboard.next")) { dismiss() } }
            }
        }
    }
}

/// A single dismissible reminder after pairing if alerts are still unavailable.
struct NotificationReminder: View {
    @Environment(AppModel.self) private var model
    @AppStorage("dismissedNotificationReminder") private var dismissed = false

    var body: some View {
        if !dismissed && model.notificationStatus == .off {
            HStack {
                Button { Task { await model.turnOnNotifications() } } label: {
                    Text(model.t("mobile.notify.off")).font(.footnote).multilineTextAlignment(.leading)
                }
                Spacer()
                IconButton(icon: "x", label: model.t("common.collapse")) { dismissed = true }
            }
            .padding(.horizontal, 16)
        }
    }
}

/// Over the tab bar while a newer app is on the App Store, until closed for that version (Settings still offers it).
struct AppUpdateReminder: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        if let offer = model.appUpdateReminder {
            HStack {
                Button { model.openAppUpdate(offer) } label: {
                    Text(model.t("mobile.update.available", ["version": offer.version])).font(.footnote).multilineTextAlignment(.leading)
                }
                Spacer()
                Button(model.t("mobile.update.action")) { model.openAppUpdate(offer) }.font(.footnote.weight(.semibold))
                IconButton(icon: "x", label: model.t("mobile.update.dismiss")) { model.dismissAppUpdate(offer) }
            }
            .padding(.horizontal, 16)
        }
    }
}

/// Over the tab bar until answered: errors are reported to Duolo's developers. Nothing is sent before.
struct ErrorReportsNotice: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        if model.errorReportsNotice {
            VStack(alignment: .leading, spacing: 8) {
                Text(model.t("reports.notice")).font(.footnote)
                HStack(spacing: 20) {
                    Spacer()
                    Button(model.t("reports.turnOff")) { model.setErrorReports(false) }.foregroundStyle(Color.secondary)
                    Button(model.t("notice.ok")) { model.toldAboutErrorReports() }
                }
                .font(.footnote.weight(.semibold))
            }
            .padding(12)
            .background(Palette.raised, in: .rect(cornerRadius: 16))
            .overlay(RoundedRectangle(cornerRadius: 16).stroke(Palette.line))
            .padding(.horizontal, 16).padding(.bottom, 8)
        }
    }
}

/// What was sent, exactly as it was.
struct SentErrorReports: View {
    @Environment(AppModel.self) private var model
    @State private var text: String?

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 12) {
                Text(model.t("reports.sent")).font(.app(17, .semibold))
                Text(model.t(text == nil ? "reports.none" : "reports.sentHint")).foregroundStyle(Color.secondary)
                if let text { Text(text).font(.code(12)).textSelection(.enabled) }
            }
            .padding(20).frame(maxWidth: .infinity, alignment: .leading)
        }
        .task {
            let sent = await model.errorReports.sent
            let encoder = JSONEncoder()
            encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
            if !sent.isEmpty { text = (try? encoder.encode(sent)).map { String(decoding: $0, as: UTF8.self) } }
        }
    }
}
