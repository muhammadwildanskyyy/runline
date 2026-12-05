import AppKit
import Combine
import UserNotifications

@MainActor
final class AppDelegate: NSObject, NSApplicationDelegate, UNUserNotificationCenterDelegate {
    private var store: RunlineStore?
    private var popupPanel: NotchPanel?
    private var statusItem: NSStatusItem?
    private var contextMenu: NSMenu?
    private var statusMenuItem: NSMenuItem?
    private var toggleMenuItem: NSMenuItem?
    private var hotkeyMonitor: GlobalHotkeyMonitor?
    private var cancellables: Set<AnyCancellable> = []

    func applicationDidFinishLaunching(_ notification: Notification) {
        setupMainMenuForClipboardShortcuts()

        if let appIcon = BrandAssets.appIcon {
            NSApp.applicationIconImage = appIcon
        }

        let store = RunlineStore()
        self.store = store

        setupNotifications(store: store)

        // Create popup panel hidden by default; only shown when Menu Bar icon is clicked or hotkey pressed.
        let panel = NotchPanel(store: store)
        self.popupPanel = panel

        store.onPopupVisibilityChanged = { [weak self] isOpen in
            guard let self else { return }
            if isOpen {
                self.popupPanel?.showAnchored(below: self.statusItem?.button)
                self.statusItem?.button?.highlight(true)
            } else {
                self.popupPanel?.hidePopup()
                self.statusItem?.button?.highlight(false)
            }
        }

        store.onQuitRequested = { [weak self] in
            self?.quitApp()
        }

        let monitor = GlobalHotkeyMonitor()
        monitor.register(hotkeyString: store.snapshot.globalHotkey) { [weak store] in
            store?.togglePopup()
        }
        self.hotkeyMonitor = monitor

        setupStatusBar(store: store)
    }

    func applicationWillTerminate(_ notification: Notification) {
        hotkeyMonitor?.unregister()
        popupPanel?.hidePopup()
        store?.shutdown()
    }

