import DuoloKit
import SwiftUI

/// A new task: the request on top, then two cards, "Where" and "Who", the blocks and words of the desktop's panel.
/// Each choice is a row that opens a sheet of its own, searchable when long: a menu can't fit long names, and a branch or
/// model may have to be typed. Same as Android (NewTaskScreen.kt).
struct NewTaskView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss

    @State private var prompt: String
    /// The account and reviewer rows are shown.
    @State private var more = false
    @State private var project: String?
    /// The base of a project of one repository; nil: the computer's default.
    @State private var base: String?
    @State private var writer: String?
    @State private var reviewer: String?
    /// The writer's own account (`AccountOverview.id`); nil: the one chosen for the agent. Not remembered.
    @State private var account: String?
    /// The repositories of a project of several the task changes, the first one first (by their names in
    /// `ProjectOverview.repos`); nil: the default ones.
    @State private var picked: [String]?
    /// The branch each of them starts from, when picked here; the others start from the project's default.
    @State private var bases: [String: String] = [:]
    /// The new branch's name; empty: named from the request.
    @State private var branch = ""
    /// The writer's model (`ModelOverview.id`); nil: its default.
    @State private var chosenModel: String?
    @State private var effort: String?
    @State private var fast: Bool?
    @State private var persistent = false
    @State private var sending = false
    @State private var sheet: Pick?
    /// The folder of a project being added from here: picked once it is in.
    @State private var awaiting: String?
    /// Images that go with the request.
    @State private var images: [MessageImage] = []
    @FocusState private var focused: Bool
    @FocusState private var naming: Bool

    init(initial: String = "") {
        _prompt = State(initialValue: initial)
    }

    /// What a row opens.
    enum Pick: String, Identifiable {
        case project, repos, base, writer, model, account, reviewer, addProject
        var id: String { rawValue }
    }

    private var overview: Overview? { model.overview }
    private var chosen: ProjectOverview? { overview?.projects.first { $0.id == project } ?? model.defaultProject }
    private func selectedAgent(_ kind: String?) -> String? {
        overview?.agents.first { $0.kind == kind }?.kind
    }

    private var writerKind: String { selectedAgent(writer) ?? overview?.writer ?? "" }
    private var reviewerKind: String { selectedAgent(reviewer) ?? overview?.reviewer ?? "" }
    private var text: String { prompt.trimmingCharacters(in: .whitespacesAndNewlines) }
    /// Words or images alone: a screenshot is a request too.
    private var empty: Bool { text.isEmpty && images.isEmpty }

    private func name(_ kind: String) -> String { overview?.agents.first { $0.kind == kind }?.name ?? kind.capitalized }
    private func agent(_ kind: String) -> AgentOption? { overview?.agents.first { $0.kind == kind } }

    /// The repositories to choose from: a project of several, on a computer that takes them.
    private var repos: [String] {
        guard let chosen, !chosen.quick, model.availability(Feature.multiRepo).isAvailable else { return [] }
        return chosen.repos
    }
    /// The repositories ticked, the first one first: those of the last task started in the project, else all of a small
    /// project (as the computer does), else the first; never none.
    private var ticked: [String] {
        let last = chosen.flatMap { model.lastRepos($0.id) }?.filter(repos.contains)
        let fallback = last.flatMap { $0.isEmpty ? nil : $0 } ?? (repos.count <= 4 ? repos : Array(repos.prefix(1)))
        let list = (picked ?? fallback).filter(repos.contains)
        return list.isEmpty ? Array(repos.prefix(1)) : list
    }
    private var mainRepo: String? { ticked.first }
    /// Quick tasks have no git: no branches to pick or name.
    private var hasGit: Bool { chosen?.quick != true }
    /// The branch the project's one repository starts new tasks from, as set on the computer; else the one checked out.
    private var projectBase: String? { chosen.flatMap { $0.repos.isEmpty ? $0.repoBases.values.first : nil } }
    /// Each repository can start from a branch of its own (else only the first one's is sent).
    private var eachBase: Bool { model.availability(Feature.repoBases).isAvailable }
    private var takesModel: Bool { model.availability(Feature.taskModel).isAvailable && chosen?.host == nil }
    // The computer's catalog describes its current account only.
    private var tuning: ModelOverview? {
        guard takesModel, account == nil || accounts?.contains(where: { $0.id == account && $0.chosen }) == true else { return nil }
        return model.models(of: writerKind)?.first { item in chosenModel.map { item.id == $0 } ?? item.default }
    }

    private func resetTuning() {
        effort = nil
        fast = nil
        persistent = false
    }

    private var modelShown: String {
        guard let id = chosenModel else { return model.t("model.default") }
        return model.models(of: writerKind)?.first { $0.id == id }?.label ?? id
    }
    /// Quick tasks are a project the computer lists: the switch at the top goes to it and back.
    /// Quick tasks: the one open, else this computer's. One on another host (WSL) is picked from the project list.
    private var quicks: [ProjectOverview] { overview?.projects.filter(\.quick) ?? [] }
    private var quickProject: ProjectOverview? {
        (model.currentProject?.quick == true ? model.currentProject : nil) ?? quicks.first { $0.host == nil } ?? quicks.first
    }

    /// "Auto" in the account picker: no account is the empty id (the default account's).
    private static let auto = "\u{0}auto"
    /// The writer's accounts to pick from: on this computer (a remote host's are its own), when it knows how and there
    /// is more than one.
    private var accounts: [AccountOverview]? {
        guard chosen?.host == nil, model.availability(Feature.taskAccount).isAvailable else { return nil }
        let list = model.accounts?.agents.first { $0.agent.kind == writerKind }?.accounts ?? []
        return list.count > 1 ? list : nil
    }

    var body: some View {
        let t = model.t
        VStack(alignment: .leading, spacing: 0) {
            HStack {
                IconButton(icon: "x", label: t("common.cancel")) { dismiss() }
                Spacer()
                Button(t("newTask.startButton"), action: send)
                    .font(.app(16, .medium)).foregroundStyle(Palette.onGreen).padding(.horizontal, 20).frame(minHeight: 44)
                    .background(Palette.green, in: .capsule).opacity(empty || sending || writerKind.isEmpty || model.preparingImages > 0 ? 0.45 : 1)
                    .disabled(empty || sending || chosen == nil || writerKind.isEmpty || model.preparingImages > 0)
            }
            .padding(.leading, 8).padding(.trailing, 16).padding(.top, 10)
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    if let quick = quickProject { modeSwitch(quick) }
                    TextField(t("mobile.new.prompt"), text: $prompt, axis: .vertical)
                        .font(.app(17)).lineLimit(4...16).focused($focused)
                    if !images.isEmpty || model.preparingImages > 0 { DraftImages(images: $images).padding(.horizontal, -16) }
                    HStack(spacing: 8) {
                        Spacer(minLength: 0)
                        if model.takesImages(nil) { ImageButton(images: $images).frame(height: 44) }
                        VoiceButton { said, _ in prompt = prompt.isEmpty ? said : prompt + "\n" + said }.frame(width: 44, height: 44)
                    }
                    heading(t("newTask.where"))
                    whereCard
                    heading(t("newTask.who"))
                    whoCard
                    if !model.computerOnline {
                        Text(t("mobile.new.queued")).font(.app(14, relativeTo: .subheadline)).foregroundStyle(Palette.muted)
                    }
                }
                .padding(.horizontal, 24).padding(.top, 16).padding(.bottom, 24)
            }
            .scrollDismissesKeyboard(.interactively)
        }
        .background(Palette.bg)
        .foregroundStyle(Palette.text)
        .font(.app(16))
        .swipeDownHidesKeyboard()
        .interactiveDismissDisabled(!empty)
        .overlay { VoiceOverlay() }
        .overlay(alignment: .top) { ProblemBanner() }
        .onAppear { focused = prompt.isEmpty }
        .task { await model.loadAccounts() }
        .sheet(item: $sheet) { pick in
            sheetView(pick).showsProblems().environment(model).presentationDetents(pick == .addProject || pick == .repos ? [.large] : [.medium, .large])
        }
        // A project added from here: picked once the computer has it, which may be before the sheet says what it waits for.
        .onChange(of: overview?.projects.map(\.id) ?? []) { pickAdded() }
        .onChange(of: awaiting) { pickAdded() }
        .onChange(of: writerKind) { resetTuning() }
        .onChange(of: account) { resetTuning() }
        .onChange(of: chosenModel) { resetTuning() }
        .onChange(of: takesModel) { resetTuning() }
    }

    private func pickAdded() {
        guard let folder = awaiting, let added = overview?.projects.first(where: { $0.name == folder && $0.host == nil }) else { return }
        choose(project: added.id)
        awaiting = nil
    }

    private func heading(_ title: String) -> some View {
        Text(title).font(.app(13, .semibold, relativeTo: .footnote)).foregroundStyle(Palette.muted).textCase(.uppercase)
            .padding(.top, 8).padding(.leading, 4).accessibilityAddTraits(.isHeader)
    }

    /// A project, or a quick task (no project, no git).
    private func modeSwitch(_ quick: ProjectOverview) -> some View {
        let t = model.t
        let isQuick = chosen?.quick == true
        return Picker("", selection: Binding(
            get: { isQuick },
            set: { on in
                guard on != isQuick else { return }
                if on {
                    choose(project: quick.id)
                } else if let other = model.projects.first(where: { !$0.quick }) {
                    // Back to the one picked before the switch, else the one the list shows first.
                    choose(project: (model.currentProject?.quick == false ? model.currentProject : nil)?.id ?? other.id)
                }
            }
        )) {
            Text(t("newTask.modeProject")).tag(false)
            Text(t("newTask.modeQuick")).tag(true)
        }
        .pickerStyle(.segmented)
    }

    private var whereCard: some View {
        let t = model.t
        return VStack(spacing: 0) {
            row(t("newTask.project"), chosen.map(model.label) ?? "", icon: chosen?.quick == true ? "file-directory" : "repo") { sheet = .project }
            if let adding = overview?.adding, !adding.isEmpty {
                VStack(alignment: .leading, spacing: 4) { ForEach(adding) { AddingRow(adding: $0) } }
                    .frame(maxWidth: .infinity, alignment: .leading).padding(.bottom, 8)
            }
            if !repos.isEmpty {
                divider
                row(t("newTask.scopeRepos"), ticked.joined(separator: ", ")) { sheet = .repos }
            } else if hasGit {
                divider
                row(t("newTask.baseBranch"), base ?? projectBase ?? chosen.flatMap { $0.branch.isEmpty ? nil : $0.branch } ?? t("model.default")) { sheet = .base }
                    // A window's overview doesn't carry them: read for the project picked.
                    .task(id: chosen?.id ?? "") {
                        if let id = chosen?.id { await model.loadBranches(id) }
                    }
            }
            if hasGit, model.availability(Feature.multiRepo).isAvailable {
                divider
                HStack(spacing: 12) {
                    Text(t("newTask.taskBranch")).foregroundStyle(Palette.muted)
                    Spacer(minLength: 8)
                    TextField(t("newTask.branchAuto"), text: $branch)
                        .multilineTextAlignment(.trailing).textInputAutocapitalization(.never).autocorrectionDisabled()
                        .font(.app(15, relativeTo: .subheadline)).focused($naming).submitLabel(.done)
                }
                .frame(minHeight: 52)
                // The whole row takes a tap, its label too.
                .contentShape(.rect).onTapGesture { naming = true }
            }
        }
        .padding(.horizontal, 16)
        .background(Palette.raised, in: .rect(cornerRadius: 14))
    }

    private func controls(_ info: ModelOverview) -> some View {
        let t = model.t
        let steps = info.efforts.filter { $0 != "persistent" }
        let level = persistent ? "persistent" : effort ?? info.defaultEffort
        let key = "model.effort." + (level ?? "")
        let label = level.map { t(key) == key ? $0 : t(key) } ?? t("model.default")
        return VStack(spacing: 4) {
            HStack {
                if let inherited = info.defaultFast {
                    Toggle(t("model.fast"), isOn: Binding(get: { fast ?? inherited }, set: { fast = $0 }))
                        .toggleStyle(.button).accessibilityHint(t("model.fastHint"))
                }
                Spacer()
                if !steps.isEmpty { Text(label).foregroundStyle(Palette.muted) }
                Spacer()
                Button(action: resetTuning) {
                    Image(systemName: "arrow.counterclockwise").frame(width: 44, height: 44)
                }.accessibilityLabel(t("model.effort.reset"))
            }
            HStack {
                if steps.count > 1 {
                    Slider(value: Binding(
                        get: { Double(steps.firstIndex(of: level ?? "") ?? (persistent ? steps.count - 1 : 0)) },
                        set: { effort = steps[Int($0)]; persistent = false }
                    ), in: 0...Double(steps.count - 1), step: 1)
                    .accessibilityLabel(t("model.effort")).accessibilityValue(label)
                } else if let only = steps.first {
                    Button(t("model.effort")) { effort = only; persistent = false }
                }
                if info.efforts.contains("persistent") {
                    Toggle(isOn: $persistent) { Image(systemName: "infinity").frame(minHeight: 32) }
                        .toggleStyle(.button).accessibilityLabel(t("model.effort.persistent"))
                }
            }
        }.font(.app(15, relativeTo: .subheadline)).padding(.vertical, 6)
    }

    private var whoCard: some View {
        let t = model.t
        let hasMore = accounts != nil || overview?.reviewsDisabled != true
        return VStack(spacing: 0) {
            row(t("newTask.writerTitle"), name(writerKind), agent: agent(writerKind)) { sheet = .writer }
            if takesModel {
                divider
                row(t("model.title"), modelShown) { sheet = .model }
                    .task(id: writerKind) { await model.loadModels(writerKind) }
                if let info = tuning, !info.efforts.isEmpty || info.defaultFast != nil {
                    divider
                    controls(info)
                }
            }
            if hasMore {
                divider
                Button { withAnimation { more.toggle() } } label: {
                    HStack(spacing: 12) {
                        Text(t("newTask.moreSettings")).foregroundStyle(Palette.muted)
                        Spacer(minLength: 8)
                        if !more { Text(moreSummary).foregroundStyle(Palette.dim).lineLimit(1).truncationMode(.middle) }
                        Icon("chevron-down", size: 12).foregroundStyle(Palette.dim).rotationEffect(.degrees(more ? 180 : 0))
                    }
                    .font(.app(15, relativeTo: .subheadline)).frame(minHeight: 52).contentShape(Rectangle())
                }
                .buttonStyle(.plain)
            }
            if more {
                if let list = accounts {
                    let at = account.flatMap { id in list.firstIndex { $0.id == id } }
                    divider
                    row(t("accountPick.title"), at.map { model.accountName(list[$0], index: $0) } ?? t("accountPick.auto")) { sheet = .account }
                    if account != nil {
                        Text(t("accountPick.hint")).font(.app(13, relativeTo: .footnote)).foregroundStyle(Palette.muted)
                            .frame(maxWidth: .infinity, alignment: .leading).padding(.bottom, 8)
                    }
                }
                if overview?.reviewsDisabled != true {
                    divider
                    row(t("newTask.reviewerTitle"), name(reviewerKind), agent: agent(reviewerKind)) { sheet = .reviewer }
                }
            }
        }
        .padding(.horizontal, 16)
        .background(Palette.raised, in: .rect(cornerRadius: 14))
    }

    /// What the settings folded away are, beside their row.
    private var moreSummary: String {
        let t = model.t
        var parts: [String] = []
        if let list = accounts, let id = account, let at = list.firstIndex(where: { $0.id == id }) { parts.append(model.accountName(list[at], index: at)) }
        if overview?.reviewsDisabled != true { parts.append(t("mobile.new.reviewedBy", ["name": name(reviewerKind)])) }
        return parts.isEmpty ? t("accountPick.auto") : parts.joined(separator: " · ")
    }

    private var divider: some View { Palette.line.frame(height: 1) }

    /// One choice: what it is on the left, what is chosen on the right, the whole row opening its sheet.
    private func row(_ label: String, _ value: String, icon: String? = nil, agent: AgentOption? = nil, open: @escaping () -> Void) -> some View {
        Button(action: open) {
            HStack(spacing: 12) {
                Text(label).foregroundStyle(Palette.muted).lineLimit(1).layoutPriority(1)
                Spacer(minLength: 8)
                if let agent { AgentMark(agent: agent, size: 16) }
                if let icon { Icon(icon, size: 14).foregroundStyle(Palette.dim) }
                Text(value).foregroundStyle(Palette.text).lineLimit(1).truncationMode(.middle)
                Icon("chevron-right", size: 12).foregroundStyle(Palette.dim)
            }
            .font(.app(15, relativeTo: .subheadline))
            .frame(minHeight: 52).contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityElement(children: .combine)
    }

    @ViewBuilder private func sheetView(_ pick: Pick) -> some View {
        let t = model.t
        let agents = overview?.agents ?? []
        switch pick {
        case .project:
            ChoiceSheet(
                title: t("newTask.project"), search: t("newTask.searchProjects"),
                choices: (overview?.projects ?? []).filter { !$0.quick || quicks.count > 1 }.map { Choice(id: $0.id, title: model.label($0), detail: $0.repos.isEmpty ? nil : $0.repos.joined(separator: ", "), icon: $0.quick ? "file-directory" : "repo") },
                chosen: chosen?.id,
                pinned: AnyView(addProjectButton)
            ) { choose(project: $0) }
        case .repos:
            if let chosen {
                ReposSheet(project: chosen, repos: repos, eachBase: eachBase, ticked: Binding(get: { ticked }, set: { picked = $0 }), bases: $bases)
            }
        case .base:
            ChoiceSheet(
                title: t("newTask.baseBranch"), search: t("newTask.searchBranches"),
                choices: (chosen.map { model.branches(of: $0) } ?? []).map { Choice(id: $0, title: $0) }, chosen: base ?? projectBase ?? chosen?.branch, typed: { $0 }
            ) { base = $0 }
        case .writer:
            ChoiceSheet(title: t("newTask.writerTitle"), choices: agents.map { Choice(id: $0.kind, title: $0.name, agent: $0) }, chosen: writerKind) { picked in
                if picked != writerKind {
                    account = nil
                    chosenModel = nil
                }
                writer = picked
            }
        case .model:
            let list = model.models(of: writerKind)
            ChoiceSheet(
                title: t("model.title"), search: t("model.search"),
                choices: [Choice(id: "", title: t("model.default"))] + (list ?? []).map { Choice(id: $0.id, title: $0.label, detail: $0.description.isEmpty ? nil : $0.description) },
                chosen: chosenModel ?? "", typed: { t("model.use", ["model": $0]) },
                note: list == nil ? t("model.loading") : list?.isEmpty == true ? t("model.hintNoList") : nil,
                pinned: tuning.flatMap { info in
                    info.efforts.isEmpty && info.defaultFast == nil ? nil : AnyView(controls(info))
                },
                staysOpen: true
            ) { chosenModel = $0.isEmpty ? nil : $0 }
        case .account:
            let list = accounts ?? []
            ChoiceSheet(
                title: t("accountPick.title"),
                choices: [Choice(id: Self.auto, title: t("accountPick.auto"))] + list.enumerated().map { Choice(id: $1.id, title: model.accountName($1, index: $0)) },
                chosen: account ?? Self.auto
            ) { account = $0 == Self.auto ? nil : $0 }
        case .reviewer:
            ChoiceSheet(title: t("newTask.reviewerTitle"), choices: agents.map { Choice(id: $0.kind, title: $0.name, agent: $0) }, chosen: reviewerKind) { reviewer = $0 }
        case .addProject:
            AddProjectSheet { folder in awaiting = folder }
        }
    }

    /// Greyed out with why when the computer can't, not hidden: else it looks like there is no way to add one.
    private var addProjectButton: some View {
        let adds = model.availability(Feature.createProject)
        return Button {
            // One sheet at a time: this one goes, the other comes.
            sheet = nil
            Task { @MainActor in
                try? await Task.sleep(for: .milliseconds(350))
                sheet = .addProject
            }
        } label: {
            HStack(spacing: 10) {
                Icon("plus", size: 16)
                VStack(alignment: .leading, spacing: 2) {
                    Text(model.t("addProject.title"))
                    if let why = adds.explanation(model.t) {
                        Text(why).font(.app(13, relativeTo: .footnote)).foregroundStyle(Palette.muted)
                    }
                }
                Spacer()
            }
            .font(.app(16, .medium)).foregroundStyle(adds.isAvailable ? Palette.greenText : Palette.dim).frame(minHeight: 52).contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(!adds.isAvailable)
    }

    private func choose(project id: String) {
        guard id != project else { return }
        project = id
        base = nil
        picked = nil
        bases = [:]
    }

    private func send() {
        guard let chosen else { return }
        sending = true
        let named = branch.trimmingCharacters(in: .whitespacesAndNewlines)
        let multi = model.availability(Feature.multiRepo).isAvailable && hasGit
        let others = mainRepo == nil ? [] : Array(ticked.dropFirst())
        // The first repository's base goes as the task's; the others' only to a computer that takes them.
        let mainBase = mainRepo.map { bases[$0] } ?? base
        let otherBases = eachBase ? bases.filter { others.contains($0.key) } : [:]
        let requested = persistent ? "persistent" : effort
        let command = Command.createTask(
            project: chosen.id, prompt: text, base: hasGit ? mainBase : nil, writer: selectedAgent(writer),
            reviewer: overview?.reviewsDisabled == true ? nil : selectedAgent(reviewer), images: images,
            account: accounts == nil ? nil : account, repo: mainRepo, branch: multi && !named.isEmpty ? named : nil,
            repos: others, model: takesModel ? chosenModel : nil, bases: otherBases,
            effort: requested.flatMap { tuning?.efforts.contains($0) == true ? $0 : nil },
            fast: tuning?.defaultFast == nil ? nil : fast)
        Task {
            let ok = await model.submit(command)
            sending = false
            if ok {
                if mainRepo != nil { model.rememberRepos(chosen.id, ticked) }
                // Showing one project: go to the new task's; showing all of them: stay.
                if model.currentProject != nil { model.choose(project: chosen.id) }
                dismiss()
            }
        }
    }
}


/// One thing to choose in a `ChoiceSheet`.
struct Choice: Identifiable {
    var id: String
    var title: String
    var detail: String? = nil
    var icon: String? = nil
    var agent: AgentOption? = nil
}

/// A list to choose one from: searchable when long, or when what is wanted may be typed (`typed` words the row that
/// uses the words searched for).
struct ChoiceSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    let title: String
    var search: String? = nil
    let choices: [Choice]
    let chosen: String?
    var typed: ((String) -> String)? = nil
    var note: String? = nil
    /// An action kept in view above the list however long it is, such as adding a project.
    var pinned: AnyView? = nil
    var staysOpen = false
    let choose: (String) -> Void

    @State private var query = ""
    @FocusState private var searching: Bool

    private var words: String { query.trimmingCharacters(in: .whitespacesAndNewlines) }
    private var shown: [Choice] {
        words.isEmpty ? choices : choices.filter { $0.title.localizedCaseInsensitiveContains(words) || $0.id.localizedCaseInsensitiveContains(words) }
    }
    private var searchable: Bool { search != nil && (choices.count > 7 || typed != nil) }

    var body: some View {
        let t = model.t
        VStack(spacing: 0) {
            HStack {
                Text(title).font(.app(17, .semibold)).accessibilityAddTraits(.isHeader)
                Spacer()
                if staysOpen {
                    Button(t("common.done")) { dismiss() }.frame(minWidth: 44, minHeight: 44)
                } else {
                    IconButton(icon: "x", label: t("common.cancel")) { dismiss() }
                }
            }
            .padding(.leading, 20).padding(.trailing, 8).padding(.top, 8)
            if let pinned {
                pinned.padding(.horizontal, 20)
                Palette.line.frame(height: 1).padding(.horizontal, 20)
            }
            if searchable, let search {
                HStack(spacing: 8) {
                    Icon("search", size: 16).foregroundStyle(Palette.dim)
                    TextField(search, text: $query).textInputAutocapitalization(.never).autocorrectionDisabled().submitLabel(.done)
                        .focused($searching)
                        .onSubmit { if typed != nil, !words.isEmpty, shown.isEmpty { pick(words) } else if shown.count == 1 { pick(shown[0].id) } }
                }
                .padding(.horizontal, 12).frame(minHeight: 44)
                .background(Palette.raised, in: .rect(cornerRadius: 10))
                // The whole box takes a tap, not just its line of text.
                .contentShape(.rect).onTapGesture { searching = true }
                .padding(.horizontal, 16).padding(.vertical, 8)
                // Nothing listed to choose: what is wanted is typed, so the keyboard is up already.
                // Asked only once the list had a moment to arrive, so a list on its way isn't covered by the keyboard.
                .task(id: choices.count) {
                    guard typed != nil, choices.count <= 1 else { return }
                    try? await Task.sleep(for: .milliseconds(700))
                    if !Task.isCancelled { searching = true }
                }
            }
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 0) {
                    if let note {
                        Text(note).font(.app(14, relativeTo: .subheadline)).foregroundStyle(Palette.muted).padding(.vertical, 8)
                    }
                    if let typed, !words.isEmpty, !choices.contains(where: { $0.id == words }) {
                        line(Choice(id: words, title: typed(words), icon: "pencil"))
                    }
                    ForEach(shown) { line($0) }
                }
                .padding(.horizontal, 20).padding(.bottom, 24)
            }
        }
        .background(Palette.bg)
        .foregroundStyle(Palette.text)
        .font(.app(16))
    }

    private func line(_ choice: Choice) -> some View {
        Button { pick(choice.id) } label: {
            HStack(spacing: 12) {
                if let agent = choice.agent { AgentMark(agent: agent, size: 20) }
                if let icon = choice.icon { Icon(icon, size: 16).foregroundStyle(Palette.dim) }
                VStack(alignment: .leading, spacing: 2) {
                    Text(choice.title).lineLimit(2)
                    if let detail = choice.detail {
                        Text(detail).font(.app(13, relativeTo: .footnote)).foregroundStyle(Palette.muted).lineLimit(2)
                    }
                }
                Spacer(minLength: 8)
                if choice.id == chosen { Icon("check", size: 16).foregroundStyle(Palette.greenText) }
            }
            .frame(minHeight: 52).contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(choice.id == chosen ? .isSelected : [])
    }

    private func pick(_ id: String) {
        choose(id)
        if staysOpen {
            query = ""
            searching = false
        } else {
            dismiss()
        }
    }
}


