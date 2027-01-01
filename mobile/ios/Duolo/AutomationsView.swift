import DuoloKit
import SwiftUI

/// Failures in a row that pause a scheduled task; keep aligned with crates/duolo-engine/src/automation.rs `FAILURES_TO_PAUSE`.
private let failuresToPause = 3

extension Schedule {
    /// "Weekdays at 09:00" in the app's language, as on the desktop; a cron that isn't one of the usual ones as it is.
    func text(_ t: Localizer) -> String {
        func clock(_ hour: Int, _ minute: Int) -> String {
            let date = Calendar.current.date(from: DateComponents(year: 2000, month: 1, day: 1, hour: hour, minute: minute)) ?? .now
            return date.formatted(.dateTime.hour(.twoDigits(amPM: .abbreviated)).minute(.twoDigits).locale(t.locale))
        }
        switch self {
        case .daily(let hour, let minute): return t("schedule.dailyAt", ["time": clock(hour, minute)])
        case .weekdays(let hour, let minute): return t("schedule.weekdaysAt", ["time": clock(hour, minute)])
        case .weekly(let day, let hour, let minute):
            var calendar = Calendar(identifier: .gregorian)
            calendar.locale = t.locale
            return t("schedule.weeklyAt", ["day": calendar.weekdaySymbols[day], "time": clock(hour, minute)])
        case .hourly(let minute): return t("schedule.hourlyAt", ["minute": String(format: "%02d", minute)])
        case .custom(let cron): return cron
        }
    }
}

extension AutomationRunOverview {
    /// What this run came to: its result, or why it didn't run.
    func label(_ t: Localizer) -> String {
        switch status {
        case "ok", "attention", "failed", "waiting", "stopped": t("automation.result.\(status)")
        case "skipped": t("automation.skip.\(reason ?? "missed")")
        case "error": t("automation.runFailedUnknown")
        default: t("automation.result.running")
        }
    }

    var color: Color {
        switch kind {
        case .ok: Palette.greenText
        case .attention: Palette.wait
        case .failed: Palette.bad
        case .running: Palette.write
        case .stopped, .skipped: Palette.muted
        }
    }
}

extension StatusStyle {
    /// A run's icon, or an automation's: paused (`kind` nil), never ran, or what its latest run came to.
    init(run kind: RunKind?, paused: Bool = false, label: String) {
        self.label = label
        count = nil
        exclaim = kind == .attention && !paused
        active = kind == .running && !paused
        switch (paused, kind) {
        case (true, _): (icon, fill, color) = ("skip", StateFill.gray, Palette.gray)
        case (_, .ok): (icon, fill, color) = ("check-circle-fill", StateFill.pass, Palette.greenText)
        case (_, .attention): (icon, fill, color) = (nil, StateFill.wait, Palette.wait)
        case (_, .failed): (icon, fill, color) = ("x-circle-fill", StateFill.bad, Palette.bad)
        case (_, .running): (icon, fill, color) = (nil, StateFill.write, Palette.write)
        case (_, .stopped): (icon, fill, color) = ("skip", StateFill.gray, Palette.gray)
        case (_, .skipped): (icon, fill, color) = ("skip", StateFill.faint, Palette.gray)
        case (_, nil): (icon, fill, color) = ("issue-draft", StateFill.faint, Palette.gray)
        }
    }
}

extension AutomationOverview {
    /// Its icon: paused, paused after failing, or what its latest run that ran came to.
    func style(_ t: Localizer) -> StatusStyle {
        if !enabled && autoPaused { return StatusStyle(run: .failed, label: t("automation.autoPaused", ["count": "\(failuresToPause)"])) }
        if !enabled { return StatusStyle(run: nil, paused: true, label: t("automation.paused")) }
        guard let latest = latestRun else { return StatusStyle(run: nil, label: t("automation.noRuns")) }
        return StatusStyle(run: latest.kind, label: latest.label(t))
    }

    /// When it runs, and when next or why it doesn't: "Weekdays at 09:00 · Next: Thu, Dec 17 09:00".
    @MainActor func when(_ model: AppModel) -> String {
        let t = model.t
        let schedule = Schedule(cron: cron).text(t)
        let next = !enabled
            ? (autoPaused ? t("automation.autoPaused", ["count": "\(failuresToPause)"]) : t("automation.paused"))
            : nextRunAt.map { t("automation.next", ["when": model.when($0)]) } ?? t("automation.never")
        return "\(schedule) · \(next)"
    }

    /// Where its runs go: a task it continues, or a new task each time in a project.
    func place(_ t: Localizer) -> String {
        if let task { return t("plan.continues", ["id": "\(task)"]) }
        guard let project else { return t("automation.noProject") }
        return t("automation.everyNewTask", ["project": project])
    }
}

