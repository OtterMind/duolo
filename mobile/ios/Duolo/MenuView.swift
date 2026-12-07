import DuoloKit
import SwiftUI

/// The menu that slides in from the left: tasks by project, computers, scheduled tasks and settings.
struct MenuView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.accessibilityReduceMotion) private var still
    @Binding var isPresented: Bool
    /// The task list is the home screen: a project filters it, and the chosen one is marked.
    var filtering = false
    /// 打开定时任务页。
    var automations: () -> Void = {}
    /// Opens the task list, of one project or all of them.
    var tasks: (String?) -> Void = { _ in }
    @State private var showSettings = false
    @State private var showPair = false
    @State private var showAccounts = false

    var body: some View {
        ZStack(alignment: .leading) {
            if isPresented {
                Color.black.opacity(0.45).ignoresSafeArea().onTapGesture { close() }.accessibilityHidden(true).transition(.opacity)
                panel.transition(still ? .opacity : .move(edge: .leading))
            }
        }
        .animation(.easeOut(duration: 0.2), value: isPresented)
        .sheet(isPresented: $showSettings) { SettingsView().environment(model) }
        .sheet(isPresented: $showAccounts) { AccountsView().environment(model) }
        .fullScreenCover(isPresented: $showPair) { PairView { showPair = false }.environment(model).overlay(alignment: .top) { ProblemBanner() } }
        .onChange(of: model.computers.count) { showPair = false }
        #if DEBUG
        .onAppear {
            if DebugLaunch.value("duoloScreen") == "settings" { showSettings = true }
            if DebugLaunch.value("duoloScreen") == "accounts" { showAccounts = true }
        }
        #endif
    }

    private func close() { isPresented = false }

    private var panel: some View {
        let t = model.t
        return VStack(alignment: .leading, spacing: 0) {
            ScrollView {
                VStack(alignment: .leading, spacing: 0) {
                    heading(t("mobile.menu.tasks"))
                    item("check-circle", t("mobile.menu.allTasks"), selected: filtering && model.currentProject == nil) {
                        counts(model.rows)
                    } action: {
                        close()
                        tasks(nil)
                    }
                    ForEach(model.overview?.projects ?? []) { project in
                        item("file-directory", project.label, selected: filtering && project.id == model.currentProject?.id) {
                            counts(model.rows(in: project.id))
                        } action: {
                            close()
                            tasks(project.id)
                        }
                    }
                    heading(t("mobile.menu.computers"))
                    ForEach(model.computers) { computer in
                        let current = computer.id == model.current?.id
                        item("device-desktop", computer.name, selected: current && model.computers.count > 1) {
                            if current { note(linkLabel(t), model.computerOnline ? Palette.greenText : Palette.dim) }
                        } action: {
                            model.select(computer)
                        }
                    }
                    item("plus", t("mobile.menu.add"), selected: false) {} action: { showPair = true }
                }
            }
            // 定时任务：有要你看的（自动暂停、最近一次有问题）时在右边标出来。
            if model.overview?.automationsDisabled != true {
                let flagged = (model.overview?.automations ?? []).filter(\.needsLook).count
                item("clock", t("automation.title"), selected: false) {
                    if flagged > 0 { note(t("sidebar.needsYou", ["count": "\(flagged)"]), Palette.wait) }
                } action: {
                    close()
                    automations()
                }
            }
            // The computer's AI accounts; greyed out with why on a computer that can't tell.
            let accounts = model.availability(Feature.accounts)
            item("person", t("account.title"), selected: false) {
                if let why = accounts.explanation(t) { note(why, Palette.dim) }
            } action: {
                if accounts.isAvailable { showAccounts = true }
            }
            .opacity(accounts.isAvailable ? 1 : 0.55)
            item("gear", t("settings.title"), selected: false) {} action: { showSettings = true }
        }
        .padding(.horizontal, 12).padding(.vertical, 8)
        .frame(maxWidth: 318, maxHeight: .infinity, alignment: .leading)
        .background(Palette.bg, ignoresSafeAreaEdges: .vertical)
        .accessibilityAddTraits(.isModal)
        .accessibilityAction(.escape) { close() }
    }

    private func linkLabel(_ t: Localizer) -> String {
        switch model.link {
        case .connected(let online): t(online ? "mobile.online" : "mobile.offline")
        case .connecting, .waiting: t("mobile.connecting")
        case .unlinked: t("mobile.offline")
        }
    }

    /// How many wait for you, or else how many are in progress.
    @ViewBuilder private func counts(_ rows: [TaskRow]) -> some View {
        let t = model.t
        let waiting = rows.filter { $0.group == .attention }.count
        let active = rows.filter { $0.group == .active }.count
        if waiting > 0 {
            note(t("sidebar.needsYou", ["count": "\(waiting)"]), Palette.wait)
        } else if active > 0 {
            note(t("mobile.menu.active", ["count": "\(active)"]), Palette.write)
        }
    }

    private func heading(_ text: String) -> some View {
        Text(text).font(.app(12, .semibold, relativeTo: .caption)).foregroundStyle(Palette.dim)
            .padding(.horizontal, 12).padding(.top, 20).padding(.bottom, 6).accessibilityAddTraits(.isHeader)
    }

    private func note(_ text: String, _ color: Color) -> some View {
        Text(text).font(.app(13, .semibold, relativeTo: .footnote)).foregroundStyle(color).lineLimit(1)
    }

    private func item(
        _ icon: String, _ label: String, selected: Bool, @ViewBuilder trailing: () -> some View, action: @escaping () -> Void
    ) -> some View {
        let trailing = trailing()
        return Button(action: action) {
            HStack(spacing: 14) {
                Icon(icon).foregroundStyle(selected ? Palette.greenText : Palette.muted)
                Text(label).font(.app(16, .medium)).lineLimit(1)
                Spacer(minLength: 8)
                trailing
            }
            .padding(.horizontal, 12).frame(minHeight: 48)
            .background(selected ? Palette.greenSoft : .clear, in: .rect(cornerRadius: 12))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(selected ? .isSelected : [])
    }
}

