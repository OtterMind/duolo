import DuoloKit
import SwiftUI
import UIKit

// What the wide layout (the regular width of an iPad and of an open iPhone Duo, docs/mobile.md) adds to the pages: on a phone,
// and in a narrow window on an iPad, none of it shows.

extension EnvironmentValues {
    /// Brings the home screen's sidebar back; nil while it's shown, and where there is none (a narrow window).
    @Entry var showSidebar: (() -> Void)?
}

/// Brings the hidden sidebar back, at the left of a page's header; nothing while the sidebar is there.
struct ShowSidebarButton: View {
    @Environment(AppModel.self) private var model
    @Environment(\.showSidebar) private var show

    var body: some View {
        if let show {
            IconButton(icon: "sidebar-collapse", label: model.t("sidebar.show"), action: show)
        }
    }
}

/// The name at the top of a tab of the home screen: on the left on a phone, in the middle beside the sidebar, as a task's.
struct PageTitle: View {
    @Environment(\.horizontalSizeClass) private var width
    let text: String

    init(_ text: String) { self.text = text }

    var body: some View {
        let wide = width == .regular
        Text(text).font(.app(17, .semibold)).lineLimit(1)
            .accessibilityAddTraits(.isHeader)
            .padding(.horizontal, wide ? 44 : 10)
            .frame(maxWidth: .infinity, minHeight: 44, alignment: wide ? .center : .leading)
            .overlay(alignment: .leading) { ShowSidebarButton() }
            .padding(.horizontal, 6).padding(.top, 4)
            .clearsWindowControls()
    }
}

/// The widest a page's content gets: longer lines are hard to read.
private let readableWidth: CGFloat = 760

extension View {
    /// In the middle of a wide page, no wider than what reads well; as it is on a phone.
    func readable() -> some View {
        frame(maxWidth: readableWidth, alignment: .leading).frame(maxWidth: .infinity)
    }

    /// A page's top row makes room for the window's own buttons (close, minimize, full screen), which an iPad draws over the
    /// top left corner of a window that isn't full screen, and for the round corners of a screen with no status bar above
    /// the page (iPhone Duo has it at the side). Nothing moves where there is neither.
    func clearsWindowControls() -> some View { modifier(TopRow()) }

    /// Where the fold of a screen that isn't lying flat (iPhone Duo) crosses the view from top to bottom, from its leading
    /// edge; nil where there is none. Xcode 26, which CI builds with, doesn't know the fold: releases are built with 27.1 or
    /// newer.
    func onFoldChange(_ action: @escaping (CGFloat?) -> Void) -> some View {
        #if compiler(>=6.4)
        onGeometryChange(for: CGFloat?.self) { view in
            guard #available(iOS 27.1, *) else { return nil }
            return view.reservedRegions(kind: .division).first { $0.isActive && $0.frame.height > $0.frame.width }?.frame.midX
        } action: { action($0) }
        #else
        self
        #endif
    }

    /// Return on an attached keyboard in a field of several lines: held with `modifiers` it starts a new line, otherwise it
    /// runs `submit`. On its own the system takes every Return as done with the field, and only puts the cursor away.
    /// (Return on the screen's keyboard starts a new line, and doesn't come here.)
    func onReturn(startsLineWith modifiers: EventModifiers = [], focused: FocusState<Bool>.Binding, submit: @escaping () -> Void = {}) -> some View {
        modifier(ReturnKey(lineModifiers: modifiers, focused: focused, submit: submit))
    }

    /// As `readable`, for a `List` or a `Form`, which scrolls from anywhere on the page: its rows keep to the middle.
    func readableRows() -> some View { modifier(ReadableRows()) }
}

/// A field of several lines in a form or a sheet, where Return on an attached keyboard starts a new line (`onReturn`).
struct LinesField: View {
    let label: String
    @Binding var text: String
    var prompt: String?
    @FocusState private var focused: Bool

    var body: some View {
        TextField(label, text: $text, prompt: prompt.map { Text($0) }, axis: .vertical)
            .focused($focused)
            .onReturn(focused: $focused)
    }
}

private struct TopRow: ViewModifier {
    @State private var atEdge = false

    func body(content: Content) -> some View {
        clear(content)
            .padding(.top, atEdge ? 14 : 0)
            // A few points: some rows have padding of their own around this. In an iPad's window it brings the row level with
            // the window's buttons.
            .onGeometryChange(for: Bool.self) { (0..<8).contains($0.frame(in: .global).minY) } action: { atEdge = $0 }
    }

    @ViewBuilder private func clear(_ content: Content) -> some View {
        if #available(iOS 26, *) { content.containerCornerOffset(.leading, sizeToFit: true) } else { content }
    }
}

private struct ReadableRows: ViewModifier {
    /// On each side; nil (the system's own) where the page is no wider than the rows get.
    @State private var margin: CGFloat?

    func body(content: Content) -> some View {
        content
            .contentMargins(.horizontal, margin, for: .scrollContent)
            .onGeometryChange(for: CGFloat?.self) { page in
                page.size.width > readableWidth ? (page.size.width - readableWidth) / 2 + 16 : nil
            } action: { margin = $0 }
    }
}

/// SwiftUI's field submits when Return is let go, whatever was done with it when it went down: what it was for is kept from
/// one to the other.
private struct ReturnKey: ViewModifier {
    let lineModifiers: EventModifiers
    var focused: FocusState<Bool>.Binding
    let submit: () -> Void
    @State private var press = Press()

    private final class Press { var done = false }

    func body(content: Content) -> some View {
        content
            .onKeyPress(keys: [.return], phases: [.down, .repeat]) { key in
                let field = FocusedField.find()
                // It picks the word being composed (Chinese, Japanese), which would be lost as the field submits.
                let composing = field?.markedTextRange != nil
                let line = key.modifiers.intersection([.shift, .command, .control, .option]) == lineModifiers
                press.done = composing || line
                guard press.done, let field else { return .ignored }
                if composing { field.unmarkText() } else { field.insertText("\n") }
                return .handled
            }
            .onSubmit {
                if !press.done { submit() }
                press.done = false
                // Submitting puts the cursor away, but the keyboard is in the hand: ready to type on.
                DispatchQueue.main.async { focused.wrappedValue = true }
            }
    }
}

/// The field being typed in: SwiftUI's own don't tell where their cursor is, or whether a word is being composed.
@MainActor private final class FocusedField: NSObject {
    fileprivate var field: (any UITextInput)?

    static func find() -> (any UITextInput)? {
        let search = FocusedField()
        UIApplication.shared.sendAction(#selector(UIResponder.reportFocusedField(_:)), to: nil, from: search, for: nil)
        return search.field
    }
}

private extension UIResponder {
    @objc func reportFocusedField(_ search: NSObject) {
        (search as? FocusedField)?.field = self as? UITextInput
    }
}
