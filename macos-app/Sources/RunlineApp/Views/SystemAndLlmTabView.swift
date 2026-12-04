import SwiftUI

struct SystemAndLlmTabView: View {
    @ObservedObject var store: RunlineStore

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
                Text("Apple Silicon Telemetry")
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(.secondary)

                VStack(alignment: .leading, spacing: 6) {
                    HStack {
                        Label("Memory Pressure:", systemImage: "memorychip")
                            .font(.system(size: 11.5))
                        Text(pressureLabel)
                            .font(.system(size: 11.5, weight: .bold))
                            .foregroundStyle(pressureColor)
                        Spacer()
                        Text(swapLabel)
                            .font(.system(size: 10.5, design: .monospaced))
                            .foregroundStyle(.secondary)
                    }

                    HStack {
                        Label(
                            store.snapshot.telemetry.onBattery ? "On Battery Power" : "AC Power Connected",
                            systemImage: store.snapshot.telemetry.onBattery ? "battery.50" : "bolt.fill"
                        )
                        .font(.system(size: 11.5))
                        .foregroundStyle(store.snapshot.telemetry.onBattery ? .orange : .green)

                        Spacer()

                        Button(store.snapshot.telemetry.caffeinateActive ? "Disable Caffeinate" : "Keep Awake") {
                            store.toggleCaffeinate()
                        }
                        .buttonStyle(TactileButtonStyle())
                        .delayedTooltip(
                            store.snapshot.telemetry.caffeinateActive
                                ? "Disable Caffeinate so your Mac can sleep normally when idle"
                                : "Keep your Mac awake and prevent automatic sleep"
                        )
                    }
                }
                .padding(8)
                .background(Color.white.opacity(0.05), in: RoundedRectangle(cornerRadius: 8))

                Text("Loaded Local LLMs (\(store.snapshot.llmModels.count))")
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(.secondary)

                if store.snapshot.llmModels.isEmpty {
                    Text("No loaded models detected in Ollama or LM Studio.")
                        .font(.system(size: 11))
                        .foregroundStyle(.secondary)
                } else {
                    ForEach(store.snapshot.llmModels, id: \.name) { model in
                        HStack(spacing: 6) {
                            Text(model.provider == .ollama ? "Ollama" : "LM Studio")
                                .font(.system(size: 10, weight: .semibold))
                                .padding(.horizontal, 5)
                                .padding(.vertical, 2)
                                .background(Color.white.opacity(0.1), in: RoundedRectangle(cornerRadius: 4))

                            Text(model.name)
                                .font(.system(size: 11.5, weight: .medium))
                                .lineLimit(1)

                            if let vram = model.sizeVramBytes {
                                Text(formatBytes(vram))
                                    .font(.system(size: 10, design: .monospaced))
                                    .foregroundStyle(.secondary)
                            }

                            Spacer()

                            Button("Unload") {
                                store.unloadLlm(provider: model.provider, modelName: model.name)
                            }
                            .buttonStyle(TactileButtonStyle(prominent: true, tint: .orange))
                            .delayedTooltip("Unload model '\(model.name)' from memory to free RAM/VRAM")
                        }
                        .padding(6)
                        .background(Color.white.opacity(0.05), in: RoundedRectangle(cornerRadius: 6))
                }
            }
        }
    }

    private var pressureLabel: String {
        switch store.snapshot.telemetry.memoryPressure {
        case .green: return "Normal (Green)"
        case .yellow: return "Warning (Yellow)"
        case .red: return "Critical (Red)"
        }
    }

    private var pressureColor: Color {
        switch store.snapshot.telemetry.memoryPressure {
        case .green: return .green
        case .yellow: return .orange
        case .red: return .red
        }
    }

    private var swapLabel: String {
        let used = formatBytes(store.snapshot.telemetry.swapUsedBytes)
        let total = formatBytes(store.snapshot.telemetry.swapTotalBytes)
        return "Swap: \(used) / \(total)"
    }

    private func formatBytes(_ bytes: UInt64) -> String {
        let gb = Double(bytes) / (1024.0 * 1024.0 * 1024.0)
        if gb >= 1.0 {
            return String(format: "%.2f GB", gb)
        }
        let mb = Double(bytes) / (1024.0 * 1024.0)
        return String(format: "%.0f MB", mb)
    }
}
