import DuoloKit
import SwiftUI

// 调度 bot（见 docs/mobile.md）：首页置顶的一行、对话里的方案卡片；任务页的审阅逐条问题也在这里。
// 和电脑上的 Sidebar.tsx 的 BotRow、PlanCard.tsx、TaskView.tsx 的 ReviewPanel 一致。

/// 首页置顶的调度 bot：第二行是等你拍板的事和在跑的任务，右边有要你拍板的事时显示个数。
struct BotRowView: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        let t = model.t
        let decide = model.botDecide
        let running = model.rows.filter { $0.state == .writing || $0.state == .reviewing }.count
        let parts = [
            decide > 0 ? t("bot.metaDecide", ["n": "\(decide)"]) : nil,
            running > 0 ? t("bot.metaRunning", ["n": "\(running)"]) : nil,
        ].compactMap { $0 }
        HStack(spacing: 12) {
            Icon("dependabot", size: 16).foregroundStyle(Palette.onGreen)
                .frame(width: 24, height: 24).background(Palette.green, in: .rect(cornerRadius: 7))
            VStack(alignment: .leading, spacing: 3) {
                Text(t("bot.name")).font(.app(16, .semibold)).lineLimit(1)
                Text(parts.isEmpty ? t("bot.metaIdle") : parts.joined(separator: " · "))
                    .font(.app(14, relativeTo: .subheadline)).foregroundStyle(Palette.muted).lineLimit(1)
            }
            Spacer(minLength: 8)
            if decide > 0 {
                Text("\(decide)").font(.app(12, .semibold)).foregroundStyle(Palette.onGreen)
                    .padding(.horizontal, 6).frame(minWidth: 20, minHeight: 20).background(Palette.green, in: .capsule)
            }
        }
        .padding(.vertical, 12)
        .overlay(alignment: .bottom) { Palette.line.frame(height: 1) }
        .padding(.horizontal, 16)
        .contentShape(Rectangle())
        .accessibilityElement(children: .combine)
    }
}

/// bot 拆出来的方案：几个任务、谁写谁审、接口约定和冲突；等你批准或取消。
struct PlanCardView: View {
    @Environment(AppModel.self) private var model
    let plan: PlanOverview
    /// 打开建好的任务。
    var open: (Int64) -> Void

    var body: some View {
        let t = model.t
        let proposed = plan.status == "proposed"
        VStack(alignment: .leading, spacing: 0) {
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                VStack(alignment: .leading, spacing: 2) {
                    Text(t("plan.title", ["title": plan.title])).font(.app(16, .semibold))
                    Text(t("plan.count", ["n": "\(plan.items.count)"])).font(.app(13, relativeTo: .footnote)).foregroundStyle(Palette.muted)
                }
                Spacer(minLength: 8)
                Text(t(proposed ? "plan.statusProposed" : plan.status == "approved" ? "plan.statusApproved" : "plan.statusDiscarded"))
                    .font(.app(12, .medium)).foregroundStyle(proposed ? Palette.greenText : Palette.muted)
                    .padding(.horizontal, 8).padding(.vertical, 2)
                    .background(proposed ? Palette.greenSoft : Palette.button, in: .capsule)
            }
            .padding(14)
            ForEach(Array(plan.items.enumerated()), id: \.offset) { i, item in
                Palette.line.frame(height: 1)
                HStack(alignment: .top, spacing: 10) {
                    Text("\(i + 1)").font(.app(13)).foregroundStyle(Palette.muted)
                    VStack(alignment: .leading, spacing: 4) {
                        HStack(spacing: 6) {
                            Text(item.title).font(.app(15, .medium)).lineLimit(2)
                            if let created = item.created {
                                Button("#\(created)") { open(created) }.font(.app(14, .medium)).foregroundStyle(Palette.greenText)
                            }
                        }
                        Text(item.task.map { t("plan.continues", ["id": "\($0)"]) } ?? item.project ?? "")
                            .font(.app(13, relativeTo: .footnote)).foregroundStyle(Palette.muted)
                        HStack(spacing: 10) {
                            HStack(spacing: 4) { AgentMark(agent: item.writer, size: 12); Text(item.writer.name) }
                            if item.review {
                                HStack(spacing: 4) { AgentMark(agent: item.reviewer, size: 12); Text(item.reviewer.name) }
                            } else {
                                Text(t("plan.noReview")).foregroundStyle(Palette.muted)
                            }
                        }
                        .font(.app(13, relativeTo: .footnote))
                        if !item.files.isEmpty {
                            Text(item.files.joined(separator: " · ")).font(.system(size: 12, design: .monospaced))
                                .foregroundStyle(Palette.muted).lineLimit(2)
                        }
                    }
                    Spacer(minLength: 0)
                }
                .padding(14)
            }
            if let agreement = plan.agreement {
                note(icon: "link", title: t("plan.agreement"), text: agreement, warn: false)
            }
            ForEach(plan.conflicts, id: \.self) { note(icon: "git-merge", title: t("plan.conflict"), text: $0, warn: true) }
            if proposed {
                Palette.line.frame(height: 1)
                HStack(spacing: 10) {
                    Button(t("plan.discard")) { Task { await model.submit(.discardPlan(plan: plan.id)) } }
                        .buttonStyle(SecondaryButtonStyle())
                    Button(t("plan.approve")) { Task { await model.submit(.approvePlan(plan: plan.id)) } }
                        .buttonStyle(PrimaryButtonStyle())
                }
                .padding(14)
            }
        }
        .background(Palette.raised, in: .rect(cornerRadius: 14))
        .opacity(plan.status == "discarded" ? 0.55 : 1)
    }

    private func note(icon: String, title: String, text: String, warn: Bool) -> some View {
        VStack(spacing: 0) {
            Palette.line.frame(height: 1)
            HStack(alignment: .top, spacing: 6) {
                Icon(icon, size: 14).foregroundStyle(warn ? Palette.wait : Palette.muted).padding(.top, 2)
                (Text(title + "  ").font(.app(14, .medium)).foregroundColor(warn ? Palette.wait : Palette.text)
                    + Text(text).font(.app(14)).foregroundColor(Palette.muted))
                Spacer(minLength: 0)
            }
            .padding(14)
        }
    }
}

