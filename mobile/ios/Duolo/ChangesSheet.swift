import DuoloKit
import SwiftUI

/// A task's changes (docs/mobile.md): the files it changed against where it branched off, and a file's diff a tap away.
/// Asked of the computer each time it opens, like the desktop's Changes panel. The same as Android's ChangesSheet.kt.
struct ChangesSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    let task: TaskOverview
    @State private var path: [FileChangeOverview] = []

    var body: some View {
        let t = model.t
        NavigationStack(path: $path) {
            content
                .background(Palette.bg)
                .navigationTitle(t("changes.title"))
                .navigationBarTitleDisplayMode(.inline)
                .toolbar {
                    ToolbarItem(placement: .topBarTrailing) { IconButton(icon: "x", label: t("common.collapse")) { dismiss() } }
                }
                .navigationDestination(for: FileChangeOverview.self) { file in
                    if let changes = model.changes[task.id]?.value { FileDiffView(task: task.id, changes: changes, file: file) }
                }
        }
        .task { await model.loadChanges(task.id) }
        #if DEBUG
        // For screenshots: `-duoloDiff <path>` opens that file's diff once the list is here.
        .onChange(of: model.changes[task.id]?.value) { _, changes in
            if let wanted = DebugLaunch.value("duoloDiff"), path.isEmpty, let file = changes?.files.first(where: { $0.path == wanted }) {
                path = [file]
            }
        }
        #endif
    }

    @ViewBuilder private var content: some View {
        switch model.changes[task.id] {
        case .loaded(let changes)?: list(changes)
        case .failed(let code)?:
            Problem(text: model.t.error(code)) { Task { await model.loadChanges(task.id) } }
        default: Loading()
        }
    }

    private func list(_ changes: ChangesOverview) -> some View {
        let t = model.t
        return List {
            Section {
                if changes.files.isEmpty && changes.more == 0 {
                    Text(t("mobile.changes.none")).font(.app(15)).foregroundStyle(Palette.muted)
                }
                ForEach(changes.files, id: \.self) { file in
                    NavigationLink(value: file) { FileRow(file: file) }
                }
            } header: {
                if !changes.files.isEmpty {
                    let count = changes.files.count + changes.more
                    let summary = [t("changes.files", ["count": "\(count)"]), changes.uncommitted ? t("changes.uncommitted") : nil]
                    Text(summary.compactMap { $0 }.joined(separator: " · ")).font(.app(13, relativeTo: .footnote))
                }
            } footer: {
                if changes.more > 0 { Text(t("changes.more", ["count": "\(changes.more)"])).font(.app(13, relativeTo: .footnote)) }
            }
            .listRowBackground(Palette.bg)
        }
        .listStyle(.plain)
        .refreshable { await model.loadChanges(task.id) }
    }
}

/// A changed file: its name, the folder it's in, how it changed, and the lines added and taken away.
private struct FileRow: View {
    @Environment(AppModel.self) private var model
    let file: FileChangeOverview

    var body: some View {
        let t = model.t
        HStack(alignment: .firstTextBaseline, spacing: 10) {
            VStack(alignment: .leading, spacing: 2) {
                Text(file.name).font(.app(15, .medium)).foregroundStyle(file.kind == "deleted" ? Palette.muted : Palette.text)
                    .strikethrough(file.kind == "deleted").lineLimit(1)
                let under = [
                    file.folder.isEmpty ? nil : file.folder,
                    file.kind == "added" || file.kind == "deleted" ? t("changes.kind.\(file.kind)") : nil,
                    file.oldPath.map { t("changes.renamedFrom", ["path": $0]) },
                ].compactMap { $0 }
                if !under.isEmpty {
                    Text(under.joined(separator: " · ")).font(.app(12, relativeTo: .caption)).foregroundStyle(Palette.muted)
                        .lineLimit(2).truncationMode(.head)
                }
            }
            Spacer(minLength: 8)
            if !file.binary {
                HStack(spacing: 6) {
                    Text("+\(file.insertions)").foregroundStyle(Palette.greenText)
                    Text("−\(file.deletions)").foregroundStyle(Palette.bad)
                }
                .font(.app(13, .medium, relativeTo: .footnote)).monospacedDigit()
            }
        }
        .padding(.vertical, 2)
        .accessibilityElement(children: .combine)
    }
}

