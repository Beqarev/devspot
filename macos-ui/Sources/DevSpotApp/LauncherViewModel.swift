import AppKit
@preconcurrency import DevSpotCore
import Foundation
import Observation

/// Main-actor UI state container bridging SwiftUI views with async `DevSpotEngine` calls.
@MainActor
@Observable
final class LauncherViewModel {
    private let engine: DevSpotEngine?
    private var persistentStartupWarning: String?
    private var searchTask: Task<Void, Never>?
    private var executionTask: Task<Void, Never>?
    private var noticeTask: Task<Void, Never>?
    private var searchGeneration: UInt64 = 0
    private var lastAppliedQuery: String = ""

    var queryText: String = ""
    var activeModePrefix: String?
    var modeCountLabel: String?
    var items: [FfiActionItem] = []
    var selectedIndex: Int = 0

    var actionMenu: FfiActionMenu?
    var actionMenuTargetItem: FfiActionItem?
    var actionMenuSelectedIndex: Int = 0

    var isVisible: Bool = false
    var statusNotice: String?
    var errorBanner: String?

    var footerLeft: String = "Ready"
    var footerPrimaryLabel: String = "Open"
    var footerSecondaryLabel: String? = "Actions"
    var focusRequestToken: UInt64 = 0

    init() {
        do {
            let createdEngine = try DevSpotEngine()
            self.engine = createdEngine
            let count = createdEngine.pluginCount()
            let noun = count == 1 ? "plugin" : "plugins"
            self.footerLeft = "\(count) \(noun) ready"
            if let warning = createdEngine.startupWarning() {
                self.persistentStartupWarning = warning
                self.errorBanner = warning
            }
        } catch {
            self.engine = nil
            self.errorBanner = Self.formatError(error)
        }
    }

    var selectedItem: FfiActionItem? {
        guard items.indices.contains(selectedIndex) else {
            return nil
        }
        return items[selectedIndex]
    }

    var selectedActionMenuItem: FfiActionItem? {
        guard let menu = actionMenu,
              menu.items.indices.contains(actionMenuSelectedIndex)
        else {
            return nil
        }
        return menu.items[actionMenuSelectedIndex]
    }

    var isModePillActive: Bool {
        activeModePrefix != nil && modeCountLabel != nil && Self.splitPrefixToken(from: queryText) != nil
    }

    var displayFilterText: String {
        if isModePillActive, let split = Self.splitPrefixToken(from: queryText) {
            return split.remainder
        }
        return queryText
    }

    var desiredPanelHeight: CGFloat {
        if actionMenu != nil {
            return DesignTokens.Layout.panelMaxHeight
        }

        let bannerHeight: CGFloat = (errorBanner != nil || statusNotice != nil)
            ? DesignTokens.Layout.bannerHeight
            : 0
        let chromeHeight = DesignTokens.Layout.searchBarHeight + bannerHeight + DesignTokens.Layout.footerHeight

        if items.isEmpty {
            return min(
                DesignTokens.Layout.panelMaxHeight,
                chromeHeight + DesignTokens.Layout.emptyStateHeight
            )
        }

        let rowsHeight = items.reduce(CGFloat(0)) { partial, item in
            let rowHeight = item.statusDot != nil
                ? DesignTokens.Layout.dockerRowHeight
                : DesignTokens.Layout.resultRowHeight
            return partial + rowHeight
        }
        let spacingHeight = CGFloat(max(0, items.count - 1)) * 2
        let listPadding: CGFloat = DesignTokens.Grid.grid2 * 2
        return min(
            DesignTokens.Layout.panelMaxHeight,
            chromeHeight + listPadding + rowsHeight + spacingHeight
        )
    }

    func updateInputText(_ newValue: String) {
        let updatedQuery: String
        if isModePillActive, let split = Self.splitPrefixToken(from: queryText) {
            updatedQuery = split.prefixWithSpace + newValue
        } else {
            updatedQuery = newValue
        }

        guard updatedQuery != queryText else {
            return
        }
        queryText = updatedQuery
        errorBanner = nil
        scheduleSearch()
    }

    func show() {
        isVisible = true
        actionMenu = nil
        actionMenuTargetItem = nil
        actionMenuSelectedIndex = 0
        statusNotice = nil
        if let warning = persistentStartupWarning {
            errorBanner = warning
        } else {
            errorBanner = nil
        }
        focusRequestToken &+= 1
        scheduleSearch()
    }

    func hide() {
        searchTask?.cancel()
        executionTask?.cancel()
        actionMenu = nil
        actionMenuTargetItem = nil
        actionMenuSelectedIndex = 0
        isVisible = false
    }

