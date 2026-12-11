import DuoloKit
import SwiftUI

/// 新任务：整页只写需求，其他按电脑上的默认值，要改再展开。
struct NewTaskView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss

    @State private var prompt: String
    @State private var expanded = false
    @State private var project: String?
    @State private var base: String?
    @State private var writer: String?
    @State private var reviewer: String?
    /// The writer's own account (`AccountOverview.id`); nil: the one chosen for the agent. Not remembered.
    @State private var account: String?
    @State private var sending = false
    /// Images that go with the request.
    @State private var images: [MessageImage] = []
    @FocusState private var focused: Bool

    init(initial: String = "") {
        _prompt = State(initialValue: initial)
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
                Button(t("mobile.send"), action: send)
                    .font(.app(16, .medium)).foregroundStyle(Palette.onGreen).padding(.horizontal, 20).frame(minHeight: 44)
                    .background(Palette.green, in: .capsule).opacity(empty || sending || writerKind.isEmpty || model.preparingImages > 0 ? 0.45 : 1)
                    .disabled(empty || sending || chosen == nil || writerKind.isEmpty || model.preparingImages > 0)
            }
            .padding(.leading, 8).padding(.trailing, 16).padding(.top, 4)
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    TextField(t("mobile.new.prompt"), text: $prompt, axis: .vertical)
                        .font(.app(17)).lineLimit(4...16).focused($focused)
                    if !images.isEmpty || model.preparingImages > 0 { DraftImages(images: $images).padding(.horizontal, -16) }
                    HStack(spacing: 8) {
                        Button { withAnimation { expanded.toggle() } } label: {
                            HStack(spacing: 6) {
                                Text(t(overview?.reviewsDisabled == true ? "mobile.new.writerSummary" : "mobile.new.summary", ["project": chosen?.label ?? "", "writer": name(writerKind), "reviewer": name(reviewerKind)]))
                                    .multilineTextAlignment(.leading)
                                Icon("chevron-down", size: 14).rotationEffect(.degrees(expanded ? 180 : 0))
                            }
                            .font(.app(14, relativeTo: .subheadline)).foregroundStyle(Palette.muted).frame(minHeight: 44).contentShape(Rectangle())
                        }
                        Spacer(minLength: 0)
                        if model.takesImages(nil) { ImageButton(images: $images).frame(height: 44) }
                        VoiceButton { said, _ in prompt = prompt.isEmpty ? said : prompt + "\n" + said }.frame(width: 44, height: 44)
                    }
                    if expanded { options }
                    if !model.computerOnline {
                        Text(t("mobile.new.queued")).font(.app(14, relativeTo: .subheadline)).foregroundStyle(Palette.muted)
                    }
                }
                .padding(.horizontal, 24).padding(.top, 16)
            }
        }
        .background(Palette.bg)
        .foregroundStyle(Palette.text)
        .font(.app(16))
        .overlay { VoiceOverlay() }
        .overlay(alignment: .top) { ProblemBanner() }
        .onAppear { focused = prompt.isEmpty }
    }

    private var options: some View {
        let t = model.t
        let agents = overview?.agents ?? []
        return VStack(spacing: 0) {
            Palette.line.frame(height: 1).padding(.bottom, 8)
            picker(t("newTask.project"), chosen?.label ?? "", (overview?.projects ?? []).map { ($0.id, $0.label) }) {
                project = $0
                base = nil
            }
            picker(t("newTask.baseBranch"), base ?? chosen?.branch ?? "", (chosen.map(model.branches(of:)) ?? []).map { ($0, $0) }) { base = $0 }
                // A window's overview doesn't carry them: read for the project picked.
                .task(id: chosen?.id) { if let id = chosen?.id { await model.loadBranches(id) } }
            picker(t("newTask.writerTitle"), name(writerKind), agents.map { ($0.kind, $0.name) }) {
                if $0 != writerKind { account = nil }
                writer = $0
            }
            if let list = accounts {
                let at = account.flatMap { id in list.firstIndex { $0.id == id } }
                picker(
                    t("accountPick.title"), at.map { model.accountName(list[$0], index: $0) } ?? t("accountPick.auto"),
                    [(Self.auto, t("accountPick.auto"))] + list.enumerated().map { ($1.id, model.accountName($1, index: $0)) }
                ) { account = $0 == Self.auto ? nil : $0 }
                if account != nil {
                    Text(t("accountPick.hint")).font(.app(13, relativeTo: .footnote)).foregroundStyle(Palette.muted)
                        .frame(maxWidth: .infinity, alignment: .leading).padding(.bottom, 8)
                }
            }
            if overview?.reviewsDisabled != true {
                picker(t("newTask.reviewerTitle"), name(reviewerKind), agents.map { ($0.kind, $0.name) }) { reviewer = $0 }
            }
        }
        .task { await model.loadAccounts() }
    }

    private func picker(_ label: String, _ value: String, _ items: [(String, String)], choose: @escaping (String) -> Void) -> some View {
        Menu {
            ForEach(items, id: \.0) { item in Button(item.1) { choose(item.0) } }
        } label: {
            HStack(spacing: 12) {
                Text(label).foregroundStyle(Palette.muted)
                Spacer(minLength: 8)
                Text(value).foregroundStyle(Palette.text).multilineTextAlignment(.trailing)
                Icon("chevron-down", size: 12).foregroundStyle(Palette.dim)
            }
            .frame(minHeight: 48).contentShape(Rectangle())
        }
        .disabled(items.isEmpty)
    }

    private func send() {
        guard let chosen else { return }
        sending = true
        Task {
            let ok = await model.submit(.createTask(project: chosen.id, prompt: text, base: base, writer: selectedAgent(writer), reviewer: overview?.reviewsDisabled == true ? nil : selectedAgent(reviewer), images: images, account: accounts == nil ? nil : account))
            sending = false
            if ok {
                // 只看一个项目时换到新任务的项目，看全部时不动。
                if model.currentProject != nil { model.choose(project: chosen.id) }
                dismiss()
            }
        }
    }
}
