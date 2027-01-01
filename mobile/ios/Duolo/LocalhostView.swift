import DuoloKit
import SwiftUI
import UIKit
import WebKit

/// 打开电脑本机的网页（Agent 起的开发服务器）。网页里的每个请求都经电脑代为发出（`AppModel.loadLocalhost`），
/// 网页视图里的地址是 `duolo-local://localhost:端口/…`，相对链接、样式、脚本、图片都走同一条路。
/// 不支持 WebSocket（热更新），点刷新即可。
struct LocalhostView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    let target: LocalhostTarget
    @State private var page: LocalhostPage?

    var body: some View {
        let t = model.t
        VStack(spacing: 0) {
            HStack(spacing: 4) {
                IconButton(icon: "x", label: t("common.collapse")) { dismiss() }
                Text(page?.address ?? target.url).font(.code(13)).foregroundStyle(Palette.muted).lineLimit(1).truncationMode(.middle)
                    .frame(maxWidth: .infinity).textSelection(.enabled)
                IconButton(icon: "sync", label: t("mobile.localhost.reload")) { page?.reload() }
            }
            .padding(.horizontal, 8).padding(.vertical, 2)
            .clearsWindowControls()
            // Swipe down on the address bar to close the web view without blocking text selection or buttons.
            .contentShape(Rectangle())
            .simultaneousGesture(DragGesture(minimumDistance: 12).onEnded { value in
                if value.translation.height > 44 && value.translation.height > abs(value.translation.width) { dismiss() }
            })
            Palette.line.frame(height: 1)
            ZStack {
                if let page { WebView(view: page.view) { dismiss() } }
                if page?.loading == true { ProgressView().frame(maxWidth: .infinity, maxHeight: .infinity).allowsHitTesting(false) }
                if let error = page?.error {
                    VStack(spacing: 16) {
                        Icon("alert", size: 24).foregroundStyle(Palette.muted)
                        Text(model.message(error)).multilineTextAlignment(.center).foregroundStyle(Palette.text)
                        Button(t("mobile.retry")) { page?.reload() }.buttonStyle(PrimaryButtonStyle())
                    }
                    .padding(32).frame(maxWidth: .infinity, maxHeight: .infinity).background(Palette.bg)
                    .simultaneousGesture(DragGesture(minimumDistance: 20).onEnded { value in
                        if value.startLocation.x < 28 && value.translation.width > 72 && value.translation.width > abs(value.translation.height) * 1.4 {
                            dismiss()
                        }
                    })
                }
            }
        }
        .background(Palette.bg)
        .onAppear {
            guard page == nil else { return }
            let page = LocalhostPage { [model] target, method, headers, body, follow in
                try await model.loadLocalhost(target, method: method, headers: headers, body: body, followRedirects: follow)
            }
            self.page = page
            page.open(target)
        }
    }
}

/// 网页视图和它的状态。
@MainActor @Observable
final class LocalhostPage: NSObject, WKNavigationDelegate {
    typealias Load = @MainActor (LocalhostTarget, String, [(String, String)], Data, Bool) async throws -> LocalhostResponse

    private(set) var address: String?
    private(set) var loading = false
    /// 网页本身没打开（子资源失败不算）。
    private(set) var error: AppError?
    @ObservationIgnored let view: WKWebView
    @ObservationIgnored private let handler: SchemeHandler

    init(load: @escaping Load) {
        handler = SchemeHandler(load: load)
        let config = WKWebViewConfiguration()
        config.setURLSchemeHandler(handler, forURLScheme: LocalhostTarget.scheme)
        config.websiteDataStore = .nonPersistent()
        view = WKWebView(frame: .zero, configuration: config)
        super.init()
        view.navigationDelegate = self
        view.allowsBackForwardNavigationGestures = true
        handler.failed = { [weak self] error in self?.error = error }
    }

    func open(_ target: LocalhostTarget) {
        guard let url = URL(string: target.local) else { return }
        error = nil
        view.load(URLRequest(url: url))
    }

    func reload() {
        error = nil
        if view.url == nil, let address, let target = LocalhostTarget(link: address) { open(target) } else { view.reload() }
    }

    func webView(_ webView: WKWebView, decidePolicyFor action: WKNavigationAction) async -> WKNavigationActionPolicy {
        guard let url = action.request.url else { return .cancel }
        switch url.scheme?.lowercased() {
        case LocalhostTarget.scheme, "about", "blob", "data": return .allow
        case "http", "https":
            // 网页里写死的 http://localhost:3000/… 换成走隧道的地址；别的网站交给系统浏览器。
            if let target = LocalhostTarget(link: url.absoluteString) {
                open(target)
            } else {
                await UIApplication.shared.open(url)
            }
            return .cancel
        default:
            await UIApplication.shared.open(url)
            return .cancel
        }
    }

