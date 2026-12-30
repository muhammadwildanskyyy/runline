import AppKit
import Combine
import Foundation

enum HudTab: String, CaseIterable, Identifiable {
    case docker = "Docker"
    case portsDb = "Ports & DB"
    case systemLlm = "System & LLM"
    case gitCi = "Git & CI"

    var id: String { rawValue }
}

struct DockerResourceSample: Identifiable {
    let id = UUID()
    let timestamp: Date
    let cpuPercent: Double
    let memoryMb: Double
    let memoryLimitMb: Double
    let netRxKbps: Double
    let netTxKbps: Double
    let diskReadMb: Double
    let diskWriteMb: Double
    let pids: UInt64
}

@MainActor
final class RunlineStore: ObservableObject {
    @Published private(set) var snapshot: FfiUiSnapshot
    @Published private(set) var isPopupOpen: Bool = false
    @Published var selectedTab: HudTab = .docker
    @Published var inspectedLogsContainer: FfiContainer?
    @Published var inspectedLogs: [String] = []
    @Published var confirmRedisFlushKey: String?
    @Published var confirmDeleteContainerId: String?
    @Published var confirmDeleteStackProject: String?
    @Published private(set) var busyContainers: Set<String> = []
    @Published private(set) var busyStacks: Set<String> = []
    @Published private(set) var busyPresets: Set<String> = []
    @Published private(set) var isPruningDocker: Bool = false
    @Published var expandedStacks: Set<String> = []
    @Published var expandedContainers: Set<String> = []
    @Published var expandedCiRepos: Set<String> = []
    @Published var expandedGitRepos: Set<String> = []
    @Published var expandedDirtySubRepos: Set<String> = []
    @Published var expandedUnpushedSubRepos: Set<String> = []
    @Published var isWatchedFoldersExpanded: Bool = false
    @Published var selectedGitBranches: [String: String] = [:]
    @Published var showDockerCharts: Bool = true
    @Published private(set) var gitCiConfig: FfiGitCiConfig = FfiGitCiConfig(githubRepos: [], scanDirs: [])
    @Published private(set) var dockerHistory: [DockerResourceSample] = []
    @Published private(set) var perContainerCpuHistory: [String: [Double]] = [:]
    @Published private(set) var perContainerMemHistory: [String: [Double]] = [:]
    private(set) var desiredPopupHeight: CGFloat = 320
    let popupHeightSubject = PassthroughSubject<CGFloat, Never>()
    @Published var toastMessage: String?

    // MARK: - Settings & Docker Resource State

    @Published var isShowingSettings: Bool = false
    @Published private(set) var dockerSettings: FfiDockerResourceSettings?
    @Published private(set) var isLoadingDockerSettings: Bool = false
    @Published private(set) var isApplyingDockerSettings: Bool = false
    @Published private(set) var isControllingDockerEngine: Bool = false
    @Published private(set) var isPruningBuildCache: Bool = false
    @Published private(set) var busyContainerLimitIds: Set<String> = []
    @Published var showContainerLimitsSection: Bool = false
    @Published var draftCpuCount: Double = 4
    @Published var draftMemoryMb: Double = 4096
    @Published var draftSwapMb: Double = 1024
    @Published var draftDiskGb: Double = 64
    @Published var draftColimaHome: String = ""
    @Published var draftDataFolder: String = ""
    @Published var draftMoveDiskImage: Bool = true
    @Published var draftResourceSaver: Bool = true
    @Published var draftResourceSaverMinutes: Double = 5
    @Published var draftGcEnabled: Bool = true
    @Published var draftGcKeepStorage: String = "20GB"
    @Published var draftExperimental: Bool = false
    @Published var draftShmSize: String = ""

    var onAlertReceived: ((FfiAlert) -> Void)?
    var onPopupVisibilityChanged: ((Bool) -> Void)?
    var onQuitRequested: (() -> Void)?

    private var core: RunlineCore?
    private var listenerBridge: CoreStateListenerBridge?
    private var clipboardTimer: Timer?
    private var lastPasteboardChangeCount: Int
    private var lastWrittenChangeCount: Int?
    private var wakeObserver: NSObjectProtocol?

    private var prevNetTotals: (rx: UInt64, tx: UInt64, at: Date)?
    private let maxHistorySamples = 30
    private var measuredChromeHeight: CGFloat = 88
    private var measuredBodyHeight: CGFloat = 220
    private var authorizedDockerFolderUrl: URL?
    private static let dockerBookmarkDefaultsKey = "com.runline.dockerSettingsBookmark"

    init() {
        self.lastPasteboardChangeCount = NSPasteboard.general.changeCount
        self.snapshot = Self.emptySnapshot(statusText: "Runline starting…", level: .ok)

        do {
            let core = try RunlineCore()
            self.core = core
            self.snapshot = core.getSnapshot()
            self.gitCiConfig = core.getGitCiConfig()

            let bridge = CoreStateListenerBridge(store: self)
            self.listenerBridge = bridge
            core.registerListener(listener: bridge)
        } catch {
            self.snapshot = Self.emptySnapshot(
                statusText: "Rust core init error: \(error.localizedDescription)",
                level: .error
            )
        }

        restoreDockerFolderBookmark()
        startClipboardWatcher()
        startWakeObserver()
    }

