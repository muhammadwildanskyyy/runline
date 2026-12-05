import SwiftUI

struct DockerTabView: View {
    @ObservedObject var store: RunlineStore

    var body: some View {
        if let logContainer = store.inspectedLogsContainer {
            logViewer(for: logContainer)
        } else {
            mainList
        }
    }

    private var mainList: some View {
        VStack(alignment: .leading, spacing: 8) {
            if !store.snapshot.presets.isEmpty {
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 6) {
                        ForEach(store.snapshot.presets, id: \.name) { preset in
                            HStack(spacing: 4) {
                                Text(preset.name)
                                    .font(.system(size: 10.5, weight: .semibold))
                                if store.busyPresets.contains(preset.name) {
                                    SpinnerCircleView(size: 13)
                                } else {
                                    Button("Start") {
                                        store.runPreset(name: preset.name, start: true)
                                    }
                                    .buttonStyle(TactileButtonStyle())
                                    .delayedTooltip("Start all containers in preset '\(preset.name)'")
                                    Button("Stop") {
                                        store.runPreset(name: preset.name, start: false)
                                    }
                                    .buttonStyle(TactileButtonStyle())
                                    .delayedTooltip("Stop all containers in preset '\(preset.name)'")
                                }
                            }
                            .padding(.horizontal, 8)
                            .padding(.vertical, 4)
                            .background(Color.white.opacity(0.06), in: RoundedRectangle(cornerRadius: 6))
                        }
                    }
                }
            }

            if store.snapshot.dockerAvailable && store.snapshot.runningContainers > 0 {
                DockerResourceMonitorCard(store: store)
            }

            HStack {
                Text(
                    store.snapshot.dockerAvailable
                        ? "Containers (\(store.snapshot.runningContainers) running)"
                        : "Docker daemon offline"
                )
                .font(.system(size: 11, weight: .semibold))
                .foregroundStyle(.secondary)

                Spacer()

                if store.snapshot.dockerAvailable {
                    if store.isPruningDocker {
                        HStack(spacing: 4) {
                            SpinnerCircleView(size: 12)
                            Text("Pruning...")
                                .font(.system(size: 10.5, weight: .medium))
                                .foregroundStyle(.secondary)
                        }
                    } else {
                        Button("Prune Unused") {
                            store.pruneUnused()
                        }
                        .buttonStyle(TactileButtonStyle())
                        .delayedTooltip("Remove stopped containers and unused images to free disk space")
                    }
                }
            }