struct SettingsView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var confirmDisconnect: Computer?
    @State private var showLicenses = false

    var body: some View {
        @Bindable var model = model
        let t = model.t
        NavigationStack {
            Form {
                Section(t("settings.general")) {
                    Picker(t("settings.language"), selection: $model.language) {
                        Text(t("sidebar.languageAuto")).tag("auto")
                        ForEach(Localizer.locales, id: \.code) { Text($0.name).tag($0.code) }
                    }
                    Picker(t("mobile.settings.appearance"), selection: $model.appearance) {
                        Text(t("mobile.settings.system")).tag("auto")
                        Text(t("mobile.settings.light")).tag("light")
                        Text(t("mobile.settings.dark")).tag("dark")
                    }
                    Toggle(t("mobile.settings.followTheme"), isOn: $model.followTheme)
                }
                NotificationSection()
                if let computer = model.current {
                    Section(computer.name) {
                        Button(t("mobile.settings.disconnect"), role: .destructive) { confirmDisconnect = computer }.foregroundStyle(Palette.bad)
                    }
                }
                Section {
                    PrivacyPolicyLink()
                    Button(t("mobile.settings.licenses")) { showLicenses = true }.foregroundStyle(Palette.text)
                } footer: {
                    Text(t("mobile.settings.version", ["version": Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String ?? ""]))
                }
            }
            .navigationTitle(t("settings.title"))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .topBarTrailing) { IconButton(icon: "x", label: t("common.collapse")) { dismiss() } }
            }
        }
        .environment(\.locale, t.locale)
        .preferredColorScheme(model.colorScheme)
        .alert(
            t("mobile.settings.disconnectTitle", ["computer": confirmDisconnect?.name ?? ""]),
            isPresented: Binding(get: { confirmDisconnect != nil }, set: { if !$0 { confirmDisconnect = nil } }), presenting: confirmDisconnect
        ) { computer in
            Button(t("mobile.settings.disconnectAction"), role: .destructive) {
                Task {
                    await model.disconnect(computer)
                    dismiss()
                }
            }
            Button(t("common.cancel"), role: .cancel) {}
        } message: { _ in
            Text(t("mobile.settings.disconnectBody"))
        }
        .sheet(isPresented: $showLicenses) {
            ScrollView { Text(Self.licenses).font(.code(12)).padding(20).frame(maxWidth: .infinity, alignment: .leading) }
        }
    }

    private static var licenses: String {
        [("LICENSES", "md"), ("OFL", "txt")].compactMap { Bundle.main.url(forResource: $0.0, withExtension: $0.1) }
            .compactMap { try? String(contentsOf: $0, encoding: .utf8) }.joined(separator: "\n\n")
    }
}