    private static func emptySnapshot(statusText: String, level: FfiStatusLevel) -> FfiUiSnapshot {
        FfiUiSnapshot(
            statusText: statusText,
            statusLevel: level,
            dockerAvailable: false,
            runningContainers: 0,
            unhealthyContainers: 0,
            composeStacks: [],
            standaloneContainers: [],
            ports: [],
            tunnels: [],
            databases: [],
            llmModels: [],
            activeBuild: nil,
            decodedClip: nil,
            telemetry: FfiSystemTelemetry(
                memoryPressure: .green,
                swapUsedBytes: 0,
                swapTotalBytes: 0,
                onBattery: false,
                caffeinateActive: false
            ),
            ciStatuses: [],
            dirtyRepos: [],
            presets: [],
            terminalApp: "iterm2",
            globalHotkey: "Cmd+Shift+D",
            launchAtLogin: false,
            githubPatConfigured: false,
            hudExpanded: false,
            version: "0.1.0"
        )
    }

    func applySnapshot(_ next: FfiUiSnapshot) {
        self.snapshot = next
        if let pendingDelete = confirmDeleteContainerId {
            let allIds = next.composeStacks.flatMap { $0.containers.map(\.id) }
                + next.standaloneContainers.map(\.id)
            if !allIds.contains(pendingDelete) {
                confirmDeleteContainerId = nil
            }
        }
        recordDockerStatsIfNeeded(next)
    }

    func updateChromeHeight(_ height: CGFloat) {
        guard height > 10 else { return }
        measuredChromeHeight = height
        updateDesiredPopupHeight(measuredChromeHeight + measuredBodyHeight + 32)
    }

    func updateBodyHeight(_ height: CGFloat) {
        guard height > 10 else { return }
        measuredBodyHeight = height
        updateDesiredPopupHeight(measuredChromeHeight + measuredBodyHeight + 32)
    }

    func updateDesiredPopupHeight(_ measuredHeight: CGFloat) {
        let clamped = min(max(measuredHeight.rounded(.up), 180), 800)
        if abs(desiredPopupHeight - clamped) > 1.5 {
            desiredPopupHeight = clamped
            popupHeightSubject.send(clamped)
        }
    }

    func handleAlert(_ alert: FfiAlert) {
        onAlertReceived?(alert)
    }

    func openPopup() {
        guard !isPopupOpen else { return }
        isPopupOpen = true
        setExpanded(true)
        onPopupVisibilityChanged?(true)
    }

    func closePopup() {
        guard isPopupOpen else { return }
        isPopupOpen = false
        HoverTooltipManager.shared.dismiss()
        confirmDeleteContainerId = nil
        confirmDeleteStackProject = nil
        confirmRedisFlushKey = nil
        closeLogs()
        setExpanded(false)
        onPopupVisibilityChanged?(false)
    }

    func togglePopup() {
        if isPopupOpen {
            closePopup()
        } else {
            openPopup()
        }
    }

    func toggleExpanded() {
        togglePopup()
    }

    func requestQuit() {
        onQuitRequested?()
    }

    func isStackExpanded(_ project: String) -> Bool {
        expandedStacks.contains(project)
    }

    func toggleStackExpanded(_ project: String) {
        if expandedStacks.contains(project) {
            expandedStacks.remove(project)
        } else {
            expandedStacks.insert(project)
        }
    }

    func isContainerExpanded(_ id: String) -> Bool {
        expandedContainers.contains(id)
    }

    func toggleContainerExpanded(_ id: String) {
        if expandedContainers.contains(id) {
            expandedContainers.remove(id)
        } else {
            expandedContainers.insert(id)
        }
    }

    func setExpanded(_ expanded: Bool) {
        guard let core else { return }
        Task.detached { [core] in
            let updated = core.setHudExpanded(expanded: expanded)
            await MainActor.run { [weak self] in
                self?.applySnapshot(updated)
            }
        }
    }

    func refreshNow() {
        guard let core else { return }
        Task.detached { [core] in
            let updated = core.refreshNow()
            await MainActor.run { [weak self] in
                self?.applySnapshot(updated)
            }
        }
    }

    // MARK: - Docker Resource History