/// One file's diff: each hunk under the function it's in, lines numbered old and new, added ones on green and taken
/// away ones on red. Long lines wrap rather than scroll sideways.
struct FileDiffView: View {
    @Environment(AppModel.self) private var model
    let task: Int64
    let changes: ChangesOverview
    let file: FileChangeOverview

    var body: some View {
        Group {
            switch model.diff(task, changes, file) {
            case .loaded(let diff)?: diffBody(diff)
            case .failed(let code)?:
                Problem(text: model.t.error(code)) { Task { await model.loadDiff(task, changes, file) } }
            default: Loading()
            }
        }
        .background(Palette.bg)
        .navigationTitle(file.name)
        .navigationBarTitleDisplayMode(.inline)
        .task { await model.loadDiff(task, changes, file) }
    }

    @ViewBuilder private func diffBody(_ diff: FileDiffOverview) -> some View {
        let t = model.t
        if diff.binary || diff.tooLarge || diff.hunks.isEmpty {
            Problem(text: t(diff.binary ? "changes.binary" : diff.tooLarge ? "changes.tooLarge" : "changes.noContent"))
        } else {
            // Wide enough for the biggest line number on either side.
            let digits = CGFloat(String(diff.hunks.flatMap(\.lines).compactMap { max($0.old ?? 0, $0.new ?? 0) }.max() ?? 0).count)
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 0) {
                    ForEach(Array(diff.hunks.enumerated()), id: \.offset) { _, hunk in
                        Text("@@ −\(hunk.oldStart) +\(hunk.newStart) @@ \(hunk.section)")
                            .font(.code(12)).foregroundStyle(Palette.muted).lineLimit(1)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .padding(.horizontal, 12).padding(.vertical, 6).background(Palette.raised)
                        ForEach(Array(hunk.lines.enumerated()), id: \.offset) { _, line in DiffLineRow(line: line, digits: digits) }
                    }
                    if diff.truncated {
                        Text(t("changes.truncated")).font(.app(13, relativeTo: .footnote)).foregroundStyle(Palette.muted).padding(16)
                    }
                }
            }
        }
    }
}

private struct DiffLineRow: View {
    let line: DiffLineOverview
    let digits: CGFloat

    var body: some View {
        let (sign, tint): (String, Color?) = switch line.kind {
        case "added": ("+", Palette.green)
        case "deleted": ("−", Palette.bad)
        default: (" ", nil)
        }
        HStack(alignment: .top, spacing: 0) {
            number(line.old)
            number(line.new)
            Text(sign).frame(width: 14)
            // Tabs as spaces: a phone's text view jumps far for a tab.
            Text(line.text.replacingOccurrences(of: "\t", with: "    ")).frame(maxWidth: .infinity, alignment: .leading)
        }
        .font(.code(12))
        .foregroundStyle(Palette.text)
        .padding(.vertical, 1).padding(.trailing, 8)
        .background(tint?.opacity(0.14) ?? .clear)
        .accessibilityElement(children: .combine)
    }

    private func number(_ n: Int?) -> some View {
        Text(n.map(String.init) ?? "").foregroundStyle(Palette.dim)
            .frame(width: digits * 7.5 + 10, alignment: .trailing).padding(.trailing, 4)
    }
}

private struct Loading: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        VStack(spacing: 12) {
            ProgressView()
            Text(model.t("changes.loading")).font(.app(14, relativeTo: .subheadline)).foregroundStyle(Palette.muted)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}

/// Why there's nothing to show, with a way to try again when it may work then.
private struct Problem: View {
    @Environment(AppModel.self) private var model
    let text: String
    var retry: (() -> Void)?

    var body: some View {
        VStack(spacing: 12) {
            Text(text).font(.app(15)).foregroundStyle(Palette.muted).multilineTextAlignment(.center)
            if let retry {
                Button(model.t("changes.refresh"), action: retry).font(.app(15, .medium)).foregroundStyle(Palette.greenText).frame(minHeight: 44)
            }
        }
        .padding(24)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}
