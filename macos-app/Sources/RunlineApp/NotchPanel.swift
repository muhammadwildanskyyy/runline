import AppKit
import Combine
import SwiftUI

@MainActor
final class NotchPanel: NSPanel {
    private let store: RunlineStore
    private let popupWidth: CGFloat = 500
    private var cancellables: Set<AnyCancellable> = []
    private var globalMouseMonitor: Any?
    private var localKeyMonitor: Any?
    private weak var anchorStatusButton: NSStatusBarButton?

    init(store: RunlineStore) {
        self.store = store
        let initialSize = NSSize(width: 500, height: store.desiredPopupHeight)
        super.init(
            contentRect: NSRect(origin: .zero, size: initialSize),
            styleMask: [.borderless, .nonactivatingPanel],
            backing: .buffered,
            defer: false
        )

        isFloatingPanel = true
        level = .popUpMenu
        collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .transient, .ignoresCycle]
        isOpaque = false
        backgroundColor = .clear
        hasShadow = true
        hidesOnDeactivate = false
        isMovable = false

        let vibrancy = NSVisualEffectView(frame: NSRect(origin: .zero, size: initialSize))
        vibrancy.material = .hudWindow
        vibrancy.blendingMode = .behindWindow
        vibrancy.state = .active
        vibrancy.wantsLayer = true
        vibrancy.layer?.cornerRadius = 14
        vibrancy.layer?.masksToBounds = true
        vibrancy.layer?.borderWidth = 0.5
        vibrancy.layer?.borderColor = NSColor.white.withAlphaComponent(0.16).cgColor

        let hosting = NSHostingView(rootView: NotchHudView(store: store))
        // Prevent NSHostingView intrinsic AutoLayout constraints from blocking NSPanel dynamic resizing.
        hosting.sizingOptions = []
        hosting.translatesAutoresizingMaskIntoConstraints = false
        vibrancy.addSubview(hosting)
        NSLayoutConstraint.activate([
            hosting.leadingAnchor.constraint(equalTo: vibrancy.leadingAnchor),
            hosting.trailingAnchor.constraint(equalTo: vibrancy.trailingAnchor),
            hosting.topAnchor.constraint(equalTo: vibrancy.topAnchor),
            hosting.bottomAnchor.constraint(equalTo: vibrancy.bottomAnchor),
        ])

        contentView = vibrancy

        store.popupHeightSubject
            .removeDuplicates()
            .receive(on: RunLoop.main)
            .sink { [weak self] _ in
                guard let self, self.isVisible else { return }
                let target = self.computePopupFrame(below: self.anchorStatusButton)
                guard abs(target.height - self.frame.height) > 1.5 else { return }
                NSAnimationContext.runAnimationGroup({ ctx in
                    ctx.duration = 0.14
                    ctx.timingFunction = CAMediaTimingFunction(name: .easeOut)
                    self.animator().setFrame(target, display: true)
                }, completionHandler: { [weak self] in
                    Task { @MainActor [weak self] in
                        self?.invalidateShadow()
                    }
                })
            }
            .store(in: &cancellables)
    }

    // Intentionally stay non-activating so opening the HUD/popup never steals focus from the user's editor or terminal.
    // Inline inputs inside the panel would require switching this dynamically; interactive prompts currently use NSAlert sheets.
    override var canBecomeKey: Bool { false }
    override var canBecomeMain: Bool { false }

    func showAnchored(below statusButton: NSStatusBarButton?) {
        anchorStatusButton = statusButton
        let targetFrame = computePopupFrame(below: statusButton)
        setFrame(targetFrame, display: true)
        orderFrontRegardless()
        installDismissMonitors()
        DispatchQueue.main.async { [weak self] in
            guard let self, self.isVisible else { return }
            let synced = self.computePopupFrame(below: self.anchorStatusButton)
            if abs(synced.height - self.frame.height) > 1.0 {
                self.setFrame(synced, display: true)
            }
        }
    }

    func hidePopup() {
        removeDismissMonitors()
        orderOut(nil)
    }

    private func computePopupFrame(below statusButton: NSStatusBarButton?) -> NSRect {
        if let btnWindow = statusButton?.window,
           let screen = btnWindow.screen ?? NSScreen.main ?? NSScreen.screens.first {
            let btnFrame = btnWindow.frame
            let visible = screen.visibleFrame
            let availableBelowMenuBar = max(260, btnFrame.minY - visible.minY - 14)
            let maxScreenHeight = min(visible.height - 24, availableBelowMenuBar)
            let targetHeight = min(max(store.desiredPopupHeight, 180), min(800, maxScreenHeight))

            let rawX = btnFrame.midX - (popupWidth / 2.0)
            let clampedX = min(
                max(rawX, visible.minX + 8),
                visible.maxX - popupWidth - 8
            )
            let originY = max(visible.minY + 8, btnFrame.minY - targetHeight - 6)
            return NSRect(
                origin: NSPoint(x: clampedX, y: originY),
                size: NSSize(width: popupWidth, height: targetHeight)
            )
        }

        if let screen = NSScreen.main ?? NSScreen.screens.first {
            let visible = screen.visibleFrame
            let maxScreenHeight = max(260, visible.height - 24)
            let targetHeight = min(max(store.desiredPopupHeight, 180), min(800, maxScreenHeight))
            let originX = visible.maxX - popupWidth - 12
            let originY = max(visible.minY + 8, visible.maxY - targetHeight - 6)
            return NSRect(
                origin: NSPoint(x: originX, y: originY),
                size: NSSize(width: popupWidth, height: targetHeight)
            )
        }

        return NSRect(origin: .zero, size: NSSize(width: popupWidth, height: store.desiredPopupHeight))
    }

    private func installDismissMonitors() {
        removeDismissMonitors()

        globalMouseMonitor = NSEvent.addGlobalMonitorForEvents(
            matching: [.leftMouseDown, .rightMouseDown]
        ) { [weak self] _ in
            let mouseLoc = NSEvent.mouseLocation
            Task { @MainActor [weak self] in
                guard let self, self.isVisible else { return }
                if self.frame.contains(mouseLoc) {
                    return
                }
                if let btnFrame = self.anchorStatusButton?.window?.frame,
                   btnFrame.contains(mouseLoc) {
                    return
                }
                self.store.closePopup()
            }
        }

        localKeyMonitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [weak self] event in
            if event.keyCode == 53 { // Escape
                Task { @MainActor [weak self] in
                    self?.store.closePopup()
                }
                return nil
            }
            return event
        }
    }

    private func removeDismissMonitors() {
        if let globalMouseMonitor {
            NSEvent.removeMonitor(globalMouseMonitor)
            self.globalMouseMonitor = nil
        }
        if let localKeyMonitor {
            NSEvent.removeMonitor(localKeyMonitor)
            self.localKeyMonitor = nil
        }
    }
}
