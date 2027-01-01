import AVFoundation
import DuoloKit
import SwiftUI
import UIKit

/// 第一次打开：连接电脑。
struct PairView: View {
    @Environment(AppModel.self) private var model
    @State private var scanning = false
    @State private var access = false
    /// 在菜单里再加一台时，可以退出。
    var onCancel: (() -> Void)?
    @Environment(\.horizontalSizeClass) private var width

    var body: some View {
        let t = model.t
        // On an iPad a phone-sized column in the middle, not buttons as wide as the screen far below what they are for.
        let wide = width == .regular
        VStack(alignment: .leading, spacing: 0) {
            if let onCancel {
                IconButton(icon: "x", label: t("common.cancel"), action: onCancel).padding(.leading, -12).clearsWindowControls()
            }
            content.frame(maxWidth: wide ? 440 : nil, maxHeight: wide ? 640 : nil)
                .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
        .padding(.horizontal, 24).padding(.bottom, 16)
        .background(Palette.bg)
        .sheet(isPresented: $access) { AccessGuide().environment(model) }
        .fullScreenCover(isPresented: $scanning) {
            ScannerView { text in
                scanning = false
                found(text)
            }
            .environment(model)
        }
    }

    private var content: some View {
        let t = model.t
        return VStack(alignment: .leading, spacing: 0) {
            Spacer()
            Logo().padding(.bottom, 32)
            Text(t("mobile.pair.title")).font(.app(28, .semibold, relativeTo: .title)).accessibilityAddTraits(.isHeader)
            Text(t("mobile.pair.body")).foregroundStyle(Palette.muted).lineSpacing(4).padding(.top, 12)
            Spacer()
            VStack(spacing: 8) {
                Button(t("mobile.pair.scan")) { scanning = true }.buttonStyle(PrimaryButtonStyle())
                Button(t("mobile.pair.paste"), action: paste).buttonStyle(SecondaryButtonStyle())
                HStack(spacing: 24) {
                    Button(t("access.title")) { access = true }
                    PrivacyPolicyLink()
                }
                .font(.app(14, relativeTo: .subheadline)).frame(maxWidth: .infinity, minHeight: 44).padding(.top, 16)
                Text(t("mobile.pair.privacy")).font(.app(13, relativeTo: .footnote)).foregroundStyle(Palette.dim)
                    .multilineTextAlignment(.center).frame(maxWidth: .infinity)
            }
        }
    }

    private func paste() { found(UIPasteboard.general.string ?? "") }

    private func found(_ text: String) {
        if let link = PairingLink(text) {
            model.pendingPairing = link
        } else {
            model.problem = AppUpdate.isInstallLink(text) ? .installCode : .badPairingLink
        }
    }
}

/// 标志：实心圆叠一个圆环，代表一写一审。和应用图标一致。
struct Logo: View {
    var body: some View {
        HStack(spacing: -26) {
            Circle().frame(width: 38, height: 38).zIndex(1)
            Circle().strokeBorder(lineWidth: 4.4).frame(width: 38, height: 38)
        }
        .foregroundStyle(Palette.text)
        .accessibilityHidden(true)
    }
}

/// 确认要连到哪个服务器：链接可能来自别的应用，不能不问就连。
struct PairConfirmView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    let link: PairingLink
    @State private var working = false
    @State private var failure: AppError?
    /// The link's server wants this phone signed in first.
    @State private var signingIn = false

    var body: some View {
        if signingIn {
            SignInView(server: link.server, compact: true) {
                signingIn = false
                connect()
            }
            .padding(24)
            .background(Palette.bg)
            .presentationDetents([.large])
            .interactiveDismissDisabled(working)
        } else {
            confirm.presentationDetents([.medium])
        }
    }

