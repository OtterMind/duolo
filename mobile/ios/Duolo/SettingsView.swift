import DuoloKit
import SwiftUI

/// The Settings tab of the home screen (`HomeView`): the computers, the computer's AI accounts, then the app's own settings.
/// What the menu used to hold, except the projects (the task list's title picks them) and the scheduled tasks (a tab of
/// their own).
struct SettingsView: View {
    @Environment(AppModel.self) private var model
    @State private var confirmDisconnect: Computer?
    @State private var showLicenses = false
    @State private var showPair = false
    @State private var showReports = false
    @State private var showAccounts = false
    @State private var confirmSignOut = false
    @State private var confirmDelete = false

    var body: some View {
        @Bindable var model = model
        let t = model.t
        VStack(spacing: 0) {
            Text(t("settings.title")).font(.app(17, .semibold)).lineLimit(1)
                .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
                .padding(.horizontal, 16).padding(.top, 4)
                .accessibilityAddTraits(.isHeader)
            Form {
                Section(t("mobile.menu.computers")) {
                    ForEach(model.computers) { computerRow($0) }
                    row("plus", t("mobile.menu.add")) {} action: { showPair = true }
                }
                if let account = model.homeAccount {
                    Section(t("mobile.duoloAccount.title")) {
                        HStack(spacing: 12) {
                            Icon("mail").foregroundStyle(Color.secondary)
                            Text(account.email).foregroundStyle(Color.primary).lineLimit(1).truncationMode(.middle)
                        }
                        Button(t("mobile.duoloAccount.signOut")) { confirmSignOut = true }.foregroundStyle(Color.primary)
                        Button(t("mobile.duoloAccount.delete"), role: .destructive) { confirmDelete = true }.foregroundStyle(Palette.bad)
                    }
                }
                Section {
                    // The computer's AI accounts; greyed out with why on a computer that can't tell.
                    let accounts = model.availability(Feature.accounts)
                    row("person", t("account.title")) {
                        if let why = accounts.explanation(t) { note(why, Color.secondary) }
                    } action: {
                        if accounts.isAvailable { showAccounts = true }
                    }
                    .opacity(accounts.isAvailable ? 1 : 0.55)
                }
                Section(t("settings.general")) {
                    // The chosen value reads as plain text, not in the theme's green.
                    Group {
                        Picker(t("settings.language"), selection: $model.language) {
                            Text(t("sidebar.languageAuto")).tag("auto")
                            ForEach(Localizer.locales, id: \.code) { Text($0.name).tag($0.code) }
                        }
                        Picker(t("mobile.settings.appearance"), selection: $model.appearance) {
                            Text(t("mobile.settings.system")).tag("auto")
                            Text(t("mobile.settings.light")).tag("light")
                            Text(t("mobile.settings.dark")).tag("dark")
                        }
                    }
                    .tint(Color.secondary)
                }
                SystemAccess()
                if let computer = model.current {
                    Section(computer.name) {
                        Button(t("mobile.settings.disconnect"), role: .destructive) { confirmDisconnect = computer }.foregroundStyle(Palette.bad)
                    }
                }
                Section {
                    Toggle(t("reports.toggle"), isOn: Binding(
                        get: { model.errorReportsOn && model.errorReportsAgreed && model.errorReportsServer != nil }, set: { model.setErrorReports($0) }))
                        .disabled(model.errorReportsServer == nil)
                    Button(t("reports.sent")) { showReports = true }.foregroundStyle(Color.primary)
                } footer: {
                    Text(t(model.errorReportsServer == nil ? "reports.otherServer" : "reports.toggleHint"))
                }
                Section {
                    if let offer = model.appUpdate {
                        Button(model.t("mobile.settings.update", ["version": offer.version])) { model.openAppUpdate(offer) }
                            .foregroundStyle(Palette.greenText)
                    }
                    PrivacyPolicyLink()
                    Button(t("mobile.settings.licenses")) { showLicenses = true }.foregroundStyle(Color.primary)
                } footer: {
                    Text(t("mobile.settings.version", ["version": Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String ?? ""]))
                }
            }
        }
        // Form supplies its own grouped surfaces, independent of the desktop palette.
        .foregroundStyle(Color.primary)
        .background(Color(uiColor: .systemGroupedBackground))
        .environment(\.locale, t.locale)
        .alert(
            t("mobile.settings.disconnectTitle", ["computer": confirmDisconnect?.name ?? ""]),
            isPresented: Binding(get: { confirmDisconnect != nil }, set: { if !$0 { confirmDisconnect = nil } }), presenting: confirmDisconnect
        ) { computer in
            Button(t("mobile.settings.disconnectAction"), role: .destructive) {
                Task { await model.disconnect(computer) }
            }
            Button(t("common.cancel"), role: .cancel) {}
        } message: { _ in
            Text(t("mobile.settings.disconnectBody"))
        }
        .alert(t("mobile.duoloAccount.signOutTitle"), isPresented: $confirmSignOut) {
            Button(t("mobile.duoloAccount.signOut"), role: .destructive) { Task { await model.signOut() } }
            Button(t("common.cancel"), role: .cancel) {}
        } message: {
            Text(t("mobile.duoloAccount.signOutBody", ["server": model.homeServer?.host ?? ""]))
        }
        .alert(t("mobile.duoloAccount.deleteTitle"), isPresented: $confirmDelete) {
            Button(t("mobile.duoloAccount.deleteAction"), role: .destructive) {
                Task {
                    do {
                        try await model.deleteAccount()
                    } catch {
                        model.problem = error as? AppError ?? .server
                    }
                }
            }
            Button(t("common.cancel"), role: .cancel) {}
        } message: {
            Text(t("mobile.duoloAccount.deleteBody"))
        }
        .sheet(isPresented: $showLicenses) {
            ScrollView { Text(Self.licenses).font(.code(12)).padding(20).frame(maxWidth: .infinity, alignment: .leading) }
        }
        .sheet(isPresented: $showReports) { SentErrorReports().environment(model) }
        .sheet(isPresented: $showAccounts) { AccountsView().showsProblems().environment(model) }
        .fullScreenCover(isPresented: $showPair) { PairView { showPair = false }.environment(model).overlay(alignment: .top) { ProblemBanner() } }
        .onChange(of: model.computers.count) { showPair = false }
        #if DEBUG
        .onAppear {
            switch DebugLaunch.value("duoloScreen") {
            case "accounts": showAccounts = true
            case "pair": showPair = true
            default: break
            }
        }
        #endif
    }

