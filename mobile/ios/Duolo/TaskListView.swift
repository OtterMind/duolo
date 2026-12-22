import DuoloKit
import SwiftUI

/// The task list: every project's tasks by default, grouped into needs you, in progress and done; the title picks one
/// project. It is the Tasks tab of the home screen (`HomeView`). Swipe a row left to close the task, right to answer it when
/// it waits for your choice.
struct TaskListView: View {
    /// 右滑要回答的任务。
    struct Answering: Identifiable {
        let id: Int64
    }

    @Environment(AppModel.self) private var model
    let open: (Int64) -> Void
    let newTask: () -> Void
    /// Scrolling down hides the home screen's tab bar.
    var barHidden: Binding<Bool> = .constant(false)
    @State private var searching = false
    @State private var query = ""
    @State private var answering: Answering?
    /// 左滑要关闭的任务，确认后关闭。
    @State private var closing: TaskOverview?
    @State private var addingProject = false
    /// The folder of a project being added from the title's menu: shown once it is in.
    @State private var awaiting: String?
    @FocusState private var searchFocused: Bool

    private var all: [TaskRow] { model.rows(in: model.currentProject?.id) }

    private var visible: [TaskRow] {
        let q = query.trimmingCharacters(in: .whitespaces)
        guard !q.isEmpty else { return all }
        return all.filter { row in
            model.title(row.task).localizedCaseInsensitiveContains(q) || row.detail.localizedCaseInsensitiveContains(q)
                || row.task.branch.localizedCaseInsensitiveContains(q) || (model.project(row.task.project)?.name.localizedCaseInsensitiveContains(q) ?? false)
        }
    }

    /// 分好组的任务：组的顺序和组内顺序都是 `TaskRow.rows` 排好的。
    private var sections: [(group: TaskRow.Group, rows: [TaskRow])] {
        TaskRow.Group.allCases.compactMap { group in
            let rows = visible.filter { $0.group == group }
            return rows.isEmpty ? nil : (group, rows)
        }
    }

    var body: some View {
        let t = model.t
        VStack(spacing: 0) {
            if searching { searchBar } else { header }
            if let adding = model.overview?.adding, !adding.isEmpty {
                VStack(alignment: .leading, spacing: 4) { ForEach(adding) { AddingRow(adding: $0) } }
                    .frame(maxWidth: .infinity, alignment: .leading).padding(.horizontal, 20).padding(.bottom, 8)
            }
            LinkNotice()
            list
        }
        .background(Palette.bg)
        .toolbar(.hidden, for: .navigationBar)
        .sheet(item: $answering) { AnswerSheet(id: $0.id).showsProblems().environment(model) }
        .sheet(isPresented: $addingProject) {
            AddProjectSheet { folder in awaiting = folder }.showsProblems().environment(model).presentationDetents([.large])
        }
        // A project added from the menu: its tasks are shown once the computer has it, which may be before the sheet
        // says what it waits for.
        .onChange(of: model.projects.map(\.id)) { showAdded() }
        .onChange(of: awaiting) { showAdded() }
        // `presenting`: the alert clears `closing` before its button runs, so the button must not read it.
        .alert(
            t("confirm.closeTitle", ["title": closing.map { model.title($0) } ?? ""]),
            isPresented: Binding(get: { closing != nil }, set: { if !$0 { closing = nil } }), presenting: closing
        ) { task in
            Button(t("confirm.closeAction"), role: .destructive) {
                Task { await model.submit(.closeTask(task: task.id)) }
            }
            Button(t("common.cancel"), role: .cancel) {}
        } message: { task in
            Text(t("confirm.closeBody", ["branch": task.branch]))
        }
    }

    private var header: some View {
        let t = model.t
        return HStack(spacing: 0) {
            projectPicker.padding(.leading, 10)
            Spacer(minLength: 8)
            IconButton(icon: "search", label: t("sidebar.search")) {
                searching = true
                searchFocused = true
            }
            IconButton(icon: "plus", label: t("sidebar.newTask"), action: newTask)
                .disabled(model.defaultProject == nil)
        }
        .foregroundStyle(Palette.text)
        .padding(.horizontal, 6).padding(.top, 4)
    }

