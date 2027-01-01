import AuthenticationServices
import CryptoKit
import DuoloKit
import SwiftUI

/// Signing in to a server (docs/design/mobile-sign-in.md): the first screen when the app's server wants it, and in the
/// pairing sheet for a computer on a server that does. Apple, Google, GitHub and an emailed code, as the server offers.
struct SignInView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.webAuthenticationSession) private var webAuthenticationSession
    @Environment(\.colorScheme) private var colorScheme
    let server: URL
    /// In the pairing sheet: the server named, no logo or explanation.
    var compact = false
    /// Signed in.
    var onSignedIn: (() -> Void)?

    @State private var email = ""
    @State private var code = ""
    @State private var codeSent = false
    @State private var working = false
    @State private var failure: AppError?
    /// The nonce the Apple sign-in in progress asked for, as the server checks it.
    @State private var appleNonce = ""
    /// One value for each field: with one for both, going from the email to the code changes nothing, and neither has it.
    @FocusState private var focused: Field?

    var body: some View {
        let t = model.t
        let methods = model.signInMethods(server)
        // Full screen, the whole of it sits in the middle, centered; in the pairing sheet, at the top as the sheet's.
        GeometryReader { screen in ScrollView {
            VStack(alignment: compact ? .leading : .center, spacing: 0) {
                if compact {
                    Text(t("mobile.signIn.toConnect", ["server": serverName])).font(.app(20, .semibold, relativeTo: .title3))
                        .accessibilityAddTraits(.isHeader).padding(.bottom, 20)
                } else {
                    Logo().padding(.bottom, 32)
                    Text(t("mobile.signIn.title")).font(.app(28, .semibold, relativeTo: .title)).accessibilityAddTraits(.isHeader)
                        .padding(.bottom, 32)
                }
                VStack(spacing: 8) {
                    VStack(spacing: 12) {
                        if methods.contains("apple") { appleButton }
                        if methods.contains("google") {
                            Button { browser("google") } label: {
                                HStack(spacing: 8) { Icon("logo-google", size: 16, original: true); Text(t("mobile.signIn.google")) }
                            }
                            .buttonStyle(SecondaryButtonStyle(small: true))
                        }
                        if methods.contains("github") {
                            Button { browser("github") } label: {
                                HStack(spacing: 8) { Icon("mark-github", size: 16); Text(t("mobile.signIn.github")) }
                            }
                            .buttonStyle(SecondaryButtonStyle(small: true))
                        }
                    }
                    if methods.contains("email") {
                        if methods.count > 1 {
                            Text(t("mobile.signIn.or")).font(.app(14, relativeTo: .subheadline)).foregroundStyle(Palette.dim).padding(.vertical, 8)
                        }
                        emailForm
                    }
                }
                .disabled(working)
                if let failure {
                    Text(t.error(failure.code)).font(.app(14, relativeTo: .subheadline)).foregroundStyle(Palette.bad)
                        .multilineTextAlignment(compact ? .leading : .center).padding(.top, 12)
                }
                if compact {
                    SignInAgreement(server: server).padding(.top, 24)
                } else {
                    VStack(spacing: 8) {
                        if ErrorReport.isOfficial(server) { SignInAgreement(server: server).multilineTextAlignment(.center) } else { PrivacyPolicyLink() }
                        Text(t("mobile.pair.privacy")).font(.app(13, relativeTo: .footnote)).foregroundStyle(Palette.dim).multilineTextAlignment(.center)
                    }
                    .frame(maxWidth: .infinity).padding(.top, 32)
                }
            }
            .padding(.horizontal, compact ? 0 : 24).padding(.vertical, compact ? 0 : 24).padding(.bottom, 16)
            // A column in the middle of an iPad.
            .frame(maxWidth: compact ? nil : 460).frame(maxWidth: compact ? nil : .infinity)
            .frame(minHeight: compact ? nil : screen.size.height, alignment: compact ? .top : .center)
        } }
        .scrollDismissesKeyboard(.interactively)
        .foregroundStyle(Palette.text)
    }

    private var serverName: String { (server.host ?? server.absoluteString) + (server.port.map { ":\($0)" } ?? "") }

    @ViewBuilder private var emailForm: some View {
        let t = model.t
        if codeSent {
            Text(t("mobile.signIn.codeSent", ["email": email])).font(.app(14, relativeTo: .subheadline)).foregroundStyle(Palette.muted)
                .multilineTextAlignment(compact ? .leading : .center).frame(maxWidth: .infinity, alignment: compact ? .leading : .center)
            field(t("mobile.signIn.code"), text: $code, .code)
                .textContentType(.oneTimeCode).keyboardType(.numberPad)
                .task { focused = .code }
                .onChange(of: code) { _, next in
                    let digits = String(next.filter(\.isNumber).prefix(6))
                    // Tidied up, it comes back here once more: sent then.
                    if digits != next {
                        code = digits
                    } else if digits.count == 6 && !working {
                        submitCode()
                    }
                }
            Button(t("mobile.signIn.submit"), action: submitCode).buttonStyle(PrimaryButtonStyle(small: true)).disabled(code.count != 6)
            HStack {
                Button(t("mobile.signIn.otherEmail")) {
                    codeSent = false
                    code = ""
                    failure = nil
                }
                Spacer()
                Button(t("mobile.signIn.resend"), action: sendCode)
            }
            .font(.app(14, relativeTo: .subheadline)).foregroundStyle(Palette.greenText).padding(.top, 4)
        } else {
            field(t("mobile.signIn.email"), text: $email, .email)
                .textContentType(.emailAddress).keyboardType(.emailAddress).textInputAutocapitalization(.never).autocorrectionDisabled()
                .submitLabel(.send).onSubmit(sendCode)
            Button(t("mobile.signIn.sendCode"), action: sendCode).buttonStyle(PrimaryButtonStyle(small: true)).disabled(!looksLikeEmail)
        }
    }

    private enum Field { case email, code }

    private func field(_ placeholder: String, text: Binding<String>, _ focus: Field) -> some View {
        TextField(placeholder, text: text)
            .focused($focused, equals: focus)
            .font(.app(15))
            .padding(.horizontal, 20).frame(minHeight: 44)
            .background(Palette.raised, in: .capsule)
            .overlay(Capsule().stroke(Palette.line))
    }

    private var looksLikeEmail: Bool {
        let parts = email.trimmingCharacters(in: .whitespaces).split(separator: "@")
        return parts.count == 2 && parts[1].contains(".")
    }

    private var appleButton: some View {
        SignInWithAppleButton(.continue) { request in
            appleNonce = BrowserSignIn.verifier()
            request.requestedScopes = [.fullName, .email]
            request.nonce = SHA256.hash(data: Data(appleNonce.utf8)).map { String(format: "%02x", $0) }.joined()
        } onCompletion: { result in
            switch result {
            case .success(let authorization):
                guard let credential = authorization.credential as? ASAuthorizationAppleIDCredential else { return }
                let nonce = appleNonce
                run { try await model.signInWithApple(credential, nonce: nonce, server: server) }
            case .failure(let error):
                if (error as? ASAuthorizationError)?.code != .canceled { failure = AppError("signInFailed") }
            }
        }
        .signInWithAppleButtonStyle(colorScheme == .dark ? .white : .black)
        .frame(height: 44).clipShape(.capsule)
        // Its style is read once: made anew when the appearance changes.
        .id(colorScheme)
    }

    private func browser(_ provider: String) {
        run {
            try await model.signInInBrowser(provider: provider, server: server) { url in
                if #available(iOS 17.4, *) {
                    try await webAuthenticationSession.authenticate(using: url, callback: .customScheme("duolo"), additionalHeaderFields: [:])
                } else {
                    try await webAuthenticationSession.authenticate(using: url, callbackURLScheme: "duolo")
                }
            }
        }
    }

    private func sendCode() {
        guard looksLikeEmail else { return }
        email = email.trimmingCharacters(in: .whitespaces)
        working = true
        failure = nil
        Task {
            do {
                try await model.sendCode(email: email, server: server)
                codeSent = true
                code = ""
            } catch {
                failure = error as? AppError ?? .server
            }
            working = false
        }
    }

    private func submitCode() {
        let (email, code) = (email, code)
        run { try await model.signIn(email: email, code: code, server: server) }
    }

    private func run(_ work: @escaping () async throws -> Void) {
        working = true
        failure = nil
        Task {
            do {
                try await work()
                onSignedIn?()
            } catch let error as ASWebAuthenticationSessionError where error.code == .canceledLogin {
                // Closed the browser: nothing to say.
            } catch {
                failure = error as? AppError ?? AppError("signInFailed")
            }
            working = false
        }
    }
}

/// What signing in to a server of Duolo's developers agrees to; nothing for a server of the user's own.
struct SignInAgreement: View {
    @Environment(AppModel.self) private var model
    let server: URL

    var body: some View {
        if ErrorReport.isOfficial(server) {
            Text(text).font(.app(13, relativeTo: .footnote)).foregroundStyle(Palette.dim).tint(Palette.greenText)
        }
    }

    private var text: AttributedString {
        let t = model.t
        let markdown = t("mobile.signIn.agree", [
            "terms": link(t("mobile.signIn.terms"), "/terms"), "privacy": link(t("mobile.signIn.privacy"), "/privacy"),
        ])
        return (try? AttributedString(markdown: markdown)) ?? AttributedString(markdown)
    }

    private func link(_ name: String, _ path: String) -> String {
        let page = server.appending(path: path).appending(queryItems: [URLQueryItem(name: "lang", value: model.t.locale.identifier)])
        return "[\(name)](\(page.absoluteString))"
    }
}
