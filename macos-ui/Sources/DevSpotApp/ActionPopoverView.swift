import DevSpotCore
import SwiftUI

/// Screen 3 bottom-right 280pt contextual action popover.
struct ActionPopoverView: View {
    let menu: FfiActionMenu
    let selectedIndex: Int
    let onSelectAction: (FfiActionItem) -> Void

    private var firstUtilityIndex: Int? {
        menu.items.firstIndex { $0.category == .utilityAction }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Text(menu.title.uppercased())
                .font(DesignTokens.Typography.labelSm)
                .tracking(0.5)
                .foregroundStyle(DesignTokens.Colors.systemGray)
                .lineLimit(1)
                .truncationMode(.tail)
                .padding(.horizontal, DesignTokens.Grid.grid2)
                .padding(.top, DesignTokens.Grid.grid1)
                .padding(.bottom, DesignTokens.Grid.grid2)

            ScrollViewReader { proxy in
                ScrollView(.vertical, showsIndicators: false) {
                    VStack(alignment: .leading, spacing: 2) {
                        ForEach(Array(menu.items.enumerated()), id: \.offset) { index, item in
                            if index == firstUtilityIndex, index > 0 {
                                Rectangle()
                                    .fill(DesignTokens.Colors.hairlineInner)
                                    .frame(height: 1)
                                    .padding(.vertical, DesignTokens.Grid.grid1)
                            }

                            ActionMenuRowView(
                                item: item,
                                isSelected: index == selectedIndex,
                                onActivate: { onSelectAction(item) }
                            )
                            .id(index)
                        }
                    }
                }
                .frame(maxHeight: 310)
                .onChange(of: selectedIndex) { _, newIndex in
                    withAnimation(.easeOut(duration: DesignTokens.Motion.rowSelectDuration)) {
                        proxy.scrollTo(newIndex, anchor: .center)
                    }
                }
            }
        }
        .padding(DesignTokens.Grid.grid2)
        .frame(width: DesignTokens.Layout.popoverWidth)
        .fixedSize(horizontal: false, vertical: true)
        .background {
            ZStack {
                VisualEffectView(material: .popover, blendingMode: .withinWindow)
                DesignTokens.Colors.popoverTint
            }
        }
        .clipShape(RoundedRectangle(cornerRadius: DesignTokens.Radius.popover, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: DesignTokens.Radius.popover, style: .continuous)
                .strokeBorder(DesignTokens.Colors.hairlineOuter, lineWidth: 1)
        )
        .shadow(color: .black.opacity(0.45), radius: 20, x: 0, y: 10)
    }
}

private struct ActionMenuRowView: View {
    let item: FfiActionItem
    let isSelected: Bool
    let onActivate: () -> Void

    @State private var isHovered = false

    var body: some View {
        HStack(spacing: DesignTokens.Grid.grid2) {
            Image(systemName: DesignTokens.symbolName(for: item.iconHint))
                .font(.system(size: 13, weight: .medium))
                .foregroundStyle(iconColor)
                .frame(width: 16, height: 16)

            Text(item.title)
                .font(DesignTokens.Typography.bodySm)
                .foregroundStyle(labelColor)
                .lineLimit(1)
                .truncationMode(.tail)

            Spacer(minLength: 0)

            if let shortcut = item.shortcutHint, !shortcut.isEmpty {
                Text(shortcut)
                    .font(DesignTokens.Typography.monoXs)
                    .foregroundStyle(isSelected ? DesignTokens.Colors.onPrimary : DesignTokens.Colors.onSurfaceMuted)
                    .fixedSize()
            }
        }
        .padding(.horizontal, DesignTokens.Grid.grid2)
        .frame(height: DesignTokens.Layout.actionRowHeight)
        .background(
            RoundedRectangle(cornerRadius: DesignTokens.Radius.pill, style: .continuous)
                .fill(backgroundColor)
        )
        .contentShape(RoundedRectangle(cornerRadius: DesignTokens.Radius.pill, style: .continuous))
        .onHover { hovering in
            isHovered = hovering
        }
        .onTapGesture {
            onActivate()
        }
        .animation(.easeOut(duration: DesignTokens.Motion.rowSelectDuration), value: isSelected)
        .animation(.easeOut(duration: DesignTokens.Motion.rowSelectDuration), value: isHovered)
    }

    private var backgroundColor: Color {
        if isSelected {
            DesignTokens.Colors.systemBlue
        } else if isHovered {
            DesignTokens.Colors.popoverHover
        } else {
            .clear
        }
    }

    private var iconColor: Color {
        if isSelected {
            DesignTokens.Colors.onSurface
        } else if item.isDestructive {
            DesignTokens.Colors.destructive
        } else {
            DesignTokens.symbolColor(for: item.iconHint)
        }
    }

    private var labelColor: Color {
        if isSelected {
            DesignTokens.Colors.onPrimary
        } else if item.isDestructive {
            DesignTokens.Colors.destructive
        } else {
            DesignTokens.Colors.onSurface
        }
    }
}