/// 最近一次审阅的逐条问题：写代码的 Agent 的回应；它说不改的由你定；还没处理的交回去。
struct FindingsSection: View {
    @Environment(AppModel.self) private var model
    let task: TaskOverview
    let review: ReviewOverview

    var body: some View {
        let t = model.t
        // 你说还是要改的那条电脑已经交回去了，不再发。
        let todo = review.findings.filter { $0.open && $0.fixed == nil && $0.decision != "must_fix" }
        VStack(alignment: .leading, spacing: 12) {
            Palette.line.frame(height: 1)
            HStack(spacing: 8) {
                AgentMark(agent: reviewer, size: 16)
                Text(t("mobile.review.by", ["agent": reviewer.name])).font(.app(16, .semibold))
                Text(t("review.round", ["n": "\(review.round)"])).font(.app(14)).foregroundStyle(Palette.muted)
            }
            if let reason = review.reason { Text(t("review.reason", ["reason": reason])).font(.app(14)).foregroundStyle(Palette.muted) }
            ForEach(review.findings) { finding in
                FindingRow(finding: finding) { decision in
                    Task { await model.submit(.decideFinding(task: task.id, item: finding.id, decision: decision)) }
                }
            }
            if !todo.isEmpty {
                Button(t("review.sendItems", ["n": "\(todo.count)", "agent": task.writer.name])) {
                    let lines = todo.map { f in "\(f.id). [\(f.severity)] \(f.location.map { "\($0) — " } ?? "")\(f.text)" }
                    let text = t("review.handoffItems", ["agent": reviewer.name]) + "\n\n" + lines.joined(separator: "\n")
                    Task { await model.submit(.sendMessage(task: task.id, text: text)) }
                }
                .buttonStyle(PrimaryButtonStyle())
                .disabled(!model.pending(for: task.id).isEmpty)
            }
        }
        .padding(.top, 6)
    }

    private var reviewer: AgentOption {
        review.reviewer.flatMap { kind in model.overview?.agents.first { $0.kind == kind } } ?? task.reviewer
    }
}

struct FindingRow: View {
    @Environment(AppModel.self) private var model
    let finding: FindingOverview
    var decide: (String) -> Void

    var body: some View {
        let t = model.t
        let f = finding
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 6) {
                Text("\(f.id)").font(.app(13)).foregroundStyle(Palette.muted)
                Text(t(f.severity == "critical" ? "review.severity.critical" : f.severity == "style" ? "review.severity.style" : "review.severity.suggestion"))
                    .font(.app(12, .medium)).foregroundStyle(severityColor)
                    .padding(.horizontal, 6).padding(.vertical, 1).background(severityColor.opacity(0.14), in: .rect(cornerRadius: 4))
                if let location = f.location {
                    Text(location).font(.system(size: 12, design: .monospaced)).foregroundStyle(Palette.muted).lineLimit(1)
                }
            }
            Text(f.text).font(.app(15))
            if let fixed = f.fixed {
                HStack(alignment: .top, spacing: 5) {
                    Icon(fixed ? "check" : "skip", size: 14).foregroundStyle(fixed ? StateFill.pass : Palette.wait).padding(.top, 2)
                    (Text(t(fixed ? "review.replyFixed" : "review.replyDeclined")).font(.app(14, .medium))
                        .foregroundColor(fixed ? StateFill.pass : Palette.wait)
                        + Text(f.note.isEmpty ? "" : " · \(f.note)").font(.app(14)).foregroundColor(Palette.muted))
                }
            }
            if f.decision == "accepted" { Text(t("review.accepted")).font(.app(13)).foregroundStyle(Palette.muted) }
            if f.decision == "must_fix" && f.fixed == nil { Text(t("review.sentBack")).font(.app(13)).foregroundStyle(Palette.muted) }
            if f.awaitsYou {
                HStack(spacing: 10) {
                    Button(t("review.accept")) { decide("accepted") }.buttonStyle(SecondaryButtonStyle())
                    Button(t("review.insist")) { decide("must_fix") }.buttonStyle(SecondaryButtonStyle())
                }
            }
        }
        .padding(12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Palette.raised, in: .rect(cornerRadius: 12))
        .opacity(f.open ? 1 : 0.6)
    }

    private var severityColor: Color {
        switch finding.severity {
        case "critical": Palette.bad
        case "style": Palette.gray
        default: Palette.wait
        }
    }
}