    /// 标题：全部或正在看的项目，有好几个项目时点了下拉选（和电脑侧边栏同样的顺序）；有任务在等你的项目下面写一行"等你"。
    @ViewBuilder private var projectPicker: some View {
        let t = model.t
        let title = Text(model.currentProject.map(model.label) ?? t("mobile.filter.all")).font(.app(17, .semibold)).lineLimit(1)
        // Always a menu: adding a project is in it too.
        if model.overview != nil {
            Menu {
                let adds = model.availability(Feature.createProject)
                Button { addingProject = true } label: {
                    Text(t("addProject.title"))
                    // Greyed out with why, not hidden: else it looks like there is no way to add one.
                    if let why = adds.explanation(t) { Text(why) }
                    Image(systemName: "plus")
                }
                .disabled(!adds.isAvailable)
                Divider()
                pick(t("mobile.filter.all"), selected: model.currentProject == nil, waiting: false) { model.choose(project: nil) }
                ForEach(model.projects) { project in
                    let waiting = model.rows(in: project.id).contains { $0.group == .attention }
                    pick(model.label(project), selected: model.currentProject?.id == project.id, waiting: waiting) { model.choose(project: project.id) }
                }
            } label: {
                HStack(spacing: 6) {
                    title
                    Icon("chevron-down", size: 14).foregroundStyle(Palette.muted)
                }
                .frame(minHeight: 44).contentShape(Rectangle())
            }
        } else {
            title
        }
    }

    private func showAdded() {
        guard let folder = awaiting, let added = model.projects.first(where: { $0.name == folder && $0.host == nil }) else { return }
        model.choose(project: added.id)
        awaiting = nil
    }

    private func pick(_ name: String, selected: Bool, waiting: Bool, action: @escaping () -> Void) -> some View {
        // 系统菜单：第一个 Text 是名字，第二个是下面一行小字，图片放在右边。
        Button(action: action) {
            Text(name)
            if waiting { Text(model.t("mobile.filter.attention")) }
            if selected { Image(systemName: "checkmark") }
        }
    }

    private var searchBar: some View {
        let t = model.t
        return HStack(spacing: 8) {
            HStack(spacing: 8) {
                Icon("search", size: 16).foregroundStyle(Palette.muted)
                TextField(t("sidebar.search"), text: $query).focused($searchFocused).submitLabel(.search).autocorrectionDisabled()
            }
            .padding(.horizontal, 14).frame(minHeight: 44).background(Palette.raised, in: .rect(cornerRadius: 22))
            Button(t("common.cancel")) {
                query = ""
                searching = false
            }
            .frame(minHeight: 44)
        }
        .padding(.horizontal, 16).padding(.top, 4)
    }