    func toggle() {
        if isVisible {
            hide()
        } else {
            show()
        }
    }

    func reportStartupError(_ message: String) {
        if persistentStartupWarning == nil {
            persistentStartupWarning = message
        }
        errorBanner = message
    }

    func dismissBanner() {
        errorBanner = nil
        statusNotice = nil
        persistentStartupWarning = nil
    }

    func scheduleSearch() {
        searchTask?.cancel()
        let query = queryText
        searchGeneration &+= 1
        let generation = searchGeneration

        searchTask = Task { [weak self] in
            guard let self, let engine = self.engine else {
                return
            }
            do {
                let response = try await engine.search(query: query)
                guard !Task.isCancelled, self.searchGeneration == generation else {
                    return
                }
                self.applySearchResponse(response, forQuery: query)
            } catch is CancellationError {
                return
            } catch {
                guard !Task.isCancelled, self.searchGeneration == generation else {
                    return
                }
                self.errorBanner = Self.formatError(error)
            }
        }
    }

    func executeSelected() {
        if let menuItem = selectedActionMenuItem {
            executeMenuAction(menuItem)
            return
        }
        guard let item = selectedItem else {
            return
        }
        executeItem(item)
    }

    func executeItem(_ item: FfiActionItem) {
        executionTask?.cancel()
        executionTask = Task { [weak self] in
            guard let self, let engine = self.engine else {
                return
            }
            do {
                let outcome = try await engine.execute(item: item)
                guard !Task.isCancelled else {
                    return
                }
                self.handleOutcome(outcome, targetItem: item)
            } catch is CancellationError {
                return
            } catch {
                guard !Task.isCancelled else {
                    return
                }
                self.errorBanner = Self.formatError(error)
            }
        }
    }

    func openSecondaryActions() {
        guard actionMenu == nil,
              let item = selectedItem,
              item.hasSecondaryActions
        else {
            return
        }

        executionTask?.cancel()
        executionTask = Task { [weak self] in
            guard let self, let engine = self.engine else {
                return
            }
            do {
                let menu = try await engine.secondaryActions(item: item)
                guard !Task.isCancelled else {
                    return
                }
                if let menu {
                    self.actionMenuTargetItem = item
                    self.actionMenu = menu
                    self.actionMenuSelectedIndex = 0
                }
            } catch is CancellationError {
                return
            } catch {
                guard !Task.isCancelled else {
                    return
                }
                self.errorBanner = Self.formatError(error)
            }
        }
    }

    func toggleSecondaryActions() {
        if actionMenu != nil {
            closeActionMenu()
        } else {
            openSecondaryActions()
        }
    }

    func executeMenuAction(_ menuItem: FfiActionItem) {
        executionTask?.cancel()
        executionTask = Task { [weak self] in
            guard let self, let engine = self.engine else {
                return
            }
            do {
                let outcome = try await engine.execute(item: menuItem)
                guard !Task.isCancelled else {
                    return
                }
                self.handleOutcome(outcome, targetItem: self.actionMenuTargetItem ?? menuItem)
            } catch is CancellationError {
                return
            } catch {
                guard !Task.isCancelled else {
                    return
                }
                self.errorBanner = Self.formatError(error)
            }
        }
    }

    func closeActionMenu() {
        actionMenu = nil
        actionMenuTargetItem = nil
        actionMenuSelectedIndex = 0
        focusRequestToken &+= 1
    }

    func selectNext() {
        if let menu = actionMenu {
            guard !menu.items.isEmpty else {
                return
            }
            actionMenuSelectedIndex = (actionMenuSelectedIndex + 1) % menu.items.count
            return
        }

        guard !items.isEmpty else {
            return
        }
        selectedIndex = (selectedIndex + 1) % items.count
    }

    func selectPrevious() {
        if let menu = actionMenu {
            guard !menu.items.isEmpty else {
                return
            }
            actionMenuSelectedIndex = (actionMenuSelectedIndex - 1 + menu.items.count) % menu.items.count
            return
        }

        guard !items.isEmpty else {
            return
        }
        selectedIndex = (selectedIndex - 1 + items.count) % items.count
    }

    func handleEscape() {
        if actionMenu != nil {
            closeActionMenu()
        } else {
            hide()
        }
    }

    @discardableResult
    func handleBackSpaceInEmptyMode() -> Bool {
        guard actionMenu == nil,
              isModePillActive,
              displayFilterText.isEmpty
        else {
            return false
        }

        queryText = ""
        activeModePrefix = nil
        modeCountLabel = nil
        focusRequestToken &+= 1
        scheduleSearch()
        return true
    }