/// The scheduled tasks tab of the home screen (`HomeView`): each one's state only; tapping one opens its page.
/// New ones and changes go through Duolo Bot (it proposes a plan you approve), so there is no form here.
struct AutomationsView: View {
    enum Show: Hashable { case all, look, paused }

    @Environment(AppModel.self) private var model
    /// Opens a scheduled task's page.
    var detail: (Int64) -> Void
    @State private var show = Show.all

    var body: some View {
        let t = model.t
        let all = model.overview?.automations ?? []
        let shown =
            switch show {
            case .all: all
            case .look: all.filter(\.needsLook)
            case .paused: all.filter { !$0.enabled }
            }
        VStack(spacing: 0) {
            PageTitle(t("automation.title"))
            if !all.isEmpty {
                Picker(t("automation.title"), selection: $show) {
                    Text(t("automation.all")).tag(Show.all)
                    Text(t("automation.filterLook")).tag(Show.look)
                    Text(t("automation.paused")).tag(Show.paused)
                }
                .pickerStyle(.segmented)
                .padding(.horizontal, 16).padding(.bottom, 8)
                .readable()
            }
            // List provides native left/right swipe actions (pause/resume and run now) while keeping the grouped card look.
            List {
                if all.isEmpty {
                    Text(t("automation.empty")).font(.app(15)).foregroundStyle(Palette.text)
                        .listRowBackground(Color.clear).listRowSeparator(.hidden)
                } else if shown.isEmpty {
                    Text(t("automation.noneShown")).font(.app(15)).foregroundStyle(Palette.muted)
                        .listRowBackground(Color.clear).listRowSeparator(.hidden)
                } else {
                    Section {
                        ForEach(shown) { a in
                            row(a)
                                .listRowInsets(EdgeInsets())
                                .listRowBackground(Palette.raised)
                                .listRowSeparatorTint(Palette.line)
                                .swipeActions(edge: .trailing, allowsFullSwipe: false) {
                                    Button(t(a.enabled ? "automation.pause" : "automation.resume")) {
                                        Task { await model.submit(.setAutomationEnabled(automation: a.id, enabled: !a.enabled)) }
                                    }
                                    .tint(a.enabled ? Palette.wait : Palette.green)
                                }
                                .swipeActions(edge: .leading, allowsFullSwipe: false) {
                                    Button(t("automation.runNow")) {
                                        Task { await model.submit(.runAutomation(automation: a.id)) }
                                    }
                                    .tint(Palette.write)
                                }
                        }
                    } footer: {
                        Text(t("mobile.automation.askBot")).font(.app(14, relativeTo: .subheadline)).foregroundStyle(Palette.muted)
                            .padding(.top, 8)
                    }
                }
                if all.isEmpty || shown.isEmpty {
                    Text(t("mobile.automation.askBot")).font(.app(14, relativeTo: .subheadline)).foregroundStyle(Palette.muted)
                        .listRowBackground(Color.clear).listRowSeparator(.hidden)
                }
            }
            .listStyle(.insetGrouped)
            .scrollContentBackground(.hidden)
            .contentMargins(.top, 8, for: .scrollContent)
            .readableRows()
        }
        .background(Palette.bg)
    }

    private func row(_ a: AutomationOverview) -> some View {
        let t = model.t
        return Button { detail(a.id) } label: {
            HStack(spacing: 12) {
                StatusBadge(style: a.style(t), size: 22)
                VStack(alignment: .leading, spacing: 3) {
                    Text(a.name).font(.app(16, .semibold)).foregroundStyle(a.enabled ? Palette.text : Palette.muted).lineLimit(1)
                    Text(a.when(model)).font(.app(13, relativeTo: .footnote))
                        .foregroundStyle(!a.enabled && a.autoPaused ? Palette.bad : Palette.muted).lineLimit(2)
                    if !a.runs.isEmpty { RunDots(runs: Array(a.runs.prefix(5))).padding(.top, 2) }
                }
                Spacer(minLength: 4)
                Icon("chevron-right", size: 13).foregroundStyle(Palette.dim)
            }
            .padding(.horizontal, 14).padding(.vertical, 12)
            .frame(maxWidth: .infinity, alignment: .leading).contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityElement(children: .combine)
        .accessibilityValue(a.style(t).label)
    }
}

/// The last few runs as dots, oldest on the left: what each came to, a ring for a skipped one.
private struct RunDots: View {
    let runs: [AutomationRunOverview]

