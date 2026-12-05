import SwiftUI

struct NotchHudView: View {
    @ObservedObject var store: RunlineStore

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            VStack(alignment: .leading, spacing: 8) {
                // Popup Header Bar
                HStack(spacing: 8) {
                    Circle()
                        .fill(statusColor)
                        .frame(width: 8, height: 8)
                        .padding(3)
                        .contentShape(Circle())
                        .delayedTooltip(overallStatusTooltip)

                    if let appLogo = BrandAssets.appIcon {
                        Image(nsImage: appLogo)
                            .resizable()
                            .interpolation(.high)
                            .frame(width: 16, height: 16)
                            .accessibilityLabel("Runline")
                    } else {
                        Image(systemName: "waveform.path.ecg")
                            .font(.system(size: 12, weight: .semibold))
                    }

                    if let build = store.snapshot.activeBuild {
                        BuildTimerPill(build: build)
                    } else {
                        Text(store.snapshot.statusText)
                            .font(.system(size: 12, weight: .semibold, design: .rounded))
                            .lineLimit(1)
                            .truncationMode(.tail)
                    }

                    Spacer(minLength: 4)

                    ciBadge

                    if store.snapshot.telemetry.caffeinateActive {
                        Image(systemName: "cup.and.saucer.fill")
                            .font(.system(size: 10.5))
                            .foregroundStyle(.yellow)
                            .delayedTooltip("Auto-Caffeinate is active: keeping your Mac awake")
                    }

                    Circle()
                        .fill(memoryPressureColor)
                        .frame(width: 7, height: 7)
                        .padding(3)
                        .contentShape(Circle())
                        .delayedTooltip(memoryPressureTooltip)

                    Button {
                        store.toggleSettings()
                    } label: {
                        Image(systemName: store.isShowingSettings ? "gearshape.fill" : "gearshape")
                            .font(.system(size: 11, weight: .semibold))
                            .foregroundStyle(store.isShowingSettings ? Color.cyan : Color.primary)
                    }
                    .buttonStyle(TactileIconButtonStyle(horizontalPadding: 6, verticalPadding: 4))
                    .background(
                        (store.isShowingSettings ? Color.cyan.opacity(0.18) : Color.primary.opacity(0.09)),
                        in: RoundedRectangle(cornerRadius: 5, style: .continuous)
                    )
                    .delayedTooltip(
                        store.isShowingSettings
                            ? "Close settings and return to the main tabs"
                            : "Open Docker, Colima, and VM resource settings"
                    )

                    Button {
                        store.refreshNow()
                    } label: {
                        Image(systemName: "arrow.clockwise")
                            .font(.system(size: 11, weight: .semibold))
                    }
                    .buttonStyle(TactileIconButtonStyle(horizontalPadding: 6, verticalPadding: 4))
                    .background(Color.primary.opacity(0.09), in: RoundedRectangle(cornerRadius: 5, style: .continuous))
                    .delayedTooltip("Refresh Docker, ports, databases, LLM, and system status")

                    Button {
                        store.requestQuit()
                    } label: {
                        Image(systemName: "power")
                            .font(.system(size: 11, weight: .semibold))
                    }
                    .buttonStyle(TactileIconButtonStyle(horizontalPadding: 6, verticalPadding: 4))
                    .background(Color.primary.opacity(0.09), in: RoundedRectangle(cornerRadius: 5, style: .continuous))
                    .delayedTooltip("Quit and remove Runline from the menu bar")
                }

                // Instant Dev-Decoder Banner (when clipboard decoded)
                if let clip = store.snapshot.decodedClip {
                    HStack(spacing: 8) {
                        Image(systemName: "wand.and.stars")
                            .font(.system(size: 11))
                            .foregroundStyle(.cyan)
                        Text(clip.summary)
                            .font(.system(size: 11, weight: .medium))
                            .lineLimit(1)
                            .truncationMode(.tail)
                        Spacer()
                        Button("Copy Result") {
                            store.writeDecodedClipToClipboard()
                        }
                        .buttonStyle(TactileButtonStyle(prominent: true))
                        .delayedTooltip("Copy the decoded clipboard result to your clipboard")
                        Button {
                            store.dismissDecodedClip()
                        } label: {
                            Image(systemName: "xmark")
                                .font(.system(size: 9, weight: .bold))
                        }
                        .buttonStyle(TactileIconButtonStyle())
                        .foregroundStyle(.secondary)
                        .delayedTooltip("Dismiss this decoded clipboard banner")
                    }
                    .padding(.horizontal, 8)
                    .padding(.vertical, 5)
                    .background(Color.white.opacity(0.08), in: RoundedRectangle(cornerRadius: 8))
                }

                Divider().opacity(0.3)

                Picker(
                    "",
                    selection: Binding<HudTab?>(
                        get: { store.isShowingSettings ? nil : store.selectedTab },
                        set: { newTab in
                            if let newTab {
                                store.selectedTab = newTab
                                store.isShowingSettings = false
                            }
                        }
                    )
                ) {
                    ForEach(HudTab.allCases) { tab in
                        Text(tab.rawValue).tag(Optional(tab))
                    }
                }
                .pickerStyle(.segmented)
                .labelsHidden()

                if let toast = store.toastMessage {
                    Text(toast)
                        .font(.system(size: 10.5, weight: .medium))
                        .foregroundStyle(.cyan)
                        .lineLimit(1)
                }
            }
            .background(
                GeometryReader { geo in
                    Color.clear
                        .onAppear {
                            store.updateChromeHeight(geo.size.height)
                        }
                        .onChange(of: geo.size.height) { _, newHeight in
                            store.updateChromeHeight(newHeight)
                        }
                }
            )

