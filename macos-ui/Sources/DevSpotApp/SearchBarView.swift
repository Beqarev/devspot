import AppKit
import DevSpotCore
import SwiftUI

/// Top 56pt search bar adapting cleanly across Screen 1 (mixed search), Screen 2 (Docker mode), and Screen 3 (breadcrumb).
struct SearchBarView: View {
    @Bindable var viewModel: LauncherViewModel

    var body: some View {
        HStack(spacing: DesignTokens.Grid.grid3) {
            if let targetItem = viewModel.actionMenuTargetItem, viewModel.actionMenu != nil {
                screen3Content(targetItem: targetItem)
            } else if viewModel.isModePillActive, let modePrefix = viewModel.activeModePrefix {
                screen2Content(modePrefix: modePrefix)
            } else {
                screen1Content
            }
        }
        .padding(.horizontal, DesignTokens.Grid.grid4)
        .frame(height: DesignTokens.Layout.searchBarHeight)
        .overlay(alignment: .bottom) {
            Rectangle()
                .fill(DesignTokens.Colors.hairlineInner)
                .frame(height: 1)
        }
    }

    @ViewBuilder
    private var screen1Content: some View {
        Image(systemName: "magnifyingglass")
            .font(.system(size: 18, weight: .medium))
            .foregroundStyle(DesignTokens.Colors.systemGray)
            .frame(width: 20, height: 20)

        SpotlightTextField(
            text: Binding(
                get: { viewModel.displayFilterText },
                set: { viewModel.updateInputText($0) }
            ),
            placeholder: "Search apps, repos, files, or docker...",
            focusRequestToken: viewModel.focusRequestToken
        )

        escButton {
            viewModel.handleEscape()
        }
    }

    @ViewBuilder
    private func screen2Content(modePrefix: String) -> some View {
        Image(systemName: "shippingbox")
            .font(.system(size: 18, weight: .medium))
            .foregroundStyle(DesignTokens.Colors.systemBlue)
            .frame(width: 20, height: 20)

        Text(modePrefix)
            .font(DesignTokens.Typography.monoSm)
            .foregroundStyle(DesignTokens.Colors.systemBlue)
            .padding(.horizontal, DesignTokens.Grid.grid2)
            .padding(.vertical, 2)
            .background(
                RoundedRectangle(cornerRadius: DesignTokens.Radius.pill, style: .continuous)
                    .fill(DesignTokens.Colors.dockerPillFill)
            )

        SpotlightTextField(
            text: Binding(
                get: { viewModel.displayFilterText },
                set: { viewModel.updateInputText($0) }
            ),
            placeholder: "Filter containers...",
            focusRequestToken: viewModel.focusRequestToken
        )

        if let countLabel = viewModel.modeCountLabel {
            Text(countLabel)
                .font(DesignTokens.Typography.labelMd)
                .monospacedDigit()
                .foregroundStyle(DesignTokens.Colors.onSurfaceMuted)
                .fixedSize()
        }
    }

    @ViewBuilder
    private func screen3Content(targetItem: FfiActionItem) -> some View {
        Image(systemName: "magnifyingglass")
            .font(.system(size: 18, weight: .medium))
            .foregroundStyle(DesignTokens.Colors.systemGray)
            .frame(width: 20, height: 20)

        let trimmedQuery = viewModel.queryText.trimmingCharacters(in: .whitespaces)
        if !trimmedQuery.isEmpty {
            Text(trimmedQuery)
                .font(DesignTokens.Typography.headlineMd)
                .tracking(DesignTokens.Typography.headlineTracking)
                .foregroundStyle(DesignTokens.Colors.onSurfaceMuted)
                .lineLimit(1)
                .truncationMode(.tail)
        }

        HStack(spacing: 6) {
            Text(targetItem.title)
                .font(DesignTokens.Typography.labelMd)
                .foregroundStyle(DesignTokens.Colors.onSurface)
                .lineLimit(1)

            if !targetItem.subtitle.isEmpty {
                Text("· \(targetItem.subtitle)")
                    .font(DesignTokens.Typography.monoXs)
                    .foregroundStyle(DesignTokens.Colors.onSurfaceMuted)
                    .lineLimit(1)
                    .truncationMode(.middle)
            }
        }
        .padding(.horizontal, DesignTokens.Grid.grid2)
        .padding(.vertical, 2)
        .background(
            RoundedRectangle(cornerRadius: DesignTokens.Radius.pill, style: .continuous)
                .fill(DesignTokens.Colors.surfaceContainer)
        )
        .overlay(
            RoundedRectangle(cornerRadius: DesignTokens.Radius.pill, style: .continuous)
                .strokeBorder(DesignTokens.Colors.hairlineInner, lineWidth: 1)
        )

        Spacer(minLength: 0)

        escButton {
            viewModel.closeActionMenu()
        }
    }