    @discardableResult
    func handleActionMenuShortcut(keyCode: UInt16, characters: String?, modifiers: NSEvent.ModifierFlags) -> Bool {
        guard let menu = actionMenu else {
            return false
        }

        let cleaned = modifiers.intersection([.command, .shift, .option, .control])
        let hint: String?
        if cleaned == .command {
            if keyCode == 51 {
                hint = "⌘⌫"
            } else if let char = characters?.lowercased() {
                switch char {
                case "t": hint = "⌘T"
                case "r": hint = "⌘R"
                case "l": hint = "⌘L"
                case "c": hint = "⌘C"
                default: hint = nil
                }
            } else {
                hint = nil
            }
        } else if cleaned == [.command, .shift], characters?.lowercased() == "o" {
            hint = "⌘⇧O"
        } else {
            hint = nil
        }

        guard let targetHint = hint,
              let matchingItem = menu.items.first(where: { $0.shortcutHint == targetHint })
        else {
            return false
        }

        executeMenuAction(matchingItem)
        return true
    }

    private func applySearchResponse(_ response: FfiSearchResponse, forQuery query: String) {
        let isSameQuery = (query == lastAppliedQuery)
        lastAppliedQuery = query
        let previousSelectedID = selectedItem?.id
        activeModePrefix = response.modePrefix
        modeCountLabel = response.modeCountLabel
        items = response.items
        footerLeft = response.footerLeft
        footerPrimaryLabel = response.footerPrimaryLabel
        footerSecondaryLabel = response.footerSecondaryLabel

        if response.items.isEmpty {
            selectedIndex = 0
        } else if isSameQuery,
                  let previousSelectedID,
                  let preservedIdx = response.items.firstIndex(where: { $0.id == previousSelectedID })
        {
            selectedIndex = preservedIdx
        } else {
            selectedIndex = 0
        }
    }

    private func handleOutcome(_ outcome: FfiExecutionOutcome, targetItem: FfiActionItem) {
        switch outcome {
        case let .copyToClipboard(text, notice, hideAfter):
            let pasteboard = NSPasteboard.general
            pasteboard.clearContents()
            guard pasteboard.setString(text, forType: .string) else {
                errorBanner = "Failed to write text to macOS clipboard."
                return
            }
            actionMenu = nil
            actionMenuTargetItem = nil
            actionMenuSelectedIndex = 0
            if hideAfter {
                hide()
            } else if let notice {
                showStatusNotice(notice)
            }

        case let .runCommand(notice, refreshQuery, hideAfter):
            actionMenu = nil
            actionMenuTargetItem = nil
            actionMenuSelectedIndex = 0
            if hideAfter {
                hide()
            } else {
                if let notice {
                    showStatusNotice(notice)
                }
                if refreshQuery {
                    scheduleSearch()
                }
            }

        case let .showActions(menu):
            actionMenuTargetItem = targetItem
            actionMenu = menu
            actionMenuSelectedIndex = 0

        case let .prefillQuery(query):
            actionMenu = nil
            actionMenuTargetItem = nil
            actionMenuSelectedIndex = 0
            queryText = query
            focusRequestToken &+= 1
            scheduleSearch()

        case .hideWindow:
            hide()

        case .refresh:
            actionMenu = nil
            actionMenuTargetItem = nil
            actionMenuSelectedIndex = 0
            scheduleSearch()
        }
    }

    private func showStatusNotice(_ notice: String) {
        noticeTask?.cancel()
        statusNotice = notice
        noticeTask = Task { [weak self] in
            try? await Task.sleep(for: .seconds(3))
            guard !Task.isCancelled, let self else {
                return
            }
            self.statusNotice = nil
        }
    }

    private static func splitPrefixToken(from text: String) -> (prefixWithSpace: String, remainder: String)? {
        let trimmedLeading = text.drop(while: { $0.isWhitespace })
        guard let wsIndex = trimmedLeading.firstIndex(where: { $0.isWhitespace }) else {
            return nil
        }
        let token = String(trimmedLeading[..<wsIndex])
        guard !token.isEmpty else {
            return nil
        }
        let afterWs = trimmedLeading.index(after: wsIndex)
        let remainder = String(trimmedLeading[afterWs...])
        return (token + " ", remainder)
    }

    private static func formatError(_ error: Error) -> String {
        if let ffiError = error as? FfiError {
            switch ffiError {
            case let .InvalidInput(message):
                return message
            case let .CommandFailed(command, reason):
                return "\(command): \(reason)"
            case let .PermissionDenied(message):
                return message
            case let .Clipboard(message):
                return message
            case let .Internal(message):
                return message
            }
        }
        return error.localizedDescription
    }
}