    /// A computer: tap to switch to it; the one shown says whether it's online.
    private func computerRow(_ computer: Computer) -> some View {
        let t = model.t
        let current = computer.id == model.current?.id
        return row("device-desktop", computer.name) {
            if current {
                note(linkLabel(t), model.computerOnline ? Palette.greenText : Color.secondary)
                if model.computers.count > 1 { Icon("check", size: 14).foregroundStyle(Palette.greenText) }
            }
        } action: {
            model.select(computer)
        }
        .accessibilityAddTraits(current ? .isSelected : [])
    }

    private func linkLabel(_ t: Localizer) -> String {
        switch model.link {
        case .connected(let online): t(online ? "mobile.online" : "mobile.offline")
        case .connecting, .waiting: t("mobile.connecting")
        case .unlinked: t("mobile.offline")
        }
    }

    private func note(_ text: String, _ color: Color) -> some View {
        Text(text).font(.app(14, relativeTo: .subheadline)).foregroundStyle(color).lineLimit(1)
    }

    private func row(_ icon: String, _ label: String, @ViewBuilder trailing: () -> some View, action: @escaping () -> Void) -> some View {
        let trailing = trailing()
        return Button(action: action) {
            HStack(spacing: 12) {
                Icon(icon).foregroundStyle(Color.secondary)
                Text(label).foregroundStyle(Color.primary).lineLimit(1)
                Spacer(minLength: 8)
                trailing
            }
            .contentShape(Rectangle())
        }
    }

    private static var licenses: String {
        [("LICENSES", "md"), ("OFL", "txt")].compactMap { Bundle.main.url(forResource: $0.0, withExtension: $0.1) }
            .compactMap { try? String(contentsOf: $0, encoding: .utf8) }.joined(separator: "\n\n")
    }
}

extension AppModel {
    /// How many scheduled tasks want a look (paused after failing, or their last run needs you); the Settings tab's dot.
    var automationsNeedingLook: Int {
        overview?.automationsDisabled == true ? 0 : (overview?.automations ?? []).filter(\.needsLook).count
    }
}