    private func heading(_ group: TaskRow.Group, _ count: Int) -> some View {
        Text("\(model.t(group.heading)) · \(count)")
            .font(.app(13, .medium, relativeTo: .footnote)).foregroundStyle(Palette.muted)
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.horizontal, 16).padding(.top, 16).padding(.bottom, 2)
            .accessibilityAddTraits(.isHeader)
    }

    @ViewBuilder private var list: some View {
        let t = model.t
        if model.overview == nil {
            ProgressView().frame(maxWidth: .infinity, maxHeight: .infinity)
        } else {
            // 用 List 才有系统的左滑、右滑；行的样子还是自己画的，不要分隔线和缩进。
            List {
                Group {
                    ForEach(newTasksWaiting) { PendingRow(item: $0) }
                    ForEach(sections, id: \.group) { section in
                        heading(section.group, section.rows.count)
                        ForEach(section.rows) { row in
                            Button { open(row.id) } label: { TaskRowView(row: row, showProject: model.currentProject == nil) }
                                .buttonStyle(.plain)
                                .swipeActions(edge: .trailing, allowsFullSwipe: false) {
                                    Button(t("confirm.closeAction")) { closing = row.task }.tint(Palette.bad)
                                }
                                .swipeActions(edge: .leading, allowsFullSwipe: false) {
                                    if row.state == .needsYou && row.task.prompt != nil {
                                        Button(t("mobile.swipe.answer")) { answering = Answering(id: row.id) }.tint(Palette.wait)
                                    }
                                }
                                // 状态变了就当成新的一行：一行从一组挪到另一组时会沿用原来画好的样子，
                                // 分组对了、右边的状态图标还是旧的（进行中显示对勾、完成里还在转）。
                                .id("\(row.id)-\(row.state.code)")
                        }
                    }
                    if model.hasOlderTasks { olderTasks }
                    if visible.isEmpty && newTasksWaiting.isEmpty && !model.hasOlderTasks {
                        VStack(spacing: 6) {
                            Text(all.isEmpty ? t("sidebar.noTasks") : t("mobile.empty.filtered")).font(.app(16, .medium))
                            if all.isEmpty {
                                Text(t("mobile.empty.hint")).font(.app(14, relativeTo: .subheadline)).foregroundStyle(Palette.muted)
                                    .multilineTextAlignment(.center)
                            }
                            // No project yet: adding one is the first thing to do.
                            if model.projects.allSatisfy(\.quick), model.availability(Feature.createProject).isAvailable {
                                Button(t("addProject.title")) { addingProject = true }
                                    .buttonStyle(PrimaryButtonStyle(small: true)).padding(.top, 10)
                            }
                        }
                        .frame(maxWidth: .infinity)
                        .padding(40)
                    }
                }
                .listRowInsets(EdgeInsets())
                .listRowSeparator(.hidden)
                .listRowBackground(Palette.bg)
            }
            .listStyle(.plain)
            .scrollContentBackground(.hidden)
            .environment(\.defaultMinListRowHeight, 0)
            .modifier(HidesTabBarOnScroll(hidden: barHidden))
            .refreshable { await model.refresh() }
        }
    }

    /// The computer sends the tasks that need you, are at work or changed lately; older ones are read a page at a time.
    private var olderTasks: some View {
        Button {
            Task { await model.loadOlderTasks() }
        } label: {
            HStack(spacing: 8) {
                if model.loadingOlder { ProgressView() }
                Text(model.t("mobile.olderTasks")).font(.app(15, .medium))
            }
            .foregroundStyle(Palette.greenText)
            .frame(maxWidth: .infinity, minHeight: 48)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(model.loadingOlder)
    }

    /// 电脑还没收到的新任务，也要看得到。
    private var newTasksWaiting: [OutboxItem] {
        guard query.isEmpty else { return [] }
        return model.outbox.filter {
            if case .createTask(let project, _, _, _, _, _, _, _, _, _, _, _, _, _) = $0.command { return model.currentProject.map { $0.id == project } ?? true }
            return false
        }
    }
}

struct TaskRowView: View {
    @Environment(AppModel.self) private var model
    let row: TaskRow
    /// 看全部项目时在名字旁边标上项目。
    var showProject = false

    /// 名字旁边的小标签：项目（看全部时）和仓库。
    private var tag: String {
        let project = showProject ? model.project(row.task.project).map(model.label) ?? "" : ""
        let repo = row.task.repo == project ? "" : row.task.repo
        return [project, repo].filter { !$0.isEmpty }.joined(separator: " / ")
    }

    /// 第二行：分支（去掉 Duolo 加的前缀）；直接在项目文件夹里运行的没有分支，写状态。
    /// Being closed: says so, and whether it waits for the computer to come back.
    private var branch: String {
        if model.pending(for: row.id).contains(where: { if case .closeTask = $0.command { true } else { false } }) {
            return model.t(model.computerOnline ? "mobile.closing" : "mobile.closeQueued")
        }
        let name = row.task.branch.hasPrefix("duolo/") ? String(row.task.branch.dropFirst(6)) : row.task.branch
        return name.isEmpty ? StatusStyle(row.state, model.t).label : name
    }