    private func setupMainMenuForClipboardShortcuts() {
        let mainMenu = NSMenu()
        let editItem = NSMenuItem()
        editItem.submenu = {
            let menu = NSMenu(title: "Edit")
            menu.addItem(withTitle: "Undo", action: Selector(("undo:")), keyEquivalent: "z")
            menu.addItem(withTitle: "Redo", action: Selector(("redo:")), keyEquivalent: "Z")
            menu.addItem(NSMenuItem.separator())
            menu.addItem(withTitle: "Cut", action: #selector(NSText.cut(_:)), keyEquivalent: "x")
            menu.addItem(withTitle: "Copy", action: #selector(NSText.copy(_:)), keyEquivalent: "c")
            menu.addItem(withTitle: "Paste", action: #selector(NSText.paste(_:)), keyEquivalent: "v")
            menu.addItem(withTitle: "Select All", action: #selector(NSText.selectAll(_:)), keyEquivalent: "a")
            return menu
        }()
        mainMenu.addItem(editItem)
        NSApp.mainMenu = mainMenu
    }

    private func setupNotifications(store: RunlineStore) {
        guard Bundle.main.bundleIdentifier != nil else { return }

        let center = UNUserNotificationCenter.current()
        center.delegate = self

        let restartAction = UNNotificationAction(
            identifier: "RESTART_CONTAINER",
            title: "Restart Container",
            options: [.foreground]
        )
        let crashCategory = UNNotificationCategory(
            identifier: "CONTAINER_CRASH",
            actions: [restartAction],
            intentIdentifiers: []
        )
        center.setNotificationCategories([crashCategory])
        center.requestAuthorization(options: [.alert, .sound]) { _, _ in }

        store.onAlertReceived = { alert in
            let content = UNMutableNotificationContent()
            content.title = alert.title
            content.body = alert.body
            content.sound = .default
            if let cid = alert.containerId {
                content.categoryIdentifier = "CONTAINER_CRASH"
                content.userInfo = ["container_id": cid]
            }
            let req = UNNotificationRequest(
                identifier: "\(alert.id)-\(Date().timeIntervalSince1970)",
                content: content,
                trigger: nil
            )
            center.add(req)
        }
    }

    nonisolated func userNotificationCenter(
        _ center: UNUserNotificationCenter,
        didReceive response: UNNotificationResponse
    ) async {
        let actionId = response.actionIdentifier
        let containerId = response.notification.request.content.userInfo["container_id"] as? String
        if actionId == "RESTART_CONTAINER", let containerId {
            await MainActor.run {
                self.store?.restartContainer(id: containerId)
            }
        }
    }

    nonisolated func userNotificationCenter(
        _ center: UNUserNotificationCenter,
        willPresent notification: UNNotification
    ) async -> UNNotificationPresentationOptions {
        [.banner, .sound]
    }

    private func setupStatusBar(store: RunlineStore) {
        let item = NSStatusBar.system.statusItem(withLength: NSStatusItem.variableLength)
        if let button = item.button {
            button.target = self
            button.action = #selector(handleStatusItemClick(_:))
            button.sendAction(on: [.leftMouseUp, .rightMouseUp])
            button.imagePosition = .imageLeading
        }
        updateStatusButton(item: item, snapshot: store.snapshot)

        let menu = NSMenu()
        let statusLine = NSMenuItem(title: store.snapshot.statusText, action: nil, keyEquivalent: "")
        statusLine.isEnabled = false
        menu.addItem(statusLine)
        self.statusMenuItem = statusLine

        menu.addItem(.separator())

        let toggleItem = NSMenuItem(
            title: "Open / Close Popup (\(store.snapshot.globalHotkey))",
            action: #selector(togglePopupAction),
            keyEquivalent: ""
        )
        toggleItem.target = self
        menu.addItem(toggleItem)
        self.toggleMenuItem = toggleItem

        let refreshItem = NSMenuItem(
            title: "Refresh Now",
            action: #selector(refreshNow),
            keyEquivalent: "r"
        )
        refreshItem.target = self
        menu.addItem(refreshItem)

        menu.addItem(.separator())

        let quitItem = NSMenuItem(
            title: "Quit Runline",
            action: #selector(quitApp),
            keyEquivalent: "q"
        )
        quitItem.target = self
        menu.addItem(quitItem)

        self.contextMenu = menu
        self.statusItem = item

        store.$snapshot
            .receive(on: RunLoop.main)
            .sink { [weak self] snapshot in
                guard let self, let item = self.statusItem else { return }
                self.updateStatusButton(item: item, snapshot: snapshot)
                self.statusMenuItem?.title = snapshot.statusText
                self.toggleMenuItem?.title = "Open / Close Popup (\(snapshot.globalHotkey))"
            }
            .store(in: &cancellables)
    }

    private func updateStatusButton(item: NSStatusItem, snapshot: FfiUiSnapshot) {
        guard let button = item.button else { return }

        let icon: NSImage?
        if snapshot.unhealthyContainers > 0 || snapshot.statusLevel == .error {
            icon = NSImage(systemSymbolName: "exclamationmark.triangle.fill", accessibilityDescription: "Runline error")
            icon?.isTemplate = true
        } else if snapshot.decodedClip != nil {
            icon = NSImage(systemSymbolName: "wand.and.stars", accessibilityDescription: "Runline decoded clipboard")
            icon?.isTemplate = true
        } else {
            icon = BrandAssets.menuBarIcon
                ?? NSImage(systemSymbolName: "waveform.path.ecg", accessibilityDescription: "Runline")
            icon?.isTemplate = true
        }
        button.image = icon

        if let build = snapshot.activeBuild {
            button.title = " \(build.elapsedSecs)s"
        } else if snapshot.dockerAvailable && snapshot.runningContainers > 0 {
            button.title = " \(snapshot.runningContainers)"
        } else {
            button.title = ""
        }
        button.toolTip = snapshot.statusText
    }

    @objc private func handleStatusItemClick(_ sender: NSStatusBarButton) {
        let event = NSApp.currentEvent
        let isRightClick = event?.type == .rightMouseUp
            || (event?.modifierFlags.contains(.control) == true)

        if isRightClick, let menu = contextMenu, let item = statusItem {
            store?.closePopup()
            item.menu = menu
            sender.performClick(nil)
            item.menu = nil
        } else {
            store?.togglePopup()
        }
    }

    @objc private func togglePopupAction() {
        store?.togglePopup()
    }

    @objc private func refreshNow() {
        store?.refreshNow()
    }

    @objc private func quitApp() {
        hotkeyMonitor?.unregister()
        popupPanel?.hidePopup()
        store?.shutdown()
        NSApp.terminate(nil)
    }
}