    private func recordDockerStatsIfNeeded(_ next: FfiUiSnapshot) {
        guard next.dockerAvailable, (isPopupOpen || next.hudExpanded) else { return }
        let allContainers = next.composeStacks.flatMap(\.containers) + next.standaloneContainers
        let liveContainerIds = Set(allContainers.map(\.id))
        perContainerCpuHistory = perContainerCpuHistory.filter { liveContainerIds.contains($0.key) }
        perContainerMemHistory = perContainerMemHistory.filter { liveContainerIds.contains($0.key) }

        let withStats = allContainers.filter { $0.cpuPercent != nil }
        guard !withStats.isEmpty else { return }

        let now = Date()
        var totalCpu = 0.0
        var totalMemMb = 0.0
        var maxLimitMb = 0.0
        var totalRx: UInt64 = 0
        var totalTx: UInt64 = 0
        var totalRead: UInt64 = 0
        var totalWrite: UInt64 = 0
        var totalPids: UInt64 = 0

        for c in withStats {
            let cpu = c.cpuPercent ?? 0.0
            let mem = c.memoryMb ?? 0.0
            totalCpu += cpu
            totalMemMb += mem
            maxLimitMb = max(maxLimitMb, c.memoryLimitMb ?? 0.0)
            totalRx = totalRx &+ (c.netRxBytes ?? 0)
            totalTx = totalTx &+ (c.netTxBytes ?? 0)
            totalRead = totalRead &+ (c.blockReadBytes ?? 0)
            totalWrite = totalWrite &+ (c.blockWriteBytes ?? 0)
            totalPids = totalPids &+ (c.pids ?? 0)

            var cpuHist = perContainerCpuHistory[c.id] ?? []
            cpuHist.append(cpu)
            if cpuHist.count > maxHistorySamples { cpuHist.removeFirst(cpuHist.count - maxHistorySamples) }
            perContainerCpuHistory[c.id] = cpuHist

            var memHist = perContainerMemHistory[c.id] ?? []
            memHist.append(mem)
            if memHist.count > maxHistorySamples { memHist.removeFirst(memHist.count - maxHistorySamples) }
            perContainerMemHistory[c.id] = memHist
        }

        var rxKbps = 0.0
        var txKbps = 0.0
        if let prev = prevNetTotals {
            let dt = max(now.timeIntervalSince(prev.at), 0.25)
            if totalRx >= prev.rx {
                rxKbps = Double(totalRx - prev.rx) / 1024.0 / dt
            }
            if totalTx >= prev.tx {
                txKbps = Double(totalTx - prev.tx) / 1024.0 / dt
            }
        }
        prevNetTotals = (totalRx, totalTx, now)

        let sample = DockerResourceSample(
            timestamp: now,
            cpuPercent: totalCpu,
            memoryMb: totalMemMb,
            memoryLimitMb: maxLimitMb,
            netRxKbps: rxKbps,
            netTxKbps: txKbps,
            diskReadMb: Double(totalRead) / (1024.0 * 1024.0),
            diskWriteMb: Double(totalWrite) / (1024.0 * 1024.0),
            pids: totalPids
        )

        dockerHistory.append(sample)
        if dockerHistory.count > maxHistorySamples {
            dockerHistory.removeFirst(dockerHistory.count - maxHistorySamples)
        }
    }

    // MARK: - Docker Actions

    private static let dockerActionCooldownNs: UInt64 = 900_000_000

    private func runDockerWithCooldown<T: Sendable>(
        tryBegin: () -> Bool,
        onCooldownEnd: @escaping @MainActor (RunlineStore) -> Void,
        errorPrefix: String,
        work: @escaping @Sendable (RunlineCore) throws -> T,
        onSuccess: (@MainActor (RunlineStore, T) -> Void)? = nil
    ) {
        guard let core, tryBegin() else { return }
        Task { [weak self] in
            do {
                let value = try await Task.detached(priority: .userInitiated) {
                    try work(core)
                }.value
                if let self {
                    onSuccess?(self, value)
                }
            } catch {
                self?.showToast("\(errorPrefix): \(error.localizedDescription)")
            }
            try? await Task.sleep(nanoseconds: Self.dockerActionCooldownNs)
            if let self {
                onCooldownEnd(self)
            }
        }
    }

    func performContainerAction(id: String, action: FfiContainerAction) {
        runDockerWithCooldown(
            tryBegin: {
                guard !busyContainers.contains(id) else { return false }
                busyContainers.insert(id)
                return true
            },
            onCooldownEnd: { store in
                store.busyContainers.remove(id)
            },
            errorPrefix: "Docker error",
            work: { core in
                try core.containerAction(containerId: id, action: action)
            }
        )
    }

    func deleteContainer(id: String, name: String, force: Bool) {
        confirmDeleteContainerId = nil
        runDockerWithCooldown(
            tryBegin: {
                guard !busyContainers.contains(id) else { return false }
                busyContainers.insert(id)
                return true
            },
            onCooldownEnd: { store in
                store.busyContainers.remove(id)
            },
            errorPrefix: "Delete failed",
            work: { core in
                try core.removeContainer(containerId: id, force: force)
            },
            onSuccess: { store, _ in
                store.perContainerCpuHistory.removeValue(forKey: id)
                store.perContainerMemHistory.removeValue(forKey: id)
                store.expandedContainers.remove(id)
                store.showToast("Deleted container '\(name)'")
            }
        )
    }

    func restartContainer(id: String) {
        performContainerAction(id: id, action: .restart)
    }

    func performStackAction(project: String, action: FfiContainerAction) {
        runDockerWithCooldown(
            tryBegin: {
                guard !busyStacks.contains(project) else { return false }
                busyStacks.insert(project)
                return true
            },
            onCooldownEnd: { store in
                store.busyStacks.remove(project)
            },
            errorPrefix: "Stack error",
            work: { core in
                try core.stackAction(project: project, action: action)
            }
        )
    }

    func deleteStack(project: String, force: Bool) {
        confirmDeleteStackProject = nil
        let targetIds = snapshot.composeStacks
            .first(where: { $0.project == project })?
            .containers
            .map(\.id) ?? []

        runDockerWithCooldown(
            tryBegin: {
                guard !busyStacks.contains(project) else { return false }
                busyStacks.insert(project)
                return true
            },
            onCooldownEnd: { store in
                store.busyStacks.remove(project)
            },
            errorPrefix: "Delete stack failed",
            work: { core in
                try core.removeStack(project: project, force: force)
            },
            onSuccess: { store, removed in
                store.expandedStacks.remove(project)
                for id in targetIds {
                    store.perContainerCpuHistory.removeValue(forKey: id)
                    store.perContainerMemHistory.removeValue(forKey: id)
                    store.expandedContainers.remove(id)
                }
                store.showToast("Deleted stack '\(project)' (\(removed) containers)")
            }
        )
    }

