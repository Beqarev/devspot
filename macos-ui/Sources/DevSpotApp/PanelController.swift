import AppKit
import QuartzCore
import SwiftUI

/// Borderless, non-activating floating panel hosting the `devspot` HUD.
final class SpotlightPanel: NSPanel {
    init(contentRect: NSRect) {
        super.init(
            contentRect: contentRect,
            styleMask: [.borderless, .nonactivatingPanel, .fullSizeContentView],
            backing: .buffered,
            defer: false
        )
        level = .floating
        collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .transient]
        isOpaque = false
        backgroundColor = .clear
        hasShadow = true
        isMovableByWindowBackground = false
        hidesOnDeactivate = false
        animationBehavior = .none
    }

    override var canBecomeKey: Bool {
        true
    }

    override var canBecomeMain: Bool {
        false
    }
}

/// Manages `SpotlightPanel` geometry, 160ms show/hide transitions, resign-key hiding, and local key navigation.
@MainActor
final class PanelController {
    private let viewModel: LauncherViewModel
    private let panel: SpotlightPanel
    private let hostingView: NSHostingView<SpotlightView>

    nonisolated(unsafe) private var keyMonitor: Any?
    nonisolated(unsafe) private var resignKeyObserver: NSObjectProtocol?

    private var isShowingPanel = false
    private var visibilityGeneration: UInt64 = 0
    private var anchoredTopY: CGFloat?

    init(viewModel: LauncherViewModel) {
        self.viewModel = viewModel
        let initialRect = NSRect(
            x: 0,
            y: 0,
            width: DesignTokens.Layout.panelWidth,
            height: viewModel.desiredPanelHeight
        )
        self.panel = SpotlightPanel(contentRect: initialRect)

        let rootView = SpotlightView(viewModel: viewModel)
        self.hostingView = NSHostingView(rootView: rootView)
        self.hostingView.wantsLayer = true
        self.hostingView.layer?.backgroundColor = NSColor.clear.cgColor

        self.panel.contentView = self.hostingView

        installResignKeyObserver()
        installKeyMonitor()
        observeViewModel()
    }

    deinit {
        if let keyMonitor {
            NSEvent.removeMonitor(keyMonitor)
        }
        if let resignKeyObserver {
            NotificationCenter.default.removeObserver(resignKeyObserver)
        }
    }

    private func installResignKeyObserver() {
        resignKeyObserver = NotificationCenter.default.addObserver(
            forName: NSWindow.didResignKeyNotification,
            object: panel,
            queue: .main
        ) { [weak self] _ in
            MainActor.assumeIsolated {
                guard let self, self.isShowingPanel else {
                    return
                }
                self.viewModel.hide()
            }
        }
    }

