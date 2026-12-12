import DevSpotCore
import SwiftUI

/// Centralized visual tokens and pure FFI display mappings matching `DESIGN.md`.
enum DesignTokens {
    enum Colors {
        static let primary = Color(hex: 0x005DB8)
        static let onPrimary = Color(hex: 0xFFFFFF)
        static let systemBlue = Color(hex: 0x0A84FF)
        static let systemCyan = Color(hex: 0x64D2FF)
        static let systemGreen = Color(hex: 0x30D158)
        static let systemIndigo = Color(hex: 0x5E5CE6)
        static let systemOrange = Color(hex: 0xFF9F0A)
        static let systemTeal = Color(hex: 0x30B0C7)
        static let systemGray = Color(hex: 0x8E8E93)
        static let surfaceContainer = Color(hex: 0x2C2C2E)
        static let onSurface = Color(hex: 0xFFFFFF)
        static let onSurfaceMuted = Color(hex: 0xAEAEB2)
        static let onSurfaceVariant = Color(hex: 0x8E8E93)
        static let outline = Color(hex: 0x3A3A3C)
        static let destructive = Color(hex: 0xFF453A)

        static let rowSelected = Color.white.opacity(0.10)
        static let rowHover = Color.white.opacity(0.06)
        static let popoverHover = Color.white.opacity(0.08)
        static let hairlineOuter = Color.white.opacity(0.12)
        static let hairlineInner = Color.white.opacity(0.08)

        static let dockerPillFill = systemBlue.opacity(0.20)
        static let runningBadgeFill = systemGreen.opacity(0.15)
        static let popoverTint = surfaceContainer.opacity(0.35)
    }

    enum Typography {
        static let headlineMd = Font.system(size: 16, weight: .medium)
        static let titleSm = Font.system(size: 14, weight: .semibold)
        static let bodySm = Font.system(size: 13, weight: .regular)
        static let labelMd = Font.system(size: 12, weight: .medium)
        static let labelSm = Font.system(size: 11, weight: .medium)
        static let monoSm = Font.system(size: 12, weight: .regular, design: .monospaced)
        static let monoXs = Font.system(size: 11, weight: .medium, design: .monospaced)

        static let headlineTracking: CGFloat = -0.2
        static let titleTracking: CGFloat = -0.1
    }

    enum Grid {
        static let grid1: CGFloat = 4
        static let grid2: CGFloat = 8
        static let grid3: CGFloat = 12
        static let grid4: CGFloat = 16
        static let grid5: CGFloat = 20
        static let grid6: CGFloat = 24
    }

    enum Radius {
        static let keycap: CGFloat = 4
        static let pill: CGFloat = 6
        static let row: CGFloat = 8
        static let popover: CGFloat = 10
        static let panel: CGFloat = 14
    }

    enum Layout {
        static let panelWidth: CGFloat = 680
        static let panelMaxHeight: CGFloat = 460
        static let searchBarHeight: CGFloat = 56
        static let footerHeight: CGFloat = 34
        static let bannerHeight: CGFloat = 34
        static let resultRowHeight: CGFloat = 44
        static let dockerRowHeight: CGFloat = 48
        static let popoverWidth: CGFloat = 280
        static let actionRowHeight: CGFloat = 32
        static let emptyStateHeight: CGFloat = 84
    }

    enum Motion {
        static let rowSelectDuration: TimeInterval = 0.08
        static let panelAppearDuration: TimeInterval = 0.16
    }

    /// Maps semantic `FfiIconHint` values to native macOS SF Symbol names.
    static func symbolName(for hint: FfiIconHint) -> String {
        switch hint {
        case .folder:
            "folder.fill"
        case .app:
            "macwindow"
        case .document:
            "doc.text.fill"
        case .docker:
            "shippingbox.fill"
        case .config:
            "gearshape.fill"
        case .editor:
            "chevron.left.forwardslash.chevron.right"
        case .terminal:
            "terminal.fill"
        case .finder:
            "folder.fill"
        case .copy:
            "doc.on.doc.fill"
        case .play:
            "play.fill"
        case .stop:
            "stop.fill"
        case .restart:
            "arrow.clockwise"
        case .logs:
            "doc.plaintext.fill"
        case .trash:
            "trash.fill"
        }
    }

    /// Maps semantic `FfiIconHint` values to Apple HIG vibrancy accent colors.
    static func symbolColor(for hint: FfiIconHint) -> Color {
        switch hint {
        case .app, .terminal:
            Colors.systemCyan
        case .folder, .finder, .editor, .stop, .restart:
            Colors.systemOrange
        case .document, .logs:
            Colors.systemIndigo
        case .docker:
            Colors.systemBlue
        case .config, .copy:
            Colors.onSurfaceMuted
        case .play:
            Colors.systemGreen
        case .trash:
            Colors.destructive
        }
    }

    /// Maps `FfiItemCategory` to its short right-aligned tag label.
    static func categoryLabel(for category: FfiItemCategory) -> String {
        switch category {
        case .repo:
            "Repo"
        case .app:
            "App"
        case .file:
            "File"
        case .config:
            "Config"
        case .docker:
            "Docker"
        case .action:
            "Action"
        case .utilityAction:
            "Utility"
        }
    }

    /// Maps `FfiStatusDot` to its indicator color.
    static func statusColor(for dot: FfiStatusDot) -> Color {
        switch dot {
        case .running:
            Colors.systemGreen
        case .stopped:
            Colors.systemGray
        }
    }
}

extension Color {
    init(hex: UInt32, opacity: Double = 1.0) {
        let red = Double((hex >> 16) & 0xFF) / 255.0
        let green = Double((hex >> 8) & 0xFF) / 255.0
        let blue = Double(hex & 0xFF) / 255.0
        self.init(.sRGB, red: red, green: green, blue: blue, opacity: opacity)
    }
}

/// Native macOS-styled keycap pill (`ESC`, `↵`, `Tab`, `⌘K`, `↑↓`).
struct KeycapBadge: View {
    let label: String

    var body: some View {
        Text(label)
            .font(DesignTokens.Typography.monoXs)
            .foregroundStyle(DesignTokens.Colors.onSurfaceMuted)
            .padding(.horizontal, 6)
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
}
