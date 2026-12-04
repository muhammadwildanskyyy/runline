import SwiftUI

/// Lightweight native real-time sparkline line + gradient fill chart (zero macro dependencies).
struct ResourceSparklineChart: View {
    let values: [Double]
    let lineColor: Color
    var fixedUpperBound: Double?
    var height: CGFloat = 38

    var body: some View {
        GeometryReader { geo in
            let w = geo.size.width
            let h = geo.size.height
            let points = normalizedPoints(width: w, height: h)

            ZStack {
                // Subtle horizontal baseline & midpoint grid
                Path { path in
                    path.move(to: CGPoint(x: 0, y: h * 0.5))
                    path.addLine(to: CGPoint(x: w, y: h * 0.5))
                    path.move(to: CGPoint(x: 0, y: h - 1))
                    path.addLine(to: CGPoint(x: w, y: h - 1))
                }
                .stroke(Color.white.opacity(0.08), style: StrokeStyle(lineWidth: 0.5, dash: [3, 3]))

                if points.count >= 2 {
                    // Area gradient fill
                    Path { path in
                        path.move(to: CGPoint(x: points[0].x, y: h))
                        for pt in points {
                            path.addLine(to: pt)
                        }
                        path.addLine(to: CGPoint(x: points[points.count - 1].x, y: h))
                        path.closeSubpath()
                    }
                    .fill(
                        LinearGradient(
                            colors: [lineColor.opacity(0.32), lineColor.opacity(0.02)],
                            startPoint: .top,
                            endPoint: .bottom
                        )
                    )

                    // Crisp stroke line
                    Path { path in
                        path.move(to: points[0])
                        for pt in points.dropFirst() {
                            path.addLine(to: pt)
                        }
                    }
                    .stroke(lineColor, style: StrokeStyle(lineWidth: 1.6, lineCap: .round, lineJoin: .round))

                    // Live latest point dot
                    if let last = points.last {
                        Circle()
                            .fill(lineColor)
                            .frame(width: 5, height: 5)
                            .position(last)
                    }
                } else {
                    Text("Sampling…")
                        .font(.system(size: 9.5))
                        .foregroundStyle(.secondary)
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                }
            }
        }
        .frame(height: height)
    }

    private func normalizedPoints(width: CGFloat, height: CGFloat) -> [CGPoint] {
        guard values.count >= 2, width > 4, height > 4 else { return [] }
        let maxVal = max(fixedUpperBound ?? (values.max() ?? 1.0) * 1.15, 0.01)
        let topPad: CGFloat = 4
        let usableH = max(height - topPad - 2, 1)
        let count = values.count

        return values.enumerated().map { idx, val in
            let x = width * CGFloat(idx) / CGFloat(max(count - 1, 1))
            let ratio = min(max(val / maxVal, 0.0), 1.0)
            let y = topPad + usableH * (1.0 - CGFloat(ratio))
            return CGPoint(x: x, y: y)
        }
    }
}

struct DockerResourceMonitorCard: View {
    @ObservedObject var store: RunlineStore

    var body: some View {
        let latest = store.dockerHistory.last
        let cpuValues = store.dockerHistory.map(\.cpuPercent)
        let memValues = store.dockerHistory.map(\.memoryMb)
        let netValues = store.dockerHistory.map { $0.netRxKbps + $0.netTxKbps }

        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 6) {
                Button {
                    store.showDockerCharts.toggle()
                } label: {
                    HStack(spacing: 5) {
                        Image(systemName: "chevron.right")
                            .font(.system(size: 9.5, weight: .bold))
                            .foregroundStyle(.secondary)
                            .rotationEffect(.degrees(store.showDockerCharts ? 90 : 0))
                            .animation(.easeInOut(duration: 0.14), value: store.showDockerCharts)
                            .frame(width: 12)
                        Image(systemName: "chart.xyaxis.line")
                            .font(.system(size: 11))
                            .foregroundStyle(.cyan)
                        Text("Docker Live Resources")
                            .font(.system(size: 11, weight: .semibold))
                    }
                    .contentShape(Rectangle())
                }
                .buttonStyle(TactileIconButtonStyle(horizontalPadding: 0, verticalPadding: 1))
                .delayedTooltip(
                    store.showDockerCharts
                        ? "Hide real-time CPU, RAM, network, and disk usage charts"
                        : "Show real-time CPU, RAM, network, and disk usage charts"
                )

                Spacer()

                if let latest {
                    Text(String(format: "CPU %.1f%% • RAM %.0fMB", latest.cpuPercent, latest.memoryMb))
                        .font(.system(size: 10, design: .monospaced))
                        .foregroundStyle(.secondary)
                }
            }

            if store.showDockerCharts {
                HStack(spacing: 8) {
                    chartTile(
                        title: "CPU",
                        value: latest.map { String(format: "%.1f%%", $0.cpuPercent) } ?? "-",
                        values: cpuValues,
                        color: .cyan,
                        upperBound: max((cpuValues.max() ?? 10.0) * 1.2, 20.0)
                    )
                    chartTile(
                        title: "RAM",
                        value: latest.map { String(format: "%.0f MB", $0.memoryMb) } ?? "-",
                        values: memValues,
                        color: .green,
                        upperBound: nil
                    )
                    chartTile(
                        title: "Net I/O",
                        value: latest.map { formatRateKbps($0.netRxKbps + $0.netTxKbps) } ?? "-",
                        values: netValues,
                        color: .orange,
                        upperBound: nil
                    )
                }

                if let latest {
                    HStack(spacing: 10) {
                        Label(
                            String(format: "Rx %@ / Tx %@", formatRateKbps(latest.netRxKbps), formatRateKbps(latest.netTxKbps)),
                            systemImage: "arrow.up.arrow.down"
                        )
                        .font(.system(size: 9.5, design: .monospaced))
                        .foregroundStyle(.secondary)

                        Spacer()

                        Label(
                            String(format: "Disk R %.1fM / W %.1fM", latest.diskReadMb, latest.diskWriteMb),
                            systemImage: "internaldrive"
                        )
                        .font(.system(size: 9.5, design: .monospaced))
                        .foregroundStyle(.secondary)

                        Text("PIDs: \(latest.pids)")
                            .font(.system(size: 9.5, design: .monospaced))
                            .foregroundStyle(.secondary)
                    }
                }
            }
        }
        .padding(8)
        .background(Color.white.opacity(0.05), in: RoundedRectangle(cornerRadius: 8))
    }

    private func chartTile(
        title: String,
        value: String,
        values: [Double],
        color: Color,
        upperBound: Double?
    ) -> some View {
        VStack(alignment: .leading, spacing: 3) {
            HStack {
                Text(title)
                    .font(.system(size: 9.5, weight: .semibold))
                    .foregroundStyle(.secondary)
                Spacer()
                Text(value)
                    .font(.system(size: 9.5, weight: .bold, design: .monospaced))
                    .foregroundStyle(color)
            }
            ResourceSparklineChart(
                values: values,
                lineColor: color,
                fixedUpperBound: upperBound,
                height: 34
            )
        }
        .padding(6)
        .background(Color.black.opacity(0.22), in: RoundedRectangle(cornerRadius: 6))
    }

    private func formatRateKbps(_ kbps: Double) -> String {
        if kbps >= 1024.0 {
            return String(format: "%.1fM/s", kbps / 1024.0)
        }
        return String(format: "%.0fK/s", kbps)
    }
}