    var body: some View {
        let style = StatusStyle(row.state, model.t)
        // 和电脑侧边栏一样：左边两行（写代码的模型图标和名字；分支和改了多少），右边状态。
        // 模型图标放在名字前面、和名字一样高，两行文字都顶到左边，不单独占一列。
        HStack(spacing: 12) {
            VStack(alignment: .leading, spacing: 3) {
                HStack(spacing: 6) {
                    AgentMark(agent: row.task.writer, size: 15)
                    Text(model.title(row.task)).font(.app(16, .semibold)).lineLimit(1)
                    // 定时任务建的：名字后面一个时钟。
                    if row.task.automation != nil {
                        Icon("clock", size: 13).foregroundStyle(Palette.muted).accessibilityLabel(model.t("automation.taskTag"))
                    }
                    if !tag.isEmpty { RepoTag(name: tag) }
                }
                HStack(spacing: 6) {
                    Text(branch).lineLimit(1)
                    if let diff = row.task.diff, diff.files > 0 {
                        Text("+\(diff.insertions)").foregroundStyle(Palette.greenText).layoutPriority(1)
                        Text("−\(diff.deletions)").foregroundStyle(Palette.bad).layoutPriority(1)
                    }
                }
                .font(.app(14, relativeTo: .subheadline)).foregroundStyle(Palette.muted).monospacedDigit()
            }
            Spacer(minLength: 8)
            StatusBadge(style: style, size: 18)
        }
        .padding(.vertical, 12)
        .overlay(alignment: .bottom) { Palette.line.frame(height: 1) }
        .padding(.horizontal, 16)
        .contentShape(Rectangle())
        .accessibilityElement(children: .combine)
    }
}

/// 还没送到电脑的新任务。
struct PendingRow: View {
    @Environment(AppModel.self) private var model
    let item: OutboxItem

    var body: some View {
        if case .createTask(_, let prompt, _, _, _, _, _, _, _, _, _, _, _, _) = item.command {
            let t = model.t
            let failed = item.state == .failed
            // 和任务行一样：名字前面一个小图标（这里是时钟），第二行是状态。
            HStack(spacing: 12) {
                VStack(alignment: .leading, spacing: 3) {
                    HStack(spacing: 6) {
                        Icon("clock", size: 15).foregroundStyle(failed ? Palette.bad : Palette.gray)
                        Text(prompt).font(.app(16, .semibold)).lineLimit(1)
                    }
                    TimelineView(.periodic(from: .now, by: 5)) { context in
                        Text(failed ? t.error(item.error ?? "internal") : model.waiting(item, at: context.date))
                            .font(.app(14, relativeTo: .subheadline)).foregroundStyle(failed ? Palette.bad : Palette.muted)
                    }
                }
                Spacer(minLength: 0)
                if failed {
                    IconButton(icon: "x", label: t("common.cancel")) { model.discard(item) }
                }
            }
            .padding(.horizontal, 16).padding(.vertical, 12)
            .contentShape(Rectangle())
            .onTapGesture { if failed { model.retry(item) } }
        }
    }
}

/// 连接有问题时一行说明；正常时什么都不显示。
struct LinkNotice: View {
    @Environment(AppModel.self) private var model
    /// 正有提示要回答：回答不排队，离线时说清楚。
    var answering = false
    /// 刚断开不马上显示，免得一闪一闪。
    @State private var settled = false

    private var text: String? {
        let t = model.t
        switch model.link {
        case .connected(true): return nil
        // 连上之前列表是上次存下的：连得慢时说一声，别当成最新的。
        case .connecting: return settled ? t("mobile.banner.connecting") : nil
        case .connected(false): return t(answering ? "error.computerOffline" : "mobile.banner.offline")
        case .waiting: return settled ? t("mobile.banner.network") : nil
        case .unlinked: return t("mobile.banner.unlinked")
        }
    }

    var body: some View {
        Group {
            if let text {
                Text(text).font(.app(14, relativeTo: .subheadline)).foregroundStyle(Palette.muted)
                    .frame(maxWidth: .infinity, alignment: .leading).padding(.horizontal, 16).padding(.vertical, 6)
            }
        }
        .task(id: model.link) {
            settled = false
            try? await Task.sleep(for: .seconds(model.link == .connecting ? 1 : 3))
            if !Task.isCancelled { settled = true }
        }
    }
}
