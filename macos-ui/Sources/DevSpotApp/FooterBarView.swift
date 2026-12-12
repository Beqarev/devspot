import SwiftUI

/// Bottom 34pt footer bar adapting cleanly across Screen 1, Screen 2 (Docker mode), and Screen 3 (Action popover).
struct FooterBarView: View {
    let viewModel: LauncherViewModel

    var body: some View {
        HStack(spacing: DesignTokens.Grid.grid3) {
            if viewModel.actionMenu != nil {
                screen3Footer
            } else {
                standardFooter
            }
        }
        .padding(.horizontal, DesignTokens.Grid.grid4)
        .frame(height: DesignTokens.Layout.footerHeight)
        .overlay(alignment: .top) {
            Rectangle()
                .fill(DesignTokens.Colors.hairlineInner)
                .frame(height: 1)
        }
    }

    @ViewBuilder
    private var standardFooter: some View {
        Text(viewModel.footerLeft)
            .font(DesignTokens.Typography.labelSm)
            .monospacedDigit()
            .foregroundStyle(DesignTokens.Colors.onSurfaceMuted)
            .lineLimit(1)

        Spacer(minLength: 0)

        HStack(spacing: DesignTokens.Grid.grid4) {
            HStack(spacing: 6) {
                KeycapBadge(label: "↵")
                Text(viewModel.footerPrimaryLabel)
                    .font(DesignTokens.Typography.labelSm)
                    .foregroundStyle(DesignTokens.Colors.onSurfaceMuted)
            }

            if let secondaryLabel = viewModel.footerSecondaryLabel {
                let canOpenActions = viewModel.selectedItem?.hasSecondaryActions ?? false
                HStack(spacing: 6) {
                    if viewModel.isModePillActive {
                        KeycapBadge(label: "⌘K")
                    } else {
                        HStack(spacing: 4) {
                            KeycapBadge(label: "Tab")
                            Text("/")
                                .font(DesignTokens.Typography.labelSm)
                                .foregroundStyle(DesignTokens.Colors.onSurfaceVariant)
                            KeycapBadge(label: "⌘K")
                        }
                    }
                    Text(secondaryLabel)
                        .font(DesignTokens.Typography.labelSm)
                        .foregroundStyle(DesignTokens.Colors.onSurfaceMuted)
                }
                .opacity(canOpenActions ? 1.0 : 0.45)
            }
        }
    }

    @ViewBuilder
    private var screen3Footer: some View {
        Button {
            viewModel.closeActionMenu()
        } label: {
            HStack(spacing: 6) {
                KeycapBadge(label: "Esc")
                Text("Back to results")
                    .font(DesignTokens.Typography.labelSm)
                    .foregroundStyle(DesignTokens.Colors.onSurfaceMuted)
            }
        }
        .buttonStyle(.plain)

        Spacer(minLength: 0)

        HStack(spacing: DesignTokens.Grid.grid4) {
            HStack(spacing: 6) {
                KeycapBadge(label: "↑↓")
                Text("Navigate")
                    .font(DesignTokens.Typography.labelSm)
                    .foregroundStyle(DesignTokens.Colors.onSurfaceMuted)
            }

            HStack(spacing: 6) {
                KeycapBadge(label: "↵")
                Text("Run Action")
                    .font(DesignTokens.Typography.labelSm)
                    .foregroundStyle(DesignTokens.Colors.onSurfaceMuted)
            }
        }
    }
}
