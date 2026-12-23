import DuoloKit
import SwiftUI
import UIKit

/// Phone colors depend only on the local appearance, including when paired with older desktops.
enum Palette {
    static let bg = pair(0xFFFFFF, 0x161616)
    static let raised = pair(0xF3F5F7, 0x222222)
    static let bubble = pair(0xEEF1F4, 0x262626)
    static let button = pair(0xE1E5EA, 0x2E2E2E)
    static let text = pair(0x1C2127, 0xE4E4E4)
    static let muted = pair(0x57606E, 0xA3A3A3)
    static let dim = pair(0x66707E, 0x8C8C8C)
    static let line = pair(0xE7EAEE, 0x2A2A2A)

    static let green = pair(0x07C160, 0x07C160)
    /// 绿色按钮上的字。
    static let onGreen = pair(0x04210F, 0x04210F)
    /// 写成文字的绿：浅色主题用深一档，不然看不清。
    static let greenText = pair(0x007A3A, 0x07C160)
    static let greenSoft = pair(0xE6F8EF, 0x14301F)

    /// 状态色，参照 GitHub（Primer）：浅色主题暗一档、深色主题亮一档；状态图标和状态文字用同一组，和电脑一致。
    static let wait = pair(0x9A6700, 0xD29922)
    static let bad = pair(0xD1242F, 0xF85149)
    static let write = pair(0x0969DA, 0x4493F8)
    static let review = pair(0x8250DF, 0xAB7DF8)
    static let gray = pair(0x59636E, 0x9198A1)
    /// The tab bar's icons not shown: brighter than `dim` in the dark, over the glass (docs/design/mobile-tabbar).
    static let tabIcon = pair(0x59636E, 0xD1D7E0)
}

extension Font {
    /// Mona Sans，大小跟随系统的字号设置；没有的字（中日韩等）系统自动换成自己的字体。
    static func app(_ size: CGFloat, _ weight: Font.Weight = .regular, relativeTo style: Font.TextStyle = .body) -> Font {
        .custom("Mona Sans", size: size, relativeTo: style).weight(weight)
    }

    static func code(_ size: CGFloat) -> Font { .system(size: size, design: .monospaced) }
}

/// GitHub Octicons, in the color of the text around them; `original` keeps a logo's own colors (Google's "G").
struct Icon: View {
    let name: String
    var size: CGFloat = 18
    var original = false

    init(_ name: String, size: CGFloat = 18, original: Bool = false) {
        self.name = name
        self.size = size
        self.original = original
    }

    @ScaledMetric(relativeTo: .body) private var scale = 1.0

    var body: some View {
        Image(name).renderingMode(original ? .original : .template).resizable().scaledToFit().frame(width: size * scale, height: size * scale).accessibilityHidden(true)
    }
}

/// 图标按钮：点按区至少 44×44，读屏时念 `label`。
struct IconButton: View {
    let icon: String
    let label: String
    let action: () -> Void

    var body: some View {
        Button(action: action) { Icon(icon).frame(width: 44, height: 44).contentShape(Rectangle()) }
            .foregroundStyle(Palette.text)
            .accessibilityLabel(label)
    }
}

struct PrimaryButtonStyle: ButtonStyle {
    /// A size down, where several are stacked (signing in).
    var small = false
    @Environment(\.isEnabled) private var enabled

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.app(small ? 15 : 16, .medium))
            .multilineTextAlignment(.center)
            .padding(.horizontal, 16).padding(.vertical, small ? 10 : 12)
            .frame(maxWidth: .infinity, minHeight: small ? 44 : 50)
            .foregroundStyle(Palette.onGreen)
            .background(Palette.green, in: .rect(cornerRadius: small ? 22 : 25))
            .opacity(enabled ? (configuration.isPressed ? 0.8 : 1) : 0.45)
    }
}

struct SecondaryButtonStyle: ButtonStyle {
    /// A size down, where several are stacked (signing in).
    var small = false
    @Environment(\.isEnabled) private var enabled

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.app(small ? 15 : 16, .medium))
            .multilineTextAlignment(.center)
            .padding(.horizontal, 16).padding(.vertical, small ? 10 : 12)
            .frame(maxWidth: .infinity, minHeight: small ? 44 : 50)
            .foregroundStyle(Palette.text)
            .background(Palette.button, in: .rect(cornerRadius: small ? 22 : 25))
            .opacity(enabled ? (configuration.isPressed ? 0.8 : 1) : 0.45)
    }
}