            if !store.snapshot.dockerAvailable {
                Text("Start Docker Desktop, OrbStack, or Colima to manage containers.")
                    .font(.system(size: 11))
                    .foregroundStyle(.secondary)
                    .padding(.vertical, 6)
            } else if store.snapshot.composeStacks.isEmpty && store.snapshot.standaloneContainers.isEmpty {
                Text("No containers found.")
                    .font(.system(size: 11))
                    .foregroundStyle(.secondary)
                    .padding(.vertical, 6)
            } else {
                VStack(alignment: .leading, spacing: 8) {
                    ForEach(store.snapshot.composeStacks, id: \.project) { stack in
                        stackCard(stack)
                    }
                    ForEach(store.snapshot.standaloneContainers, id: \.id) { container in
                        containerRow(container, isSubContainer: false)
                    }
                }
            }
        }
    }

    private func stackCard(_ stack: FfiComposeStack) -> some View {
        let expanded = store.isStackExpanded(stack.project)
        let runningInStack = stack.containers.filter { $0.state == .running }.count

        return VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 6) {
                Button {
                    store.toggleStackExpanded(stack.project)
                } label: {
                    HStack(spacing: 6) {
                        Image(systemName: "chevron.right")
                            .font(.system(size: 10, weight: .bold))
                            .foregroundStyle(.secondary)
                            .rotationEffect(.degrees(expanded ? 90 : 0))
                            .animation(.easeInOut(duration: 0.14), value: expanded)
                            .frame(width: 12)

                        Image(systemName: "square.stack.3d.up")
                            .font(.system(size: 11))
                            .foregroundStyle(.cyan)

                        Text(stack.project)
                            .font(.system(size: 11.5, weight: .semibold))
                            .lineLimit(1)

                        Text("\(runningInStack)/\(stack.containers.count)")
                            .font(.system(size: 10, design: .monospaced))
                            .foregroundStyle(.secondary)
                    }
                    .contentShape(Rectangle())
                }
                .buttonStyle(TactileIconButtonStyle(horizontalPadding: 0, verticalPadding: 1))
                .delayedTooltip(
                    expanded
                        ? "Collapse container list for stack '\(stack.project)'"
                        : "Expand container list for stack '\(stack.project)'"
                )

                Spacer()

                if store.busyStacks.contains(stack.project) {
                    SpinnerCircleView(size: 14)
                        .delayedTooltip("Processing action for stack '\(stack.project)'")
                } else {
                    Button("Start") { store.performStackAction(project: stack.project, action: .start) }
                        .buttonStyle(TactileButtonStyle())
                        .delayedTooltip("Start all containers in stack '\(stack.project)'")
                    Button("Stop") { store.performStackAction(project: stack.project, action: .stop) }
                        .buttonStyle(TactileButtonStyle())
                        .delayedTooltip("Stop all containers in stack '\(stack.project)'")
                    Button("Restart") { store.performStackAction(project: stack.project, action: .restart) }
                        .buttonStyle(TactileButtonStyle())
                        .delayedTooltip("Restart all containers in stack '\(stack.project)'")
                }

                let isStackBusy = store.busyStacks.contains(stack.project)
                Button {
                    store.confirmDeleteStackProject =
                        (store.confirmDeleteStackProject == stack.project) ? nil : stack.project
                } label: {
                    Image(systemName: "trash")
                        .foregroundStyle(.red.opacity(isStackBusy ? 0.35 : 0.85))
                }
                .buttonStyle(TactileIconButtonStyle())
                .disabled(isStackBusy)
                .delayedTooltip("Delete entire stack '\(stack.project)' and all \(stack.containers.count) containers (asks for confirmation)")
            }

            if store.confirmDeleteStackProject == stack.project {
                HStack(spacing: 6) {
                    Text("Remove entire stack '\(stack.project)' (\(stack.containers.count) containers)?")
                        .font(.system(size: 10, weight: .medium))
                        .foregroundStyle(.red)
                    Spacer()
                    Button("Confirm Delete") {
                        store.deleteStack(project: stack.project, force: true)
                    }
                    .buttonStyle(TactileButtonStyle(prominent: true, tint: .red))
                    .disabled(store.busyStacks.contains(stack.project))
                    .delayedTooltip("Force remove all containers in stack '\(stack.project)'")
                    Button("Cancel") {
                        store.confirmDeleteStackProject = nil
                    }
                    .buttonStyle(TactileButtonStyle())
                    .delayedTooltip("Cancel deleting stack '\(stack.project)'")
                }
                .padding(6)
                .background(Color.red.opacity(0.12), in: RoundedRectangle(cornerRadius: 6))
            }

            if expanded {
                VStack(alignment: .leading, spacing: 5) {
                    ForEach(stack.containers, id: \.id) { container in
                        containerRow(container, isSubContainer: true)
                    }
                }
                .padding(.leading, 14)
            }
        }
        .padding(8)
        .background(Color.white.opacity(0.05), in: RoundedRectangle(cornerRadius: 8))
    }

    private func containerRow(_ container: FfiContainer, isSubContainer: Bool) -> some View {
        let expanded = store.isContainerExpanded(container.id)
        let isConfirmingDelete = store.confirmDeleteContainerId == container.id

        return VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 6) {
                Button {
                    store.toggleContainerExpanded(container.id)
                } label: {
                    HStack(spacing: 6) {
                        Image(systemName: "chevron.right")
                            .font(.system(size: 9.5, weight: .bold))
                            .foregroundStyle(.secondary)
                            .rotationEffect(.degrees(expanded ? 90 : 0))
                            .animation(.easeInOut(duration: 0.14), value: expanded)
                            .frame(width: 12)

                        Circle()
                            .fill(containerDotColor(container))
                            .frame(width: 7, height: 7)

                        Text(container.name)
                            .font(.system(size: 11.5, weight: .medium))
                            .lineLimit(1)
                            .truncationMode(.tail)

                        if let cpu = container.cpuPercent, let mem = container.memoryMb {
                            Text(String(format: "%.1f%% • %.0fMB", cpu, mem))
                                .font(.system(size: 10, design: .monospaced))
                                .foregroundStyle(.secondary)
                        }
                    }
                    .contentShape(Rectangle())
                }
                .buttonStyle(TactileIconButtonStyle(horizontalPadding: 0, verticalPadding: 1))
                .delayedTooltip(
                    expanded
                        ? "Hide details, charts, and actions for '\(container.name)'"
                        : "Show details, charts, and actions for '\(container.name)'"
                )

                Spacer()

                let isBusy = store.busyContainers.contains(container.id)

                if isBusy {
                    SpinnerCircleView(size: 14)
                        .delayedTooltip("Processing action for container '\(container.name)'")
                } else {
                    if container.state == .running {
                        Button { store.performContainerAction(id: container.id, action: .stop) } label: {
                            Image(systemName: "stop.fill")
                        }
                        .buttonStyle(TactileIconButtonStyle())
                        .delayedTooltip("Stop container '\(container.name)'")
                    } else if container.state == .paused {
                        Button { store.performContainerAction(id: container.id, action: .unpause) } label: {
                            Image(systemName: "play.fill")
                        }
                        .buttonStyle(TactileIconButtonStyle())
                        .delayedTooltip("Resume paused container '\(container.name)'")
                    } else {
                        Button { store.performContainerAction(id: container.id, action: .start) } label: {
                            Image(systemName: "play.fill")
                        }
                        .buttonStyle(TactileIconButtonStyle())
                        .delayedTooltip("Start container '\(container.name)'")
                    }

                    Button { store.performContainerAction(id: container.id, action: .restart) } label: {
                        Image(systemName: "arrow.triangle.2.circlepath")
                    }
                    .buttonStyle(TactileIconButtonStyle())
                    .delayedTooltip("Restart container '\(container.name)'")
                }

                Button {
                    store.confirmDeleteContainerId =
                        (store.confirmDeleteContainerId == container.id) ? nil : container.id
                } label: {
                    Image(systemName: "trash")
                        .foregroundStyle(.red.opacity(isBusy ? 0.35 : 0.85))
                }
                .buttonStyle(TactileIconButtonStyle())
                .disabled(isBusy)
                .delayedTooltip("Delete container '\(container.name)' (asks for confirmation)")
            }

            if isConfirmingDelete {
                HStack(spacing: 6) {
                    Text("Remove '\(container.name)'\(container.state == .running ? " (force stop)" : "")?")
                        .font(.system(size: 10, weight: .medium))
                        .foregroundStyle(.red)
                    Spacer()
                    Button("Confirm Delete") {
                        store.deleteContainer(id: container.id, name: container.name, force: true)
                    }
                    .buttonStyle(TactileButtonStyle(prominent: true, tint: .red))
                    .disabled(store.busyContainers.contains(container.id))
                    .delayedTooltip("Permanently remove container '\(container.name)'")
                    Button("Cancel") {
                        store.confirmDeleteContainerId = nil
                    }
                    .buttonStyle(TactileButtonStyle())
                    .delayedTooltip("Cancel deleting container '\(container.name)'")
                }
                .padding(6)
                .background(Color.red.opacity(0.12), in: RoundedRectangle(cornerRadius: 6))
            }

            if expanded {
                VStack(alignment: .leading, spacing: 6) {
                    HStack(spacing: 8) {
                        Text(container.image)
                            .font(.system(size: 10, design: .monospaced))
                            .foregroundStyle(.secondary)
                            .lineLimit(1)
                            .truncationMode(.middle)
                        Spacer()
                        Text(container.shortId)
                            .font(.system(size: 10, design: .monospaced))
                            .foregroundStyle(.secondary)
                    }

                    // Per-container mini real-time CPU & RAM sparklines when running
                    if container.state == .running, let cpu = container.cpuPercent, let mem = container.memoryMb {
                        let cpuHist = store.perContainerCpuHistory[container.id] ?? [cpu]
                        let memHist = store.perContainerMemHistory[container.id] ?? [mem]
                        HStack(spacing: 6) {
                            VStack(alignment: .leading, spacing: 2) {
                                Text(String(format: "CPU %.1f%%", cpu))
                                    .font(.system(size: 9, weight: .semibold, design: .monospaced))
                                    .foregroundStyle(.cyan)
                                ResourceSparklineChart(
                                    values: cpuHist,
                                    lineColor: .cyan,
                                    fixedUpperBound: max((cpuHist.max() ?? 10) * 1.2, 20),
                                    height: 22
                                )
                            }
                            .padding(5)
                            .background(Color.black.opacity(0.22), in: RoundedRectangle(cornerRadius: 5))

                            VStack(alignment: .leading, spacing: 2) {
                                Text(String(format: "RAM %.0fMB", mem))
                                    .font(.system(size: 9, weight: .semibold, design: .monospaced))
                                    .foregroundStyle(.green)
                                ResourceSparklineChart(
                                    values: memHist,
                                    lineColor: .green,
                                    fixedUpperBound: nil,
                                    height: 22
                                )
                            }
                            .padding(5)
                            .background(Color.black.opacity(0.22), in: RoundedRectangle(cornerRadius: 5))
                        }

                        HStack(spacing: 8) {
                            Text(String(
                                format: "Net ↓%@ ↑%@",
                                formatBytesCompact(container.netRxBytes ?? 0),
                                formatBytesCompact(container.netTxBytes ?? 0)
                            ))
                            .font(.system(size: 9.5, design: .monospaced))
                            .foregroundStyle(.secondary)

                            Text(String(
                                format: "Disk R:%@ W:%@",
                                formatBytesCompact(container.blockReadBytes ?? 0),
                                formatBytesCompact(container.blockWriteBytes ?? 0)
                            ))
                            .font(.system(size: 9.5, design: .monospaced))
                            .foregroundStyle(.secondary)

                            Spacer()

                            if let pids = container.pids {
                                Text("PIDs: \(pids)")
                                    .font(.system(size: 9.5, design: .monospaced))
                                    .foregroundStyle(.secondary)
                            }
                        }
                    }

                    if !container.ports.isEmpty {
                        HStack(spacing: 6) {
                            ForEach(container.ports, id: \.compositeId) { port in
                                Button("localhost:\(port.hostPort) → :\(port.containerPort)") {
                                    store.openPortInBrowser(port: port.hostPort)
                                }
                                .buttonStyle(TactileIconButtonStyle(horizontalPadding: 2, verticalPadding: 1))
                                .foregroundStyle(Color.accentColor)
                                .font(.system(size: 10, design: .monospaced))
                                .delayedTooltip("Open http://localhost:\(port.hostPort) in your browser")
                            }
                        }
                    }

                    HStack(spacing: 6) {
                        if container.state == .running {
                            if store.busyContainers.contains(container.id) {
                                SpinnerCircleView(size: 12)
                            } else {
                                Button("Pause") {
                                    store.performContainerAction(id: container.id, action: .pause)
                                }
                                .buttonStyle(TactileButtonStyle())
                                .delayedTooltip("Pause container '\(container.name)' without stopping it")
                            }
                        }

                        Button("Logs") {
                            store.loadLogs(for: container)
                        }
                        .buttonStyle(TactileButtonStyle())
                        .delayedTooltip("View the last 50 log lines for '\(container.name)'")

                        Button("Shell") {
                            store.openShellInTerminal(containerId: container.shortId)
                        }
                        .buttonStyle(TactileButtonStyle())
                        .delayedTooltip("Open an interactive shell (docker exec sh) for '\(container.name)' in terminal")

                        Button("Tail iTerm") {
                            store.openLogsInTerminal(containerId: container.shortId)
                        }
                        .buttonStyle(TactileButtonStyle())
                        .delayedTooltip("Stream live logs for '\(container.name)' in your terminal app")

                        Button("Copy ID") {
                            store.copyToClipboard(container.shortId, feedback: "Copied ID \(container.shortId)")
                        }
                        .buttonStyle(TactileButtonStyle())
                        .delayedTooltip("Copy container ID (\(container.shortId)) to clipboard")
                    }
                }
                .padding(.leading, 18)
                .padding(.top, 2)
            }
        }
        .padding(6)
        .background(
            Color.white.opacity(isSubContainer ? 0.035 : 0.05),
            in: RoundedRectangle(cornerRadius: 6)
        )
    }

    private func logViewer(for container: FfiContainer) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack {
                Text("Logs: \(container.name)")
                    .font(.system(size: 11.5, weight: .semibold))
                Spacer()
                Button("Open in Terminal") {
                    store.openLogsInTerminal(containerId: container.shortId)
                }
                .buttonStyle(TactileButtonStyle())
                .delayedTooltip("Open a live log stream for this container in terminal")
                Button("Back") {
                    store.closeLogs()
                }
                .buttonStyle(TactileButtonStyle(prominent: true))
                .delayedTooltip("Return to the Docker containers list")
            }

            ScrollView {
                let logRows = store.inspectedLogs.enumerated().map { idx, line in
                    LogLineRow(id: "\(container.id):\(idx):\(line)", text: line)
                }
                LazyVStack(alignment: .leading, spacing: 2) {
                    ForEach(logRows) { row in
                        Text(row.text)
                            .font(.system(size: 10, design: .monospaced))
                            .textSelection(.enabled)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            .frame(height: 280)
            .padding(6)
            .background(Color.black.opacity(0.35), in: RoundedRectangle(cornerRadius: 6))
        }
    }

    private func containerDotColor(_ container: FfiContainer) -> Color {
        if container.health == .unhealthy || container.state == .restarting {
            return .red
        }
        switch container.state {
        case .running: return .green
        case .paused: return .yellow
        default: return .gray
        }
    }

    private func formatBytesCompact(_ bytes: UInt64) -> String {
        let mb = Double(bytes) / (1024.0 * 1024.0)
        if mb >= 1.0 {
            return String(format: "%.1fM", mb)
        }
        let kb = Double(bytes) / 1024.0
        return String(format: "%.0fK", kb)
    }
}

private struct LogLineRow: Identifiable {
    let id: String
    let text: String
}

private extension FfiPortBinding {
    var compositeId: String { "\(hostPort):\(containerPort):\(`protocol`)" }
}
