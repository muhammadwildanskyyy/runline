use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use async_trait::async_trait;
use git2::{BranchType, Oid, Repository, Sort, Status, StatusOptions};
use runline_domain::config::GitConfig;
use runline_domain::entities::{
    DirtyFileEntry, DirtyGitRepo, GitBranchStatus, UnpushedCommitEntry,
};
use runline_domain::ports::GitScannerPort;
use runline_domain::{DomainError, DomainResult};

use crate::config::expand_tilde;

/// `git2`-backed workspace scanner surfacing dirty working trees and unpushed commits.
#[derive(Debug, Default, Clone, Copy)]
pub struct Git2ScannerAdapter;

#[async_trait]
impl GitScannerPort for Git2ScannerAdapter {
    async fn scan_dirty_repos(&self, config: &GitConfig) -> DomainResult<Vec<DirtyGitRepo>> {
        let dirs = config.scan_dirs.clone();
        let home = std::env::var_os("HOME").map(PathBuf::from);
        tokio::task::spawn_blocking(move || scan_roots(&dirs, home.as_deref()))
            .await
            .map_err(|err| DomainError::Git(format!("git scanner task failed: {err}")))
    }
}

fn scan_roots(scan_dirs: &[String], home: Option<&Path>) -> Vec<DirtyGitRepo> {
    let mut repo_paths = BTreeSet::new();
    for raw in scan_dirs {
        let root = expand_tilde(raw, home);
        if root.exists() {
            discover_repos(&root, 0, 2, &mut repo_paths);
        }
    }

    let mut dirty = Vec::new();
    for path in repo_paths {
        if let Some(report) = inspect_repo(&path) {
            dirty.push(report);
        }
    }
    dirty
}

fn discover_repos(dir: &Path, depth: usize, max_depth: usize, out: &mut BTreeSet<PathBuf>) {
    if dir.join(".git").exists() {
        out.insert(dir.to_path_buf());
        return;
    }
    if depth >= max_depth {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str.starts_with('.') || matches!(name_str.as_ref(), "target" | "node_modules") {
            continue;
        }
        discover_repos(&path, depth + 1, max_depth, out);
    }
}

/// Maximum number of file/commit details returned per repo to keep FFI snapshots lightweight.
const MAX_DETAIL_ENTRIES: usize = 50;

/// Inspects a single Git repository for uncommitted files and unpushed commits ahead of upstream.
pub fn inspect_repo(repo_path: &Path) -> Option<DirtyGitRepo> {
    let repo = Repository::open(repo_path).ok()?;
    let mut status_opts = StatusOptions::new();
    status_opts
        .include_untracked(true)
        .recurse_untracked_dirs(true)
        .exclude_submodules(true);

    let statuses = repo.statuses(Some(&mut status_opts)).ok()?;
    let uncommitted_files = u32::try_from(statuses.len()).unwrap_or(u32::MAX);
    let dirty_files = statuses
        .iter()
        .take(MAX_DETAIL_ENTRIES)
        .filter_map(|entry| {
            let rel_path = entry.path().ok()?.to_string();
            let name = Path::new(&rel_path)
                .file_name()
                .and_then(|n| n.to_str())
                .map(str::to_string)
                .unwrap_or_else(|| rel_path.clone());
            Some(DirtyFileEntry {
                name,
                path: rel_path,
                status: short_status_label(entry.status()).to_string(),
            })
        })
        .collect();

    let current_branch = current_branch_name(&repo);
    let branches = collect_all_branches(&repo);
    let (unpushed_commits, unpushed_commit_items) = branches
        .iter()
        .find(|b| b.is_current)
        .map(|b| (b.unpushed_commits, b.unpushed_commit_items.clone()))
        .unwrap_or((0, Vec::new()));

    let any_branch_unpushed = branches.iter().any(|b| b.unpushed_commits > 0);
    if uncommitted_files == 0 && unpushed_commits == 0 && !any_branch_unpushed {
        return None;
    }

    let name = repo_path
        .file_name()
        .and_then(|n| n.to_str())
        .map(str::to_string)
        .unwrap_or_else(|| repo_path.display().to_string());

    Some(DirtyGitRepo {
        path: repo_path.display().to_string(),
        name,
        current_branch,
        uncommitted_files,
        unpushed_commits,
        dirty_files,
        unpushed_commit_items,
        branches,
    })
}

fn short_status_label(status: Status) -> &'static str {
    if status.is_wt_new() || status.is_index_new() {
        if status.is_index_new() {
            "A"
        } else {
            "?"
        }
    } else if status.is_wt_deleted() || status.is_index_deleted() {
        "D"
    } else if status.is_wt_renamed() || status.is_index_renamed() {
        "R"
    } else if status.is_conflicted() {
        "U"
    } else {
        "M"
    }
}

fn current_branch_name(repo: &Repository) -> String {
    repo.head()
        .ok()
        .and_then(|h| h.shorthand().ok().map(str::to_string))
        .unwrap_or_else(|| "HEAD".to_string())
}