    var body: some View {
        HStack(spacing: 4) {
            ForEach(Array(runs.reversed().enumerated()), id: \.offset) { _, run in
                if run.kind == .skipped {
                    Circle().strokeBorder(StateFill.faint, lineWidth: 1.5).frame(width: 7, height: 7)
                } else {
                    Circle().fill(run.color).frame(width: 7, height: 7)
                }
            }
        }
        .accessibilityHidden(true)
    }
}

/// One scheduled task: where and when it runs, run now, pause, and its runs by day; a run opens in a sheet.
struct AutomationDetailView: View {
    /// A run picked to read in full.
    private struct Picked: Identifiable {
        let id = UUID()
        let run: AutomationRunOverview
    }

    let id: Int64
    /// Opens a task the scheduled task made.
    var open: (Int64) -> Void
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var picked: Picked?

    var body: some View {
        let t = model.t
        if let a = model.overview?.automations.first(where: { $0.id == id }) {
            VStack(spacing: 0) {
                HStack(spacing: 4) {
                    IconButton(icon: "chevron-left", label: t("mobile.back")) { dismiss() }
                    Spacer()
                }
                .padding(.horizontal, 4)
                .clearsWindowControls()
                ScrollView {
                    VStack(alignment: .leading, spacing: 18) {
                        head(a)
                        Button(t("automation.runNow")) { Task { await model.submit(.runAutomation(automation: a.id)) } }
                            .buttonStyle(PrimaryButtonStyle(small: true))
                        history(a)
                        VStack(alignment: .leading, spacing: 6) {
                            Text(t("automation.prompt")).font(.app(13, .medium)).foregroundStyle(Palette.dim)
                            Text(a.prompt).font(.app(15)).foregroundStyle(Palette.text).textSelection(.enabled)
                                .padding(14).frame(maxWidth: .infinity, alignment: .leading)
                                .background(Palette.raised, in: .rect(cornerRadius: 16))
                        }
                        Text(t("mobile.automation.askBot")).font(.app(14, relativeTo: .subheadline)).foregroundStyle(Palette.muted)
                    }
                    .padding(.horizontal, 16).padding(.bottom, 24)
                    .readable()
                }
            }
            .background(Palette.bg)
            .toolbar(.hidden, for: .navigationBar)
            .enablesInteractivePop()
            .sheet(item: $picked) { pick in
                // As the computer has it now, so a run that finishes while open shows its result.
                RunSheet(run: a.runs.first { $0.at == pick.run.at } ?? pick.run, name: a.name) { task in
                    picked = nil
                    open(task)
                }
                .environment(model)
            }
        } else if model.overview != nil {
            // Deleted on the computer while open.
            Color.clear.onAppear { dismiss() }
        } else {
            // No overview for now: stays open, as on Android, and shows it again once one comes.
            Palette.bg
        }
    }

    private func head(_ a: AutomationOverview) -> some View {
        let t = model.t
        return HStack(alignment: .top, spacing: 12) {
            VStack(alignment: .leading, spacing: 4) {
                HStack(spacing: 8) {
                    StatusBadge(style: a.style(t), size: 20)
                    Text(a.name).font(.app(24, .bold)).foregroundStyle(Palette.text).lineLimit(2)
                        .accessibilityAddTraits(.isHeader)
                }
                Text(a.when(model)).font(.app(14)).foregroundStyle(!a.enabled && a.autoPaused ? Palette.bad : Palette.text)
                Text(a.place(t)).font(.app(13)).foregroundStyle(Palette.muted)
            }
            Spacer(minLength: 8)
            Toggle(t(a.enabled ? "automation.pause" : "automation.resume"), isOn: Binding(
                get: { a.enabled },
                set: { on in Task { await model.submit(.setAutomationEnabled(automation: a.id, enabled: on)) } }
            ))
            .labelsHidden().tint(Palette.green)
        }
    }

    @ViewBuilder private func history(_ a: AutomationOverview) -> some View {
        let t = model.t
        VStack(alignment: .leading, spacing: 8) {
            Text(t("automation.history")).font(.app(20, .bold)).foregroundStyle(Palette.text).accessibilityAddTraits(.isHeader)
            if a.runs.isEmpty {
                Text(t("automation.noRuns")).font(.app(15)).foregroundStyle(Palette.muted)
            } else {
                Text(t("automation.runStats", ["count": "\(a.runs.count)", "stats": stats(a.runs)]))
                    .font(.app(13, relativeTo: .footnote)).foregroundStyle(Palette.muted)
            }
            ForEach(RunHistory.byDay(a.runs), id: \.day) { day in
                VStack(alignment: .leading, spacing: 6) {
                    Text(dayLabel(day.day)).font(.app(13, .medium)).foregroundStyle(Palette.dim).padding(.leading, 4).padding(.top, 6)
                    VStack(spacing: 0) {
                        ForEach(Array(day.runs.enumerated()), id: \.offset) { i, run in
                            if i > 0 { Palette.line.frame(height: 1).padding(.leading, 14) }
                            runRow(run)
                        }
                    }
                    .background(Palette.raised, in: .rect(cornerRadius: 16))
                }
            }
        }
    }