/// Whether notifications reach this phone, and the way to turn them on.
struct NotificationSection: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        let t = model.t
        Section {
            switch model.notificationStatus {
            case .on:
                LabeledContent(t("mobile.settings.notifications"), value: t("mobile.notify.on"))
            case .onWithoutTimeSensitive:
                LabeledContent(t("mobile.settings.notifications"), value: t("mobile.notify.on"))
                Text(t("mobile.notify.timeSensitiveOff")).font(.app(13, relativeTo: .footnote)).foregroundStyle(Palette.muted)
                Button(t("mobile.notify.openSettings")) { Task { await model.turnOnNotifications() } }
            case .off, .notAsked:
                Text(t(model.notificationStatus == .off ? "mobile.notify.off" : "mobile.notify.nudge"))
                Button(t(model.notificationStatus == .off ? "mobile.notify.openSettings" : "mobile.notify.turnOn")) {
                    Task { await model.turnOnNotifications() }
                }
            case .unknown:
                EmptyView()
            }
        } header: {
            Text(t("mobile.settings.notifications"))
        }
        .task { await model.refreshNotificationStatus() }
    }
}

extension AutomationOverview {
    /// 要你看一下：连续失败被自动暂停了，或者最近一次发现问题、没做成、在等你。
    var needsLook: Bool {
        autoPaused || ["attention", "failed", "waiting", "error"].contains(runs.first?.status ?? "")
    }
}

extension AutomationRunOverview {
    /// 这次怎么样：有结果的说结果，没执行的说为什么。
    func label(_ t: Localizer) -> String {
        switch status {
        case "ok", "attention", "failed", "waiting": t("automation.result.\(status)")
        case "skipped": t("automation.skip.\(reason ?? "missed")")
        case "error": t("automation.runFailedUnknown")
        default: t("automation.result.running")
        }
    }

    var color: Color {
        switch status {
        case "ok": Palette.greenText
        case "attention", "waiting": Palette.wait
        case "failed", "error": Palette.bad
        default: Palette.muted
        }
    }
}

/// 定时任务页：每个定时任务的时间表、下一次、最近几次的结果和总结；能暂停、恢复、立即运行，点一次结果打开它建的任务。
/// 新建、修改交给 Duolo Bot（它提方案等你批准），这里不放表单。
struct AutomationsView: View {
    /// 连续失败几次自动暂停，和 crates/duolo-engine/src/automation.rs 的 `FAILURES_TO_PAUSE` 一致。
    private let failuresToPause = 3

    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    /// 打开定时任务建的任务。
    var open: (Int64) -> Void