    func pruneUnused() {
        runDockerWithCooldown(
            tryBegin: {
                guard !isPruningDocker else { return false }
                isPruningDocker = true
                return true
            },
            onCooldownEnd: { store in
                store.isPruningDocker = false
            },
            errorPrefix: "Prune error",
            work: { core in
                try core.pruneUnused()
            },
            onSuccess: { store, reclaimed in
                let mb = Double(reclaimed) / (1024.0 * 1024.0)
                store.showToast(String(format: "Pruned %.1f MB", mb))
            }
        )
    }

    func loadLogs(for container: FfiContainer) {
        guard let core else { return }
        inspectedLogsContainer = container
        Task.detached { [core] in
            do {
                let lines = try core.fetchContainerLogs(containerId: container.id, tailLines: 60)
                await MainActor.run { [weak self] in
                    self?.inspectedLogs = lines
                }
            } catch {
                await MainActor.run { [weak self] in
                    self?.inspectedLogs = ["Failed to fetch logs: \(error.localizedDescription)"]
                }
            }
        }
    }

    func closeLogs() {
        inspectedLogsContainer = nil
        inspectedLogs = []
    }

    func openShellInTerminal(containerId: String) {
        guard let core else { return }
        Task.detached { [core] in
            do {
                try core.openContainerShell(containerId: containerId)
            } catch {
                await MainActor.run { [weak self] in
                    self?.showToast("Terminal error: \(error.localizedDescription)")
                }
            }
        }
    }

    func openLogsInTerminal(containerId: String) {
        guard let core else { return }
        Task.detached { [core] in
            do {
                try core.openContainerLogsTerminal(containerId: containerId)
            } catch {
                await MainActor.run { [weak self] in
                    self?.showToast("Terminal error: \(error.localizedDescription)")
                }
            }
        }
    }

    func openPortInBrowser(port: UInt16) {
        guard let url = URL(string: "http://localhost:\(port)") else { return }
        NSWorkspace.shared.open(url)
    }

    func runPreset(name: String, start: Bool) {
        runDockerWithCooldown(
            tryBegin: {
                guard !busyPresets.contains(name) else { return false }
                busyPresets.insert(name)
                return true
            },
            onCooldownEnd: { store in
                store.busyPresets.remove(name)
            },
            errorPrefix: "Preset error",
            work: { core in
                try core.runPreset(presetName: name, start: start)
            },
            onSuccess: { store, _ in
                store.showToast("Preset '\(name)' \(start ? "started" : "stopped")")
            }
        )
    }

    // MARK: - Docker Resource Settings & Engine Control

    var allContainers: [FfiContainer] {
        snapshot.composeStacks.flatMap(\.containers) + snapshot.standaloneContainers
    }

    func toggleSettings() {
        isShowingSettings.toggle()
        if isShowingSettings {
            loadDockerResourceSettings()
        }
    }

    func openSettings() {
        isShowingSettings = true
        loadDockerResourceSettings()
    }

    func closeSettings() {
        isShowingSettings = false
    }

    func loadDockerResourceSettings() {
        guard let core, !isLoadingDockerSettings else { return }
        isLoadingDockerSettings = true
        Task { [weak self] in
            do {
                let loaded = try await Task.detached(priority: .userInitiated) {
                    try core.getDockerResourceSettings()
                }.value
                self?.applyLoadedDockerSettings(loaded)
            } catch {
                self?.showToast("Settings error: \(error.localizedDescription)")
            }
            self?.isLoadingDockerSettings = false
        }
    }

    private func applyLoadedDockerSettings(_ loaded: FfiDockerResourceSettings) {
        dockerSettings = loaded
        draftCpuCount = Double(max(1, loaded.cpus))
        draftMemoryMb = Double(max(1024, loaded.memoryMb))
        draftSwapMb = Double(loaded.swapMb)
        draftDiskGb = Double(max(16, loaded.diskSizeMb / 1024))
        draftColimaHome = loaded.colimaHome
        draftDataFolder = loaded.dataFolder
        draftMoveDiskImage = true
        draftResourceSaver = loaded.useResourceSaver
        draftResourceSaverMinutes = Double(max(1, loaded.resourceSaverTimeoutMinutes))
        draftGcEnabled = loaded.daemon.builderGcEnabled
        draftGcKeepStorage = loaded.daemon.builderGcKeepStorage.isEmpty ? "20GB" : loaded.daemon.builderGcKeepStorage
        draftExperimental = loaded.daemon.experimental
        draftShmSize = loaded.daemon.defaultShmSize
    }

    var hasVmResourceChanges: Bool {
        guard let settings = dockerSettings else { return false }

        let baselineCpus = max(1, settings.cpus)
        let currentCpus = UInt32(max(1, Int(draftCpuCount.rounded())))
        if currentCpus != baselineCpus { return true }

        let baselineMem = max(1024, settings.memoryMb)
        let currentMem = UInt64(max(1024, Int(draftMemoryMb.rounded())))
        if currentMem != baselineMem { return true }

        let baselineDiskGb = max(16, settings.diskSizeMb / 1024)
        let currentDiskGb = UInt64(max(16, Int(draftDiskGb.rounded())))
        if currentDiskGb != baselineDiskGb { return true }

        if settings.runtime == .colima {
            let baselineColimaHome = settings.colimaHome.trimmingCharacters(in: .whitespacesAndNewlines)
            let currentColimaHome = draftColimaHome.trimmingCharacters(in: .whitespacesAndNewlines)
            if currentColimaHome != baselineColimaHome { return true }
        }

        let baselineFolder = settings.dataFolder.trimmingCharacters(in: .whitespacesAndNewlines)
        let currentFolder = draftDataFolder.trimmingCharacters(in: .whitespacesAndNewlines)
        if currentFolder != baselineFolder { return true }

        if settings.runtime != .colima {
            let currentSwap = UInt64(max(0, Int(draftSwapMb.rounded())))
            if currentSwap != settings.swapMb { return true }

            if draftResourceSaver != settings.useResourceSaver { return true }

            if draftResourceSaver {
                let baselineTimeout = max(1, settings.resourceSaverTimeoutMinutes)
                let currentTimeout = UInt32(max(1, Int(draftResourceSaverMinutes.rounded())))
                if currentTimeout != baselineTimeout { return true }
            }
        }

        return false
    }