    private var confirm: some View {
        let t = model.t
        return VStack(alignment: .leading, spacing: 16) {
            Text(t("mobile.pair.confirm", ["server": link.serverName])).font(.app(20, .semibold, relativeTo: .title3))
            Text(t("mobile.pair.privacy")).font(.app(14, relativeTo: .subheadline)).foregroundStyle(Palette.muted)
            if let failure {
                Text(t.error(failure.code)).font(.app(14, relativeTo: .subheadline)).foregroundStyle(Palette.bad)
            }
            Spacer(minLength: 0)
            Button(working ? t("mobile.connecting") : t("mobile.pair.connect"), action: connect).buttonStyle(PrimaryButtonStyle()).disabled(working)
            Button(t("common.cancel")) { dismiss() }.buttonStyle(SecondaryButtonStyle()).disabled(working)
        }
        .padding(24)
        .frame(maxWidth: .infinity, alignment: .leading)
        .foregroundStyle(Palette.text)
        .background(Palette.bg)
        .interactiveDismissDisabled(working)
    }

    private func connect() {
        working = true
        failure = nil
        Task {
            do {
                try await model.pair(link)
                dismiss()
            } catch let error as AppError where error == .signInRequired {
                signingIn = true
            } catch {
                failure = error as? AppError ?? .server
            }
            working = false
        }
    }
}

/// 扫二维码。
struct ScannerView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @Environment(\.scenePhase) private var phase
    @State private var status = AVCaptureDevice.authorizationStatus(for: .video)
    /// The system took the camera away: another app has it, or this iPad can't share it between apps on screen.
    @State private var interrupted = false
    let found: @MainActor @Sendable (String) -> Void

    var body: some View {
        let t = model.t
        ZStack(alignment: .topLeading) {
            if status == .denied || status == .restricted {
                VStack(spacing: 16) {
                    Text(t("mobile.pair.camera")).multilineTextAlignment(.center)
                    Button(t("mobile.openSettings")) {
                        if let url = URL(string: UIApplication.openSettingsURLString) { UIApplication.shared.open(url) }
                    }
                    .buttonStyle(PrimaryButtonStyle())
                }
                .padding(32).frame(maxWidth: .infinity, maxHeight: .infinity).background(Palette.bg)
            } else if status == .authorized {
                CameraPreview(found: found, interrupted: { interrupted = $0 }).ignoresSafeArea().accessibilityLabel(t("mobile.pair.scan"))
                if interrupted {
                    Text(t("mobile.pair.cameraBusy")).multilineTextAlignment(.center)
                        .padding(32).frame(maxWidth: .infinity, maxHeight: .infinity).background(Palette.bg)
                }
            }
            IconButton(icon: "x", label: t("common.cancel")) { dismiss() }
                .background(.ultraThinMaterial, in: .circle).padding(12).clearsWindowControls()
        }
        .task(id: phase) {
            guard phase == .active else { return }
            if AVCaptureDevice.authorizationStatus(for: .video) == .notDetermined {
                _ = await AVCaptureDevice.requestAccess(for: .video)
            }
            status = AVCaptureDevice.authorizationStatus(for: .video)
        }
    }
}

private struct CameraPreview: UIViewRepresentable {
    let found: @MainActor @Sendable (String) -> Void
    let interrupted: @MainActor @Sendable (Bool) -> Void

    func makeCoordinator() -> Coordinator { Coordinator(found: found, interrupted: interrupted) }

    func makeUIView(context: Context) -> PreviewView {
        let view = PreviewView()
        view.previewLayer.videoGravity = .resizeAspectFill
        view.previewLayer.session = context.coordinator.session
        // The preview has a connection to turn only once the session has the camera.
        context.coordinator.start { [weak view] in view?.keepUpright() }
        return view
    }

    func updateUIView(_ view: PreviewView, context: Context) {}

    static func dismantleUIView(_ view: PreviewView, coordinator: Coordinator) { coordinator.stop() }

    final class PreviewView: UIView {
        override class var layerClass: AnyClass { AVCaptureVideoPreviewLayer.self }
        var previewLayer: AVCaptureVideoPreviewLayer { layer as! AVCaptureVideoPreviewLayer }
        private var rotation: AVCaptureDevice.RotationCoordinator?
        private var turning: NSKeyValueObservation?

