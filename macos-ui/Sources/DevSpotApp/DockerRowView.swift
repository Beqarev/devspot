import DevSpotCore
import SwiftUI

/// Screen 2 two-line 48pt Docker container row.
struct DockerRowView: View {
    let item: FfiActionItem
    let isSelected: Bool
    let onActivate: () -> Void

    @State private var isHovered = false

    private var statusDot: FfiStatusDot {
        item.statusDot ?? .stopped
    }

    private var isRunning: Bool {
        statusDot == .running
    }

    var body: some View {
        HStack(spacing: DesignTokens.Grid.grid3) {
            Circle()
                .fill(DesignTokens.statusColor(for: statusDot))
                .frame(width: 8, height: 8)

            VStack(alignment: .leading, spacing: 2) {
                Text(item.title)
                    .font((isSelected || isRunning) ? DesignTokens.Typography.titleSm : DesignTokens.Typography.bodySm)
                    .tracking((isSelected || isRunning) ? DesignTokens.Typography.titleTracking : 0)
                    .foregroundStyle(DesignTokens.Colors.onSurface)
                    .lineLimit(1)

                if !item.subtitle.isEmpty {
                    Text(item.subtitle)
                        .font(DesignTokens.Typography.monoSm)
                        .monospacedDigit()
                        .foregroundStyle(DesignTokens.Colors.onSurfaceMuted)
                        .lineLimit(1)
                        .truncationMode(.tail)
                }
            }

            Spacer(minLength: 0)

            HStack(spacing: DesignTokens.Grid.grid3) {
                if let badge = item.badge, !badge.isEmpty {
                    Text(badge)
                        .font(DesignTokens.Typography.labelSm)
                        .foregroundStyle(isRunning ? DesignTokens.Colors.systemGreen : DesignTokens.Colors.onSurfaceMuted)
                        .padding(.horizontal, DesignTokens.Grid.grid2)
                        .padding(.vertical, 2)
                        .background(
                            RoundedRectangle(cornerRadius: DesignTokens.Radius.pill, style: .continuous)
                                .fill(isRunning ? DesignTokens.Colors.runningBadgeFill : DesignTokens.Colors.surfaceContainer)
                        )
                        .fixedSize()
                }

                Text(item.actionHint ?? "")
                    .font(DesignTokens.Typography.monoXs)
                    .foregroundStyle(DesignTokens.Colors.onSurfaceMuted)
                    .frame(width: 52, alignment: .trailing)
            }
        }
        .padding(.horizontal, DesignTokens.Grid.grid3)
        .frame(height: DesignTokens.Layout.dockerRowHeight)
        .background(
            RoundedRectangle(cornerRadius: DesignTokens.Radius.row, style: .continuous)
                .fill(backgroundColor)
        )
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