extension Color {
    /// `#rrggbb`，读不出来时为空。
    init?(hex: String) {
        guard hex.hasPrefix("#"), hex.count == 7, let value = UInt32(hex.dropFirst(), radix: 16) else { return nil }
        self.init(red: Double(value >> 16 & 0xFF) / 255, green: Double(value >> 8 & 0xFF) / 255, blue: Double(value & 0xFF) / 255)
    }
}

/// An agent's icon: the plugin's own (built in by mobile/scripts/gen-agent-icons.mjs), in the color the computer sends;
/// for an agent added in the computer's Settings, the icon it sends (`AgentIcon`); without either, the initial.
struct AgentMark: View {
    @Environment(AppModel.self) private var model: AppModel?
    let agent: AgentOption
    var size: CGFloat = 14

    var body: some View {
        let color = agent.color.flatMap(Color.init(hex:)) ?? Palette.muted
        Group {
            if UIImage(named: "agent-\(agent.kind)") != nil {
                Image("agent-\(agent.kind)").renderingMode(.template).resizable().scaledToFit().foregroundStyle(color)
            } else if let drawing = model?.drawing(for: agent) {
                Canvas { context, size in
                    let (transform, scale) = drawing.transform(into: size)
                    for shape in drawing.shapes {
                        let path = Path(shape.path).applying(transform)
                        if let width = shape.stroke {
                            context.stroke(path, with: .color(color), style: StrokeStyle(lineWidth: width * scale, lineCap: shape.cap))
                        } else {
                            context.fill(path, with: .color(color), style: FillStyle(eoFill: shape.evenOdd))
                        }
                    }
                }
            } else {
                Text(agent.kind.prefix(1).uppercased()).font(.system(size: size * 0.72, weight: .semibold)).foregroundStyle(Palette.muted)
                    .frame(maxWidth: .infinity, maxHeight: .infinity).background(Palette.button, in: .rect(cornerRadius: 3))
            }
        }
        .frame(width: size, height: size)
        .accessibilityLabel(agent.name)
    }
}

/// 列表里任务行左边的 Agent 图标：圆角方块，占名字和状态两行高。
/// 项目里的哪个仓库。
struct RepoTag: View {
    let name: String

    var body: some View {
        Text(name).font(.app(12, relativeTo: .caption)).foregroundStyle(Palette.muted).lineLimit(1)
            .padding(.horizontal, 6).padding(.vertical, 1).background(Palette.raised, in: .rect(cornerRadius: 5))
            .fixedSize()
    }
}

/// 任务状态的颜色、图标和名字，列表和详情都用这一份。
/// 状态图标的颜色，和状态文字同一组（Palette）；审阅通过用 GitHub 的绿，不用主题的微信绿。
enum StateFill {
    static var wait: Color { Palette.wait }
    static var bad: Color { Palette.bad }
    static var write: Color { Palette.write }
    static var review: Color { Palette.review }
    static let pass = pair(0x1A7F37, 0x3FB950)
    static var gray: Color { Palette.gray }
    /// 未启动，比灰色再淡一档。
    static let faint = pair(0x818B98, 0x656C76)
    /// 实心圆上的感叹号、数字。
    static let ink = pair(0xFFFFFF, 0x0D1117)
}

/// Resolve at draw time so changing the phone appearance also updates existing views.
private func pair(_ light: UInt32, _ dark: UInt32) -> Color {
    Color(uiColor: UIColor { traits in
        let hex = traits.userInterfaceStyle == .dark ? dark : light
        return UIColor(
            red: CGFloat(hex >> 16 & 0xFF) / 255, green: CGFloat(hex >> 8 & 0xFF) / 255, blue: CGFloat(hex & 0xFF) / 255, alpha: 1)
    })
}

struct StatusStyle {
    /// 上了色的 Octicon；审出问题时是圆里的问题数，等你确认是圆里的感叹号，进行中是转的圈，这几种没有图标。
    let icon: String?
    let count: Int?
    let exclaim: Bool
    let fill: Color
    /// 写成文字时的颜色。
    let color: Color
    let label: String
    let active: Bool

