import DuoloKit
import SwiftUI

/// The token usage tab of the home screen (`HomeView`, docs/design/mobile-tabbar/Tokens.html): how many tokens the
/// computer's agents used in a period, the same numbers as the desktop's token page. Shown while the computer's token
/// usage plugin is on (`AppModel.tokenUsageOn`).
struct TokensView: View {
    /// The periods to pick from, in days (1: the last 24 hours, by the hour); the same as the desktop's.
    private static let periods = [1, 7, 30, 90]

    /// What asking again depends on.
    private struct Ask: Equatable {
        let days: Int
        let online: Bool
        let on: Bool
        let shown: Bool
    }

    /// Its tab is the one shown: every tab stays alive under it (`HomeView`), and it asks only while it is seen.
    let shown: Bool

    @Environment(AppModel.self) private var model
    @AppStorage("tokenPeriod") private var days = 7

    var body: some View {
        let t = model.t
        VStack(spacing: 0) {
            PageTitle(t("tokens.title"))
            Picker(t("tokens.title"), selection: $days) {
                ForEach(Self.periods, id: \.self) { period in
                    Text(period == 1 ? t("tokens.period.day") : t("tokens.period.days", ["n": "\(period)"])).tag(period)
                }
            }
            .pickerStyle(.segmented)
            .padding(.horizontal, 16).padding(.bottom, 8)
            .readable()
            TabView(selection: $days) {
                ForEach(Self.periods, id: \.self) { period in
                    ScrollView {
                        content(for: period).padding(16).readable()
                    }
                    .refreshable { await model.loadTokenUsage(days: period) }
                    .tag(period)
                }
            }
            .tabViewStyle(.page(indexDisplayMode: .never))
        }
        .background(Palette.bg)
        // Asked each time the tab is opened, and again once the computer is there: shown before it was, the question
        // didn't go.
        .task(id: Ask(days: days, online: model.computerOnline, on: model.tokenUsageOn, shown: shown)) {
            if shown && model.computerOnline { await model.loadTokenUsage(days: days) }
        }
    }