fn collect_all_branches(repo: &Repository) -> Vec<GitBranchStatus> {
    let Ok(iter) = repo.branches(Some(BranchType::Local)) else {
        return Vec::new();
    };
    let mut branches = Vec::new();
    for item in iter.flatten() {
        let (branch, _) = item;
        let Ok(Some(name)) = branch.name() else {
            continue;
        };
        let is_current = branch.is_head();
        let local_oid = branch.get().target();
        let upstream_oid = branch.upstream().ok().and_then(|u| u.get().target());
        let (unpushed_commits, unpushed_commit_items) = match (local_oid, upstream_oid) {
            (Some(l), Some(u)) => collect_ahead_commits(repo, l, u),
            _ => (0, Vec::new()),
        };
        branches.push(GitBranchStatus {
            name: name.to_string(),
            is_current,
            unpushed_commits,
            unpushed_commit_items,
        });
    }
    branches.sort_by(|a, b| {
        b.is_current
            .cmp(&a.is_current)
            .then_with(|| a.name.cmp(&b.name))
    });
    branches
}

fn collect_ahead_commits(
    repo: &Repository,
    local_oid: Oid,
    upstream_oid: Oid,
) -> (u32, Vec<UnpushedCommitEntry>) {
    let ahead = repo
        .graph_ahead_behind(local_oid, upstream_oid)
        .map(|(a, _)| u32::try_from(a).unwrap_or(u32::MAX))
        .unwrap_or(0);
    if ahead == 0 {
        return (0, Vec::new());
    }

    let mut items = Vec::new();
    if let Ok(mut revwalk) = repo.revwalk() {
        let _ = revwalk.set_sorting(Sort::TOPOLOGICAL | Sort::TIME);
        if revwalk.push(local_oid).is_ok() && revwalk.hide(upstream_oid).is_ok() {
            for oid in revwalk.flatten().take(MAX_DETAIL_ENTRIES) {
                if let Ok(commit) = repo.find_commit(oid) {
                    let full_id = oid.to_string();
                    let hash = full_id.chars().take(7).collect();
                    let message = commit
                        .summary()
                        .ok()
                        .flatten()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or("(no commit message)")
                        .to_string();
                    items.push(UnpushedCommitEntry { hash, message });
                }
            }
        }
    }

    (ahead, items)
}

pub type NoopGitScannerAdapter = Git2ScannerAdapter;

#[cfg(test)]
mod tests {
    use super::*;
    use git2::Signature;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn inspect_repo_collects_dirty_files_and_unpushed_commits(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let unique = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
        let root = std::env::temp_dir().join(format!("runline_git_test_{unique}"));
        let remote_dir = root.join("remote.git");
        let local_dir = root.join("local");
        fs::create_dir_all(&remote_dir)?;
        fs::create_dir_all(&local_dir)?;

        let _bare = Repository::init_bare(&remote_dir)?;
        let repo = Repository::init(&local_dir)?;
        let sig = Signature::now("Runline", "dev@example.com")?;

        // Initial commit pushed to origin/main
        fs::write(local_dir.join("README.md"), "hello\n")?;
        let mut idx = repo.index()?;
        idx.add_path(Path::new("README.md"))?;
        idx.write()?;
        let tree_id = idx.write_tree()?;
        let tree = repo.find_tree(tree_id)?;
        let init_oid = repo.commit(Some("refs/heads/main"), &sig, &sig, "init", &tree, &[])?;
        drop(tree);
        repo.set_head("refs/heads/main")?;

        let remote_str = remote_dir.to_str().ok_or("non-utf8 remote path")?;
        let mut remote = repo.remote("origin", remote_str)?;
        remote.push(&["refs/heads/main:refs/heads/main"], None)?;
        drop(remote);

        // Set upstream tracking branch
        repo.reference("refs/remotes/origin/main", init_oid, true, "track")?;
        let mut branch = repo.find_branch("main", BranchType::Local)?;
        branch.set_upstream(Some("origin/main"))?;
        drop(branch);

        // Create an unpushed commit
        fs::write(local_dir.join("README.md"), "hello world\n")?;
        let mut idx = repo.index()?;
        idx.add_path(Path::new("README.md"))?;
        idx.write()?;
        let tree_id = idx.write_tree()?;
        let tree = repo.find_tree(tree_id)?;
        let parent = repo.find_commit(init_oid)?;
        repo.commit(
            Some("HEAD"),
            &sig,
            &sig,
            "feat: add greeting",
            &tree,
            &[&parent],
        )?;
        drop(tree);
        drop(parent);

        // Create a dirty nested untracked file
        fs::create_dir_all(local_dir.join("src"))?;
        fs::write(local_dir.join("src/main.rs"), "fn main() {}\n")?;

        let inspected = inspect_repo(&local_dir).ok_or("repo should be dirty and unpushed")?;
        assert_eq!(inspected.current_branch, "main");
        assert_eq!(inspected.uncommitted_files, 1);
        assert_eq!(inspected.unpushed_commits, 1);
        assert_eq!(inspected.dirty_files.len(), 1);
        assert_eq!(inspected.dirty_files[0].name, "main.rs");
        assert_eq!(inspected.dirty_files[0].path, "src/main.rs");
        assert_eq!(inspected.dirty_files[0].status, "?");
        assert_eq!(inspected.unpushed_commit_items.len(), 1);
        assert_eq!(inspected.unpushed_commit_items[0].hash.len(), 7);
        assert_eq!(
            inspected.unpushed_commit_items[0].message,
            "feat: add greeting"
        );
        assert_eq!(inspected.branches.len(), 1);
        assert_eq!(inspected.branches[0].name, "main");
        assert!(inspected.branches[0].is_current);
        assert_eq!(inspected.branches[0].unpushed_commits, 1);

        let _ = fs::remove_dir_all(&root);
        Ok(())
    }
}
