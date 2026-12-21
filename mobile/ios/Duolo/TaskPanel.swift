import DuoloKit
import SwiftUI

/// What the task panel behind the input's apps button opens; the task page opens it once the panel has gone.
enum TaskPanelPick {
    case handoff, terminal, changes, pullRequest, merge
}

/// The apps button by a task's input: what can be done with the task (hand it to another agent, its terminal, its
/// changes), delivering them (a pull request, a merge), then adding photos. Each greyed out, with why, when it can't be
/// done now.
struct TaskPanelSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    let task: TaskOverview
    let changes: ChangesAvailability
    /// The message's images, nil where the message can't take them.
    var images: Binding<[MessageImage]>? = nil
    let pick: (TaskPanelPick) -> Void
    @State private var picking = false
    @State private var shooting = false

    var body: some View {
        let t = model.t
        let handoff = model.availability(Feature.handoff, task: task)
        let terminal = model.availability(Feature.terminal, task: task)
        NavigationStack {
            List {
                Section {
                    row("person", t("handoff.button"), why: handoff.explanation(t), pick: .handoff) {
                        HStack(spacing: 6) {
                            AgentMark(agent: task.writer, size: 14)
                            Text(task.writer.name)
                        }
                    }
                    row("terminal", t("mobile.terminal.open"), why: terminal.explanation(t), pick: .terminal) { EmptyView() }
                    row("diff", t("changes.title"), why: changes.explanation(t), pick: .changes) {
                        if let diff = task.diff, diff.files > 0 {
                            HStack(spacing: 4) {
                                Text("+\(diff.insertions)").foregroundStyle(Palette.greenText)
                                Text("−\(diff.deletions)").foregroundStyle(Palette.bad)
                            }
                        }
                    }
                }
                let deliver = model.deliverUnavailable(task)
                Section {
                    row("git-pull-request", t("mobile.deliver.pr"), why: deliver, pick: .pullRequest) { EmptyView() }
                    row("git-merge", t("mobile.deliver.merge"), why: deliver, pick: .merge) { EmptyView() }
                }
                if let images, ImagePicking.room(images.wrappedValue, model) > 0 {
                    Section {
                        photo("image", t("mobile.image.library")) { picking = true }
                        if ImagePicking.hasCamera { photo("camera", t("mobile.image.camera")) { shooting = true } }
                    }
                }
            }
            .listStyle(.insetGrouped)
            .navigationTitle(t("mobile.taskPanel"))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .confirmationAction) { Button(t("mobile.done")) { dismiss() } } }
            .tint(Palette.text)
        }
        // The library and the camera open over this sheet; it closes once some are picked.
        .modifier(ImagePicking(images: images ?? .constant([]), picking: $picking, shooting: $shooting) { dismiss() })
    }

    /// One thing to do with the task: what it is now on the right, or why it can't be done.
    private func row(
        _ icon: String, _ title: String, why: String?, pick choice: TaskPanelPick, @ViewBuilder value: () -> some View
    ) -> some View {
        Button {
            dismiss()
            pick(choice)
        } label: {
            HStack(spacing: 14) {
                Icon(icon, size: 16).foregroundStyle(.white)
                    .frame(width: 29, height: 29).background(why == nil ? Palette.text : Palette.dim, in: .rect(cornerRadius: 7))
                VStack(alignment: .leading, spacing: 2) {
                    Text(title).font(.app(17)).foregroundStyle(why == nil ? Palette.text : Palette.dim)
                    if let why { Text(why).font(.app(13, relativeTo: .footnote)).foregroundStyle(Palette.muted).lineLimit(2) }
                }
                Spacer(minLength: 8)
                if why == nil {
                    value().font(.app(15)).foregroundStyle(Palette.muted)
                    Icon("chevron-right", size: 13).foregroundStyle(Palette.dim)
                }
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(why != nil)
    }

    private func photo(_ icon: String, _ title: String, _ action: @escaping () -> Void) -> some View {
        Button(action: action) {
            HStack(spacing: 14) {
                Icon(icon, size: 16).foregroundStyle(.white).frame(width: 29, height: 29).background(Palette.green, in: .rect(cornerRadius: 7))
                Text(title).font(.app(17)).foregroundStyle(Palette.text)
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
    }
}

/// The task page's empty-input hints (`ComposerHint`), the apps button drawn where a line names it.
@MainActor
func composerHints(_ order: [ComposerHint], _ t: Localizer) -> [Text] {
    order.map { hint in
        switch hint {
        case .say: appsText(t("mobile.composer"))
        case .terminal: appsText(t("mobile.hint.terminal", ["icon": appsMark]))
        case .handoff: appsText(t("mobile.hint.handoff", ["icon": appsMark]))
        case .changes: appsText(t("mobile.hint.changes", ["icon": appsMark]))
        case .deliver: appsText(t("mobile.hint.deliver", ["icon": appsMark]))
        case .images: appsText(t("mobile.hint.images", ["icon": appsMark]))
        }
    }
}

/// Stands for the apps button in a translated line (its `{icon}`), until `appsText` draws the button there.
let appsMark = "\u{FFFC}"

/// A line naming the apps button (`appsMark`), with the button drawn there.
func appsText(_ text: String) -> Text {
    let parts = text.components(separatedBy: appsMark)
    var line = Text(parts[0])
    for part in parts.dropFirst() {
        line = line + Text(Image("apps")).baselineOffset(-1) + Text(part)
    }
    return line
}

/// The base moved on since the task started: merging needs a merge commit. `error` names the base.
struct MergeCommitAsk: Identifiable {
    let error: AppError
    let push: Bool
    var id: String { error.params["base"] ?? "" }
}

/// Delivering a task's changes from the phone: confirming a pull request or a merge, then what came of it.
struct DeliverDialogs: ViewModifier {
    @Environment(AppModel.self) private var model
    @Environment(\.openURL) private var openURL
    let task: TaskOverview?
    @Binding var ask: TaskPanelPick?
    @Binding var prOpened: String?
    @Binding var mergedText: String?
    @Binding var mergeCommitAsk: MergeCommitAsk?
    let openPr: (TaskOverview, Bool) -> Void
    let merge: (TaskOverview, Bool, Bool) -> Void

    func body(content: Content) -> some View {
        let t = model.t
        let branch = ["branch": task?.branch ?? ""]
        content
            .confirmationDialog(
                ask == .merge ? t("mobile.deliver.mergeTitle", branch) : t("mobile.deliver.prTitle", branch),
                isPresented: Binding(get: { ask != nil && task != nil }, set: { if !$0 { ask = nil } }), titleVisibility: .visible,
                presenting: task.flatMap { task in ask.map { (task, $0) } }
            ) { task, pick in
                if pick == .merge {
                    Button(t("mobile.deliver.mergePush")) { merge(task, false, true) }
                    Button(t("mobile.deliver.mergeOnly")) { merge(task, false, false) }
                } else {
                    Button(t("changes.prAction")) { openPr(task, false) }
                    Button(t("changes.prDraft")) { openPr(task, true) }
                }
                Button(t("common.cancel"), role: .cancel) {}
            } message: { _, pick in
                Text(t(pick == .merge ? "mobile.deliver.mergeBody" : "mobile.deliver.prBody"))
            }
            .alert(t("changes.prCreated"), isPresented: Binding(get: { prOpened != nil }, set: { if !$0 { prOpened = nil } })) {
                if let url = prOpened.flatMap(URL.init(string:)), !(prOpened ?? "").isEmpty {
                    Button(t("mobile.deliver.openPr")) { openURL(url) }
                }
                Button(t("common.done"), role: .cancel) {}
            } message: {
                Text(prOpened ?? "")
            }
            .alert(mergedText ?? "", isPresented: Binding(get: { mergedText != nil }, set: { if !$0 { mergedText = nil } })) {
                Button(t("common.done"), role: .cancel) {}
            }
            .alert(
                t("changes.notFastForwardTitle", mergeCommitAsk?.error.params ?? [:]),
                isPresented: Binding(get: { mergeCommitAsk != nil }, set: { if !$0 { mergeCommitAsk = nil } }),
                presenting: mergeCommitAsk
            ) { asked in
                Button(t("changes.mergeCommitAction")) { if let task { merge(task, true, asked.push) } }
                Button(t("common.cancel"), role: .cancel) {}
            } message: { asked in
                Text(t("changes.notFastForwardBody", asked.error.params))
            }
    }
}

/// Above a task's input once the agent is done: what changed, and opening a pull request; closed, it stays away until
/// the changes change. While delivering: what is under way.
struct NextStepBar: View {
    @Environment(AppModel.self) private var model
    let task: TaskOverview
    let delivering: TaskPanelPick?
    /// The summary of what changed opens the changes.
    var openChanges: () -> Void = {}
    let openPr: () -> Void

    var body: some View {
        let t = model.t
        HStack(spacing: 10) {
            Icon("diff", size: 14).foregroundStyle(Palette.muted)
            if let delivering {
                Text(t(delivering == .merge ? "mobile.deliver.merging" : "mobile.deliver.pushing"))
                    .font(.app(14)).foregroundStyle(Palette.muted).lineLimit(1)
                Spacer(minLength: 4)
                ProgressView().controlSize(.small)
            } else {
                Button(action: openChanges) {
                    HStack(spacing: 0) {
                        if let diff = task.diff {
                            (Text(t("changes.files", ["count": "\(diff.files)"])) + Text("  +\(diff.insertions)").foregroundColor(Palette.greenText)
                                + Text(" −\(diff.deletions)").foregroundColor(Palette.bad))
                                .font(.app(14)).foregroundStyle(Palette.text).lineLimit(1)
                        }
                        Spacer(minLength: 4)
                    }
                    .frame(minHeight: 32).contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(t("changes.title"))
                Button(action: openPr) {
                    Text(t("mobile.nextStep.prShort")).font(.app(14, .semibold)).foregroundStyle(Palette.bg)
                        .padding(.horizontal, 12).padding(.vertical, 6).background(Palette.text, in: .capsule)
                }
                .buttonStyle(.plain)
                Button { model.closeNextStep(task) } label: {
                    Icon("x", size: 12).foregroundStyle(Palette.muted).frame(width: 28, height: 28).contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(t("mobile.nextStep.hide"))
            }
        }
        .padding(.leading, 14).padding(.trailing, 6).padding(.vertical, 6)
        .background(Palette.raised, in: .rect(cornerRadius: 14))
        .overlay(RoundedRectangle(cornerRadius: 14).stroke(Palette.line))
        .transition(.move(edge: .bottom).combined(with: .opacity))
    }
}
