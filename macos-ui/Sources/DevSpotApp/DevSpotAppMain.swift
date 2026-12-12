import AppKit

/// `@main` AppKit entry point configuring `.accessory` mode, menu bar item, `PanelController`, and `Option + Space`.
@main
@MainActor
final class DevSpotAppMain: NSObject, NSApplicationDelegate {
    private var viewModel: LauncherViewModel?
    private var panelController: PanelController?
    private var hotkeyManager: GlobalHotkeyManager?
    private var statusItem: NSStatusItem?

    static func main() {
        let app = NSApplication.shared
        let delegate = DevSpotAppMain()
        app.setActivationPolicy(.accessory)
        app.delegate = delegate
        withExtendedLifetime(delegate) {
            app.run()
        }
    }

    func applicationDidFinishLaunching(_ notification: Notification) {
        let vm = LauncherViewModel()
        let controller = PanelController(viewModel: vm)
        let hotkey = GlobalHotkeyManager { [weak vm] in
            vm?.toggle()
        }

        if let hotkeyError = hotkey.registerOptionSpace() {
            vm.reportStartupError(hotkeyError)
        }

        self.viewModel = vm
        self.panelController = controller
        self.hotkeyManager = hotkey

        setupMainMenu()
        setupStatusItem()
        vm.show()
    }

    private func setupMainMenu() {
        let mainMenu = NSMenu()
        let editMenuItem = NSMenuItem()
        let editMenu = NSMenu(title: "Edit")
        editMenu.addItem(withTitle: "Undo", action: Selector(("undo:")), keyEquivalent: "z")
        editMenu.addItem(withTitle: "Redo", action: Selector(("redo:")), keyEquivalent: "Z")
        editMenu.addItem(.separator())
        editMenu.addItem(withTitle: "Cut", action: #selector(NSText.cut(_:)), keyEquivalent: "x")
        editMenu.addItem(withTitle: "Copy", action: #selector(NSText.copy(_:)), keyEquivalent: "c")
        editMenu.addItem(withTitle: "Paste", action: #selector(NSText.paste(_:)), keyEquivalent: "v")
        editMenu.addItem(withTitle: "Select All", action: #selector(NSText.selectAll(_:)), keyEquivalent: "a")
        editMenuItem.submenu = editMenu
        mainMenu.addItem(editMenuItem)
        NSApplication.shared.mainMenu = mainMenu
    }

    func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows flag: Bool) -> Bool {
        viewModel?.show()
        return false
    }

    func applicationWillTerminate(_ notification: Notification) {
        hotkeyManager?.unregister()
    }

    private func setupStatusItem() {
        let item = NSStatusBar.system.statusItem(withLength: NSStatusItem.variableLength)
        if let button = item.button {
            if let image = NSImage(
                systemSymbolName: "sparkle.magnifyingglass",
                accessibilityDescription: "devspot"
            ) {
                image.isTemplate = true
                button.image = image
            } else {
                button.title = "devspot"
            }
            button.toolTip = "devspot (⌥Space)"
        }

        let menu = NSMenu()
        let openItem = NSMenuItem(
            title: "Open devspot (⌥Space)",
            action: #selector(openLauncher),
            keyEquivalent: ""
        )
        openItem.target = self
        menu.addItem(openItem)

        menu.addItem(.separator())

        let quitItem = NSMenuItem(
            title: "Quit devspot",
            action: #selector(quitApp),
            keyEquivalent: "q"
        )
        quitItem.target = self
        menu.addItem(quitItem)

        item.menu = menu
        self.statusItem = item
    }

    @objc private func openLauncher() {
        viewModel?.show()
    }

    @objc private func quitApp() {
        NSApplication.shared.terminate(nil)
    }
}