    var hasDaemonSettingsChanges: Bool {
        guard let settings = dockerSettings else { return false }

        if draftGcEnabled != settings.daemon.builderGcEnabled { return true }

        let baselineKeep = settings.daemon.builderGcKeepStorage.isEmpty
            ? "20GB"
            : settings.daemon.builderGcKeepStorage
        if draftGcEnabled && draftGcKeepStorage != baselineKeep { return true }

        if draftExperimental != settings.daemon.experimental { return true }

        let baselineShm = settings.daemon.defaultShmSize.trimmingCharacters(in: .whitespacesAndNewlines)
        let currentShm = draftShmSize.trimmingCharacters(in: .whitespacesAndNewlines)
        if currentShm != baselineShm { return true }

        return false
    }

    func resetVmDrafts() {
        guard let settings = dockerSettings else { return }
        draftCpuCount = Double(max(1, settings.cpus))
        draftMemoryMb = Double(max(1024, settings.memoryMb))
        draftSwapMb = Double(settings.swapMb)
        draftDiskGb = Double(max(16, settings.diskSizeMb / 1024))
        draftColimaHome = settings.colimaHome
        draftDataFolder = settings.dataFolder
        draftMoveDiskImage = true
        draftResourceSaver = settings.useResourceSaver
        draftResourceSaverMinutes = Double(max(1, settings.resourceSaverTimeoutMinutes))
        showToast("Reset VM resource drafts")
    }

    func resetDaemonDrafts() {
        guard let settings = dockerSettings else { return }
        draftGcEnabled = settings.daemon.builderGcEnabled
        draftGcKeepStorage = settings.daemon.builderGcKeepStorage.isEmpty
            ? "20GB"
            : settings.daemon.builderGcKeepStorage
        draftExperimental = settings.daemon.experimental
        draftShmSize = settings.daemon.defaultShmSize
        showToast("Reset daemon drafts")
    }

    func resetDockerDrafts() {
        guard let dockerSettings else { return }
        applyLoadedDockerSettings(dockerSettings)
        showToast("Reset resource drafts")
    }

    func saveDockerResourceSettings(updateVm: Bool, updateDaemon: Bool, restartAfter: Bool) {
        let daemon = FfiDockerDaemonSettings(
            experimental: draftExperimental,
            builderGcEnabled: draftGcEnabled,
            builderGcKeepStorage: draftGcKeepStorage,
            defaultShmSize: draftShmSize
        )
        let update = FfiDockerResourceUpdate(
            cpus: UInt32(max(1, Int(draftCpuCount.rounded()))),
            memoryMb: UInt64(max(1024, Int(draftMemoryMb.rounded()))),
            swapMb: UInt64(max(0, Int(draftSwapMb.rounded()))),
            diskSizeMb: UInt64(max(16, Int(draftDiskGb.rounded()))) * 1024,
            colimaHome: draftColimaHome,
            dataFolder: draftDataFolder,
            moveDiskImage: draftMoveDiskImage,
            useResourceSaver: draftResourceSaver,
            resourceSaverTimeoutMinutes: UInt32(max(1, Int(draftResourceSaverMinutes.rounded()))),
            daemon: daemon,
            updateVmSettings: updateVm,
            updateDaemonSettings: updateDaemon,
            restartAfterSave: restartAfter
        )

        runDockerWithCooldown(
            tryBegin: {
                guard !isApplyingDockerSettings else { return false }
                isApplyingDockerSettings = true
                return true
            },
            onCooldownEnd: { store in
                store.isApplyingDockerSettings = false
            },
            errorPrefix: "Save settings error",
            work: { core in
                try core.updateDockerResourceSettings(update: update)
            },
            onSuccess: { store, updated in
                store.applyLoadedDockerSettings(updated)
                let name = updated.runtime == .colima ? "Colima" : "Docker"
                store.showToast(restartAfter ? "Applied & restarted \(name)" : "Saved \(name) settings")
            }
        )
    }

    func controlDockerDesktop(action: FfiContainerAction) {
        let runtimeName = dockerSettings?.runtime == .colima ? "Colima" : "Docker Desktop"
        let label: String = switch action {
        case .start: "Started \(runtimeName)"
        case .stop: "Stopped \(runtimeName)"
        case .restart: "Restarted \(runtimeName)"
        default: "Updated \(runtimeName)"
        }

        runDockerWithCooldown(
            tryBegin: {
                guard !isControllingDockerEngine else { return false }
                isControllingDockerEngine = true
                return true
            },
            onCooldownEnd: { store in
                store.isControllingDockerEngine = false
            },
            errorPrefix: "\(runtimeName) error",
            work: { core in
                try core.controlDockerDesktop(action: action)
            },
            onSuccess: { store, _ in
                store.showToast(label)
                store.loadDockerResourceSettings()
            }
        )
    }

