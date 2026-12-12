import DevSpotCore
import SwiftUI

/// Screen 1 single-line 44pt result row.
struct ResultRowView: View {
    let item: FfiActionItem
    let isSelected: Bool
    let onActivate: () -> Void

    @State private var isHovered = false

    var body: some View {
        HStack(spacing: DesignTokens.Grid.grid3) {
            leadingIcon

            HStack(spacing: DesignTokens.Grid.grid2) {
                Text(item.title)
                    .font(isSelected ? DesignTokens.Typography.titleSm : DesignTokens.Typography.bodySm)
                    .tracking(isSelected ? DesignTokens.Typography.titleTracking : 0)
                    .foregroundStyle(DesignTokens.Colors.onSurface)
                    .lineLimit(1)
                    .layoutPriority(1)

                if !item.subtitle.isEmpty {
                    Text(item.subtitle)
                        .font(DesignTokens.Typography.monoSm)
                        .foregroundStyle(DesignTokens.Colors.onSurfaceMuted)
                        .lineLimit(1)
                        .truncationMode(.middle)
                }
            }

            Spacer(minLength: 0)

            HStack(spacing: DesignTokens.Grid.grid3) {
                if let badge = item.badge, !badge.isEmpty {
                    Text(badge)
                        .font(DesignTokens.Typography.monoXs)
                        .foregroundStyle(DesignTokens.Colors.onSurfaceMuted)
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
                        .fixedSize()
                }

                Text(DesignTokens.categoryLabel(for: item.category))
                    .font(DesignTokens.Typography.labelMd)
                    .foregroundStyle(DesignTokens.Colors.onSurfaceMuted)
                    .frame(width: 44, alignment: .trailing)
            }
        }
        .padding(.horizontal, DesignTokens.Grid.grid3)
        .frame(height: DesignTokens.Layout.resultRowHeight)
        .background(rowBackground)
        .contentShape(RoundedRectangle(cornerRadius: DesignTokens.Radius.row, style: .continuous))
        .onHover { hovering in
            isHovered = hovering
        }
        .onTapGesture {
            onActivate()
        }
        .animation(.easeOut(duration: DesignTokens.Motion.rowSelectDuration), value: isSelected)
        .animation(.easeOut(duration: DesignTokens.Motion.rowSelectDuration), value: isHovered)
    }

    @ViewBuilder
    private var leadingIcon: some View {
        if let iconPath = item.iconPath,
           !iconPath.isEmpty,
           let nsImage = AppIconCache.shared.icon(forFile: iconPath) {
            Image(nsImage: nsImage)
                .resizable()
                .interpolation(.high)
                .frame(width: 22, height: 22)
                .frame(width: 24, height: 24)
        } else {
            let symbolColor = DesignTokens.symbolColor(for: item.iconHint)
            ZStack {
                RoundedRectangle(cornerRadius: DesignTokens.Radius.pill, style: .continuous)
                    .fill(symbolColor.opacity(0.16))
                    .overlay(
                        RoundedRectangle(cornerRadius: DesignTokens.Radius.pill, style: .continuous)
                            .strokeBorder(symbolColor.opacity(0.25), lineWidth: 1)
                    )

                Image(systemName: DesignTokens.symbolName(for: item.iconHint))
                    .font(.system(size: 12, weight: .semibold))
                    .foregroundStyle(symbolColor)
            }
            .frame(width: 24, height: 24)
        }
    }

    private var rowBackground: some View {
        RoundedRectangle(cornerRadius: DesignTokens.Radius.row, style: .continuous)
            .fill(backgroundColor)
    }

    private var backgroundColor: Color {
        if isSelected {
            DesignTokens.Colors.rowSelected
        } else if isHovered {
            DesignTokens.Colors.rowHover
        } else {
            .clear
        }
    }
}