    @ViewBuilder private func content(for period: Int) -> some View {
        let t = model.t
        if let report = model.tokenReports[period] {
            if report.total.total == 0 {
                Text(t("tokens.empty")).font(.app(15)).foregroundStyle(Palette.muted).frame(maxWidth: .infinity, alignment: .leading)
            } else {
                VStack(alignment: .leading, spacing: 18) {
                    summary(report)
                    Divider().overlay(Palette.line)
                    chart(report)
                    Divider().overlay(Palette.line)
                    models(report)
                    Text(t("tokens.note")).font(.app(12, relativeTo: .caption)).foregroundStyle(Palette.dim)
                }
            }
        } else if !model.computerOnline {
            // Asked once it is back.
            Problem(text: t.error("offlineToView"))
        } else if let code = model.tokenFailed[period] {
            Problem(text: t.error(code)) { Task { await model.loadTokenUsage(days: period) } }
        } else {
            HStack(spacing: 10) {
                ProgressView()
                Text(t("tokens.reading")).font(.app(14, relativeTo: .subheadline)).foregroundStyle(Palette.muted)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
    }

    private func summary(_ report: TokenReport) -> some View {
        let t = model.t
        let kinds: [(String, KeyPath<Tokens, Int64>, Color)] = [
            (t("tokens.kind.input"), \.input, Palette.text),
            (t("tokens.kind.cacheRead"), \.cacheRead, Palette.green.opacity(0.45)),
            (t("tokens.kind.cacheWrite"), \.cacheWrite, Palette.green),
            (t("tokens.kind.output"), \.output, Palette.wait),
        ]
        return VStack(alignment: .leading, spacing: 10) {
            VStack(alignment: .leading, spacing: 2) {
                Text(t("tokens.processed")).font(.app(13, relativeTo: .footnote)).foregroundStyle(Palette.muted)
                HStack(alignment: .firstTextBaseline, spacing: 8) {
                    Text(compact(report.total.total)).font(.app(34, .bold, relativeTo: .largeTitle))
                    Text(t("tokens.sessions", ["count": "\(report.sessions)"])).font(.app(14, relativeTo: .subheadline)).foregroundStyle(Palette.muted)
                }
            }
            GeometryReader { size in
                let total = CGFloat(max(report.total.total, 1))
                let shown = kinds.filter { report.total[keyPath: $0.1] > 0 }
                let room = size.size.width - CGFloat(max(shown.count - 1, 0)) * 2
                HStack(spacing: 2) {
                    ForEach(shown, id: \.0) { kind in
                        kind.2.frame(width: max(2, room * CGFloat(report.total[keyPath: kind.1]) / total))
                    }
                }
            }
            .frame(height: 8).clipShape(.capsule)
            LazyVGrid(columns: [GridItem(.flexible(), spacing: 16), GridItem(.flexible())], alignment: .leading, spacing: 6) {
                ForEach(kinds, id: \.0) { kind in
                    HStack(spacing: 6) {
                        RoundedRectangle(cornerRadius: 2).fill(kind.2).frame(width: 8, height: 8)
                        Text(kind.0).foregroundStyle(Palette.muted).lineLimit(1)
                        Spacer(minLength: 4)
                        Text(compact(report.total[keyPath: kind.1])).fontWeight(.semibold)
                    }
                    .font(.app(13, relativeTo: .footnote))
                }
            }
        }
        .accessibilityElement(children: .combine)
    }

    private func chart(_ report: TokenReport) -> some View {
        let t = model.t
        let peak = CGFloat(max(report.buckets.map { $0.agents.reduce(0, +) }.max() ?? 1, 1))
        // About seven labels, the last (now) always.
        let every = max(1, Int((Double(report.buckets.count) / 7).rounded(.up)))
        return VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 10) {
                Text(report.hourly ? t("tokens.byHour") : t("tokens.byDay")).foregroundStyle(Palette.muted)
                Spacer(minLength: 0)
                ForEach(Array(report.agents.enumerated()), id: \.offset) { i, agent in
                    HStack(spacing: 4) {
                        Circle().fill(color(report, i)).frame(width: 8, height: 8)
                        Text(agent.name).foregroundStyle(Palette.muted).lineLimit(1)
                    }
                }
            }
            .font(.app(13, relativeTo: .footnote))
            HStack(alignment: .bottom, spacing: report.buckets.count > 31 ? 1 : 3) {
                ForEach(Array(report.buckets.enumerated()), id: \.offset) { b, bucket in
                    let last = b == report.buckets.count - 1
                    VStack(spacing: 6) {
                        VStack(spacing: 0) {
                            ForEach(Array(bucket.agents.enumerated().reversed()), id: \.offset) { i, n in
                                if n > 0 { color(report, i).frame(height: 120 * CGFloat(n) / peak) }
                            }
                        }
                        .frame(maxWidth: 22, minHeight: 1, alignment: .bottom)
                        .clipShape(.rect(cornerRadius: report.buckets.count > 31 ? 1 : 4))
                        .frame(height: 120, alignment: .bottom)
                        Text((report.buckets.count - 1 - b) % every == 0 ? label(bucket.start, hourly: report.hourly) : " ")
                            .font(.app(10, last ? .semibold : .regular, relativeTo: .caption2))
                            .foregroundStyle(last ? Palette.text : Palette.muted)
                            .lineLimit(1).fixedSize()
                            // As wide as it is, past its bar's (90 bars a few points each), without widening the
                            // chart: its neighbours have none. Sized by its label, the row grew past the screen and
                            // took every tab with it (`HomeView` keeps them all in one stack).
                            .frame(minWidth: 0, maxWidth: .infinity)
                    }
                    .frame(maxWidth: .infinity)
                }
            }
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(report.hourly ? t("tokens.byHour") : t("tokens.byDay"))
    }

    private func models(_ report: TokenReport) -> some View {
        let t = model.t
        let total = Double(max(report.total.total, 1))
        return VStack(alignment: .leading, spacing: 0) {
            Text(t("tokens.byModel")).font(.app(13, relativeTo: .footnote)).foregroundStyle(Palette.muted).padding(.bottom, 4)
            ForEach(Array(report.models.enumerated()), id: \.offset) { m, row in
                HStack(spacing: 10) {
                    Circle().fill(color(report, report.agents.firstIndex { $0.agent == row.agent } ?? 0)).frame(width: 8, height: 8)
                    Text(row.model).lineLimit(1).truncationMode(.middle)
                    Spacer(minLength: 8)
                    Text("\(Int((Double(row.tokens.total) / total * 100).rounded()))%").foregroundStyle(Palette.muted)
                    Text(compact(row.tokens.total)).fontWeight(.semibold).frame(minWidth: 64, alignment: .trailing)
                }
                .font(.app(14, relativeTo: .subheadline))
                .padding(.vertical, 9)
                .overlay(alignment: .bottom) { if m < report.models.count - 1 { Palette.line.frame(height: 0.5) } }
                .accessibilityElement(children: .combine)
            }
        }
    }

    /// Agent `i`'s color: its plugin's, else one of the status colors in turn (as on the desktop).
    private func color(_ report: TokenReport, _ i: Int) -> Color {
        if report.agents.indices.contains(i), let hex = report.agents[i].color, let color = Color(hex: hex) { return color }
        let series = [Palette.write, Palette.review, Palette.green, Palette.wait, Palette.bad, Palette.gray]
        return series[i % series.count]
    }

    /// 1.82 亿, 182M: three significant digits at most, in the app's language.
    private func compact(_ n: Int64) -> String {
        n.formatted(.number.notation(.compactName).precision(.significantDigits(1...3)).locale(model.t.locale))
    }

    private func label(_ start: Int64, hourly: Bool) -> String {
        let date = Date(timeIntervalSince1970: TimeInterval(start))
        return hourly
            ? date.formatted(.dateTime.hour().locale(model.t.locale))
            : date.formatted(.dateTime.month(.defaultDigits).day().locale(model.t.locale))
    }
}