    private func escButton(action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Text("ESC")
                .font(DesignTokens.Typography.monoXs)
                .foregroundStyle(DesignTokens.Colors.onSurfaceMuted)
                .padding(.horizontal, DesignTokens.Grid.grid2)
                .padding(.vertical, 2)
                .background(
                    RoundedRectangle(cornerRadius: DesignTokens.Radius.keycap, style: .continuous)
                        .fill(DesignTokens.Colors.surfaceContainer)
                )
                .overlay(
                    RoundedRectangle(cornerRadius: DesignTokens.Radius.keycap, style: .continuous)
                        .strokeBorder(DesignTokens.Colors.hairlineInner, lineWidth: 1)
                )
        }
        .buttonStyle(.plain)
    }
}

/// AppKit `NSTextField` wrapper providing `#0A84FF` caret tint and deterministic end-of-text cursor placement.
private struct SpotlightTextField: NSViewRepresentable {
    @Binding var text: String
    let placeholder: String
    let focusRequestToken: UInt64

    func makeCoordinator() -> Coordinator {
        Coordinator(text: $text)
    }

    func makeNSView(context: Context) -> CaretTintedTextField {
        let textField = CaretTintedTextField()
        textField.delegate = context.coordinator
        textField.isBordered = false
        textField.drawsBackground = false
        textField.focusRingType = .none
        textField.font = NSFont.systemFont(ofSize: 16, weight: .medium)
        textField.textColor = NSColor(srgbRed: 1, green: 1, blue: 1, alpha: 1)
        textField.cell?.isScrollable = true
        textField.cell?.usesSingleLineMode = true
        textField.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        applyPlaceholder(to: textField)
        return textField
    }

    func updateNSView(_ nsView: CaretTintedTextField, context: Context) {
        context.coordinator.textBinding = $text
        applyPlaceholder(to: nsView)

        if nsView.stringValue != text {
            context.coordinator.isUpdatingFromSwiftUI = true
            nsView.stringValue = text
            context.coordinator.isUpdatingFromSwiftUI = false
            nsView.moveCaretToEnd()
        }

        if context.coordinator.lastFocusToken != focusRequestToken {
            context.coordinator.lastFocusToken = focusRequestToken
            Task { @MainActor [weak nsView] in
                guard let nsView, let window = nsView.window else {
                    return
                }
                if window.firstResponder !== nsView.currentEditor() {
                    window.makeFirstResponder(nsView)
                }
                nsView.moveCaretToEnd()
            }
        }
    }

    private func applyPlaceholder(to textField: NSTextField) {
        let placeholderColor = NSColor(
            srgbRed: 0x8E / 255.0,
            green: 0x8E / 255.0,
            blue: 0x93 / 255.0,
            alpha: 1.0
        )
        let font = NSFont.systemFont(ofSize: 16, weight: .medium)
        textField.placeholderAttributedString = NSAttributedString(
            string: placeholder,
            attributes: [
                .foregroundColor: placeholderColor,
                .font: font,
            ]
        )
    }

    @MainActor
    final class Coordinator: NSObject, NSTextFieldDelegate {
        var textBinding: Binding<String>
        var isUpdatingFromSwiftUI = false
        var lastFocusToken: UInt64 = 0

        init(text: Binding<String>) {
            self.textBinding = text
        }

        func controlTextDidChange(_ obj: Notification) {
            guard !isUpdatingFromSwiftUI,
                  let textField = obj.object as? NSTextField
            else {
                return
            }
            textBinding.wrappedValue = textField.stringValue
        }
    }
}

private final class CaretTintedTextField: NSTextField {
    private static let caretColor = NSColor(
        srgbRed: 0x0A / 255.0,
        green: 0x84 / 255.0,
        blue: 1.0,
        alpha: 1.0
    )

    override func becomeFirstResponder() -> Bool {
        let became = super.becomeFirstResponder()
        if became {
            moveCaretToEnd()
        }
        return became
    }

    func moveCaretToEnd() {
        guard let editor = currentEditor() as? NSTextView else {
            return
        }
        editor.insertionPointColor = Self.caretColor
        let endLocation = (stringValue as NSString).length
        editor.selectedRange = NSRange(location: endLocation, length: 0)
    }
}
