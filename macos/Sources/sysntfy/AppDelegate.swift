import AppKit
import SwiftUI
import SysntfyCore
import SysntfyViews

/// Creates the parts of the app once macOS has started it, and connects them.
@MainActor
final class AppDelegate: NSObject, NSApplicationDelegate, NSWindowDelegate {
    private var menuBarItem: MenuBarItem?
    private var settings: (window: NSWindow, form: SettingsForm)?

    func applicationDidFinishLaunching(_ notification: Notification) {
        do {
            let session = try Session(
                directory: .applicationSupportDirectory.appending(path: "sysntfy"))
            menuBarItem = MenuBarItem(session: session) { [weak self] in
                self?.showSettings(of: session)
            }
            NSApp.mainMenu = mainMenu()
        } catch {
            let alert = NSAlert(error: error)
            alert.messageText = "sysntfy cannot open its files"
            alert.informativeText = error.localizedDescription
            alert.runModal()
            NSApp.terminate(nil)
        }
    }

    /// The menus of a menu bar app are never visible, but their shortcuts work. Without them, not
    /// even pasting into a text field would.
    private func mainMenu() -> NSMenu {
        func menu(_ items: [(String, Selector, String)]) -> NSMenuItem {
            let menu = NSMenu()
            for (title, action, key) in items {
                menu.addItem(withTitle: title, action: action, keyEquivalent: key)
            }
            let item = NSMenuItem()
            item.submenu = menu
            return item
        }
        let main = NSMenu()
        main.items = [
            menu([
                ("Close", #selector(NSWindow.performClose), "w"),
                ("Quit sysntfy", #selector(NSApplication.terminate), "q"),
            ]),
            menu([
                ("Undo", Selector(("undo:")), "z"),
                ("Redo", Selector(("redo:")), "Z"),
                ("Cut", #selector(NSText.cut), "x"),
                ("Copy", #selector(NSText.copy(_:)), "c"),
                ("Paste", #selector(NSText.paste), "v"),
                ("Select All", #selector(NSText.selectAll), "a"),
            ]),
        ]
        return main
    }

    private func showSettings(of session: Session) {
        let window = settings?.window ?? settingsWindow(of: session)
        NSApp.activate()
        window.makeKeyAndOrderFront(nil)
    }

    private func settingsWindow(of session: Session) -> NSWindow {
        let form = SettingsForm(session: session)
        let window = NSWindow(
            contentViewController: NSHostingController(rootView: SettingsView(form: form)))
        window.title = "sysntfy Settings"
        window.styleMask = [.titled, .closable]
        window.isReleasedWhenClosed = false
        window.delegate = self
        window.center()
        settings = (window, form)
        return window
    }

    /// Save what was typed. If there is something to say about that, the window stays open the first
    /// time.
    func windowShouldClose(_ window: NSWindow) -> Bool {
        guard let form = settings?.form else { return true }
        let isExplained = form.serverError != nil
        form.saveServer()
        return isExplained || form.serverError == nil
    }

    func windowWillClose(_ notification: Notification) {
        // The next window starts with the settings in use, not with what was typed in this one.
        settings = nil
    }
}
