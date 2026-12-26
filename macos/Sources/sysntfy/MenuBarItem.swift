import AppKit
import SwiftUI
import SysntfyCore

/// The icon in the menu bar, with its popover and its menu.
@MainActor
final class MenuBarItem: NSObject, NSPopoverDelegate {
    private let session: Session
    private let showSettings: () -> Void
    private let item = NSStatusBar.system.statusItem(withLength: NSStatusItem.variableLength)
    private let popover = NSPopover()

    /// - Parameters:
    ///   - session: What to show
    ///   - showSettings: Opens the settings window
    init(session: Session, showSettings: @escaping () -> Void) {
        self.session = session
        self.showSettings = showSettings
        super.init()
        // A transient popover closes when the user clicks elsewhere.
        popover.behavior = .transient
        popover.delegate = self
        item.button?.target = self
        item.button?.action = #selector(click)
        // The menu waits for the release: if it opened during the press, the button would never see
        // the release, and would ignore the next click.
        item.button?.sendAction(on: [.leftMouseDown, .rightMouseUp])
        update()
    }

    private func draw() {
        let isOnline = session.status == .online
        let count = session.unread.count
        // The popover stays centered below the icon, which gets narrower as the count goes down.
        // Keep its width meanwhile, so that "Delete" does not move away from the mouse.
        let minWidth = popover.isShown ? item.button?.image?.size.width ?? 0 : 0
        item.button?.image = MenuBarIcon.draw(count: count, isOnline: isOnline, minWidth: minWidth)
        let state =
            switch (isOnline, count) {
            case (false, _): "offline"
            case (true, 0): "no unread messages"
            case (true, _): "\(count) unread"
            }
        item.button?.toolTip = "ntfy: \(state)"
        item.button?.setAccessibilityLabel("ntfy: \(state)")
    }

    /// Draw the icon now, and again whenever something that it shows has changed.
    private func update() {
        withObservationTracking {
            draw()
        } onChange: { [weak self] in
            // This runs just before the change, so wait until it is done.
            Task { @MainActor in self?.update() }
        }
    }

    @objc private func click() {
        let event = NSApp.currentEvent
        if event?.type == .rightMouseUp || event?.modifierFlags.contains(.control) == true {
            popover.close()
            showMenu()
        } else if popover.isShown {
            popover.close()
        } else {
            showPopover()
        }
    }

    private func showPopover() {
        guard let button = item.button else { return }
        session.loadHistory()
        let history = HistoryView(session: session) { [weak self] in self?.openSettings() }
        popover.contentViewController = NSHostingController(rootView: history)
        popover.show(relativeTo: button.bounds, of: button, preferredEdge: .minY)
        NSApp.activate()
        popover.contentViewController?.view.window?.makeKey()
    }

    func popoverDidClose(_ notification: Notification) {
        popover.contentViewController = nil
        session.unloadHistory()
        draw()
    }

    private func showMenu() {
        let menu = NSMenu()
        // Without this, macOS would disable or enable the items by itself.
        menu.autoenablesItems = false
        func add(_ title: String, _ action: Selector, key: String = "", target: AnyObject?) {
            let item = menu.addItem(withTitle: title, action: action, keyEquivalent: key)
            item.target = target
        }
        add("Mark All as Read", #selector(markAllRead), target: self)
        menu.items.last?.isEnabled = session.unread.count > 0
        menu.addItem(.separator())
        add("Settings…", #selector(openSettings), key: ",", target: self)
        add("Quit sysntfy", #selector(NSApplication.terminate), key: "q", target: NSApp)
        // Not `item.menu`, which would also open the menu on a left click.
        if let button = item.button {
            menu.popUp(positioning: nil, at: NSPoint(x: 0, y: button.bounds.maxY + 4), in: button)
        }
    }

    @objc private func markAllRead() {
        session.markAllRead()
    }

    @objc private func openSettings() {
        popover.close()
        showSettings()
    }
}