    init(_ state: TaskRow.State, _ t: Localizer) {
        active = state.group == .active
        // 文案和电脑共用 state.*。
        var issues: Int?
        if case .issues(let n) = state { issues = n }
        count = issues
        exclaim = state == .needsYou
        label = t("state.\(state.code)", ["count": "\(issues ?? 0)"])
        switch state {
        case .needsYou: (icon, fill, color) = (nil, StateFill.wait, Palette.wait)
        case .issues: (icon, fill, color) = (nil, StateFill.bad, Palette.bad)
        case .reviewFailed: (icon, fill, color) = ("alert", StateFill.bad, Palette.bad)
        case .crashed: (icon, fill, color) = ("x-circle-fill", StateFill.bad, Palette.bad)
        case .writing: (icon, fill, color) = (nil, StateFill.write, Palette.write)
        case .reviewing: (icon, fill, color) = (nil, StateFill.review, Palette.review)
        case .passed: (icon, fill, color) = ("check-circle-fill", StateFill.pass, Palette.greenText)
        case .reviewed: (icon, fill, color) = ("eye", StateFill.gray, Palette.gray)
        case .written: (icon, fill, color) = ("check-circle", StateFill.gray, Palette.gray)
        case .ended: (icon, fill, color) = ("skip", StateFill.gray, Palette.gray)
        case .notStarted: (icon, fill, color) = ("issue-draft", StateFill.faint, Palette.gray)
        }
    }
}

/// 状态图标，参照 GitHub：颜色在图标上，不加底；只有等你确认（感叹号）和审出问题（数字）是实心圆。
/// 进行中只有一个圈，一段弧线在转。读屏念状态名。
/// A faint circle with a quarter arc turning on it: a task that is writing or reviewing (the badges in the list, the avatars
/// on the home screen). Stands still when the system asks for less motion.
struct StatusRing: View {
    let color: Color
    let lineWidth: CGFloat
    @Environment(\.accessibilityReduceMotion) private var still

    var body: some View {
        // 角度按时间算，不用 withAnimation(.repeatForever)：那种动画会带到同一次刷新里的别的变化上，
        // 任务换了分组、状态变了，旧的图标一直"动画"着换不下来（进行中显示对勾、已完成里还在转）。
        TimelineView(.animation(minimumInterval: 1 / 30, paused: still)) { context in
            let turn = context.date.timeIntervalSinceReferenceDate.truncatingRemainder(dividingBy: 1.6) / 1.6
            ZStack {
                Circle().stroke(color.opacity(0.3), lineWidth: lineWidth)
                Circle().trim(from: 0, to: 0.25).stroke(color, style: StrokeStyle(lineWidth: lineWidth, lineCap: .round))
                    .rotationEffect(.degrees(still ? -90 : turn * 360 - 90))
            }
        }
    }
}

struct StatusBadge: View {
    let style: StatusStyle
    var size: CGFloat = 32

    var body: some View {
        let ring = size / 10
        ZStack {
            if style.active {
                StatusRing(color: style.fill, lineWidth: ring)
            } else if let count = style.count {
                Circle().fill(style.fill)
                Text(count > 9 ? "9+" : "\(count)").font(.app(size * (count > 9 ? 0.5 : 0.62), .bold)).monospacedDigit()
                    .foregroundStyle(StateFill.ink).dynamicTypeSize(.large)
            } else if style.exclaim {
                Circle().fill(style.fill)
                // 感叹号：一竖加一点，自己画，粗细跟着大小走。
                VStack(spacing: size * 0.1) {
                    Capsule().frame(width: size * 0.12, height: size * 0.34)
                    Circle().frame(width: size * 0.12, height: size * 0.12)
                }
                .foregroundStyle(StateFill.ink)
            } else if let icon = style.icon {
                Image(icon).renderingMode(.template).resizable().scaledToFit().foregroundStyle(style.fill)
            }
        }
        .padding(style.active ? ring / 2 : 0)
        .frame(width: size, height: size)
        .accessibilityElement()
        .accessibilityLabel(style.label)
    }
}