            ScrollView(.vertical, showsIndicators: true) {
                VStack(alignment: .leading, spacing: 0) {
                    if store.isShowingSettings {
                        SettingsTabView(store: store)
                    } else {
                        switch store.selectedTab {
                        case .docker:
                            DockerTabView(store: store)
                        case .portsDb:
                            PortsAndDbTabView(store: store)
                        case .systemLlm:
                            SystemAndLlmTabView(store: store)
                        case .gitCi:
                            GitAndCiTabView(store: store)
                        }
                    }
                }
                .frame(maxWidth: .infinity, alignment: .topLeading)
                .fixedSize(horizontal: false, vertical: true)
                .background(
                    GeometryReader { geo in
                        Color.clear
                            .onAppear {
                                store.updateBodyHeight(geo.size.height)
                            }
                            .onChange(of: geo.size.height) { _, newHeight in
                                store.updateBodyHeight(newHeight)
                            }
                    }
                )
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 12)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .overlay(HoverTooltipOverlay())
    }

    private var statusColor: Color {
        switch store.snapshot.statusLevel {
        case .ok: return .green
        case .warn: return .orange
        case .error: return .red
        }
    }

    private var memoryPressureColor: Color {
        switch store.snapshot.telemetry.memoryPressure {
        case .green: return .green
        case .yellow: return .orange
        case .red: return .red
        }
    }

    private var overallStatusTooltip: String {
        switch store.snapshot.statusLevel {
        case .ok:
            return "Overall Runline Status: Normal (all monitored services healthy)"
        case .warn:
            return "Overall Runline Status: Warning (unhealthy container or elevated Mac memory pressure)"
        case .error:
            return "Overall Runline Status: Critical (high memory pressure or error alert)"
        }
    }

    private var memoryPressureTooltip: String {
        switch store.snapshot.telemetry.memoryPressure {
        case .green:
            return "Mac Memory Pressure: Normal (RAM usage is healthy)"
        case .yellow:
            return "Mac Memory Pressure: Warning (RAM is getting full; check System & LLM)"
        case .red:
            return "Mac Memory Pressure: Critical (RAM is heavily pressured)"
        }
    }

    @ViewBuilder
    private var ciBadge: some View {
        if let failing = store.snapshot.ciStatuses.first(where: { $0.state == .failure }) {
            Circle().fill(.red).frame(width: 7, height: 7)
                .padding(3)
                .contentShape(Circle())
                .delayedTooltip("CI Failed: \(failing.repo)")
        } else if let running = store.snapshot.ciStatuses.first(where: { $0.state == .running }) {
            Circle().fill(.orange).frame(width: 7, height: 7)
                .padding(3)
                .contentShape(Circle())
                .delayedTooltip("CI Running: \(running.repo)")
        } else if !store.snapshot.ciStatuses.isEmpty {
            Circle().fill(.green).frame(width: 7, height: 7)
                .padding(3)
                .contentShape(Circle())
                .delayedTooltip("All CI Passing")
        }
    }
}

private struct BuildTimerPill: View {
    let build: FfiBuildTimer

    var body: some View {
        HStack(spacing: 5) {
            Circle()
                .fill(pillColor)
                .frame(width: 6, height: 6)
            Text("\(build.elapsedSecs)s • \(build.command)")
                .font(.system(size: 11, weight: .semibold, design: .monospaced))
                .foregroundStyle(pillColor)
                .lineLimit(1)
                .truncationMode(.tail)
        }
    }

    private var pillColor: Color {
        switch build.status {
        case .running: return .orange
        case .succeeded: return .green
        case .failed: return .red
        }
    }
}