        /// Turns the picture as an iPad is turned: the preview alone stays as the camera sees it, sideways in landscape.
        func keepUpright() {
            guard rotation == nil, let camera = AVCaptureDevice.default(for: .video) else { return }
            let rotation = AVCaptureDevice.RotationCoordinator(device: camera, previewLayer: previewLayer)
            self.rotation = rotation
            turn()
            // Told on the main queue.
            turning = rotation.observe(\.videoRotationAngleForHorizonLevelPreview) { [weak self] _, _ in
                MainActor.assumeIsolated { self?.turn() }
            }
        }

        private func turn() {
            guard let angle = rotation?.videoRotationAngleForHorizonLevelPreview, let connection = previewLayer.connection,
                connection.isVideoRotationAngleSupported(angle)
            else { return }
            connection.videoRotationAngle = angle
        }
    }

    /// 会话的开关在自己的队列上做，不卡界面。
    final class Coordinator: NSObject, AVCaptureMetadataOutputObjectsDelegate, @unchecked Sendable {
        let session = AVCaptureSession()
        private let queue = DispatchQueue(label: "duolo.scanner")
        private let found: @MainActor @Sendable (String) -> Void
        private var done = false
        private var watching: [any NSObjectProtocol] = []

        init(found: @escaping @MainActor @Sendable (String) -> Void, interrupted: @escaping @MainActor @Sendable (Bool) -> Void) {
            self.found = found
            super.init()
            for (name, now) in [(AVCaptureSession.wasInterruptedNotification, true), (AVCaptureSession.interruptionEndedNotification, false)] {
                watching.append(NotificationCenter.default.addObserver(forName: name, object: session, queue: .main) { note in
                    // In the background is no news: the camera is back with the app.
                    let why = (note.userInfo?[AVCaptureSessionInterruptionReasonKey] as? Int).flatMap(AVCaptureSession.InterruptionReason.init)
                    guard why != .videoDeviceNotAvailableInBackground else { return }
                    MainActor.assumeIsolated { interrupted(now) }
                })
            }
        }

        deinit { watching.forEach(NotificationCenter.default.removeObserver) }

        func start(_ started: @escaping @MainActor @Sendable () -> Void) {
            queue.async { [self] in
                guard let camera = AVCaptureDevice.default(for: .video), let input = try? AVCaptureDeviceInput(device: camera),
                    session.canAddInput(input)
                else { return }
                session.addInput(input)
                let output = AVCaptureMetadataOutput()
                guard session.canAddOutput(output) else { return }
                session.addOutput(output)
                output.setMetadataObjectsDelegate(self, queue: queue)
                output.metadataObjectTypes = [.qr]
                // An iPad showing another app beside this one: without it the system stops the camera.
                if session.isMultitaskingCameraAccessSupported { session.isMultitaskingCameraAccessEnabled = true }
                session.startRunning()
                Task { @MainActor in started() }
            }
        }

        func stop() { queue.async { [self] in session.stopRunning() } }

        func metadataOutput(_ output: AVCaptureMetadataOutput, didOutput objects: [AVMetadataObject], from connection: AVCaptureConnection) {
            guard !done, let code = objects.compactMap({ ($0 as? AVMetadataMachineReadableCodeObject)?.stringValue }).first else { return }
            done = true
            Task { @MainActor [found] in found(code) }
        }
    }
}

/// The policy follows the paired server, including when the pairing uses the demo API.
struct PrivacyPolicyLink: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        if let server = model.pendingPairing?.server ?? model.homeServer,
           let policy = URL(string: "/privacy", relativeTo: server)?.absoluteURL {
            Link(model.t("site.privacy"), destination: policy.appending(
                queryItems: [URLQueryItem(name: "lang", value: model.t.locale.identifier)]))
        }
    }
}