/// The repositories a new task changes, ticked, the first one first; each with the branch it starts from.
private struct ReposSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    let project: ProjectOverview
    let repos: [String]
    /// Each repository's base can be picked; else only the first one's.
    let eachBase: Bool
    @Binding var ticked: [String]
    @Binding var bases: [String: String]

    /// The repository whose base is being picked.
    @State private var picking: String?

    /// The ticked ones first, in their order, then the others as the project lists them.
    private var shown: [String] { ticked + repos.filter { !ticked.contains($0) } }

    /// The branch `repo` starts from: picked here, else the project's default for it, else its current one.
    private func base(_ repo: String) -> String {
        bases[repo] ?? project.repoBases[repo] ?? model.t("model.default")
    }

    var body: some View {
        let t = model.t
        VStack(alignment: .leading, spacing: 0) {
            HStack {
                Text(t("newTask.scopeRepos")).font(.app(17, .semibold)).accessibilityAddTraits(.isHeader)
                Spacer()
                Button(t("common.done")) { dismiss() }.font(.app(16, .medium)).foregroundStyle(Palette.greenText).frame(minHeight: 44)
            }
            .padding(.horizontal, 20).padding(.top, 8)
            ScrollView {
                LazyVStack(spacing: 0) {
                    ForEach(shown, id: \.self) { repo in line(repo) }
                    Text(ticked.count > 1 ? t("newTask.scopeResult", ["repos": ticked.joined(separator: ", ")]) : t("mobile.new.firstHint"))
                        .font(.app(14, relativeTo: .subheadline)).foregroundStyle(Palette.muted)
                        .frame(maxWidth: .infinity, alignment: .leading).padding(.top, 12)
                }
                .padding(.horizontal, 20).padding(.bottom, 24)
            }
        }
        .background(Palette.bg)
        .foregroundStyle(Palette.text)
        .font(.app(16))
        .sheet(item: Binding(get: { picking.map(Repo.init) }, set: { picking = $0?.name })) { repo in
            ChoiceSheet(
                title: t("newTask.repoBaseBranch", ["repo": repo.name]), search: t("newTask.searchBranches"),
                choices: model.branches(of: project, repo: repo.name).map { Choice(id: $0, title: $0) },
                chosen: bases[repo.name] ?? project.repoBases[repo.name], typed: { $0 }
            ) { bases[repo.name] = $0 }
            .task { await model.loadBranches(project.id, repo: repo.name) }
            .showsProblems().environment(model).presentationDetents([.medium, .large])
        }
    }

    private struct Repo: Identifiable {
        let name: String
        var id: String { name }
    }

    private func line(_ repo: String) -> some View {
        let t = model.t
        let on = ticked.contains(repo)
        let first = ticked.first == repo
        return HStack(spacing: 10) {
            Button {
                if on { ticked.removeAll { $0 == repo } } else { ticked.append(repo) }
            } label: {
                HStack(spacing: 12) {
                    Icon(on ? "check-circle-fill" : "circle", size: 20).foregroundStyle(on ? Palette.greenText : Palette.dim)
                    Text(repo).lineLimit(1).truncationMode(.middle)
                    if first && ticked.count > 1 {
                        Text(t("newTask.scopeFirst")).font(.app(12, .medium, relativeTo: .caption)).foregroundStyle(Palette.muted)
                            .padding(.horizontal, 6).padding(.vertical, 2).background(Palette.raised, in: .capsule)
                    }
                    Spacer(minLength: 4)
                }
                .frame(minHeight: 52).contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            // The last one ticked stays: a task changes at least one.
            .disabled(on && ticked.count == 1)
            .accessibilityAddTraits(on ? .isSelected : [])
            if on && (first || eachBase) {
                Button { picking = repo } label: {
                    HStack(spacing: 4) {
                        Text(base(repo)).lineLimit(1).truncationMode(.middle)
                        Icon("chevron-right", size: 12).foregroundStyle(Palette.dim)
                    }
                    .font(.app(14, relativeTo: .subheadline)).foregroundStyle(Palette.muted).frame(minHeight: 44).contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(t("newTask.repoBaseBranch", ["repo": repo]))
                .accessibilityValue(base(repo))
            }
            if on && !first {
                IconButton(icon: "arrow-up", label: t("newTask.moveFirst")) {
                    ticked.removeAll { $0 == repo }
                    ticked.insert(repo, at: 0)
                }
            }
        }
    }
}

/// Adds a project on the computer: a folder already on it (browsed from here), a clone of one repository or several
/// (one project), or a new empty folder. `added` gets the folder it goes to.
struct AddProjectSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    let added: (String) -> Void

    enum Source: Hashable { case folder, clone, create }

    @State private var source: Source?
    @State private var urls = [""]
    @State private var folder = ""
    @State private var sending = false
    @FocusState private var focused: Field?

    private enum Field: Hashable { case url(Int), name, folder }

    /// More ways than a single clone or an empty folder.
    private var more: Bool { model.availability(Feature.projectSources).isAvailable }
    private var sources: [Source] { more ? [.folder, .clone, .create] : [.clone, .create] }
    private var picked: Source { source ?? sources[0] }
    private var trimmedURLs: [String] { urls.map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty } }
    private var trimmedFolder: String { folder.trimmingCharacters(in: .whitespacesAndNewlines) }
    private var ready: Bool { !sending && model.computerOnline && (picked == .clone ? !trimmedURLs.isEmpty : !trimmedFolder.isEmpty) }

    var body: some View {
        let t = model.t
        VStack(alignment: .leading, spacing: 16) {
            HStack {
                Text(t("addProject.title")).font(.app(17, .semibold)).accessibilityAddTraits(.isHeader)
                Spacer()
                IconButton(icon: "x", label: t("common.cancel")) { dismiss() }
            }
            .padding(.horizontal, 20).padding(.top, 8)
            Picker("", selection: Binding(get: { picked }, set: { source = $0 })) {
                ForEach(sources, id: \.self) { Text(title($0)).tag($0) }
            }
            .pickerStyle(.segmented).padding(.horizontal, 20)
            switch picked {
            case .folder: FolderBrowser(adds: !sending && model.computerOnline) { path in add(path: path) }
            case .clone: ScrollView { cloneForm.padding(.horizontal, 20) }
            case .create: createForm.padding(.horizontal, 20)
            }
            if picked != .folder { Spacer(minLength: 0) }
        }
        .background(Palette.bg)
        .foregroundStyle(Palette.text)
        .font(.app(16))
        .onAppear { if picked == .clone { focused = .url(0) } }
        // The other way to add one: its first field takes the typing.
        .onChange(of: picked) { _, picked in focused = picked == .clone ? .url(0) : picked == .create ? .folder : nil }
    }

    private func title(_ source: Source) -> String {
        switch source {
        case .folder: model.t("mobile.addProject.sourceFolder")
        case .clone: model.t("addProject.sourceClone")
        case .create: model.t("addProject.sourceScratch")
        }
    }

    private var cloneForm: some View {
        let t = model.t
        return VStack(alignment: .leading, spacing: 12) {
            ForEach(urls.indices, id: \.self) { at in
                HStack(spacing: 4) {
                    field(t("addProject.repoUrl"), text: Binding(get: { urls[at] }, set: { typed in paste(typed, at: at) }), .url(at), keyboard: .URL)
                    if urls.count > 1 {
                        IconButton(icon: "x", label: t("addProject.removeUrl")) { urls.remove(at: at) }
                    }
                }
            }
            if more {
                Button {
                    urls.append("")
                    focused = .url(urls.count - 1)
                } label: {
                    HStack(spacing: 8) {
                        Icon("plus", size: 14)
                        Text(t("addProject.addUrl"))
                    }
                    .font(.app(15, .medium)).foregroundStyle(Palette.greenText).frame(minHeight: 44)
                }
                .buttonStyle(.plain)
            }
            field(t(trimmedURLs.count > 1 ? "addProject.name" : "mobile.addProject.nameOptional"), text: $folder, .name)
            Text(t("mobile.addProject.where")).font(.app(14, relativeTo: .subheadline)).foregroundStyle(Palette.muted)
            Button(trimmedURLs.count > 1 ? t("mobile.addProject.cloneCount", ["count": String(trimmedURLs.count)]) : t("addProject.cloneAction"), action: send)
                .buttonStyle(PrimaryButtonStyle()).disabled(!ready)
        }
    }

    private var createForm: some View {
        let t = model.t
        return VStack(alignment: .leading, spacing: 12) {
            field(t("addProject.folderName"), text: $folder, .folder)
            Text(t("mobile.addProject.where")).font(.app(14, relativeTo: .subheadline)).foregroundStyle(Palette.muted)
            Button(t("addProject.createAction"), action: send).buttonStyle(PrimaryButtonStyle()).disabled(!ready)
        }
    }

    /// Several addresses pasted at once go one to a line.
    private func paste(_ typed: String, at: Int) {
        let lines = typed.split(whereSeparator: \.isNewline).map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }
        guard more, lines.count > 1 else {
            urls[at] = typed
            return
        }
        urls.replaceSubrange(at...at, with: lines)
    }

    private func field(_ placeholder: String, text: Binding<String>, _ which: Field, keyboard: UIKeyboardType = .default) -> some View {
        TextField(placeholder, text: text)
            .keyboardType(keyboard).textInputAutocapitalization(.never).autocorrectionDisabled().submitLabel(.done)
            .focused($focused, equals: which)
            .padding(.horizontal, 14).frame(minHeight: 50)
            .background(Palette.raised, in: .rect(cornerRadius: 12))
            // The whole box takes a tap, not just its line of text.
            .contentShape(.rect).onTapGesture { focused = which }
    }

    private func send() {
        let name = trimmedFolder.isEmpty ? nil : trimmedFolder
        if picked == .create {
            submit(.createProject(name: name, url: nil), goesTo: name ?? "")
            return
        }
        let list = trimmedURLs
        if list.count > 1 {
            // As the computer names the folder of several: the name given, else after the first one.
            submit(.createProject(name: name, url: nil, urls: list), goesTo: name ?? list.first.flatMap(Self.repoName).map { "\($0)-workspace" } ?? "")
        } else {
            submit(.createProject(name: name, url: list.first), goesTo: name ?? list.first.flatMap(Self.repoName) ?? "")
        }
    }

    private func add(path: String) {
        let name = path.split(whereSeparator: { $0 == "/" || $0 == "\\" }).last.map(String.init) ?? path
        submit(.createProject(name: nil, url: nil, path: path), goesTo: name)
    }

    private func submit(_ command: Command, goesTo: String) {
        // Once: a second tap while the first is on its way would add it twice.
        guard !sending else { return }
        sending = true
        Task {
            let ok = await model.submit(command)
            sending = false
            if ok {
                added(goesTo)
                dismiss()
            }
        }
    }

    /// The repository's name in a clone URL, as git names the folder (`…/shop.git` → `shop`).
    static func repoName(_ url: String) -> String? {
        let last = url.split(whereSeparator: { $0 == "/" || $0 == ":" }).last.map(String.init) ?? ""
        let name = last.hasSuffix(".git") ? String(last.dropLast(4)) : last
        return name.isEmpty ? nil : name
    }
}

