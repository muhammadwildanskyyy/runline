import SwiftUI

struct PortsAndDbTabView: View {
    @ObservedObject var store: RunlineStore

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
                // Databases & Caches
                Text("Databases & Caches")
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(.secondary)

                ForEach(store.snapshot.databases, id: \.kind) { db in
                    dbRow(db)
                }

                // Active Tunnels
                if !store.snapshot.tunnels.isEmpty {
                    Text("Active Tunnels (\(store.snapshot.tunnels.count))")
                        .font(.system(size: 11, weight: .semibold))
                        .foregroundStyle(.secondary)

                    ForEach(store.snapshot.tunnels, id: \.pid) { tunnel in
                        HStack(spacing: 6) {
                            Circle().fill(.green).frame(width: 6, height: 6)
                            Text(tunnelLabel(tunnel.kind))
                                .font(.system(size: 11, weight: .semibold))
                            Text(tunnel.target)
                                .font(.system(size: 10.5, design: .monospaced))
                                .lineLimit(1)
                                .truncationMode(.middle)
                            Spacer()
                            Button("Copy") {
                                let copyVal = tunnel.localPort.map { "http://localhost:\($0)" } ?? tunnel.target
                                store.copyToClipboard(copyVal, feedback: "Copied \(copyVal)")
                            }
                            .buttonStyle(TactileButtonStyle())
                            .delayedTooltip("Copy this local tunnel address to clipboard")
                        }
                        .padding(6)
                        .background(Color.white.opacity(0.05), in: RoundedRectangle(cornerRadius: 6))
                    }
                }

                // Listening Dev Ports
                Text("Local Dev Ports (\(store.snapshot.ports.count))")
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(.secondary)

                if store.snapshot.ports.isEmpty {
                    Text("No matching dev ports listening.")
                        .font(.system(size: 11))
                        .foregroundStyle(.secondary)
                } else {
                    ForEach(store.snapshot.ports, id: \.compositeId) { proc in
                        HStack(spacing: 6) {
                            Text(":\(proc.port)")
                                .font(.system(size: 11.5, weight: .bold, design: .monospaced))
                                .foregroundStyle(.cyan)
                            Text(proc.processName)
                                .font(.system(size: 11, weight: .medium))
                            if let folder = proc.projectFolder {
                                Text("[\(folder)]")
                                    .font(.system(size: 10.5))
                                    .foregroundStyle(.secondary)
                                    .lineLimit(1)
                            }
                            Text("pid \(proc.pid)")
                                .font(.system(size: 10, design: .monospaced))
                                .foregroundStyle(.secondary)
                            Spacer()
                            Button("Kill") {
                                store.killPort(pid: proc.pid, force: false)
                            }
                            .buttonStyle(TactileButtonStyle())
                            .delayedTooltip("Gracefully stop process \(proc.processName) (PID \(proc.pid)) using SIGTERM")
                            Button("Force") {
                                store.killPort(pid: proc.pid, force: true)
                            }
                            .buttonStyle(TactileButtonStyle(prominent: true, tint: .red))
                            .delayedTooltip("Force kill process \(proc.processName) (PID \(proc.pid)) immediately using SIGKILL")
                        }
                        .padding(6)
                        .background(Color.white.opacity(0.05), in: RoundedRectangle(cornerRadius: 6))
                    }
            }
        }
    }

    private func dbRow(_ db: FfiDbHealth) -> some View {
        let key = "\(db.host):\(db.port)"
        return HStack(spacing: 6) {
            Circle()
                .fill(db.reachable ? Color.green : Color.gray)
                .frame(width: 7, height: 7)
            Text(dbLabel(db.kind))
                .font(.system(size: 11.5, weight: .medium))
            Text(":\(db.port)")
                .font(.system(size: 10.5, design: .monospaced))
                .foregroundStyle(.secondary)
            if let ms = db.latencyMs {
                Text("\(ms)ms")
                    .font(.system(size: 10, design: .monospaced))
                    .foregroundStyle(.green)
            } else {
                Text("offline")
                    .font(.system(size: 10))
                    .foregroundStyle(.secondary)
            }
            Spacer()

            Button("Copy URI") {
                store.copyDatabaseUri(
                    kind: db.kind,
                    label: dbLabel(db.kind),
                    fallbackUri: db.connectionUri
                )
            }
            .buttonStyle(TactileButtonStyle())
            .delayedTooltip("Copy \(dbLabel(db.kind)) connection URI to clipboard")

            if db.kind == .redis && db.reachable {
                if store.confirmRedisFlushKey == key {
                    Button("Confirm Flush") {
                        store.confirmRedisFlushKey = nil
                        store.flushRedis(host: db.host, port: db.port)
                    }
                    .buttonStyle(TactileButtonStyle(prominent: true, tint: .red))
                    .delayedTooltip("Confirm flushing all keys from Redis at \(db.host):\(db.port) (FLUSHALL)")
                    Button("Cancel") {
                        store.confirmRedisFlushKey = nil
                    }
                    .buttonStyle(TactileButtonStyle())
                    .delayedTooltip("Cancel Redis flush")
                } else {
                    Button("Flush") {
                        store.confirmRedisFlushKey = key
                    }
                    .buttonStyle(TactileButtonStyle(prominent: true, tint: .orange))
                    .delayedTooltip("Clear all cached keys in Redis at \(db.host):\(db.port) (asks for confirmation)")
                }
            }
        }
        .padding(6)
        .background(Color.white.opacity(0.05), in: RoundedRectangle(cornerRadius: 6))
    }

    private func dbLabel(_ kind: FfiDatabaseKind) -> String {
        switch kind {
        case .postgres: return "PostgreSQL"
        case .redis: return "Redis"
        case .mongoDb: return "MongoDB"
        }
    }

    private func tunnelLabel(_ kind: FfiTunnelKind) -> String {
        switch kind {
        case .sshLocalForward: return "SSH"
        case .kubectlPortForward: return "kubectl"
        case .ngrok: return "ngrok"
        case .cloudflared: return "cloudflared"
        }
    }
}

private extension FfiPortProcess {
    var compositeId: String { "\(pid):\(port)" }
}