    var body: some View {
        let t = model.t
        let automations = model.overview?.automations ?? []
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    if automations.isEmpty {
                        Text(t("automation.empty")).font(.app(15)).foregroundStyle(Palette.text)
                        Text(t("mobile.automation.askBot")).font(.app(14, relativeTo: .subheadline)).foregroundStyle(Palette.muted)
                    }
                    ForEach(automations) { card($0) }
                }
                .padding(16)
            }
            .background(Palette.bg)
            .navigationTitle(t("automation.title"))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .topBarLeading) {
                    IconButton(icon: "x", label: t("common.collapse")) { dismiss() }.foregroundStyle(Palette.text)
                }
            }
        }
    }

    private func card(_ a: AutomationOverview) -> some View {
        let t = model.t
        let state = !a.enabled ? (a.autoPaused ? t("automation.autoPaused", ["count": "\(failuresToPause)"]) : t("automation.paused"))
            : a.nextRunAt.map { t("automation.next", ["when": model.when($0)]) } ?? t("automation.never")
        return VStack(alignment: .leading, spacing: 0) {
            HStack(alignment: .top, spacing: 10) {
                VStack(alignment: .leading, spacing: 4) {
                    Text(a.name).font(.app(16, .semibold)).lineLimit(2)
                    HStack(spacing: 8) {
                        Text(a.task.map { t("plan.continues", ["id": "\($0)"]) } ?? a.project ?? t("automation.noProject"))
                            .font(.app(12, .medium)).foregroundStyle(Palette.muted)
                            .padding(.horizontal, 6).background(Palette.bg, in: .rect(cornerRadius: 6))
                        Text(a.cron).font(.system(size: 12, design: .monospaced)).foregroundStyle(Palette.muted)
                    }
                    .lineLimit(1)
                    Text(state).font(.app(13, relativeTo: .footnote)).foregroundStyle(a.autoPaused && !a.enabled ? Palette.bad : Palette.muted)
                }
                Spacer(minLength: 8)
                Toggle(t(a.enabled ? "automation.pause" : "automation.resume"), isOn: Binding(
                    get: { a.enabled },
                    set: { on in Task { await model.submit(.setAutomationEnabled(automation: a.id, enabled: on)) } }
                ))
                .labelsHidden().tint(Palette.green)
            }
            .padding(14)
            if a.runs.isEmpty {
                Palette.line.frame(height: 1)
                Text(t("mobile.automation.noRuns")).font(.app(14, relativeTo: .subheadline)).foregroundStyle(Palette.muted).padding(14)
            }
            ForEach(Array(a.runs.prefix(3).enumerated()), id: \.offset) { _, run in
                Palette.line.frame(height: 1)
                runRow(run)
            }
            Palette.line.frame(height: 1)
            Button(t("automation.runNow")) { Task { await model.submit(.runAutomation(automation: a.id)) } }
                .font(.app(15, .medium)).foregroundStyle(Palette.text)
                .frame(maxWidth: .infinity, minHeight: 44)
        }
        .background(Palette.raised, in: .rect(cornerRadius: 16))
    }

    private func runRow(_ run: AutomationRunOverview) -> some View {
        let t = model.t
        let task = run.task.flatMap { id in model.overview?.tasks.first { $0.id == id } }
        return Button { if let task { open(task.id) } } label: {
            VStack(alignment: .leading, spacing: 4) {
                HStack(spacing: 8) {
                    Text(model.when(run.at)).font(.app(13, relativeTo: .footnote)).foregroundStyle(Palette.muted)
                    Text(run.label(t)).font(.app(12, .medium)).foregroundStyle(run.color)
                        .padding(.horizontal, 6).padding(.vertical, 1).background(run.color.opacity(0.12), in: .capsule)
                    Spacer(minLength: 4)
                    if task != nil { Icon("chevron-right", size: 13).foregroundStyle(Palette.muted) }
                }
                if !run.summary.isEmpty {
                    Text(run.summary).font(.app(14, relativeTo: .subheadline)).foregroundStyle(Palette.text).lineLimit(3)
                        .multilineTextAlignment(.leading)
                }
            }
            .padding(.horizontal, 14).padding(.vertical, 10).frame(maxWidth: .infinity, alignment: .leading).contentShape(Rectangle())
        }
        // 没有任务可开的不用 disabled（会变灰，看着像过时了），只是点了没反应。
        .buttonStyle(.plain).allowsHitTesting(task != nil)
    }
}