    func webView(_ webView: WKWebView, didStartProvisionalNavigation navigation: WKNavigation!) {
        loading = true
        error = nil
    }

    func webView(_ webView: WKWebView, didCommit navigation: WKNavigation!) {
        address = webView.url.flatMap { LocalhostTarget(link: $0.absoluteString) }?.url
    }

    func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) { loading = false }
    func webView(_ webView: WKWebView, didFail navigation: WKNavigation!, withError error: any Error) { loading = false }
    func webView(_ webView: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!, withError error: any Error) {
        loading = false
        // 用户点了别的链接（取消了这次）不算错。
        if (error as NSError).code != NSURLErrorCancelled, self.error == nil { self.error = .network }
    }
}

/// 网页视图里 `duolo-local://` 的请求交给电脑。
@MainActor
private final class SchemeHandler: NSObject, WKURLSchemeHandler {
    private let load: LocalhostPage.Load
    private var running: [ObjectIdentifier: Task<Void, Never>] = [:]
    var failed: ((AppError) -> Void)?

    init(load: @escaping LocalhostPage.Load) {
        self.load = load
    }

    func webView(_ webView: WKWebView, start task: any WKURLSchemeTask) {
        let request = task.request
        guard let url = request.url, let target = LocalhostTarget(link: url.absoluteString) else {
            task.didFailWithError(URLError(.badURL))
            return
        }
        let main = request.mainDocumentURL == url
        let headers = (request.allHTTPHeaderFields ?? [:]).map { ($0.key, $0.value) }
        let body = request.httpBody ?? request.httpBodyStream.map(Self.read) ?? Data()
        let key = ObjectIdentifier(task)
        running[key] = Task { [weak self] in
            guard let self else { return }
            do {
                // 网页本身的重定向让网页视图换地址（相对链接才对）；子资源的由核心库跟着走。
                var response = try await load(target, request.httpMethod ?? "GET", headers, body, !main)
                guard running.removeValue(forKey: key) != nil else { return }
                if main, response.isRedirect {
                    response = Self.redirectPage(from: response)
                }
                let fields = response.headers.reduce(into: [String: String]()) { all, h in
                    all[h.0] = all[h.0].map { "\($0), \(h.1)" } ?? h.1
                }
                let http = HTTPURLResponse(url: url, statusCode: response.status, httpVersion: "HTTP/1.1", headerFields: fields)
                task.didReceive(http ?? URLResponse(url: url, mimeType: response.mimeType, expectedContentLength: response.body.count, textEncodingName: nil))
                task.didReceive(response.body)
                task.didFinish()
            } catch {
                guard running.removeValue(forKey: key) != nil else { return }
                if main { failed?(error as? AppError ?? .network) }
                task.didFailWithError(error)
            }
        }
    }

    func webView(_ webView: WKWebView, stop task: any WKURLSchemeTask) {
        running.removeValue(forKey: ObjectIdentifier(task))?.cancel()
    }

    private static func read(_ stream: InputStream) -> Data {
        var data = Data()
        stream.open()
        defer { stream.close() }
        var buffer = [UInt8](repeating: 0, count: 16 * 1024)
        while stream.hasBytesAvailable, data.count <= Localhost.maxRequestBody {
            let n = stream.read(&buffer, maxLength: buffer.count)
            if n <= 0 { break }
            data.append(buffer, count: n)
        }
        return data
    }

    /// 网页本身被重定向：回一个马上跳过去的小页面。跳出本机的交给系统浏览器（导航代理里处理）。
    private static func redirectPage(from response: LocalhostResponse) -> LocalhostResponse {
        let location = response.header("location") ?? ""
        let next = response.target.redirect(location)?.local ?? location
        let json = (try? String(data: JSONEncoder().encode(next), encoding: .utf8)) ?? "\"\""
        let html = "<!doctype html><meta charset=utf-8><script>location.replace(\(json))</script>"
        return LocalhostResponse(status: 200, headers: [("content-type", "text/html; charset=utf-8")], body: Data(html.utf8), target: response.target)
    }
}

/// Hosts `WKWebView` and attaches a UIKit left-edge pan gesture that closes the viewer when the page cannot go back,
/// so the gesture is not swallowed by `WKWebView`'s own scroll/back-forward recognizers.
private struct WebView: UIViewRepresentable {
    let view: WKWebView
    let onEdgeClose: () -> Void