    /// "2 all good · 1 needs a look", the kinds there were.
    private func stats(_ runs: [AutomationRunOverview]) -> String {
        let t = model.t
        let keys: [(RunKind, String)] = [
            (.ok, "automation.count.ok"), (.attention, "automation.count.attention"), (.failed, "automation.count.failed"),
            (.running, "automation.count.running"), (.stopped, "automation.count.stopped"), (.skipped, "automation.count.skipped"),
        ]
        return keys.compactMap { kind, key in
            let n = runs.filter { $0.kind == kind }.count
            return n > 0 ? t(key, ["count": "\(n)"]) : nil
        }
        .joined(separator: " · ")
    }

    private func dayLabel(_ day: Date) -> String {
        let t = model.t
        if Calendar.current.isDateInToday(day) { return t("automation.today") }
        if Calendar.current.isDateInYesterday(day) { return t("automation.yesterday") }
        return day.formatted(.dateTime.month(.abbreviated).day().weekday(.abbreviated).locale(t.locale))
    }

    private func runRow(_ run: AutomationRunOverview) -> some View {
        let t = model.t
        let task = run.task.flatMap { id in model.overview?.tasks.first { $0.id == id } }
        let skipped = run.kind == .skipped
        let line = skipped ? run.label(t) : !run.summary.isEmpty ? run.summary : task?.title ?? ""
        let opens = !skipped && (task != nil || !run.summary.isEmpty)
        return Button { picked = Picked(run: run) } label: {
            HStack(alignment: .top, spacing: 10) {
                VStack(alignment: .leading, spacing: 4) {
                    HStack(spacing: 8) {
                        Text(Date(timeIntervalSince1970: Double(run.at) / 1000).formatted(.dateTime.hour().minute().locale(t.locale)))
                            .font(.app(14, relativeTo: .subheadline)).foregroundStyle(Palette.muted).monospacedDigit()
                        if !skipped {
                            Text(run.label(t)).font(.app(12, .medium)).foregroundStyle(run.color)
                                .padding(.horizontal, 7).padding(.vertical, 1).background(run.color.opacity(0.12), in: .capsule)
                        }
                    }
                    if !line.isEmpty {
                        Text(line).font(.app(15)).foregroundStyle(skipped ? Palette.muted : Palette.text).lineLimit(2)
                            .multilineTextAlignment(.leading)
                    }
                }
                Spacer(minLength: 4)
                if opens { Icon("chevron-right", size: 13).foregroundStyle(Palette.dim).padding(.top, 3) }
            }
            .padding(.horizontal, 14).padding(.vertical, 11).frame(maxWidth: .infinity, alignment: .leading).contentShape(Rectangle())
        }
        // Nothing to read isn't `disabled` (greyed out, it would look stale): a tap just does nothing.
        .buttonStyle(.plain).allowsHitTesting(opens)
    }
}

/// One run read in full: what it came to, its whole summary, and its task to open.
private struct RunSheet: View {
    let run: AutomationRunOverview
    /// The scheduled task's name.
    let name: String
    var open: (Int64) -> Void
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        let t = model.t
        let task = run.task.flatMap { id in model.overview?.tasks.first { $0.id == id } }
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 16) {
                    HStack(spacing: 8) {
                        StatusBadge(style: StatusStyle(run: run.kind, label: run.label(t)), size: 20)
                        Text(run.label(t)).font(.app(17, .semibold)).foregroundStyle(run.color)
                    }
                    Text("\(name) · \(model.when(run.at))").font(.app(14)).foregroundStyle(Palette.muted)
                    if !run.summary.isEmpty {
                        Text(run.summary).font(.app(16)).foregroundStyle(Palette.text).textSelection(.enabled)
                    }
                }
                .padding(16).frame(maxWidth: .infinity, alignment: .leading)
            }
            .safeAreaInset(edge: .bottom) {
                if let task {
                    Button(t("automation.openTask", ["task": task.title])) { open(task.id) }
                        .buttonStyle(PrimaryButtonStyle()).padding(16)
                }
            }
            .background(Palette.bg)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .topBarTrailing) { IconButton(icon: "x", label: t("common.collapse")) { dismiss() } }
            }
        }
        .presentationDetents([.medium, .large])
    }
}
