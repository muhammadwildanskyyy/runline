import AppKit
import SwiftUI

/// Manages a single popup-wide delayed hover tooltip that appears only after hovering for >= 2 seconds.
@MainActor
final class HoverTooltipManager: ObservableObject {
    static let shared = HoverTooltipManager()

    /// Minimum continuous hover duration before showing the tooltip (2.0 seconds).
    private static let hoverDelayNs: UInt64 = 2_000_000_000

    @Published private(set) var activeText: String?
    @Published private(set) var anchorPoint: CGPoint = .zero
    @Published private(set) var panelSize: CGSize = CGSize(width: 460, height: 320)

    private var hoveredKey: String?
    private var delayTask: Task<Void, Never>?

    private init() {}

    func beginHover(text: String) {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }

        if hoveredKey == trimmed, activeText == trimmed {
            return
        }

        delayTask?.cancel()
        activeText = nil
        hoveredKey = trimmed

        delayTask = Task { @MainActor [weak self] in
            try? await Task.sleep(nanoseconds: Self.hoverDelayNs)
            guard let self, !Task.isCancelled, self.hoveredKey == trimmed else { return }
            self.captureCursorInPanel()
            self.activeText = trimmed
        }
    }

    func endHover(text: String) {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard hoveredKey == trimmed else { return }
        dismiss()
    }

    func dismiss() {
        delayTask?.cancel()
        delayTask = nil
        hoveredKey = nil
        if activeText != nil {
            activeText = nil
        }
    }

    private func captureCursorInPanel() {
        let panel = NSApp.windows.first { $0 is NotchPanel && $0.isVisible }
            ?? NSApp.windows.first { $0.isVisible }
        guard let panel, let contentView = panel.contentView else { return }

        let bounds = contentView.bounds.size
        let screenPoint = NSEvent.mouseLocation
        let windowPoint = panel.convertPoint(fromScreen: screenPoint)
        let swiftUIPoint = CGPoint(
            x: max(0, min(bounds.width, windowPoint.x)),
            y: max(0, min(bounds.height, bounds.height - windowPoint.y))
        )

        panelSize = bounds
        anchorPoint = swiftUIPoint
    }
}

/// Floating tooltip bubble rendered at the top level of `NotchHudView` so it never clips inside ScrollViews.
struct HoverTooltipOverlay: View {
    @ObservedObject private var manager = HoverTooltipManager.shared

    var body: some View {
        if let text = manager.activeText {
            let maxBubbleWidth: CGFloat = 250
            let estimatedHalfWidth: CGFloat = min(maxBubbleWidth, max(120, CGFloat(text.count) * 5.8)) / 2.0
            let clampedX = min(
                max(estimatedHalfWidth + 12, manager.anchorPoint.x),
                max(estimatedHalfWidth + 12, manager.panelSize.width - estimatedHalfWidth - 12)
            )
            let showBelow = manager.anchorPoint.y < 64
            let targetY = showBelow
                ? min(manager.panelSize.height - 24, manager.anchorPoint.y + 28)
                : max(24, manager.anchorPoint.y - 30)

            HStack(alignment: .top, spacing: 5) {
                Image(systemName: "info.circle.fill")
                    .font(.system(size: 10))
                    .foregroundStyle(.cyan)
                    .padding(.top, 1)
                Text(text)
                    .font(.system(size: 10.5, weight: .medium))
                    .foregroundStyle(.white)
                    .fixedSize(horizontal: false, vertical: true)
                    .multilineTextAlignment(.leading)
            }
            .padding(.horizontal, 8)
            .padding(.vertical, 6)
            .frame(maxWidth: maxBubbleWidth, alignment: .leading)
            .background(
                RoundedRectangle(cornerRadius: 7, style: .continuous)
                    .fill(Color(nsColor: .windowBackgroundColor).opacity(0.95))
            )
            .overlay(
                RoundedRectangle(cornerRadius: 7, style: .continuous)
                    .strokeBorder(Color.cyan.opacity(0.45), lineWidth: 0.9)
            )
            .shadow(color: .black.opacity(0.45), radius: 8, x: 0, y: 3)
            .position(x: clampedX, y: targetY)
            .allowsHitTesting(false)
            .transition(.opacity.combined(with: .scale(scale: 0.96)))
            .animation(.easeOut(duration: 0.14), value: manager.activeText)
        }
    }
}

extension View {
    /// Shows an action explanation tooltip after hovering continuously for at least 2 seconds.
    func delayedTooltip(_ text: String) -> some View {
        onHover { hovering in
            if hovering {
                HoverTooltipManager.shared.beginHover(text: text)
            } else {
                HoverTooltipManager.shared.endHover(text: text)
            }
        }
    }
}