    func pruneBuildCache() {
        runDockerWithCooldown(
            tryBegin: {
                guard !isPruningBuildCache else { return false }
                isPruningBuildCache = true
                return true
            },
            onCooldownEnd: { store in
                store.isPruningBuildCache = false
            },
            errorPrefix: "Build cache prune error",
            work: { core in
                try core.pruneBuildCache()
            },
            onSuccess: { store, reclaimed in
                let mb = Double(reclaimed) / (1024.0 * 1024.0)
                store.showToast(String(format: "Cleared %.1f MB build cache", mb))
                store.loadDockerResourceSettings()
            }
        )
    }

    func updateContainerLimits(id: String, name: String, cpuCores: Double, memoryMb: UInt64) {
        runDockerWithCooldown(
            tryBegin: {
                guard !busyContainerLimitIds.contains(id) else { return false }
                busyContainerLimitIds.insert(id)
                return true
            },
            onCooldownEnd: { store in
                store.busyContainerLimitIds.remove(id)
            },
            errorPrefix: "Limit error",
            work: { core in
                try core.updateContainerResources(
                    containerId: id,
                    cpuCores: cpuCores,
                    memoryMb: memoryMb
                )
            },
            onSuccess: { store, _ in
                let cpuText = cpuCores > 0 ? String(format: "%.1f CPU", cpuCores) : "Max CPU"
                let memText = memoryMb > 0 ? "\(memoryMb) MB" : "Max RAM"
                store.showToast("Updated '\(name)': \(cpuText) • \(memText)")
            }
        )
    }

    func browseColimaHome() {
        let panel = NSOpenPanel()
        panel.title = "Choose Colima Home (COLIMA_HOME)"
        panel.message = "Select the folder where Colima stores its configuration, VM disk, and Docker data (e.g. /Volumes/ssd_mini/colima_home or ~/.colima)."
        panel.canChooseFiles = false
        panel.canChooseDirectories = true
        panel.canCreateDirectories = true
        panel.allowsMultipleSelection = false

        let initialPath = draftColimaHome.trimmingCharacters(in: .whitespacesAndNewlines)
        if !initialPath.isEmpty {
            panel.directoryURL = URL(fileURLWithPath: initialPath)
        }

        NSApp.activate(ignoringOtherApps: true)
        guard panel.runModal() == .OK, let selected = panel.url else { return }

        let previousHome = draftColimaHome.trimmingCharacters(in: .whitespacesAndNewlines)
        let newHome = selected.path
        draftColimaHome = newHome

        // Keep the displayed Disk Image Location synced when it was inside the previous Colima Home.
        if !previousHome.isEmpty, draftDataFolder.hasPrefix(previousHome) {
            let suffix = String(draftDataFolder.dropFirst(previousHome.count))
            draftDataFolder = newHome + suffix
        } else if draftDataFolder.isEmpty {
            draftDataFolder = URL(fileURLWithPath: newHome)
                .appendingPathComponent("_lima/_disks/colima")
                .path
        }
    }

    func browseDockerDiskLocation() {
        let isColima = dockerSettings?.runtime == .colima
        let panel = NSOpenPanel()
        panel.title = isColima ? "Choose Colima Disk Image Location" : "Choose Docker Disk Image Location"
        panel.message = isColima
            ? "Select the folder where Colima stores its Lima datadisk (e.g. external SSD or ~/.colima/_lima/_disks/colima)."
            : "Select the folder where Docker Desktop stores Docker.raw (e.g. external SSD or ~/Library/Containers/com.docker.docker/Data/vms/0/data)."
        panel.canChooseFiles = false
        panel.canChooseDirectories = true
        panel.canCreateDirectories = true
        panel.allowsMultipleSelection = false

        let initialPath = draftDataFolder.trimmingCharacters(in: .whitespacesAndNewlines)
        if !initialPath.isEmpty {
            panel.directoryURL = URL(fileURLWithPath: initialPath)
        }

        NSApp.activate(ignoringOtherApps: true)
        guard panel.runModal() == .OK, let selected = panel.url else { return }
        draftDataFolder = selected.path
    }

    func authorizeDockerSettingsFolder() {
        let panel = NSOpenPanel()
        panel.title = "Authorize Docker Desktop Settings"
        panel.message = "Select ~/Library/Group Containers/group.com.docker to allow Runline to read & update VM resource limits."
        panel.canChooseFiles = true
        panel.canChooseDirectories = true
        panel.allowsMultipleSelection = false
        let defaultDir = FileManager.default.homeDirectoryForCurrentUser
            .appendingPathComponent("Library/Group Containers/group.com.docker")
        panel.directoryURL = defaultDir

        NSApp.activate(ignoringOtherApps: true)
        guard panel.runModal() == .OK, let selected = panel.url else { return }

        if selected.startAccessingSecurityScopedResource() {
            authorizedDockerFolderUrl?.stopAccessingSecurityScopedResource()
            authorizedDockerFolderUrl = selected
            if let data = try? selected.bookmarkData(
                options: .withSecurityScope,
                includingResourceValuesForKeys: nil,
                relativeTo: nil
            ) {
                UserDefaults.standard.set(data, forKey: Self.dockerBookmarkDefaultsKey)
            }
        }
        loadDockerResourceSettings()
    }

    func openDockerDesktopApp() {
        let dockerUrl = URL(fileURLWithPath: "/Applications/Docker.app")
        if FileManager.default.fileExists(atPath: dockerUrl.path) {
            NSWorkspace.shared.open(dockerUrl)
        } else {
            showToast("Docker.app not found in /Applications")
        }
    }

