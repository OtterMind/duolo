import DuoloKit
import SwiftUI

/// A task's review on a page of its own, like the computer's review panel: the latest round's findings to decide and hand
/// back (or its text, when it has no numbered findings), then the earlier rounds. The chat keeps one line per round, and
/// the mark by its title (`ReviewMark`) opens this page. Android's ReviewPage.kt is the same.
struct ReviewPage: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    let id: Int64
    @State private var reviewAgain = false
    @State private var picks = FindingPicks()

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
            .safeAreaInset(edge: .bottom, spacing: 0) {
                if let row, row.state != .reviewing, let review = row.task.review {
                    SendFindingsBar(task: row.task, review: review, picks: $picks)
                }
            }
            .background(Palette.bg)
            .navigationTitle(t("mobile.review.title"))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) { Button(t("mobile.done")) { dismiss() } }
                if let row, !row.task.inPlace, row.task.reviewingSince == nil, model.overview?.reviewsDisabled != true {
                    ToolbarItem(placement: .cancellationAction) { Button(t(ReviewSheet.title(row.task))) { reviewAgain = true } }
                }
            }
            .sheet(isPresented: $reviewAgain) {
                if let row { ReviewSheet(task: row.task).hostsSelectText().showsProblems().environment(model).presentationDetents([.medium]) }
            }
        }
        .tint(Palette.text)
        // Closed (Done, or swiped away): what waits for a decision has been looked at.
        .onDisappear {
            if let task = model.row(id)?.task { Task { await model.lookedAt(task) } }
        }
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
            if let base = review.staleBase {
                Text(t("review.staleNote", ["base": base])).font(.app(14, relativeTo: .subheadline)).foregroundStyle(Palette.wait)
            }
            if review.findings.isEmpty {
                // A round for another base shows no verdict: it isn't about the current change.
                let stale = review.staleBase != nil
                ReviewLine(
                    reviewer: review.reviewer ?? row.task.reviewer.kind, ok: review.ok || stale, verdict: stale ? "unknown" : review.verdict,
                    issues: review.issues)
                if let output = model.reviewOutput(row.task, review) { reviewText(row, review, output) }
            } else {
                // A new round starts over: what was opened in the last one is folded away.
                FindingsSection(task: row.task, review: review, picks: $picks).id(review.round)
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

/// The task's review next to its title: how it went, as its status icon (one that found issues has their number in it),
/// with how many findings wait for your decision on it; nothing before the first. Opens `ReviewPage`.
struct ReviewMark: View {
    @Environment(AppModel.self) private var model
    let row: TaskRow
    let open: () -> Void

    var body: some View {
        let t = model.t
        let review = row.task.review
        if row.state == .reviewing || review != nil {
            let state: TaskRow.State =
                if row.state == .reviewing { .reviewing } else if let review {
                    review.staleBase != nil
                        ? .reviewed
                        : !review.ok ? .reviewFailed : review.verdict == "issues" ? .issues(review.issues) : review.verdict == "pass" ? .passed : .reviewed
                } else { .reviewed }
            let style = StatusStyle(state, t)
            let waiting = row.state == .reviewing ? 0 : review?.waitingCount ?? 0
            let name = model.overview?.agents.first { $0.kind == review?.reviewer }?.name ?? row.task.reviewer.name
            Button(action: open) {
                StatusBadge(style: style, size: 20)
                    .overlay(alignment: .topTrailing) {
                        if waiting > 0 {
                            Text(waiting > 99 ? "99+" : "\(waiting)").font(.app(10, .semibold, relativeTo: .caption2)).foregroundStyle(Palette.bg)
                                .padding(.horizontal, 4).frame(minWidth: 15, minHeight: 15).background(Palette.wait, in: .capsule)
                                .fixedSize().offset(x: 8, y: -6)
                        }
                    }
                    .frame(width: 44, height: 44).contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(waiting > 0 ? t("mobile.review.entryWaiting", ["n": "\(waiting)"]) : "\(name) · \(style.label)")
            .accessibilityHint(t("mobile.review.title"))
        }
    }
}