/// The folders of the computer, browsed one at a time, from the user's home folder: one is added as a project.
private struct FolderBrowser: View {
    @Environment(AppModel.self) private var model
    /// Adding is possible: the computer is online and nothing is being added yet.
    let adds: Bool
    let add: (String) -> Void

    var body: some View {
        let t = model.t
        let listing = model.folderListing
        VStack(alignment: .leading, spacing: 0) {
            if let listing {
                Text(listing.path).font(.app(13, relativeTo: .footnote)).foregroundStyle(Palette.muted).lineLimit(1).truncationMode(.head)
                    .padding(.horizontal, 20).padding(.bottom, 4)
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 0) {
                        if let parent = listing.parent {
                            Button { Task { await model.browseFolders(parent) } } label: {
                                HStack(spacing: 12) {
                                    Icon("arrow-up", size: 16).foregroundStyle(Palette.dim)
                                    Text(t("mobile.addProject.up"))
                                    Spacer()
                                }
                                .frame(minHeight: 52).contentShape(Rectangle())
                            }
                            .buttonStyle(.plain)
                        }
                        if let error = listing.error {
                            Text(t("error.\(error)", ["path": listing.path])).font(.app(14, relativeTo: .subheadline)).foregroundStyle(Palette.bad).padding(.vertical, 8)
                        } else if listing.folders.isEmpty {
                            Text(t("mobile.addProject.noFolders")).font(.app(14, relativeTo: .subheadline)).foregroundStyle(Palette.muted).padding(.vertical, 8)
                        }
                        ForEach(listing.folders) { entry in
                            HStack(spacing: 8) {
                                // A repository is added as it is (there's nothing in it to browse); any other folder opens.
                                Button { if entry.repo { add(entry.path) } else { Task { await model.browseFolders(entry.path) } } } label: {
                                    HStack(spacing: 12) {
                                        Icon(entry.repo ? "repo" : "file-directory", size: 16).foregroundStyle(Palette.dim)
                                        Text(entry.name).lineLimit(1).truncationMode(.middle)
                                        Spacer(minLength: 4)
                                        if !entry.repo { Icon("chevron-right", size: 12).foregroundStyle(Palette.dim) }
                                    }
                                    .frame(minHeight: 52).contentShape(Rectangle())
                                }
                                .buttonStyle(.plain)
                                .disabled(entry.repo && !adds)
                                .accessibilityHidden(entry.repo)
                                if entry.repo {
                                    Button(t("mobile.addProject.add")) { add(entry.path) }
                                        .buttonStyle(SecondaryButtonStyle(small: true)).frame(width: 96).disabled(!adds)
                                        .accessibilityLabel(t("mobile.addProject.addNamed", ["name": entry.name]))
                                }
                            }
                        }
                    }
                    .padding(.horizontal, 20).padding(.bottom, 16)
                }
                // Another folder starts at its top, not where the one before was scrolled to.
                .id(listing.path)
                if listing.error == nil, listing.parent != nil {
                    Button(t("mobile.addProject.addThis"), action: { add(listing.path) })
                        .buttonStyle(PrimaryButtonStyle()).disabled(!adds)
                        .padding(.horizontal, 20).padding(.bottom, 16)
                }
            } else {
                HStack(spacing: 8) {
                    ProgressView().controlSize(.small)
                    Text(t(model.computerOnline ? "mobile.addProject.reading" : "error.computerOffline")).foregroundStyle(Palette.muted)
                }
                .font(.app(14, relativeTo: .subheadline)).padding(.horizontal, 20)
                Spacer()
            }
        }
        .task { await model.browseFolders() }
    }
}


/// A project being added on the computer: how far its clone is, or why it couldn't be.
struct AddingRow: View {
    @Environment(AppModel.self) private var model
    let adding: AddingProject

    var body: some View {
        let t = model.t
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            if let error = adding.error {
                Icon("alert", size: 14).foregroundStyle(Palette.bad)
                Text(t("mobile.adding.failed", ["name": adding.name, "error": error])).foregroundStyle(Palette.bad)
            } else {
                ProgressView().controlSize(.mini)
                Text(adding.percent.map { t("mobile.adding.percent", ["name": adding.name, "percent": String($0)]) } ?? t("mobile.adding.cloning", ["name": adding.name]))
                    .foregroundStyle(Palette.muted)
            }
        }
        .font(.app(13, relativeTo: .footnote))
    }
}
