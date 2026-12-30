import AppKit
import SwiftUI

struct SettingsTabView: View {
    @ObservedObject var store: RunlineStore

    private let keepStorageChoices = ["10GB", "20GB", "40GB", "80GB"]

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            headerBar

            if let settings = store.dockerSettings {
                enginePowerCard(settings)
                vmResourcesCard(settings)
                diskUsageCard(settings.diskUsage)
                daemonConfigCard
                containerLimitsCard
            } else if store.isLoadingDockerSettings {
                HStack(spacing: 8) {
                    SpinnerCircleView(size: 14)
                    Text("Loading Docker resource settings…")
                        .font(.system(size: 11))
                        .foregroundStyle(.secondary)
                }
                .padding(.vertical, 10)
            } else {
                HStack {
                    Text("Settings not loaded yet.")
                        .font(.system(size: 11))
                        .foregroundStyle(.secondary)
                    Spacer()
                    Button("Load Settings") {
                        store.loadDockerResourceSettings()
                    }
                    .buttonStyle(TactileButtonStyle())
                    .delayedTooltip("Load current VM resource configuration and Docker disk usage")
                }
            }

            appPreferencesCard
        }
    }

    private var headerBar: some View {
        HStack(spacing: 6) {
            Image(systemName: "slider.horizontal.3")
                .font(.system(size: 12, weight: .semibold))
                .foregroundStyle(.cyan)
            Text("Docker & Resource Settings")
                .font(.system(size: 12, weight: .semibold))
            Spacer()
            if store.isLoadingDockerSettings {
                SpinnerCircleView(size: 12)
            } else {
                Button {
                    store.loadDockerResourceSettings()
                } label: {
                    Image(systemName: "arrow.clockwise")
                        .font(.system(size: 10.5, weight: .semibold))
                }
                .buttonStyle(TactileIconButtonStyle(horizontalPadding: 5, verticalPadding: 3))
                .background(Color.primary.opacity(0.08), in: RoundedRectangle(cornerRadius: 5, style: .continuous))
                .delayedTooltip("Reload the latest VM resource settings and disk usage")
            }

            Button("Done") {
                store.closeSettings()
            }
            .buttonStyle(TactileButtonStyle(prominent: true))
            .delayedTooltip("Close Settings and return to the main view")
        }
    }

    private func enginePowerCard(_ settings: FfiDockerResourceSettings) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 6) {
                Circle()
                    .fill(settings.engineAvailable ? Color.green : Color.red)
                    .frame(width: 7, height: 7)
                Text(runtimeLabel(settings.runtime))
                    .font(.system(size: 11.5, weight: .semibold))
                if !settings.serverVersion.isEmpty {
                    Text("v\(settings.serverVersion)")
                        .font(.system(size: 10, design: .monospaced))
                        .foregroundStyle(.secondary)
                }
                Spacer()
                if store.isControllingDockerEngine {
                    SpinnerCircleView(size: 14)
                } else {
                    if !settings.engineAvailable {
                        Button("Start") {
                            store.controlDockerDesktop(action: .start)
                        }
                        .buttonStyle(TactileButtonStyle(prominent: true, tint: .green))
                        .delayedTooltip("Start the \(runtimeLabel(settings.runtime)) engine")
                    } else {
                        Button("Restart") {
                            store.controlDockerDesktop(action: .restart)
                        }
                        .buttonStyle(TactileButtonStyle())
                        .delayedTooltip("Restart the \(runtimeLabel(settings.runtime)) engine")
                        Button("Stop") {
                            store.controlDockerDesktop(action: .stop)
                        }
                        .buttonStyle(TactileButtonStyle(prominent: true, tint: .red))
                        .delayedTooltip("Stop \(runtimeLabel(settings.runtime)) and all running containers")
                    }
                }
            }

            HStack(spacing: 10) {
                if settings.engineAvailable {
                    Text(
                        String(
                            format: "Active VM: %d CPUs • %.1f GB RAM",
                            settings.activeCpus,
                            Double(settings.activeMemoryMb) / 1024.0
                        )
                    )
                    .font(.system(size: 10, design: .monospaced))
                    .foregroundStyle(.cyan)
                } else {
                    Text("Docker Engine is stopped")
                        .font(.system(size: 10))
                        .foregroundStyle(.secondary)
                }
                Spacer()
                Text(
                    String(
                        format: "Mac: %d CPUs • %.0f GB",
                        settings.hostCpus,
                        Double(settings.hostMemoryMb) / 1024.0
                    )
                )
                .font(.system(size: 10, design: .monospaced))
                .foregroundStyle(.secondary)
            }
        }
        .padding(8)
        .background(Color.white.opacity(0.06), in: RoundedRectangle(cornerRadius: 8))
    }

    private func vmResourcesCard(_ settings: FfiDockerResourceSettings) -> some View {
        let isColima = settings.runtime == .colima
        let runtimeName = runtimeLabel(settings.runtime)
        let maxCpus = Double(max(1, settings.hostCpus))
        let maxMemMb = Double(max(2048, settings.hostMemoryMb))
        let currentDiskGb = Double(max(16, settings.diskSizeMb / 1024))
        let minDiskGb = isColima ? currentDiskGb : 16
        let maxDiskGb = max(256, currentDiskGb + 128)
        let memRatio = store.draftMemoryMb / maxMemMb

        return VStack(alignment: .leading, spacing: 8) {
            HStack {
                Text("Virtual Machine Resources")
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(.secondary)
                Spacer()
                if !settings.vmSettingsWritable {
                    Text("Read-Only")
                        .font(.system(size: 9.5, weight: .semibold))
                        .padding(.horizontal, 5)
                        .padding(.vertical, 2)
                        .background(Color.orange.opacity(0.22), in: Capsule())
                        .foregroundStyle(.orange)
                }
            }

            if !settings.vmSettingsWritable {
                VStack(alignment: .leading, spacing: 6) {
                    Text(settings.vmSettingsStatus)
                        .font(.system(size: 10))
                        .foregroundStyle(.orange)
                    HStack(spacing: 6) {
                        Button("Authorize Folder") {
                            store.authorizeDockerSettingsFolder()
                        }
                        .buttonStyle(TactileButtonStyle(prominent: true, tint: .orange))
                        .delayedTooltip("Grant access to the Docker Desktop settings folder so sliders can be saved")
                        Button("Open Docker Desktop") {
                            store.openDockerDesktopApp()
                        }
                        .buttonStyle(TactileButtonStyle())
                        .delayedTooltip("Open Docker Desktop to adjust settings manually")
                    }
                }
                .padding(7)
                .background(Color.orange.opacity(0.1), in: RoundedRectangle(cornerRadius: 6))
            }

            // CPU Limit Slider
            VStack(alignment: .leading, spacing: 2) {
                HStack {
                    Text("CPU Limit")
                        .font(.system(size: 11, weight: .medium))
                    Spacer()
                    Text("\(Int(store.draftCpuCount.rounded())) / \(settings.hostCpus) CPUs")
                        .font(.system(size: 10.5, weight: .semibold, design: .monospaced))
                }
                Slider(value: $store.draftCpuCount, in: 1...maxCpus, step: 1)
                    .controlSize(.small)
                    .disabled(!settings.vmSettingsWritable || store.isApplyingDockerSettings)
            }

            // Memory Limit Slider
            VStack(alignment: .leading, spacing: 2) {
                HStack {
                    Text("Memory Limit")
                        .font(.system(size: 11, weight: .medium))
                    if memRatio > 0.75 {
                        Text("High host usage")
                            .font(.system(size: 9.5, weight: .medium))
                            .foregroundStyle(.orange)
                    }
                    Spacer()
                    Text(String(format: "%.1f GB / %.0f GB", store.draftMemoryMb / 1024.0, maxMemMb / 1024.0))
                        .font(.system(size: 10.5, weight: .semibold, design: .monospaced))
                }
                Slider(value: $store.draftMemoryMb, in: 1024...maxMemMb, step: 512)
                    .controlSize(.small)
                    .disabled(!settings.vmSettingsWritable || store.isApplyingDockerSettings)
            }

            // Swap Slider (Docker Desktop)
            if !isColima {
                VStack(alignment: .leading, spacing: 2) {
                    HStack {
                        Text("Swap")
                            .font(.system(size: 11, weight: .medium))
                        Spacer()
                        Text(String(format: "%.1f GB", store.draftSwapMb / 1024.0))
                            .font(.system(size: 10.5, weight: .semibold, design: .monospaced))
                    }
                    Slider(value: $store.draftSwapMb, in: 0...4096, step: 512)
                        .controlSize(.small)
                        .disabled(!settings.vmSettingsWritable || store.isApplyingDockerSettings)
                }
            }

            // Virtual Disk Limit Slider
            VStack(alignment: .leading, spacing: 2) {
                HStack {
                    Text("Virtual Disk Limit")
                        .font(.system(size: 11, weight: .medium))
                    if isColima {
                        Text("Grow only")
                            .font(.system(size: 9.5))
                            .foregroundStyle(.secondary)
                    }
                    Spacer()
                    Text("\(Int(store.draftDiskGb.rounded())) GB")
                        .font(.system(size: 10.5, weight: .semibold, design: .monospaced))
                }
                Slider(value: $store.draftDiskGb, in: minDiskGb...maxDiskGb, step: 4)
                    .controlSize(.small)
                    .disabled(!settings.vmSettingsWritable || store.isApplyingDockerSettings)
            }

            // Colima Home Directory (COLIMA_HOME)
            if isColima {
                VStack(alignment: .leading, spacing: 4) {
                    HStack {
                        Text("Colima Home (COLIMA_HOME)")
                            .font(.system(size: 11, weight: .medium))
                        Spacer()
                        if store.draftColimaHome.hasPrefix("/Volumes/") {
                            Text("External Volume")
                                .font(.system(size: 9.5, weight: .medium))
                                .foregroundStyle(.cyan)
                        }
                    }

                    HStack(spacing: 6) {
                        Text(store.draftColimaHome.isEmpty ? "Not detected" : store.draftColimaHome)
                            .font(.system(size: 10, design: .monospaced))
                            .foregroundStyle(.secondary)
                            .lineLimit(1)
                            .truncationMode(.middle)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .padding(.horizontal, 6)
                            .padding(.vertical, 4)
                            .background(Color.black.opacity(0.2), in: RoundedRectangle(cornerRadius: 5))
                            .help(store.draftColimaHome)

                        Button("Browse…") {
                            store.browseColimaHome()
                        }
                        .buttonStyle(TactileButtonStyle())
                        .disabled(!settings.vmSettingsWritable || store.isApplyingDockerSettings)
                        .delayedTooltip("Choose COLIMA_HOME folder for storing Colima config, VM disk, and Docker data")
                    }

                    if store.draftColimaHome != settings.colimaHome, !store.draftColimaHome.isEmpty {
                        Toggle(
                            "Migrate existing Colima data if destination is empty",
                            isOn: $store.draftMoveDiskImage
                        )
                        .font(.system(size: 10.5))
                        .foregroundStyle(.cyan)
                        .disabled(store.isApplyingDockerSettings)
                    }
                }
            }

            // Disk Image Location (Docker Desktop dataFolder / Colima Lima datadisk)
            VStack(alignment: .leading, spacing: 4) {
                HStack {
                    Text("Disk Image Location")
                        .font(.system(size: 11, weight: .medium))
                    Spacer()
                    if store.draftDataFolder.hasPrefix("/Volumes/") {
                        Text("External Volume")
                            .font(.system(size: 9.5, weight: .medium))
                            .foregroundStyle(.cyan)
                    }
                }

                HStack(spacing: 6) {
                    Text(store.draftDataFolder.isEmpty ? "Not detected" : store.draftDataFolder)
                        .font(.system(size: 10, design: .monospaced))
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                        .truncationMode(.middle)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(.horizontal, 6)
                        .padding(.vertical, 4)
                        .background(Color.black.opacity(0.2), in: RoundedRectangle(cornerRadius: 5))
                        .help(store.draftDataFolder)

                    Button("Browse…") {
                        store.browseDockerDiskLocation()
                    }
                    .buttonStyle(TactileButtonStyle())
                    .disabled(!settings.vmSettingsWritable || store.isApplyingDockerSettings)
                    .delayedTooltip("Choose destination folder for storing the virtual disk (\(isColima ? "datadisk" : "Docker.raw"))")
                }

                let colimaHomeChanged = isColima && store.draftColimaHome != settings.colimaHome
                if !colimaHomeChanged, store.draftDataFolder != settings.dataFolder, !store.draftDataFolder.isEmpty {
                    Toggle(
                        isColima ? "Move existing datadisk to new location" : "Move existing Docker.raw to new location",
                        isOn: $store.draftMoveDiskImage
                    )
                    .font(.system(size: 10.5))
                    .foregroundStyle(.cyan)
                    .disabled(store.isApplyingDockerSettings)
                }
            }

            // Resource Saver (Docker Desktop)
            if !isColima {
                HStack(spacing: 8) {
                    Toggle("Resource Saver (sleep VM after idle)", isOn: $store.draftResourceSaver)
                        .font(.system(size: 11))
                        .disabled(!settings.vmSettingsWritable || store.isApplyingDockerSettings)
                    Spacer()
                    if store.draftResourceSaver {
                        Text("\(Int(store.draftResourceSaverMinutes.rounded()))m")
                            .font(.system(size: 10.5, design: .monospaced))
                            .foregroundStyle(.secondary)
                        Stepper("", value: $store.draftResourceSaverMinutes, in: 1...120, step: 5)
                            .labelsHidden()
                            .controlSize(.mini)
                            .disabled(!settings.vmSettingsWritable || store.isApplyingDockerSettings)
                    }
                }
            }

            if settings.vmSettingsWritable {
                let vmDirty = store.hasVmResourceChanges
                HStack(spacing: 6) {
                    Button("Reset") {
                        store.resetVmDrafts()
                    }
                    .buttonStyle(TactileButtonStyle())
                    .disabled(!vmDirty || store.isApplyingDockerSettings)
                    .delayedTooltip("Revert VM resource sliders and disk location to saved values")

                    Spacer()

                    if store.isApplyingDockerSettings {
                        let movingColimaHome = isColima && store.draftColimaHome != settings.colimaHome
                        let movingDisk = store.draftDataFolder != settings.dataFolder && store.draftMoveDiskImage
                        HStack(spacing: 5) {
                            SpinnerCircleView(size: 13)
                            Text(
                                movingColimaHome
                                    ? "Updating Colima home & restarting…"
                                    : (movingDisk ? "Moving sparse disk & restarting…" : "Applying & restarting…")
                            )
                            .font(.system(size: 10.5))
                            .foregroundStyle(.secondary)
                        }
                    } else {
                        if isColima {
                            Button("Save") {
                                store.saveDockerResourceSettings(
                                    updateVm: true,
                                    updateDaemon: store.hasDaemonSettingsChanges,
                                    restartAfter: false
                                )
                            }
                            .buttonStyle(TactileButtonStyle())
                            .disabled(!vmDirty)
                            .delayedTooltip("Save Colima home and VM configuration without restarting")
                        }
                        Button("Apply & Restart \(runtimeName)") {
                            store.saveDockerResourceSettings(
                                updateVm: true,
                                updateDaemon: store.hasDaemonSettingsChanges,
                                restartAfter: true
                            )
                        }
                        .buttonStyle(TactileButtonStyle(prominent: true))
                        .disabled(!vmDirty)
                        .delayedTooltip("Save VM resource changes, relocate disk/home if changed, and restart \(runtimeName)")
                    }
                }
            }
        }
        .padding(8)
        .background(Color.white.opacity(0.06), in: RoundedRectangle(cornerRadius: 8))
    }

    private func diskUsageCard(_ usage: FfiDockerDiskUsage?) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack {
                Text("Storage & Disk Usage")
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(.secondary)
                Spacer()
                if store.isPruningDocker || store.isPruningBuildCache {
                    SpinnerCircleView(size: 13)
                } else {
                    Button("Prune Unused") {
                        store.pruneUnused()
                    }
                    .buttonStyle(TactileButtonStyle())
                    .delayedTooltip("Remove stopped containers and unused images to free disk space")
                    Button("Clear Build Cache") {
                        store.pruneBuildCache()
                    }
                    .buttonStyle(TactileButtonStyle())
                    .delayedTooltip("Purge all Docker build cache entries to reclaim disk storage")
                }
            }

            if let usage {
                HStack(spacing: 6) {
                    diskStatPill(
                        title: "Images (\(usage.imagesCount))",
                        used: formatBytes(usage.imagesBytes),
                        reclaimable: formatBytes(usage.imagesReclaimableBytes)
                    )
                    diskStatPill(
                        title: "Volumes (\(usage.volumesCount))",
                        used: formatBytes(usage.volumesBytes),
                        reclaimable: formatBytes(usage.volumesReclaimableBytes)
                    )
                    diskStatPill(
                        title: "Build Cache",
                        used: formatBytes(usage.buildCacheBytes),
                        reclaimable: formatBytes(usage.buildCacheReclaimableBytes)
                    )
                }
            } else {
                Text("Start Docker Engine to inspect live image, volume, and build cache usage.")
                    .font(.system(size: 10))
                    .foregroundStyle(.secondary)
            }
        }
        .padding(8)
        .background(Color.white.opacity(0.06), in: RoundedRectangle(cornerRadius: 8))
    }

    private func diskStatPill(title: String, used: String, reclaimable: String) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(title)
                .font(.system(size: 9.5, weight: .medium))
                .foregroundStyle(.secondary)
                .lineLimit(1)
            Text(used)
                .font(.system(size: 11, weight: .semibold, design: .monospaced))
            Text("Reclaim \(reclaimable)")
                .font(.system(size: 9, design: .monospaced))
                .foregroundStyle(.cyan)
                .lineLimit(1)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(6)
        .background(Color.black.opacity(0.18), in: RoundedRectangle(cornerRadius: 6))
    }

    private var daemonConfigCard: some View {
        let isColima = store.dockerSettings?.runtime == .colima
        let sourceLabel = isColima ? "colima.yaml → docker" : "~/.docker/daemon.json"

        return VStack(alignment: .leading, spacing: 6) {
            HStack {
                Text("Daemon & Build Cache GC (\(sourceLabel))")
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(.secondary)
                Spacer()
            }

            HStack {
                Toggle("Builder Garbage Collection", isOn: $store.draftGcEnabled)
                    .font(.system(size: 11))
                Spacer()
                Toggle("Experimental", isOn: $store.draftExperimental)
                    .font(.system(size: 11))
            }

            if store.draftGcEnabled {
                HStack(spacing: 5) {
                    Text("Keep Storage:")
                        .font(.system(size: 10.5))
                        .foregroundStyle(.secondary)
                    ForEach(keepStorageChoices, id: \.self) { size in
                        Button(size) {
                            store.draftGcKeepStorage = size
                        }
                        .buttonStyle(
                            TactileButtonStyle(
                                prominent: store.draftGcKeepStorage == size,
                                tint: .cyan
                            )
                        )
                        .delayedTooltip("Set retained build cache garbage collection limit to \(size)")
                    }
                    Spacer()
                }
            }

            let daemonDirty = store.hasDaemonSettingsChanges
            HStack(spacing: 6) {
                Button("Reset") {
                    store.resetDaemonDrafts()
                }
                .buttonStyle(TactileButtonStyle())
                .disabled(!daemonDirty || store.isApplyingDockerSettings)
                .delayedTooltip("Revert Daemon & Build Cache GC settings to saved values")

                Spacer()
                if store.isApplyingDockerSettings {
                    SpinnerCircleView(size: 13)
                } else {
                    Button("Save Daemon") {
                        store.saveDockerResourceSettings(
                            updateVm: false,
                            updateDaemon: true,
                            restartAfter: false
                        )
                    }
                    .buttonStyle(TactileButtonStyle())
                    .disabled(!daemonDirty)
                    .delayedTooltip("Save daemon settings to disk without restarting the engine")
                    Button("Save Daemon & Restart") {
                        store.saveDockerResourceSettings(
                            updateVm: false,
                            updateDaemon: true,
                            restartAfter: true
                        )
                    }
                    .buttonStyle(TactileButtonStyle(prominent: true))
                    .disabled(!daemonDirty)
                    .delayedTooltip("Save daemon settings and restart the engine to apply changes")
                }
            }
        }
        .padding(8)
        .background(Color.white.opacity(0.06), in: RoundedRectangle(cornerRadius: 8))
    }

    private var containerLimitsCard: some View {
        let containers = store.allContainers

        return VStack(alignment: .leading, spacing: 6) {
            Button {
                store.showContainerLimitsSection.toggle()
            } label: {
                HStack(spacing: 6) {
                    Image(systemName: "chevron.right")
                        .font(.system(size: 9.5, weight: .bold))
                        .foregroundStyle(.secondary)
                        .rotationEffect(.degrees(store.showContainerLimitsSection ? 90 : 0))
                        .animation(.easeInOut(duration: 0.14), value: store.showContainerLimitsSection)
                        .frame(width: 12)
                    Text("Per-Container Live Limits (docker update)")
                        .font(.system(size: 11, weight: .semibold))
                        .foregroundStyle(.secondary)
                    Spacer()
                    Text("\(containers.count)")
                        .font(.system(size: 10, design: .monospaced))
                        .foregroundStyle(.secondary)
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(TactileIconButtonStyle(horizontalPadding: 0, verticalPadding: 1))
            .delayedTooltip(
                store.showContainerLimitsSection
                    ? "Collapse per-container live CPU & RAM resource limits"
                    : "Expand per-container live CPU & RAM resource limits"
            )

            if store.showContainerLimitsSection {
                if containers.isEmpty {
                    Text("No containers available.")
                        .font(.system(size: 10.5))
                        .foregroundStyle(.secondary)
                } else {
                    ForEach(containers, id: \.id) { container in
                        HStack(spacing: 6) {
                            VStack(alignment: .leading, spacing: 1) {
                                Text(container.name)
                                    .font(.system(size: 11, weight: .medium))
                                    .lineLimit(1)
                                if let limit = container.memoryLimitMb, limit > 0 {
                                    Text(String(format: "RAM cap: %.0f MB", limit))
                                        .font(.system(size: 9.5, design: .monospaced))
                                        .foregroundStyle(.secondary)
                                } else {
                                    Text("Tap preset to cap CPU + RAM")
                                        .font(.system(size: 9.5))
                                        .foregroundStyle(.secondary)
                                }
                            }
                            Spacer()
                            if store.busyContainerLimitIds.contains(container.id) {
                                SpinnerCircleView(size: 13)
                            } else {
                                Button("1C/512M") {
                                    store.updateContainerLimits(
                                        id: container.id,
                                        name: container.name,
                                        cpuCores: 1.0,
                                        memoryMb: 512
                                    )
                                }
                                .buttonStyle(TactileButtonStyle())
                                .delayedTooltip("Limit '\(container.name)' to 1 CPU core and 512 MB RAM live")
                                Button("2C/1G") {
                                    store.updateContainerLimits(
                                        id: container.id,
                                        name: container.name,
                                        cpuCores: 2.0,
                                        memoryMb: 1024
                                    )
                                }
                                .buttonStyle(TactileButtonStyle())
                                .delayedTooltip("Limit '\(container.name)' to 2 CPU cores and 1 GB RAM live")
                                Button("Max") {
                                    store.updateContainerLimits(
                                        id: container.id,
                                        name: container.name,
                                        cpuCores: 0.0,
                                        memoryMb: 0
                                    )
                                }
                                .buttonStyle(TactileButtonStyle())
                                .delayedTooltip("Remove CPU & RAM caps on '\(container.name)' (unlimited)")
                            }
                        }
                        .padding(6)
                        .background(Color.black.opacity(0.18), in: RoundedRectangle(cornerRadius: 6))
                    }
                }
            }
        }
        .padding(8)
        .background(Color.white.opacity(0.06), in: RoundedRectangle(cornerRadius: 8))
    }

    private var appPreferencesCard: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text("Runline Preferences")
                .font(.system(size: 11, weight: .semibold))
                .foregroundStyle(.secondary)
            Toggle(
                "Launch Runline at Login (LaunchAgent)",
                isOn: Binding(
                    get: { store.snapshot.launchAtLogin },
                    set: { store.setLaunchAtLogin($0) }
                )
            )
            .font(.system(size: 11))
            Text("App config: ~/.config/runline/config.toml (Terminal: \(store.snapshot.terminalApp))")
                .font(.system(size: 9.5, design: .monospaced))
                .foregroundStyle(.secondary)
        }
        .padding(8)
        .background(Color.white.opacity(0.06), in: RoundedRectangle(cornerRadius: 8))
    }

    private func runtimeLabel(_ runtime: FfiDockerRuntimeKind) -> String {
        switch runtime {
        case .dockerDesktop: return "Docker Desktop"
        case .colima: return "Colima"
        case .orbStack: return "OrbStack"
        case .rancherDesktop: return "Rancher Desktop"
        case .unknown: return "Docker Engine"
        }
    }

    private func formatBytes(_ bytes: UInt64) -> String {
        let gb = Double(bytes) / (1024.0 * 1024.0 * 1024.0)
        if gb >= 1.0 {
            return String(format: "%.1f GB", gb)
        }
        let mb = Double(bytes) / (1024.0 * 1024.0)
        return String(format: "%.0f MB", mb)
    }
}