    private func installKeyMonitor() {
        keyMonitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [weak self] event in
            guard let self else {
                return event
            }
            return self.handleKeyDown(event)
        }
    }

    private func observeViewModel() {
        withObservationTracking {
            _ = viewModel.isVisible
            _ = viewModel.desiredPanelHeight
        } onChange: { [weak self] in
            Task { @MainActor [weak self] in
                guard let self else {
                    return
                }
                self.syncPanelWithViewModel()
                self.observeViewModel()
            }
        }
    }

    private func syncPanelWithViewModel() {
        if viewModel.isVisible && !isShowingPanel {
            showPanel()
        } else if !viewModel.isVisible && isShowingPanel {
            hidePanel()
        } else if isShowingPanel {
            updatePanelFrame()
        }
    }

    private func showPanel() {
        visibilityGeneration &+= 1
        isShowingPanel = true
        anchoredTopY = nil
        updatePanelFrame()

        panel.alphaValue = 0
        panel.orderFrontRegardless()
        panel.makeKey()

        NSAnimationContext.runAnimationGroup { context in
            context.duration = DesignTokens.Motion.panelAppearDuration
            context.timingFunction = CAMediaTimingFunction(controlPoints: 0.2, 0, 0, 1)
            panel.animator().alphaValue = 1
        }
    }

    private func hidePanel() {
        visibilityGeneration &+= 1
        let expectedGeneration = visibilityGeneration
        isShowingPanel = false
        anchoredTopY = nil

        NSAnimationContext.runAnimationGroup { context in
            context.duration = DesignTokens.Motion.panelAppearDuration
            context.timingFunction = CAMediaTimingFunction(controlPoints: 0.2, 0, 0, 1)
            panel.animator().alphaValue = 0
        } completionHandler: { [weak self] in
            Task { @MainActor [weak self] in
                guard let self,
                      self.visibilityGeneration == expectedGeneration,
                      !self.isShowingPanel
                else {
                    return
                }
                self.panel.orderOut(nil)
            }
        }
    }

    private func updatePanelFrame() {
        let targetHeight = viewModel.desiredPanelHeight
        let targetWidth = DesignTokens.Layout.panelWidth
        let screen = activeScreen()
        let visibleFrame = screen?.visibleFrame ?? NSRect(x: 0, y: 0, width: 1280, height: 800)

        let topY: CGFloat
        if let existingTopY = anchoredTopY {
            topY = existingTopY
        } else {
            // Anchor the top edge where a full 460pt HUD sits vertically centered on the active screen.
            topY = visibleFrame.midY + (DesignTokens.Layout.panelMaxHeight / 2.0)
            anchoredTopY = topY
        }

        let originX = round(visibleFrame.midX - (targetWidth / 2.0))
        let originY = round(topY - targetHeight)
        let frame = NSRect(x: originX, y: originY, width: targetWidth, height: targetHeight)
        panel.setFrame(frame, display: true)
    }

    private func activeScreen() -> NSScreen? {
        let mouseLocation = NSEvent.mouseLocation
        return NSScreen.screens.first { NSMouseInRect(mouseLocation, $0.frame, false) }
            ?? NSScreen.main
            ?? NSScreen.screens.first
    }

    private func handleKeyDown(_ event: NSEvent) -> NSEvent? {
        guard panel.isVisible, panel.isKeyWindow else {
            return event
        }

        if let textView = panel.firstResponder as? NSTextView, textView.hasMarkedText() {
            return event
        }

        let cleanedModifiers = event.modifierFlags.intersection([.command, .shift, .option, .control])

        if viewModel.actionMenu != nil {
            if viewModel.handleActionMenuShortcut(
                keyCode: event.keyCode,
                characters: event.charactersIgnoringModifiers,
                modifiers: event.modifierFlags
            ) {
                return nil
            }

            switch event.keyCode {
            case 126: // Up Arrow
                viewModel.selectPrevious()
                return nil
            case 125: // Down Arrow
                viewModel.selectNext()
                return nil
            case 36, 76: // Return / Keypad Enter
                viewModel.executeSelected()
                return nil
            case 53: // Escape
                viewModel.handleEscape()
                return nil
            case 48: // Tab
                viewModel.closeActionMenu()
                return nil
            default:
                if cleanedModifiers == .command,
                   event.charactersIgnoringModifiers?.lowercased() == "k"
                {
                    viewModel.toggleSecondaryActions()
                    return nil
                }
                return nil
            }
        }

        if cleanedModifiers == .command,
           let key = event.charactersIgnoringModifiers?.lowercased()
        {
            switch key {
            case "k":
                viewModel.toggleSecondaryActions()
                return nil
            case "a":
                if NSApp.sendAction(#selector(NSText.selectAll(_:)), to: nil, from: nil) {
                    return nil
                }
            case "c":
                if NSApp.sendAction(#selector(NSText.copy(_:)), to: nil, from: nil) {
                    return nil
                }
            case "v":
                if NSApp.sendAction(#selector(NSText.paste(_:)), to: nil, from: nil) {
                    return nil
                }
            case "x":
                if NSApp.sendAction(#selector(NSText.cut(_:)), to: nil, from: nil) {
                    return nil
                }
            case "z":
                if NSApp.sendAction(Selector(("undo:")), to: nil, from: nil) {
                    return nil
                }
            default:
                break
            }
        }

        switch event.keyCode {
        case 126: // Up Arrow
            viewModel.selectPrevious()
            return nil
        case 125: // Down Arrow
            viewModel.selectNext()
            return nil
        case 36, 76: // Return / Keypad Enter
            viewModel.executeSelected()
            return nil
        case 48: // Tab
            if cleanedModifiers.isEmpty {
                viewModel.openSecondaryActions()
                return nil
            }
            return event
        case 53: // Escape
            viewModel.handleEscape()
            return nil
        case 51: // Backspace
            if cleanedModifiers.isEmpty, viewModel.handleBackSpaceInEmptyMode() {
                return nil
            }
            return event
        default:
            return event
        }
    }
}