    func makeCoordinator() -> Coordinator { Coordinator(onEdgeClose: onEdgeClose) }

    func makeUIView(context: Context) -> WKWebView {
        context.coordinator.attach(to: view)
        return view
    }

    func updateUIView(_ uiView: WKWebView, context: Context) {
        context.coordinator.onEdgeClose = onEdgeClose
        context.coordinator.attach(to: uiView)
    }

    final class Coordinator: NSObject, UIGestureRecognizerDelegate {
        var onEdgeClose: () -> Void
        private weak var webView: WKWebView?
        private var edgePan: UIScreenEdgePanGestureRecognizer?

        init(onEdgeClose: @escaping () -> Void) {
            self.onEdgeClose = onEdgeClose
        }

        @MainActor func attach(to view: WKWebView) {
            guard webView !== view else { return }
            if let old = edgePan { webView?.removeGestureRecognizer(old) }
            let gesture = UIScreenEdgePanGestureRecognizer(target: self, action: #selector(handleEdgePan(_:)))
            gesture.edges = .left
            gesture.delegate = self
            view.addGestureRecognizer(gesture)
            webView = view
            edgePan = gesture
        }

        func gestureRecognizerShouldBegin(_ gestureRecognizer: UIGestureRecognizer) -> Bool {
            guard let webView else { return false }
            return !webView.canGoBack
        }

        func gestureRecognizer(_ gestureRecognizer: UIGestureRecognizer, shouldRecognizeSimultaneouslyWith other: UIGestureRecognizer) -> Bool {
            other is UIScreenEdgePanGestureRecognizer
        }

        @MainActor @objc func handleEdgePan(_ gesture: UIScreenEdgePanGestureRecognizer) {
            guard gesture.state == .ended, let view = gesture.view else { return }
            let dx = gesture.translation(in: view).x
            let vx = gesture.velocity(in: view).x
            if dx > 72 || vx > 500 { onEdgeClose() }
        }
    }
}

/// 选一个要打开的本机网页：手动输入端口或地址，或者点任务对话里出现过的地址。
struct LocalhostPicker: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    let links: [String]
    let open: (LocalhostTarget) -> Void

    @State private var input = ""
    @State private var invalid = false
    @FocusState private var focused: Bool

    var body: some View {
        let t = model.t
        VStack(alignment: .leading, spacing: 16) {
            HStack {
                Text(t("mobile.localhost.title")).font(.app(18, .semibold)).accessibilityAddTraits(.isHeader)
                Spacer()
                IconButton(icon: "x", label: t("common.cancel")) { dismiss() }
            }
            HStack(spacing: 8) {
                TextField(t("mobile.localhost.placeholder"), text: $input)
                    .font(.code(16)).keyboardType(.URL).textInputAutocapitalization(.never).autocorrectionDisabled()
                    .focused($focused).submitLabel(.go).onSubmit(go)
                    .padding(.horizontal, 12).frame(minHeight: 44).background(Palette.raised, in: .rect(cornerRadius: 10))
                Button(t("mobile.localhost.go"), action: go).buttonStyle(PrimaryButtonStyle()).fixedSize()
                    .disabled(input.trimmingCharacters(in: .whitespaces).isEmpty)
            }
            if invalid { Text(t("mobile.localhost.invalid")).font(.app(14, relativeTo: .subheadline)).foregroundStyle(Palette.bad) }
            if !links.isEmpty {
                Text(t("mobile.localhost.found")).font(.app(14, relativeTo: .subheadline)).foregroundStyle(Palette.muted)
                ScrollView {
                    VStack(alignment: .leading, spacing: 0) {
                        ForEach(links, id: \.self) { link in
                            Button {
                                if let target = LocalhostTarget(link: link) { open(target) }
                            } label: {
                                HStack(spacing: 10) {
                                    Icon("browser", size: 16).foregroundStyle(Palette.muted)
                                    Text(link).font(.code(14)).lineLimit(1).truncationMode(.middle)
                                    Spacer(minLength: 0)
                                }
                                .frame(minHeight: 44).contentShape(Rectangle())
                            }
                            .foregroundStyle(Palette.text)
                        }
                    }
                }
            }
            Text(t("mobile.localhost.hint")).font(.app(13, relativeTo: .footnote)).foregroundStyle(Palette.muted)
            Spacer(minLength: 0)
        }
        .padding(24)
        .background(Palette.bg)
        .onAppear { focused = links.isEmpty }
    }

    private func go() {
        guard let target = LocalhostTarget(input: input) else {
            invalid = true
            return
        }
        open(target)
    }
}