    private func restoreDockerFolderBookmark() {
        guard let data = UserDefaults.standard.data(forKey: Self.dockerBookmarkDefaultsKey) else {
            return
        }
        var stale = false
        guard let url = try? URL(
            resolvingBookmarkData: data,
            options: [.withSecurityScope],
            relativeTo: nil,
            bookmarkDataIsStale: &stale
        ) else {
            return
        }
        if url.startAccessingSecurityScopedResource() {
            authorizedDockerFolderUrl = url
        }
    }

    // MARK: - Ports, Tunnels, DB, LLM, System, Git/CI

    func killPort(pid: UInt32, force: Bool) {
        guard let core else { return }
        Task.detached { [core] in
            do {
                try core.killPort(pid: pid, force: force)
                await MainActor.run { [weak self] in
                    self?.showToast("Sent \(force ? "SIGKILL" : "SIGTERM") to PID \(pid)")
                }
            } catch {
                await MainActor.run { [weak self] in
                    self?.showToast("Kill failed: \(error.localizedDescription)")
                }
            }
        }
    }

    func copyDatabaseUri(kind: FfiDatabaseKind, label: String, fallbackUri: String) {
        guard let core else {
            copyToClipboard(fallbackUri, feedback: "Copied \(label) URI")
            return
        }
        Task.detached { [core] in
            do {
                let uri = try core.getDatabaseUri(kind: kind)
                await MainActor.run { [weak self] in
                    self?.copyToClipboard(uri, feedback: "Copied \(label) URI")
                }
            } catch {
                await MainActor.run { [weak self] in
                    self?.showToast("Keychain error: \(error.localizedDescription)")
                }
            }
        }
    }

    func flushRedis(host: String, port: UInt16) {
        guard let core else { return }
        Task.detached { [core] in
            do {
                try core.flushRedis(host: host, port: port)
                await MainActor.run { [weak self] in
                    self?.showToast("Flushed Redis at \(host):\(port)")
                }
            } catch {
                await MainActor.run { [weak self] in
                    self?.showToast("Redis flush failed: \(error.localizedDescription)")
                }
            }
        }
    }

    func unloadLlm(provider: FfiLlmProvider, modelName: String) {
        guard let core else { return }
        Task.detached { [core] in
            do {
                try core.unloadLlm(provider: provider, modelName: modelName)
                await MainActor.run { [weak self] in
                    self?.showToast("Unloaded \(modelName)")
                }
            } catch {
                await MainActor.run { [weak self] in
                    self?.showToast("Unload failed: \(error.localizedDescription)")
                }
            }
        }
    }

    func toggleCaffeinate() {
        guard let core else { return }
        let target = !snapshot.telemetry.caffeinateActive
        Task.detached { [core] in
            do {
                try core.setManualCaffeinate(active: target)
            } catch {
                await MainActor.run { [weak self] in
                    self?.showToast("Caffeinate error: \(error.localizedDescription)")
                }
            }
        }
    }

    func setLaunchAtLogin(_ enabled: Bool) {
        guard let core else { return }
        Task.detached { [core] in
            do {
                let updated = try core.setLaunchAtLogin(enabled: enabled)
                await MainActor.run { [weak self] in
                    self?.applySnapshot(updated)
                }
            } catch {
                await MainActor.run { [weak self] in
                    self?.showToast("LaunchAgent error: \(error.localizedDescription)")
                }
            }
        }
    }

    func saveGithubPat(_ token: String) {
        guard let core else { return }
        Task.detached { [core] in
            do {
                try core.saveGithubPat(token: token)
                await MainActor.run { [weak self] in
                    self?.showToast("GitHub PAT saved to Keychain")
                }
            } catch {
                await MainActor.run { [weak self] in
                    self?.showToast("Keychain error: \(error.localizedDescription)")
                }
            }
        }
    }

    func addGithubRepos(_ rawEntries: [String]) {
        let cleaned = rawEntries
            .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            .filter { !$0.isEmpty }
        guard !cleaned.isEmpty else { return }

        var nextRepos = gitCiConfig.githubRepos
        for entry in cleaned where !nextRepos.contains(where: { $0.caseInsensitiveCompare(entry) == .orderedSame }) {
            nextRepos.append(entry)
        }
        persistGitCiConfig(
            repos: nextRepos,
            scanDirs: gitCiConfig.scanDirs,
            successToast: "Added GitHub repository to CI & Vercel tracker"
        )
    }

    func removeGithubRepo(_ repo: String) {
        let nextRepos = gitCiConfig.githubRepos.filter {
            $0.caseInsensitiveCompare(repo) != .orderedSame
        }
        persistGitCiConfig(
            repos: nextRepos,
            scanDirs: gitCiConfig.scanDirs,
            successToast: "Removed '\(repo)' from CI & Vercel tracker"
        )
    }

