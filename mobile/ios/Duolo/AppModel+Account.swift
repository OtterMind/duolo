import AuthenticationServices
import DuoloKit
import Foundation

/// Signing in (docs/design/mobile-sign-in.md): a server may want phones signed in before they pair. The phone keeps one
/// account a server; each computer still has its own token, as before.
extension AppModel {
    /// The server the app pairs with when no link says otherwise (config/public-url.txt).
    static let defaultServer: URL? = {
        guard let file = Bundle.main.url(forResource: "public-url", withExtension: "txt"),
            let text = try? String(contentsOf: file, encoding: .utf8)
        else { return nil }
        return URL(string: text.trimmingCharacters(in: .whitespacesAndNewlines))
    }()

    /// The server of the computer shown, or with none the app's own.
    var homeServer: URL? { current?.server ?? Self.defaultServer }

    /// The server this phone must sign in to before going on: the home server, when it wants phones signed in and this
    /// one isn't.
    var signInServer: URL? {
        guard let server = homeServer, signIns[server] == nil else { return nil }
        return signInOptions[server.absoluteString]?.required == true ? server : nil
    }

    /// The account on the home server, for Settings.
    var homeAccount: Account? { homeServer.flatMap { signIns[$0] } }

    /// The ways to sign in to `server`, as it last said (email until it has).
    func signInMethods(_ server: URL) -> [String] { signInOptions[server.absoluteString]?.methods ?? ["email"] }

    /// Computers already in this phone's account on their server: paired while signed in, or taken in since.
    private var adopted: Set<String> {
        get { Set(UserDefaults.standard.stringArray(forKey: "adoptedComputers") ?? []) }
        set { UserDefaults.standard.set(Array(newValue), forKey: "adoptedComputers") }
    }

    func loadAccounts() {
        if let data = UserDefaults.standard.data(forKey: "signInOptions"),
            let kept = try? JSONDecoder().decode([String: SignInOptions].self, from: data)
        {
            signInOptions = kept
        }
        for server in Set(computers.map(\.server) + [Self.defaultServer].compactMap { $0 }) {
            if let account = try? accountStore.load(server: server) { signIns[server] = account }
        }
        // Nothing to go by until the server answers (`refreshAccount`, when the app comes to the front).
        checkingSignIn = homeServer.map { signInOptions[$0.absoluteString] == nil } ?? false
    }

    /// Asks the home server what it wants of phones, and whether this phone's sign-in there still holds; takes computers
    /// paired before signing in into the account. Each time the app comes to the front.
    func refreshAccount() async {
        defer { checkingSignIn = false }
        guard let server = homeServer else { return }
        let api = ServerAPI(server: server)
        if let options = try? await api.signInOptions() { remember(options, for: server) }
        guard var account = signIns[server] else { return }
        do {
            account.email = try await api.accountEmail(token: account.token)
            keep(account)
            await adoptComputers(account)
        } catch let error as AppError where error == .unauthorized {
            forgetAccount(server)
        } catch {
            // Offline: asked again next time.
        }
    }

    private func remember(_ options: SignInOptions, for server: URL) {
        guard signInOptions[server.absoluteString] != options else { return }
        signInOptions[server.absoluteString] = options
        UserDefaults.standard.set(try? JSONEncoder().encode(signInOptions), forKey: "signInOptions")
    }

    /// The account to pair on `server` with; nil where the server doesn't want one. Throws `signInRequired` when it does
    /// and this phone isn't signed in there.
    func accountToPair(_ server: URL) async throws -> Account? {
        if let account = signIns[server] ?? (try? accountStore.load(server: server)) {
            signIns[server] = account
            return account
        }
        let options = try await ServerAPI(server: server).signInOptions()
        remember(options, for: server)
        if options.required { throw AppError.signInRequired }
        return nil
    }

    func markAdopted(_ computer: Computer) { adopted.insert(computer.id) }

    // MARK: Signing in

    func sendCode(email: String, server: URL) async throws {
        try await ServerAPI(server: server).sendCode(email: email, locale: t.code)
    }

    func signIn(email: String, code: String, server: URL) async throws {
        let token = try await ServerAPI(server: server).signIn(email: email, code: code)
        await signedIn(Account(server: server, token: token, email: email))
    }

    func signInWithApple(_ credential: ASAuthorizationAppleIDCredential, nonce: String, server: URL) async throws {
        guard let data = credential.identityToken, let idToken = String(data: data, encoding: .utf8) else { throw AppError("signInFailed") }
        let api = ServerAPI(server: server)
        let token = try await api.signInWithApple(
            idToken: idToken, nonce: nonce, givenName: credential.fullName?.givenName, familyName: credential.fullName?.familyName)
        let email = (try? await api.accountEmail(token: token)) ?? credential.email ?? ""
        await signedIn(Account(server: server, token: token, email: email))
    }

    /// Signs in with Google or GitHub. `authenticate` shows the system browser at a URL and gives the link it came back
    /// with.
    func signInInBrowser(provider: String, server: URL, authenticate: (URL) async throws -> URL) async throws {
        let verifier = BrowserSignIn.verifier()
        let back = try await authenticate(BrowserSignIn.start(server: server, provider: provider, challenge: BrowserSignIn.challenge(verifier)))
        switch BrowserSignIn.callback(back) {
        case .signedIn(let flow)?:
            let api = ServerAPI(server: server)
            let token = try await api.exchange(flow: flow, verifier: verifier)
            let email = try await api.accountEmail(token: token)
            await signedIn(Account(server: server, token: token, email: email))
        case .failed(let code)?: throw AppError(code)
        case nil: throw AppError("signInFailed")
        }
    }

    private func signedIn(_ account: Account) async {
        if ErrorReport.isOfficial(account.server) { agreeToErrorReports() }
        keep(account)
        await adoptComputers(account)
    }

    private func keep(_ account: Account) {
        guard signIns[account.server] != account else { return }
        signIns[account.server] = account
        do {
            try accountStore.save(account)
        } catch {
            // Signed in for now; next launch asks again.
            problem = .storage
        }
    }

    func forgetAccount(_ server: URL) {
        signIns[server] = nil
        try? accountStore.remove(server: server)
    }

    /// Computers paired before signing in join the account, once each.
    private func adoptComputers(_ account: Account) async {
        let api = ServerAPI(server: account.server)
        for computer in computers where computer.server == account.server && !adopted.contains(computer.id) {
            guard let token = try? secrets.load(computer.id)?.token else { continue }
            do {
                try await api.adopt(computerToken: token, token: account.token)
                adopted.insert(computer.id)
            } catch let error as AppError where error.code == "pairingOtherAccount" {
                // It goes on working as it is; it's in another account.
                adopted.insert(computer.id)
            } catch {
                // Offline or busy: tried again next time.
            }
        }
    }

    // MARK: Signing out

    /// Signs out of the home server's account. The computers on that server are the account's: this phone disconnects
    /// from them too.
    func signOut() async {
        guard let account = homeAccount else { return }
        for computer in computers where computer.server == account.server { await disconnect(computer) }
        try? await ServerAPI(server: account.server).signOut(token: account.token)
        forgetAccount(account.server)
    }

    /// Deletes the home server's account, and with it every phone's and computer's place in it.
    func deleteAccount() async throws {
        guard let account = homeAccount else { return }
        try await ServerAPI(server: account.server).deleteAccount(token: account.token)
        for computer in computers where computer.server == account.server { await disconnect(computer) }
        forgetAccount(account.server)
    }
}
