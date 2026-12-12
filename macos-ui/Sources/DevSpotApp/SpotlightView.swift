import DevSpotCore
import SwiftUI

/// Root 680pt macOS dark-vibrancy HUD hosting the search bar, results list, footer, and Screen 3 popover.
struct SpotlightView: View {
    @Bindable var viewModel: LauncherViewModel

    private var isActionMenuOpen: Bool {
        viewModel.actionMenu != nil
    }

    var body: some View {
        VStack(spacing: 0) {
            SearchBarView(viewModel: viewModel)

            if let errorBanner = viewModel.errorBanner {
                BannerStripView(
                    message: errorBanner,
                    isError: true,
                    onDismiss: { viewModel.dismissBanner() }
                )
            } else if let statusNotice = viewModel.statusNotice {
                BannerStripView(
                    message: statusNotice,
                    isError: false,
                    onDismiss: { viewModel.dismissBanner() }
                )
            }

            ZStack(alignment: .bottomTrailing) {
                resultsArea
                    .opacity(isActionMenuOpen ? 0.35 : 1.0)
                    .allowsHitTesting(!isActionMenuOpen)
                    .animation(.easeOut(duration: DesignTokens.Motion.rowSelectDuration), value: isActionMenuOpen)

                if let menu = viewModel.actionMenu {
                    Color.clear
                        .contentShape(Rectangle())
                        .onTapGesture {
                            viewModel.closeActionMenu()
                        }

                    ActionPopoverView(
                        menu: menu,
                        selectedIndex: viewModel.actionMenuSelectedIndex,
                        onSelectAction: { action in
                            viewModel.executeMenuAction(action)
                        }
                    )
                    .padding(.trailing, DesignTokens.Grid.grid3)
                    .padding(.bottom, DesignTokens.Grid.grid3)
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)

            FooterBarView(viewModel: viewModel)
        }
        .frame(width: DesignTokens.Layout.panelWidth, height: viewModel.desiredPanelHeight)
        .background(
            VisualEffectView(material: .hudWindow, blendingMode: .behindWindow)
        )
        .clipShape(RoundedRectangle(cornerRadius: DesignTokens.Radius.panel, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: DesignTokens.Radius.panel, style: .continuous)
                .strokeBorder(DesignTokens.Colors.hairlineOuter, lineWidth: 1)
        )
    }

    @ViewBuilder
    private var resultsArea: some View {
        if viewModel.items.isEmpty {
            VStack {
                Spacer(minLength: 0)
                Text(viewModel.isModePillActive ? "No matching containers" : "No matching results")
                    .font(DesignTokens.Typography.bodySm)
                    .foregroundStyle(DesignTokens.Colors.onSurfaceVariant)
                Spacer(minLength: 0)
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        } else {
            ScrollViewReader { proxy in
                ScrollView(.vertical, showsIndicators: false) {
                    LazyVStack(spacing: 2) {
                        ForEach(Array(viewModel.items.enumerated()), id: \.offset) { index, item in
                            let isSelected = index == viewModel.selectedIndex
                            Group {
                                if item.statusDot != nil {
                                    DockerRowView(item: item, isSelected: isSelected) {
                                        viewModel.selectedIndex = index
                                        viewModel.executeItem(item)
                                    }
                                } else {
                                    ResultRowView(item: item, isSelected: isSelected) {
                                        viewModel.selectedIndex = index
                                        viewModel.executeItem(item)
                                    }
                                }
                            }
                            .id(index)
                        }
                    }
                    .padding(.vertical, DesignTokens.Grid.grid2)
                    .padding(.horizontal, DesignTokens.Grid.grid2)
                }
                .onChange(of: viewModel.selectedIndex) { _, newIndex in
                    withAnimation(.easeOut(duration: DesignTokens.Motion.rowSelectDuration)) {
                        proxy.scrollTo(newIndex, anchor: .center)
                    }
                }
            }
        }
    }
}

private struct BannerStripView: View {
    let message: String
    let isError: Bool
    let onDismiss: () -> Void

    var body: some View {
        HStack(spacing: DesignTokens.Grid.grid2) {
            Image(systemName: isError ? "exclamationmark.triangle.fill" : "checkmark.circle.fill")
                .font(.system(size: 12, weight: .medium))
                .foregroundStyle(isError ? DesignTokens.Colors.destructive : DesignTokens.Colors.systemGreen)

            Text(message)
                .font(DesignTokens.Typography.labelSm)
                .foregroundStyle(DesignTokens.Colors.onSurface)
                .lineLimit(1)
                .truncationMode(.tail)

            Spacer(minLength: 0)

            Button(action: onDismiss) {
                Image(systemName: "xmark")
                    .font(.system(size: 10, weight: .semibold))
                    .foregroundStyle(DesignTokens.Colors.onSurfaceMuted)
                    .frame(width: 18, height: 18)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
        }
        .padding(.horizontal, DesignTokens.Grid.grid4)
        .frame(height: DesignTokens.Layout.bannerHeight)
        .background(isError ? DesignTokens.Colors.destructive.opacity(0.12) : DesignTokens.Colors.systemGreen.opacity(0.12))
        .overlay(alignment: .bottom) {
            Rectangle()
                .fill(DesignTokens.Colors.hairlineInner)
                .frame(height: 1)
        }
    }
}