    func addGitScanFoldersViaFinder() {
        let panel = NSOpenPanel()
        panel.title = "Add Local Git Scan Folder"
        panel.message = "Select one or more folders to watch for uncommitted or unpushed Git repositories."
        panel.prompt = "Add Folder"
        panel.canChooseFiles = false
        panel.canChooseDirectories = true
        panel.canCreateDirectories = false
        panel.allowsMultipleSelection = true

        let home = FileManager.default.homeDirectoryForCurrentUser
        let programmingDir = home.appendingPathComponent("Programming")
        panel.directoryURL = FileManager.default.fileExists(atPath: programmingDir.path) ? programmingDir : home

        NSApp.activate(ignoringOtherApps: true)
        guard panel.runModal() == .OK else { return }

        let chosenPaths = panel.urls.map { abbreviateHomePath($0.path) }
        guard !chosenPaths.isEmpty else { return }

        var nextDirs = gitCiConfig.scanDirs
        var addedCount = 0
        for path in chosenPaths {
            if !nextDirs.contains(path) {
                nextDirs.append(path)
                addedCount += 1
            }
        }

        guard addedCount > 0 else {
            showToast("Selected folder is already in Git scan list")
            return
        }

        persistGitCiConfig(
            repos: gitCiConfig.githubRepos,
            scanDirs: nextDirs,
            successToast: "Added \(addedCount) folder\(addedCount == 1 ? "" : "s") to Git watcher"
        )
    }

    func removeGitScanFolder(_ folder: String) {
        let nextDirs = gitCiConfig.scanDirs.filter { $0 != folder }
        persistGitCiConfig(
            repos: gitCiConfig.githubRepos,
            scanDirs: nextDirs,
            successToast: "Removed '\(folder)' from Git watcher"
        )
    }

    private func persistGitCiConfig(repos: [String], scanDirs: [String], successToast: String) {
        guard let core else { return }
        Task.detached { [core] in
            do {
                let updated = try core.updateGitCiConfig(githubRepos: repos, scanDirs: scanDirs)
                let savedConfig = core.getGitCiConfig()
                await MainActor.run { [weak self] in
                    self?.gitCiConfig = savedConfig
                    self?.applySnapshot(updated)
                    self?.showToast(successToast)
                }
            } catch {
                await MainActor.run { [weak self] in
                    self?.showToast("Config error: \(error.localizedDescription)")
                }
            }
        }
    }

    private func abbreviateHomePath(_ path: String) -> String {
        let homePath = FileManager.default.homeDirectoryForCurrentUser.path
        if path == homePath {
            return "~"
        }
        if path.hasPrefix(homePath + "/") {
            return "~/" + path.dropFirst(homePath.count + 1)
        }
        return path
    }

    // MARK: - Clipboard & Decoder

    func copyToClipboard(_ text: String, feedback: String? = "Copied to clipboard") {
        let pasteboard = NSPasteboard.general
        pasteboard.clearContents()
        pasteboard.setString(text, forType: .string)
        lastWrittenChangeCount = pasteboard.changeCount
        lastPasteboardChangeCount = pasteboard.changeCount
        if let feedback {
            showToast(feedback)
        }
    }

    func writeDecodedClipToClipboard() {
        guard let clip = snapshot.decodedClip else { return }
        copyToClipboard(clip.formattedOutput, feedback: "Decoded result copied")
        dismissDecodedClip()
    }

    func dismissDecodedClip() {
        guard let core else { return }
        Task.detached { [core] in
            let updated = core.dismissDecodedClip()
            await MainActor.run { [weak self] in
                self?.applySnapshot(updated)
            }
        }
    }

    private func startClipboardWatcher() {
        clipboardTimer = Timer.scheduledTimer(withTimeInterval: 1.0, repeats: true) { [weak self] _ in
            Task { @MainActor [weak self] in
                self?.pollClipboardChangeCount()
            }
        }
    }

    private func pollClipboardChangeCount() {
        let pasteboard = NSPasteboard.general
        let current = pasteboard.changeCount
        guard current != lastPasteboardChangeCount else { return }
        lastPasteboardChangeCount = current
        if let written = lastWrittenChangeCount, written == current {
            return
        }
        guard let text = pasteboard.string(forType: .string), !text.isEmpty else { return }
        guard let core else { return }

        Task.detached { [core] in
            let updated = core.inspectClipboard(text: text)
            await MainActor.run { [weak self] in
                self?.applySnapshot(updated)
            }
        }
    }

    private func startWakeObserver() {
        wakeObserver = NSWorkspace.shared.notificationCenter.addObserver(
            forName: NSWorkspace.didWakeNotification,
            object: nil,
            queue: .main
        ) { [weak self] _ in
            Task { @MainActor [weak self] in
                guard let core = self?.core else { return }
                Task.detached { [core] in
                    core.notifySystemWake()
                }
            }
        }
    }

    func showToast(_ message: String) {
        toastMessage = message
        Task { @MainActor [weak self] in
            try? await Task.sleep(nanoseconds: 2_800_000_000)
            if self?.toastMessage == message {
                self?.toastMessage = nil
            }
        }
    }

    func shutdown() {
        clipboardTimer?.invalidate()
        clipboardTimer = nil
        if let wakeObserver {
            NSWorkspace.shared.notificationCenter.removeObserver(wakeObserver)
            self.wakeObserver = nil
        }
        authorizedDockerFolderUrl?.stopAccessingSecurityScopedResource()
        authorizedDockerFolderUrl = nil
        core?.shutdown()
    }
}

private final class CoreStateListenerBridge: StateListener, @unchecked Sendable {
    weak var store: RunlineStore?

    init(store: RunlineStore) {
        self.store = store
    }

    func onStateChanged(snapshot: FfiUiSnapshot) {
        Task { @MainActor [weak self] in
            self?.store?.applySnapshot(snapshot)
        }
    }

    func onAlert(alert: FfiAlert) {
        Task { @MainActor [weak self] in
            self?.store?.handleAlert(alert)
        }
    }
}
