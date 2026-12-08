import DuoloKit
import SwiftUI

/// A task's review on a page of its own, like the computer's review panel: the latest round's findings to decide and hand
/// back (or its text, when it has no numbered findings), then the earlier rounds. The chat keeps one line per round, and
/// the line above the input (`ReviewEntry`) opens this page. Android's ReviewPage.kt is the same.
struct ReviewPage: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    let id: Int64
    @State private var reviewAgain = false

    var body: some View {
        let t = model.t
        let row = model.row(id)
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    if let row { content(row) }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.horizontal, 20).padding(.vertical, 12)
            }
            .background(Palette.bg)
            .navigationTitle(t("mobile.review.title"))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) { Button(t("mobile.done")) { dismiss() } }
                if let row, row.state != .reviewing, model.overview?.reviewsDisabled != true {
                    ToolbarItem(placement: .cancellationAction) { Button(t(ReviewSheet.title(row.task))) { reviewAgain = true } }
                }
            }
            .sheet(isPresented: $reviewAgain) {
                if let row { ReviewSheet(task: row.task).showsProblems().environment(model).presentationDetents([.medium]) }
            }
        }
        .tint(Palette.text)
    }

    @ViewBuilder private func content(_ row: TaskRow) -> some View {
        let t = model.t
        if row.state == .reviewing {
            HStack(spacing: 8) {
                StatusBadge(style: StatusStyle(.reviewing, t), size: 16)
                Text("\(t("state.reviewing")) · \(row.task.reviewer.name)")
            }
            .font(.app(14, .medium, relativeTo: .subheadline)).foregroundStyle(Palette.muted)
        } else if let review = row.task.review {
            if review.findings.isEmpty {
                ReviewLine(reviewer: review.reviewer ?? row.task.reviewer.kind, ok: review.ok, verdict: review.verdict, issues: review.issues)
                if let output = model.opened?.review { reviewText(row, review, output) }
            } else {
                FindingsSection(task: row.task, review: review)
            }
        } else {
            Text(t("mobile.review.none")).font(.app(15)).foregroundStyle(Palette.muted)
        }
        // FindingsSection shows the earlier rounds itself; otherwise they're here, also after a recheck that passed.
        if row.state != .reviewing, let review = row.task.review, review.findings.isEmpty, !review.earlier.isEmpty,
            model.availability(Feature.reviewRounds, task: row.task).isAvailable
        {
            EarlierRounds(task: row.task, rounds: review.earlier).padding(.top, 6)
        }
    }

    /// The latest review's text when it has no numbered findings; when it found problems, handing it back to the writer.
    @ViewBuilder private func reviewText(_ row: TaskRow, _ review: ReviewOverview, _ output: String) -> some View {
        let t = model.t
        MarkdownText(ReviewText.body(output))
        if case .issues = row.state {
            Button(t("review.sendToWriter", ["agent": row.task.writer.name])) {
                Task { await model.sendFindings(row.task, review: review, items: nil) }
            }
            .buttonStyle(PrimaryButtonStyle())
            .disabled(!model.pending(for: row.id).isEmpty)
        }
    }
}

/// The line above a task's input when it has a review: how it went, or how many findings wait for you; opens `ReviewPage`.
struct ReviewEntry: View {
    @Environment(AppModel.self) private var model
    let task: TaskOverview
    let review: ReviewOverview
    let open: () -> Void

    var body: some View {
        let t = model.t
        let state: TaskRow.State = !review.ok ? .reviewFailed : review.verdict == "issues" ? .issues(review.issues) : review.verdict == "pass" ? .passed : .reviewed
        let style = StatusStyle(state, t)
        let waiting = review.findings.filter(\.awaitsYou).count
        let name = model.overview?.agents.first { $0.kind == review.reviewer }?.name ?? task.reviewer.name
        Button(action: open) {
            HStack(spacing: 8) {
                StatusBadge(style: style, size: 18).accessibilityHidden(true)
                Text(waiting > 0 ? t("mobile.review.entryWaiting", ["n": "\(waiting)"]) : "\(name) · \(style.label)")
                    .font(.app(14, .medium)).foregroundStyle(Palette.text).lineLimit(1)
                Icon("chevron-right", size: 12).foregroundStyle(Palette.muted)
            }
            .padding(.leading, 8).padding(.trailing, 12).frame(minHeight: 40)
            .background(Palette.bg, in: .capsule)
            .overlay(Capsule().stroke(Palette.line))
        }
        .buttonStyle(.plain)
        .frame(maxWidth: .infinity)
        .accessibilityHint(t("mobile.review.title"))
    }
}
