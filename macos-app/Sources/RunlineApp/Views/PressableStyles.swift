import SwiftUI

/// Tactile pill button style with immediate spring press animation and clear disabled appearance.
struct TactileButtonStyle: ButtonStyle {
    var prominent: Bool = false
    var tint: Color = .accentColor

    func makeBody(configuration: Configuration) -> some View {
        TactilePillBody(
            configuration: configuration,
            prominent: prominent,
            tint: tint
        )
    }
}

private struct TactilePillBody: View {
    @Environment(\.isEnabled) private var isEnabled
    let configuration: ButtonStyle.Configuration
    let prominent: Bool
    let tint: Color

    var body: some View {
        let activePress = isEnabled && configuration.isPressed
        configuration.label
            .font(.system(size: 11, weight: .medium))
            .padding(.horizontal, 8)
            .padding(.vertical, 3)
            .foregroundStyle(
                isEnabled
                    ? (prominent ? Color.white : Color.primary)
                    : Color.secondary.opacity(0.65)
            )
            .background(
                RoundedRectangle(cornerRadius: 5, style: .continuous)
                    .fill(
                        isEnabled
                            ? (prominent ? tint : Color.primary.opacity(0.09))
                            : Color.primary.opacity(0.05)
                    )
            )
            .overlay(
                RoundedRectangle(cornerRadius: 5, style: .continuous)
                    .strokeBorder(
                        isEnabled
                            ? (prominent ? tint.opacity(0.4) : Color.primary.opacity(0.14))
                            : Color.primary.opacity(0.08),
                        lineWidth: 0.75
                    )
            )
            .contentShape(RoundedRectangle(cornerRadius: 5, style: .continuous))
            .scaleEffect(activePress ? 0.92 : 1.0)
            .opacity(isEnabled ? (activePress ? 0.72 : 1.0) : 0.55)
            .animation(.spring(response: 0.16, dampingFraction: 0.65), value: activePress)
            .onChange(of: configuration.isPressed) { _, pressed in
                if pressed {
                    HoverTooltipManager.shared.dismiss()
                }
            }
    }
}

/// Tactile icon/plain button style with spring scale + opacity press feedback.
struct TactileIconButtonStyle: ButtonStyle {
    var horizontalPadding: CGFloat = 2
    var verticalPadding: CGFloat = 2

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .padding(.horizontal, horizontalPadding)
            .padding(.vertical, verticalPadding)
            .contentShape(Rectangle())
            .scaleEffect(configuration.isPressed ? 0.82 : 1.0)
            .opacity(configuration.isPressed ? 0.62 : 1.0)
            .animation(.spring(response: 0.15, dampingFraction: 0.62), value: configuration.isPressed)
            .onChange(of: configuration.isPressed) { _, pressed in
                if pressed {
                    HoverTooltipManager.shared.dismiss()
                }
            }
    }
}

/// Compact circular spinner for in-flight / cooldown Docker actions.
struct SpinnerCircleView: View {
    var size: CGFloat = 13

    var body: some View {
        ProgressView()
            .progressViewStyle(.circular)
            .controlSize(.small)
            .scaleEffect(0.62)
            .frame(width: size, height: size)
    }
}
