import AppKit
import SwiftUI

struct GitAndCiTabView: View {
    @ObservedObject var store: RunlineStore

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            githubCiSection
            Divider().opacity(0.25)
            localGitSection
            Divider().opacity(0.25)

            HStack {
                Toggle("Launch Runline at Login (LaunchAgent)", isOn: Binding(
                    get: { store.snapshot.launchAtLogin },
                    set: { store.setLaunchAtLogin($0) }
                ))
                .font(.system(size: 11.5))
                Spacer()
            }
        }
    }

    // MARK: - GitHub CI/CD & Vercel

    private var githubCiSection: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 6) {
                Text("GitHub CI/CD & Vercel")
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(.secondary)

                if !store.gitCiConfig.githubRepos.isEmpty {
                    Text("\(store.gitCiConfig.githubRepos.count)")
                        .font(.system(size: 10, weight: .semibold, design: .rounded))
                        .padding(.horizontal, 5)
                        .padding(.vertical, 1)
                        .background(Color.primary.opacity(0.09), in: Capsule())
                        .foregroundStyle(.secondary)
                }

                Spacer()

                Button {
                    promptAddGithubRepo()
                } label: {
                    HStack(spacing: 4) {
                        Image(systemName: "plus")
                            .font(.system(size: 10, weight: .bold))
                        Text("Add Repo")
                    }
                }
                .buttonStyle(TactileButtonStyle(prominent: true, tint: .cyan))
                .delayedTooltip("Add a GitHub repository (owner/repo or URL) to monitor Actions and Vercel deployments")

                Button {
                    promptGithubPat()
                } label: {
                    HStack(spacing: 4) {
                        Image(systemName: store.snapshot.githubPatConfigured ? "checkmark.shield.fill" : "key.fill")
                            .font(.system(size: 10))
                            .foregroundStyle(store.snapshot.githubPatConfigured ? Color.green : Color.primary)
                        Text(store.snapshot.githubPatConfigured ? "PAT Set" : "Set PAT")
                    }
                }
                .buttonStyle(TactileButtonStyle())
                .delayedTooltip("Save or update your GitHub Personal Access Token securely in macOS Keychain")
            }

            if store.snapshot.ciStatuses.isEmpty && store.gitCiConfig.githubRepos.isEmpty {
                HStack(spacing: 10) {
                    Image(systemName: "arrow.triangle.2.circlepath.circle")
                        .font(.system(size: 16))
                        .foregroundStyle(.cyan.opacity(0.85))
                    VStack(alignment: .leading, spacing: 2) {
                        Text("No GitHub repositories tracked")
                            .font(.system(size: 11.5, weight: .medium))
                        Text("Click 'Add Repo' to track GitHub Actions workflows or Vercel deployments.")
                            .font(.system(size: 10))
                            .foregroundStyle(.secondary)
                    }
                    Spacer()
                }
                .padding(8)
                .background(Color.white.opacity(0.04), in: RoundedRectangle(cornerRadius: 7, style: .continuous))
            } else {
                VStack(spacing: 5) {
                    ForEach(groupedCiStatuses, id: \.repo) { group in
                        if group.runs.count == 1, let single = group.runs.first {
                            ciStatusRow(single)
                        } else {
                            ciGroupCard(repo: group.repo, runs: group.runs)
                        }
                    }
                    ForEach(pendingConfigRepos, id: \.self) { repo in
                        pendingRepoRow(repo)
                    }
                }
            }
        }
    }

    private var groupedCiStatuses: [(repo: String, runs: [FfiCiRepoStatus])] {
        var order: [String] = []
        var displayNames: [String: String] = [:]
        var grouped: [String: [FfiCiRepoStatus]] = [:]

        for run in store.snapshot.ciStatuses {
            let key = run.repo.lowercased()
            if grouped[key] == nil {
                order.append(key)
                displayNames[key] = run.repo
            }
            grouped[key, default: []].append(run)
        }

        return order.compactMap { key in
            guard let runs = grouped[key], let repo = displayNames[key] else { return nil }
            return (repo: repo, runs: runs)
        }
    }

    private func aggregatedCiState(_ runs: [FfiCiRepoStatus]) -> FfiCiRunState {
        if runs.contains(where: { $0.state == .failure }) { return .failure }
        if runs.contains(where: { $0.state == .running }) { return .running }
        if runs.contains(where: { $0.state == .success }) { return .success }
        return .unknown
    }

    private func ciGroupCard(repo: String, runs: [FfiCiRepoStatus]) -> some View {
        let key = repo.lowercased()
        let isExpanded = store.expandedCiRepos.contains(key)
        let summaryState = aggregatedCiState(runs)

        return VStack(alignment: .leading, spacing: 5) {
            HStack(spacing: 7) {
                Button {
                    toggleSet(&store.expandedCiRepos, key: key)
                } label: {
                    HStack(spacing: 6) {
                        Image(systemName: "chevron.right")
                            .font(.system(size: 9.5, weight: .semibold))
                            .foregroundStyle(.secondary)
                            .rotationEffect(.degrees(isExpanded ? 90 : 0))
                            .frame(width: 10)

                        Circle()
                            .fill(ciColor(summaryState))
                            .frame(width: 7, height: 7)

                        VStack(alignment: .leading, spacing: 1) {
                            Text(repo)
                                .font(.system(size: 11.5, weight: .medium))
                                .lineLimit(1)
                                .truncationMode(.middle)
                            Text("\(runs.count) checks")
                                .font(.system(size: 10))
                                .foregroundStyle(.secondary)
                        }
                    }
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)

                Spacer(minLength: 6)

                Button {
                    store.removeGithubRepo(repo)
                } label: {
                    Image(systemName: "xmark")
                        .font(.system(size: 9.5, weight: .semibold))
                        .foregroundStyle(.secondary)
                }
                .buttonStyle(TactileIconButtonStyle(horizontalPadding: 4, verticalPadding: 4))
                .delayedTooltip("Stop tracking \(repo)")
            }

            if isExpanded {
                VStack(spacing: 4) {
                    ForEach(runs, id: \.compositeId) { run in
                        ciChildRow(run)
                    }
                }
                .padding(.leading, 16)
            }
        }
        .padding(.horizontal, 8)
        .padding(.vertical, 6)
        .background(Color.white.opacity(0.05), in: RoundedRectangle(cornerRadius: 7, style: .continuous))
    }

    private func ciChildRow(_ run: FfiCiRepoStatus) -> some View {
        HStack(spacing: 7) {
            Circle()
                .fill(ciColor(run.state))
                .frame(width: 6.5, height: 6.5)

            Text("\(run.workflowName) • \(run.branch)")
                .font(.system(size: 10.5))
                .foregroundStyle(.secondary)
                .lineLimit(1)
                .truncationMode(.middle)

            Spacer(minLength: 6)

            if run.state == .failure, let urlStr = run.htmlUrl, let url = URL(string: urlStr) {
                Button("Open Failed Logs") {
                    NSWorkspace.shared.open(url)
                }
                .buttonStyle(TactileButtonStyle(prominent: true, tint: .red))
                .delayedTooltip("Open the failed workflow or deployment logs in your browser")
            } else if let urlStr = run.htmlUrl, let url = URL(string: urlStr) {
                Button("Open") {
                    NSWorkspace.shared.open(url)
                }
                .buttonStyle(TactileButtonStyle())
                .delayedTooltip("Open the latest run or deployment details in your browser")
            }
        }
        .padding(.horizontal, 7)
        .padding(.vertical, 4)
        .background(Color.white.opacity(0.035), in: RoundedRectangle(cornerRadius: 6, style: .continuous))
    }

    private func toggleSet(_ set: inout Set<String>, key: String) {
        if set.contains(key) {
            set.remove(key)
        } else {
            set.insert(key)
        }
    }

    private var pendingConfigRepos: [String] {
        let active = Set(store.snapshot.ciStatuses.map { $0.repo.lowercased() })
        return store.gitCiConfig.githubRepos.filter { !active.contains($0.lowercased()) }
    }

    private func ciStatusRow(_ run: FfiCiRepoStatus) -> some View {
        HStack(spacing: 7) {
            Circle()
                .fill(ciColor(run.state))
                .frame(width: 7, height: 7)

            VStack(alignment: .leading, spacing: 1) {
                Text(run.repo)
                    .font(.system(size: 11.5, weight: .medium))
                    .lineLimit(1)
                    .truncationMode(.middle)
                Text("\(run.workflowName) • \(run.branch)")
                    .font(.system(size: 10))
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
            }

            Spacer(minLength: 6)

            if run.state == .failure, let urlStr = run.htmlUrl, let url = URL(string: urlStr) {
                Button("Open Failed Logs") {
                    NSWorkspace.shared.open(url)
                }
                .buttonStyle(TactileButtonStyle(prominent: true, tint: .red))
                .delayedTooltip("Open the failed workflow or deployment logs in your browser")
            } else if let urlStr = run.htmlUrl, let url = URL(string: urlStr) {
                Button("Open") {
                    NSWorkspace.shared.open(url)
                }
                .buttonStyle(TactileButtonStyle())
                .delayedTooltip("Open the latest run or deployment details in your browser")
            }

            Button {
                store.removeGithubRepo(run.repo)
            } label: {
                Image(systemName: "xmark")
                    .font(.system(size: 9.5, weight: .semibold))
                    .foregroundStyle(.secondary)
            }
            .buttonStyle(TactileIconButtonStyle(horizontalPadding: 4, verticalPadding: 4))
            .delayedTooltip("Stop tracking \(run.repo)")
        }
        .padding(.horizontal, 8)
        .padding(.vertical, 6)
        .background(Color.white.opacity(0.05), in: RoundedRectangle(cornerRadius: 7, style: .continuous))
    }

    private func pendingRepoRow(_ repo: String) -> some View {
        HStack(spacing: 7) {
            SpinnerCircleView(size: 11)
            VStack(alignment: .leading, spacing: 1) {
                Text(repo)
                    .font(.system(size: 11.5, weight: .medium))
                Text("Fetching status…")
                    .font(.system(size: 10))
                    .foregroundStyle(.secondary)
            }
            Spacer()
            Button {
                store.removeGithubRepo(repo)
            } label: {
                Image(systemName: "xmark")
                    .font(.system(size: 9.5, weight: .semibold))
                    .foregroundStyle(.secondary)
            }
            .buttonStyle(TactileIconButtonStyle(horizontalPadding: 4, verticalPadding: 4))
            .delayedTooltip("Stop tracking \(repo)")
        }
        .padding(.horizontal, 8)
        .padding(.vertical, 6)
        .background(Color.white.opacity(0.04), in: RoundedRectangle(cornerRadius: 7, style: .continuous))
    }

    // MARK: - Local Git Repositories & Finder Folder Watcher

    private var localGitSection: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 6) {
                Text("Local Git Repositories")
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(.secondary)

                if !store.snapshot.dirtyRepos.isEmpty {
                    Text("\(store.snapshot.dirtyRepos.count) dirty")
                        .font(.system(size: 10, weight: .semibold))
                        .padding(.horizontal, 5)
                        .padding(.vertical, 1)
                        .background(Color.orange.opacity(0.18), in: Capsule())
                        .foregroundStyle(.orange)
                }

                Spacer()

                Button {
                    store.addGitScanFoldersViaFinder()
                } label: {
                    HStack(spacing: 4) {
                        Image(systemName: "folder.badge.plus")
                            .font(.system(size: 10.5))
                        Text("Add Folder…")
                    }
                }
                .buttonStyle(TactileButtonStyle())
                .delayedTooltip("Select one or more local folders in Finder to scan for uncommitted or unpushed Git repos")
            }

            watchedFoldersCard

            if store.snapshot.dirtyRepos.isEmpty {
                HStack(spacing: 6) {
                    Image(systemName: "checkmark.circle.fill")
                        .font(.system(size: 11))
                        .foregroundStyle(.green)
                    Text("All repositories in watched folders are clean and pushed.")
                        .font(.system(size: 11))
                        .foregroundStyle(.secondary)
                }
                .padding(.vertical, 2)
            } else {
                VStack(spacing: 5) {
                    ForEach(store.snapshot.dirtyRepos, id: \.path) { repo in
                        dirtyRepoCard(repo)
                    }
                }
            }
        }
    }

    private func dirtyRepoCard(_ repo: FfiDirtyGitRepo) -> some View {
        let isExpanded = store.expandedGitRepos.contains(repo.path)
        let selectedBranchName = store.selectedGitBranches[repo.path] ?? repo.currentBranch
        let selectedBranch = repo.branches.first(where: { $0.name == selectedBranchName })
        let activeUnpushedCount = selectedBranch?.unpushedCommits ?? repo.unpushedCommits
        let activeUnpushedItems = selectedBranch?.unpushedCommitItems ?? repo.unpushedCommitItems
        let isViewingCurrentBranch = selectedBranchName == repo.currentBranch

        return VStack(alignment: .leading, spacing: 5) {
            HStack(spacing: 6) {
                Button {
                    toggleSet(&store.expandedGitRepos, key: repo.path)
                } label: {
                    HStack(spacing: 6) {
                        Image(systemName: "chevron.right")
                            .font(.system(size: 9.5, weight: .semibold))
                            .foregroundStyle(.secondary)
                            .rotationEffect(.degrees(isExpanded ? 90 : 0))
                            .frame(width: 10)

                        Label(repo.name, systemImage: "arrow.triangle.branch")
                            .font(.system(size: 11.5, weight: .medium))
                            .lineLimit(1)
                            .delayedTooltip(repo.path)
                    }
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)

                if !repo.branches.isEmpty {
                    Menu {
                        ForEach(repo.branches, id: \.name) { branch in
                            Button {
                                store.selectedGitBranches[repo.path] = branch.name
                            } label: {
                                HStack {
                                    Text(branchLabel(branch))
                                    if branch.name == selectedBranchName {
                                        Image(systemName: "checkmark")
                                    }
                                }
                            }
                        }
                    } label: {
                        HStack(spacing: 3) {
                            Text(selectedBranchName)
                                .font(.system(size: 9.5, weight: .medium, design: .monospaced))
                                .lineLimit(1)
                            Image(systemName: "chevron.down")
                                .font(.system(size: 8, weight: .semibold))
                        }
                        .padding(.horizontal, 5)
                        .padding(.vertical, 2)
                        .background(Color.white.opacity(0.08), in: Capsule())
                        .foregroundStyle(.secondary)
                    }
                    .menuStyle(.borderlessButton)
                    .fixedSize()
                    .delayedTooltip("Switch inspected local branch")
                }

                Spacer()

                if repo.uncommittedFiles > 0 && isViewingCurrentBranch {
                    Text("\(repo.uncommittedFiles) dirty")
                        .font(.system(size: 10.5, weight: .medium))
                        .foregroundStyle(.orange)
                }
                if activeUnpushedCount > 0 {
                    Text("\(activeUnpushedCount) unpushed")
                        .font(.system(size: 10.5, weight: .medium))
                        .foregroundStyle(.cyan)
                }

                Button {
                    NSWorkspace.shared.selectFile(nil, inFileViewerRootedAtPath: repo.path)
                } label: {
                    Image(systemName: "folder")
                        .font(.system(size: 10.5))
                        .foregroundStyle(.secondary)
                }
                .buttonStyle(TactileIconButtonStyle(horizontalPadding: 4, verticalPadding: 3))
                .delayedTooltip("Open \(repo.name) folder in Finder")
            }

            if isExpanded {
                VStack(alignment: .leading, spacing: 4) {
                    if repo.uncommittedFiles > 0 && isViewingCurrentBranch {
                        dirtyFilesSubSection(repo)
                    }
                    if activeUnpushedCount > 0 {
                        unpushedCommitsSubSection(
                            repoPath: repo.path,
                            count: activeUnpushedCount,
                            commits: activeUnpushedItems
                        )
                    }
                    if (!isViewingCurrentBranch || repo.uncommittedFiles == 0) && activeUnpushedCount == 0 {
                        Text("No unpushed commits on \(selectedBranchName).")
                            .font(.system(size: 10))
                            .foregroundStyle(.secondary)
                            .padding(.horizontal, 6)
                            .padding(.vertical, 2)
                    }
                }
                .padding(.leading, 16)
            }
        }
        .padding(.horizontal, 8)
        .padding(.vertical, 6)
        .background(Color.white.opacity(0.05), in: RoundedRectangle(cornerRadius: 7, style: .continuous))
    }

    private func branchLabel(_ branch: FfiGitBranchStatus) -> String {
        var parts = [branch.name]
        if branch.isCurrent {
            parts.append("(current)")
        }
        if branch.unpushedCommits > 0 {
            parts.append("• \(branch.unpushedCommits) unpushed")
        }
        return parts.joined(separator: " ")
    }

    private func dirtyFilesSubSection(_ repo: FfiDirtyGitRepo) -> some View {
        let isExpanded = store.expandedDirtySubRepos.contains(repo.path)

        return VStack(alignment: .leading, spacing: 4) {
            Button {
                toggleSet(&store.expandedDirtySubRepos, key: repo.path)
            } label: {
                HStack(spacing: 5) {
                    Image(systemName: "chevron.right")
                        .font(.system(size: 9, weight: .semibold))
                        .foregroundStyle(.secondary)
                        .rotationEffect(.degrees(isExpanded ? 90 : 0))
                        .frame(width: 9)

                    Circle()
                        .fill(.orange)
                        .frame(width: 6, height: 6)

                    Text("dirty (\(repo.uncommittedFiles))")
                        .font(.system(size: 10.5, weight: .medium))
                        .foregroundStyle(.orange)

                    Spacer()
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)

            if isExpanded {
                VStack(alignment: .leading, spacing: 3) {
                    ForEach(repo.dirtyFiles, id: \.compositeId) { file in
                        HStack(spacing: 6) {
                            Text(file.status)
                                .font(.system(size: 9.5, weight: .bold, design: .monospaced))
                                .foregroundStyle(.orange)
                                .frame(width: 12, alignment: .center)

                            VStack(alignment: .leading, spacing: 0.5) {
                                Text(file.name)
                                    .font(.system(size: 10.5, weight: .medium))
                                    .lineLimit(1)
                                if file.path != file.name {
                                    Text(file.path)
                                        .font(.system(size: 9.5, design: .monospaced))
                                        .foregroundStyle(.secondary)
                                        .lineLimit(1)
                                        .truncationMode(.head)
                                }
                            }
                            Spacer()
                        }
                        .padding(.horizontal, 6)
                        .padding(.vertical, 3)
                        .background(Color.white.opacity(0.03), in: RoundedRectangle(cornerRadius: 5, style: .continuous))
                    }
                }
                .padding(.leading, 14)
            }
        }
        .padding(.horizontal, 6)
        .padding(.vertical, 4)
        .background(Color.white.opacity(0.03), in: RoundedRectangle(cornerRadius: 6, style: .continuous))
    }

    private func unpushedCommitsSubSection(
        repoPath: String,
        count: UInt32,
        commits: [FfiUnpushedCommitEntry]
    ) -> some View {
        let isExpanded = store.expandedUnpushedSubRepos.contains(repoPath)

        return VStack(alignment: .leading, spacing: 4) {
            Button {
                toggleSet(&store.expandedUnpushedSubRepos, key: repoPath)
            } label: {
                HStack(spacing: 5) {
                    Image(systemName: "chevron.right")
                        .font(.system(size: 9, weight: .semibold))
                        .foregroundStyle(.secondary)
                        .rotationEffect(.degrees(isExpanded ? 90 : 0))
                        .frame(width: 9)

                    Circle()
                        .fill(.cyan)
                        .frame(width: 6, height: 6)

                    Text("unpushed (\(count))")
                        .font(.system(size: 10.5, weight: .medium))
                        .foregroundStyle(.cyan)

                    Spacer()
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)

            if isExpanded {
                VStack(alignment: .leading, spacing: 3) {
                    ForEach(commits, id: \.hash) { commit in
                        HStack(spacing: 6) {
                            Text(commit.hash)
                                .font(.system(size: 9.5, weight: .semibold, design: .monospaced))
                                .foregroundStyle(.cyan)
                            Text(commit.message)
                                .font(.system(size: 10.5))
                                .lineLimit(1)
                                .truncationMode(.tail)
                            Spacer()
                        }
                        .padding(.horizontal, 6)
                        .padding(.vertical, 3)
                        .background(Color.white.opacity(0.03), in: RoundedRectangle(cornerRadius: 5, style: .continuous))
                    }
                }
                .padding(.leading, 14)
            }
        }
        .padding(.horizontal, 6)
        .padding(.vertical, 4)
        .background(Color.white.opacity(0.03), in: RoundedRectangle(cornerRadius: 6, style: .continuous))
    }

    private var watchedFoldersCard: some View {
        VStack(alignment: .leading, spacing: 5) {
            Button {
                store.isWatchedFoldersExpanded.toggle()
            } label: {
                HStack(spacing: 5) {
                    Image(systemName: "chevron.right")
                        .font(.system(size: 9, weight: .semibold))
                        .foregroundStyle(.secondary)
                        .rotationEffect(.degrees(store.isWatchedFoldersExpanded ? 90 : 0))
                        .frame(width: 9)

                    Text("Watched Folders (\(store.gitCiConfig.scanDirs.count))")
                        .font(.system(size: 10, weight: .medium))
                        .foregroundStyle(.secondary)

                    Spacer()
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)

            if store.isWatchedFoldersExpanded {
                if store.gitCiConfig.scanDirs.isEmpty {
                    Text("No local folders watched. Click 'Add Folder…' to pick one in Finder.")
                        .font(.system(size: 10.5))
                        .foregroundStyle(.secondary)
                        .padding(.leading, 14)
                } else {
                    VStack(spacing: 4) {
                        ForEach(store.gitCiConfig.scanDirs, id: \.self) { folder in
                            HStack(spacing: 6) {
                                Image(systemName: "folder.fill")
                                    .font(.system(size: 10.5))
                                    .foregroundStyle(.cyan)
                                Text(folder)
                                    .font(.system(size: 11, design: .monospaced))
                                    .lineLimit(1)
                                    .truncationMode(.middle)
                                    .delayedTooltip("Watching \(folder) for uncommitted changes and unpushed commits")
                                Spacer()
                                Button {
                                    store.removeGitScanFolder(folder)
                                } label: {
                                    Image(systemName: "xmark")
                                        .font(.system(size: 9, weight: .semibold))
                                        .foregroundStyle(.secondary)
                                }
                                .buttonStyle(TactileIconButtonStyle(horizontalPadding: 3, verticalPadding: 2))
                                .delayedTooltip("Remove \(folder) from watched folders")
                            }
                            .padding(.horizontal, 7)
                            .padding(.vertical, 4)
                            .background(Color.white.opacity(0.04), in: RoundedRectangle(cornerRadius: 5, style: .continuous))
                        }
                    }
                    .padding(.leading, 14)
                }
            }
        }
        .padding(7)
        .background(Color.white.opacity(0.03), in: RoundedRectangle(cornerRadius: 7, style: .continuous))
    }

    // MARK: - Helpers & Prompts

    private func ciColor(_ state: FfiCiRunState) -> Color {
        switch state {
        case .running: return .orange
        case .success: return .green
        case .failure: return .red
        case .unknown: return .gray
        }
    }

    private func promptGithubPat() {
        let alert = NSAlert()
        alert.messageText = "GitHub Personal Access Token"
        alert.informativeText = "Stored exclusively in macOS Keychain (com.runline.github). Grant Actions + Deployments (Read-only)."
        alert.addButton(withTitle: "Save")
        alert.addButton(withTitle: "Cancel")

        let input = NSSecureTextField(frame: NSRect(x: 0, y: 0, width: 300, height: 24))
        input.placeholderString = "ghp_... or github_pat_..."
        alert.accessoryView = input
        alert.window.initialFirstResponder = input

        NSApp.activate(ignoringOtherApps: true)
        if alert.runModal() == .alertFirstButtonReturn {
            let token = input.stringValue.trimmingCharacters(in: .whitespacesAndNewlines)
            if !token.isEmpty {
                store.saveGithubPat(token)
            }
        }
    }

    private func promptAddGithubRepo() {
        let alert = NSAlert()
        alert.messageText = "Add GitHub Repository"
        alert.informativeText = "Enter owner/repo or paste a GitHub repository URL. Tracks GitHub Actions, Vercel deployments, and commit statuses."
        alert.addButton(withTitle: "Add")
        alert.addButton(withTitle: "Cancel")

        let input = NSTextField(frame: NSRect(x: 0, y: 0, width: 320, height: 24))
        input.placeholderString = "owner/repo or https://github.com/owner/repo"
        alert.accessoryView = input
        alert.window.initialFirstResponder = input

        NSApp.activate(ignoringOtherApps: true)
        if alert.runModal() == .alertFirstButtonReturn {
            let entries = input.stringValue
                .components(separatedBy: CharacterSet(charactersIn: ",\n"))
                .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
                .filter { !$0.isEmpty }
            if !entries.isEmpty {
                store.addGithubRepos(entries)
            }
        }
    }
}

private extension FfiCiRepoStatus {
    var compositeId: String { "\(workflowName):\(branch)" }
}

private extension FfiDirtyFileEntry {
    var compositeId: String { "\(status):\(path)" }
}
