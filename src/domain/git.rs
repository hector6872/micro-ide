//! Presentation-agnostic Git repository operations, diffs, history, worktrees, and file watcher.

use git2::{DiffFormat, DiffOptions, Repository, Status, StatusOptions};
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use crate::domain::{
    os::{normalize_path, resolve_repo_root},
    style::DomainColor,
    theme::Theme,
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FileStatus {
    New,
    Modified,
    Deleted,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct FileEntry {
    pub path: String,
    pub status: FileStatus,
    pub stats: DiffStats,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct DiffStats {
    pub insertions: usize,
    pub deletions: usize,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ParentDiffStats {
    pub base_branch: String,
    pub files_changed: usize,
    pub stats: DiffStats,
}


impl FileStatus {
    pub fn from_git2(status: Status) -> Self {
        if status.intersects(Status::WT_DELETED)
            || (status.intersects(Status::INDEX_DELETED) && !status.intersects(Status::WT_NEW))
        {
            Self::Deleted
        } else if status.intersects(Status::INDEX_NEW | Status::WT_NEW) {
            Self::New
        } else {
            Self::Modified
        }
    }

    pub fn badge(self) -> &'static str {
        match self {
            Self::New => "A",
            Self::Modified => "M",
            Self::Deleted => "D",
        }
    }

    pub fn domain_color(self, theme: &Theme) -> DomainColor {
        match self {
            Self::New => theme.diff_add_color,
            Self::Modified => theme.accent_color,
            Self::Deleted => theme.diff_del_color,
        }
    }
}


#[derive(Clone, PartialEq, Eq, Debug)]
pub enum RevertTarget {
    File(String),
    All,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum HistoryResetMode {
    Soft,
    Hard,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct HistoryResetTarget {
    pub hash: String,
    pub summary: String,
    pub mode: HistoryResetMode,
}


#[derive(Clone, PartialEq, Eq, Debug)]
pub struct WorktreeEntry {
    pub path: PathBuf,
    pub branch: String,
    pub branch_ref: Option<String>,
    pub head_short: String,
    pub is_main: bool,
    pub is_current: bool,
    pub is_dirty: bool,
    pub is_locked: bool,
    pub is_prunable: bool,
}


#[derive(Clone, PartialEq, Eq, Debug)]
pub enum WorktreeDeleteOutcome {
    Removed { note: String },
    RemovedBranchFailed { message: String },
    Failed { error: String },
}

pub enum WorktreeListUpdate {
    Entries(Result<Vec<WorktreeEntry>, String>),
    DirtyFlags(Vec<(PathBuf, bool)>),
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum DiffPreviewSource {
    BranchVsTarget,
    CommitVsParent { hash: String },
    CommitVsWorkingTree { hash: String },
}

pub fn read_git_blob_text(repo: &Repository, rev: &str, path: &str) -> Result<String, String> {
    let obj = repo
        .revparse_single(rev)
        .map_err(|e| format!("Could not resolve {rev}: {e}"))?;
    let commit = obj
        .peel_to_commit()
        .map_err(|e| format!("Not a commit ({rev}): {e}"))?;
    let tree = commit
        .tree()
        .map_err(|e| format!("Could not read tree for {rev}: {e}"))?;
    let entry = tree
        .get_path(Path::new(path))
        .map_err(|e| format!("{path} not found in {rev}: {e}"))?;
    let blob_obj = entry
        .to_object(repo)
        .map_err(|e| format!("Could not read object for {path}: {e}"))?;
    let blob = blob_obj
        .peel_to_blob()
        .map_err(|e| format!("{path} is not a file blob: {e}"))?;
    Ok(String::from_utf8_lossy(blob.content()).into_owned())
}


pub fn is_git_cli_available() -> bool {
    Command::new("git")
        .arg("--version")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

pub fn format_git_spawn_error(action: &str, err: &std::io::Error) -> String {
    if err.kind() == std::io::ErrorKind::NotFound {
        "git CLI is not installed".to_string()
    } else {
        format!("{action}: {err}")
    }
}

pub fn paths_refer_to_same_dir(a: &Path, b: &Path) -> bool {
    if normalize_path(a) == normalize_path(b) {
        return true;
    }
    match (fs::canonicalize(a), fs::canonicalize(b)) {
        (Ok(ca), Ok(cb)) => ca == cb,
        _ => false,
    }
}

pub fn is_strict_parent_dir(parent: &Path, child: &Path) -> bool {
    let norm_parent = normalize_path(parent);
    let norm_child = normalize_path(child);
    if norm_child.starts_with(&norm_parent) && norm_child != norm_parent {
        return true;
    }
    match (fs::canonicalize(parent), fs::canonicalize(child)) {
        (Ok(cp), Ok(cc)) => cc.starts_with(&cp) && cc != cp,
        _ => false,
    }
}

pub fn is_worktree_dirty(path: &Path) -> bool {
    let Ok(repo) = Repository::open(path) else {
        return false;
    };
    let mut opts = StatusOptions::new();
    opts.include_untracked(true).recurse_untracked_dirs(true);
    let Ok(statuses) = repo.statuses(Some(&mut opts)) else {
        return false;
    };
    statuses
        .iter()
        .any(|entry| entry.status() != Status::CURRENT && !entry.status().is_ignored())
}

pub fn parse_worktree_list_porcelain(output: &str, current_root: &Path) -> Vec<WorktreeEntry> {
    let mut entries = Vec::new();
    let mut path: Option<PathBuf> = None;
    let mut head_short = String::new();
    let mut branch: Option<String> = None;
    let mut branch_ref: Option<String> = None;
    let mut is_bare = false;
    let mut is_detached = false;
    let mut is_locked = false;
    let mut is_prunable = false;

    let flush_entry = |entries: &mut Vec<WorktreeEntry>,
                       path: &mut Option<PathBuf>,
                       head_short: &mut String,
                       branch: &mut Option<String>,
                       branch_ref: &mut Option<String>,
                       is_bare: &mut bool,
                       is_detached: &mut bool,
                       is_locked: &mut bool,
                       is_prunable: &mut bool| {
        if let Some(p) = path.take() {
            let is_main = entries.is_empty();
            let is_current = !*is_bare && paths_refer_to_same_dir(&p, current_root);
            let branch_label = if *is_bare {
                "(bare)".to_string()
            } else if let Some(b) = branch.take() {
                b
            } else if *is_detached {
                if head_short.is_empty() {
                    "(detached)".to_string()
                } else {
                    format!("detached ({head_short})")
                }
            } else {
                "(unknown)".to_string()
            };
            entries.push(WorktreeEntry {
                path: p,
                branch: branch_label,
                branch_ref: branch_ref.take(),
                head_short: std::mem::take(head_short),
                is_main,
                is_current,
                is_dirty: false,
                is_locked: *is_locked,
                is_prunable: *is_prunable,
            });
        }
        head_short.clear();
        *branch = None;
        *branch_ref = None;
        *is_bare = false;
        *is_detached = false;
        *is_locked = false;
        *is_prunable = false;
    };

    for raw_line in output.lines() {
        let line = raw_line.trim_end_matches('\r');
        if line.is_empty() {
            flush_entry(
                &mut entries,
                &mut path,
                &mut head_short,
                &mut branch,
                &mut branch_ref,
                &mut is_bare,
                &mut is_detached,
                &mut is_locked,
                &mut is_prunable,
            );
            continue;
        }
        if let Some(rest) = line.strip_prefix("worktree ") {
            flush_entry(
                &mut entries,
                &mut path,
                &mut head_short,
                &mut branch,
                &mut branch_ref,
                &mut is_bare,
                &mut is_detached,
                &mut is_locked,
                &mut is_prunable,
            );
            path = Some(normalize_path(Path::new(rest)));
        } else if let Some(rest) = line.strip_prefix("HEAD ") {
            head_short = rest.chars().take(7).collect();
        } else if let Some(rest) = line.strip_prefix("branch ") {
            let short = rest.strip_prefix("refs/heads/").unwrap_or(rest).to_string();
            branch = Some(short.clone());
            branch_ref = Some(short);
        } else if line == "bare" {
            is_bare = true;
        } else if line == "detached" {
            is_detached = true;
        } else if line == "locked" || line.starts_with("locked ") {
            is_locked = true;
        } else if line == "prunable" || line.starts_with("prunable ") {
            is_prunable = true;
        }
    }

    flush_entry(
        &mut entries,
        &mut path,
        &mut head_short,
        &mut branch,
        &mut branch_ref,
        &mut is_bare,
        &mut is_detached,
        &mut is_locked,
        &mut is_prunable,
    );

    entries
}

pub fn list_git_worktrees_fast() -> Result<Vec<WorktreeEntry>, String> {
    let output = Command::new("git")
        .args(["worktree", "list", "--porcelain"])
        .output()
        .map_err(|e| format_git_spawn_error("Failed to run git worktree list", &e))?;
    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr);
        return Err(err
            .lines()
            .next()
            .unwrap_or("git worktree list failed")
            .to_string());
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let current_root = resolve_repo_root();
    Ok(parse_worktree_list_porcelain(&stdout, &current_root))
}

pub fn remove_git_worktree(
    path: &Path,
    force: bool,
    delete_branch: Option<&str>,
) -> WorktreeDeleteOutcome {
    let path_str = path.to_string_lossy().to_string();
    let mut args = vec!["worktree", "remove"];
    if force {
        args.push("--force");
    }
    args.push(&path_str);

    let out = match Command::new("git").args(&args).output() {
        Ok(out) => out,
        Err(e) => {
            return WorktreeDeleteOutcome::Failed {
                error: format_git_spawn_error("Failed to run git worktree remove", &e),
            };
        }
    };
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return WorktreeDeleteOutcome::Failed {
            error: err
                .lines()
                .next()
                .unwrap_or("git worktree remove failed")
                .to_string(),
        };
    }

    if let Some(branch) = delete_branch {
        let branch_flag = if force { "-D" } else { "-d" };
        let branch_out = match Command::new("git")
            .args(["branch", branch_flag, branch])
            .output()
        {
            Ok(out) => out,
            Err(e) => {
                return WorktreeDeleteOutcome::RemovedBranchFailed {
                    message: format!(
                        "Worktree removed, but failed to delete branch {branch}: {}",
                        format_git_spawn_error("git branch", &e)
                    ),
                };
            }
        };
        if !branch_out.status.success() {
            let err = String::from_utf8_lossy(&branch_out.stderr);
            return WorktreeDeleteOutcome::RemovedBranchFailed {
                message: format!(
                    "Worktree removed, but branch '{branch}' not deleted: {}",
                    err.lines().next().unwrap_or("failed")
                ),
            };
        }
        return WorktreeDeleteOutcome::Removed {
            note: format!("Removed worktree {} and branch '{branch}'", path.display()),
        };
    }

    WorktreeDeleteOutcome::Removed {
        note: format!("Removed worktree {}", path.display()),
    }
}

pub fn compute_per_file_diff_stats(repo: &Repository) -> std::collections::HashMap<String, DiffStats> {
    let mut map = std::collections::HashMap::new();
    let head_tree = repo.head().ok().and_then(|h| h.peel_to_tree().ok());
    let mut opts = DiffOptions::new();
    opts.include_untracked(true)
        .recurse_untracked_dirs(true)
        .show_untracked_content(true)
        .ignore_submodules(true);
    let Ok(mut diff) = repo.diff_tree_to_workdir_with_index(head_tree.as_ref(), Some(&mut opts))
    else {
        return map;
    };
    let _ = diff.find_similar(None);
    for (idx, delta) in diff.deltas().enumerate() {
        let Some(path) = delta
            .new_file()
            .path()
            .or_else(|| delta.old_file().path())
            .map(|p| p.to_string_lossy().to_string())
        else {
            continue;
        };
        if let Ok(Some(patch)) = git2::Patch::from_diff(&diff, idx)
            && let Ok((_, ins, del)) = patch.line_stats()
        {
            map.insert(
                path,
                DiffStats {
                    insertions: ins,
                    deletions: del,
                },
            );
        }
    }
    map
}

pub fn get_modified_files() -> Vec<FileEntry> {
    let Ok(repo) = Repository::open(".") else {
        return vec![];
    };
    let mut opts = StatusOptions::new();
    opts.include_untracked(true).recurse_untracked_dirs(true);
    let Ok(statuses) = repo.statuses(Some(&mut opts)) else {
        return vec![];
    };
    let per_file_stats = compute_per_file_diff_stats(&repo);
    statuses
        .iter()
        .filter_map(|entry| {
            let path = entry.path().ok()?;
            if path.ends_with('/') || Path::new(path).is_dir() {
                return None;
            }
            let stats = per_file_stats.get(path).copied().unwrap_or_default();
            Some(FileEntry {
                path: path.to_string(),
                status: FileStatus::from_git2(entry.status()),
                stats,
            })
        })
        .collect()
}

pub fn remove_worktree_entry(workdir: &Path, rel_path: &str) -> Result<(), String> {
    let full_path = workdir.join(rel_path.trim_end_matches('/'));
    if full_path.is_dir() {
        std::fs::remove_dir_all(&full_path).map_err(|e| e.to_string())
    } else if full_path.exists() {
        std::fs::remove_file(&full_path).map_err(|e| e.to_string())
    } else {
        Ok(())
    }
}

pub fn revert_file(path: &str) -> Result<(), String> {
    let repo = Repository::open(".").map_err(|e| e.message().to_string())?;
    revert_file_in_repo(&repo, path)
}

pub fn revert_file_in_repo(repo: &Repository, path: &str) -> Result<(), String> {
    let workdir = repo
        .workdir()
        .ok_or_else(|| "repository has no working directory".to_string())?;
    let status = repo
        .status_file(Path::new(path))
        .map_err(|e| e.message().to_string())?;

    let head_commit = repo.head().ok().and_then(|h| h.peel_to_commit().ok());
    let in_head = head_commit
        .as_ref()
        .and_then(|c| c.tree().ok())
        .map(|tree| tree.get_path(Path::new(path)).is_ok())
        .unwrap_or(false);

    if !in_head && (status.contains(Status::WT_NEW) || status.contains(Status::INDEX_NEW)) {
        if status.contains(Status::INDEX_NEW) {
            let mut idx = repo.index().map_err(|e| e.message().to_string())?;
            let _ = idx.remove_path(Path::new(path));
            idx.write().map_err(|e| e.message().to_string())?;
        }
        return remove_worktree_entry(workdir, path);
    }

    if let Some(ref commit) = head_commit {
        let _ = repo.reset_default(Some(commit.as_object()), [path]);
    }
    let mut checkout_opts = git2::build::CheckoutBuilder::new();
    checkout_opts
        .path(path)
        .map_err(|e| e.message().to_string())?
        .force();
    repo.checkout_head(Some(&mut checkout_opts))
        .map_err(|e| e.message().to_string())
}

pub fn revert_all() -> Result<(), String> {
    let repo = Repository::open(".").map_err(|e| e.message().to_string())?;
    revert_all_in_repo(&repo)
}

pub fn revert_all_in_repo(repo: &Repository) -> Result<(), String> {
    let workdir = repo
        .workdir()
        .ok_or_else(|| "repository has no working directory".to_string())?;

    let mut untracked_paths = Vec::new();
    let mut opts = StatusOptions::new();
    opts.include_untracked(true).recurse_untracked_dirs(true);
    if let Ok(statuses) = repo.statuses(Some(&mut opts)) {
        for entry in statuses.iter() {
            if entry.status().contains(Status::WT_NEW)
                && let Ok(path) = entry.path()
            {
                untracked_paths.push(path.to_string());
            }
        }
    }

    match repo.head().and_then(|h| h.peel_to_commit()) {
        Ok(head_commit) => {
            repo.reset(head_commit.as_object(), git2::ResetType::Hard, None)
                .map_err(|e| e.message().to_string())?;
        }
        _ => {
            if let Ok(mut idx) = repo.index() {
                let _ = idx.clear();
                idx.write().map_err(|e| e.message().to_string())?;
            }
        }
    }

    for path in untracked_paths {
        remove_worktree_entry(workdir, &path)?;
    }
    Ok(())
}

pub fn reset_to_commit(hash: &str, reset_type: git2::ResetType) -> Result<(), String> {
    let repo = Repository::open(".").map_err(|e| e.message().to_string())?;
    reset_to_commit_in_repo(&repo, hash, reset_type)
}

pub fn reset_to_commit_in_repo(
    repo: &Repository,
    hash: &str,
    reset_type: git2::ResetType,
) -> Result<(), String> {
    let oid = git2::Oid::from_str(hash).map_err(|e| e.message().to_string())?;
    let commit = repo.find_commit(oid).map_err(|e| e.message().to_string())?;
    repo.reset(commit.as_object(), reset_type, None)
        .map_err(|e| e.message().to_string())
}

pub fn create_tag_in_repo(
    repo_path: &Path,
    hash: &str,
    tag_name: &str,
    tag_message: Option<&str>,
) -> Result<(), String> {
    let repo = Repository::open(repo_path).map_err(|e| e.message().to_string())?;
    let oid = git2::Oid::from_str(hash).map_err(|e| e.message().to_string())?;
    let obj = repo
        .find_object(oid, None)
        .map_err(|e| e.message().to_string())?;
    let msg = tag_message.map(str::trim).filter(|s| !s.is_empty());
    if let Some(message) = msg {
        let sig = repo.signature().map_err(|e| e.message().to_string())?;
        repo.tag(tag_name, &obj, &sig, message, false)
            .map_err(|e| e.message().to_string())?;
    } else {
        repo.tag_lightweight(tag_name, &obj, false)
            .map_err(|e| e.message().to_string())?;
    }
    Ok(())
}

pub fn find_last_annotated_tag(repo_path: &Path) -> Option<String> {
    let repo = Repository::open(repo_path).ok()?;
    let opts = git2::DescribeOptions::new();
    if let Ok(desc) = repo.describe(&opts) {
        let mut fmt = git2::DescribeFormatOptions::new();
        fmt.abbreviated_size(0);
        if let Ok(name) = desc.format(Some(&fmt))
            && !name.is_empty()
        {
            return Some(name);
        }
    }
    let refs = repo.references_glob("refs/tags/*").ok()?;
    let mut best: Option<(i64, String)> = None;
    for r in refs.flatten() {
        let Ok(obj) = r.peel(git2::ObjectType::Tag) else {
            continue;
        };
        let Some(tag) = obj.as_tag() else {
            continue;
        };
        let Ok(name) = tag.name() else {
            continue;
        };
        let ts = tag.tagger().map(|t| t.when().seconds()).unwrap_or(0);
        if best.as_ref().is_none_or(|(best_ts, _)| ts > *best_ts) {
            best = Some((ts, name.to_string()));
        }
    }
    best.map(|(_, name)| name)
}

pub fn resolve_git_remote(repo_path: &Path) -> String {
    let Ok(repo) = Repository::open(repo_path) else {
        return "origin".to_string();
    };
    if let Ok(head) = repo.head()
        && let Ok(branch_ref) = head.name()
        && let Ok(remote_buf) = repo.branch_upstream_remote(branch_ref)
        && let Ok(remote) = remote_buf.as_str()
        && !remote.is_empty()
    {
        return remote.to_string();
    }
    if let Ok(remotes) = repo.remotes() {
        let names: Vec<&str> = (0..remotes.len())
            .filter_map(|i| remotes.get(i).ok().flatten())
            .collect();
        if names.contains(&"origin") {
            return "origin".to_string();
        }
        if let Some(first) = names.first() {
            return (*first).to_string();
        }
    }
    "origin".to_string()
}

pub fn compute_repo_diff_stats(repo: &Repository) -> DiffStats {
    let head_tree = repo.head().ok().and_then(|h| h.peel_to_tree().ok());
    let mut opts = DiffOptions::new();
    opts.include_untracked(true)
        .recurse_untracked_dirs(true)
        .show_untracked_content(true)
        .ignore_submodules(true);
    let Ok(mut diff) = repo.diff_tree_to_workdir_with_index(head_tree.as_ref(), Some(&mut opts))
    else {
        return DiffStats::default();
    };
    let _ = diff.find_similar(None);
    match diff.stats() {
        Ok(stats) => DiffStats {
            insertions: stats.insertions(),
            deletions: stats.deletions(),
        },
        Err(_) => DiffStats::default(),
    }
}

pub fn get_git_diff_stats() -> DiffStats {
    let Ok(repo) = Repository::open(".") else {
        return DiffStats::default();
    };
    compute_repo_diff_stats(&repo)
}

pub fn resolve_default_base_branch(repo: &Repository) -> Option<(String, git2::Oid)> {
    if let Ok(origin_head) = repo.find_reference("refs/remotes/origin/HEAD")
        && let Ok(Some(target_ref)) = origin_head.symbolic_target()
    {
        if let Some(short) = target_ref.strip_prefix("refs/remotes/origin/")
            && let Ok(local_ref) = repo.find_reference(&format!("refs/heads/{short}"))
            && let Some(oid) = local_ref.target()
        {
            return Some((short.to_string(), oid));
        }
        if let Ok(remote_ref) = repo.find_reference(target_ref)
            && let Some(oid) = remote_ref.target()
        {
            let display = target_ref
                .strip_prefix("refs/remotes/")
                .unwrap_or(target_ref);
            return Some((display.to_string(), oid));
        }
    }

    for candidate in ["main", "master", "develop", "dev", "trunk"] {
        if let Ok(local_ref) = repo.find_reference(&format!("refs/heads/{candidate}"))
            && let Some(oid) = local_ref.target()
        {
            return Some((candidate.to_string(), oid));
        }
        if let Ok(remote_ref) = repo.find_reference(&format!("refs/remotes/origin/{candidate}"))
            && let Some(oid) = remote_ref.target()
        {
            return Some((format!("origin/{candidate}"), oid));
        }
    }

    None
}

pub fn resolve_parent_branch(repo: &Repository) -> Option<(String, git2::Oid)> {
    let head = repo.head().ok()?;
    let head_oid = head.peel_to_commit().ok()?.id();
    let current_branch = if head.is_branch() {
        head.shorthand().ok().map(str::to_string)
    } else {
        None
    };

    let (default_name, default_oid) = resolve_default_base_branch(repo)?;
    if current_branch.as_deref() == Some(default_name.as_str()) {
        return None;
    }

    let default_merge_base = repo.merge_base(head_oid, default_oid).ok()?;
    let mut best_name = default_name.clone();
    let mut best_base = default_merge_base;

    if let Ok(branches) = repo.branches(Some(git2::BranchType::Local)) {
        for branch_res in branches {
            let Ok((branch, _)) = branch_res else {
                continue;
            };
            let Ok(name) = branch.name() else {
                continue;
            };
            if current_branch.as_deref() == Some(name) || name == default_name {
                continue;
            }
            let Some(cand_oid) = branch.get().target() else {
                continue;
            };
            if cand_oid == head_oid {
                continue;
            }
            let Ok(mb) = repo.merge_base(head_oid, cand_oid) else {
                continue;
            };
            if mb == cand_oid
                && mb != best_base
                && repo.graph_descendant_of(mb, best_base).unwrap_or(false)
            {
                best_name = name.to_string();
                best_base = mb;
            }
        }
    }

    Some((best_name, best_base))
}

pub fn compute_parent_diff_stats(repo: &Repository) -> Option<ParentDiffStats> {
    let (base_branch, merge_base_oid) = resolve_parent_branch(repo)?;
    let base_tree = repo.find_commit(merge_base_oid).ok()?.tree().ok()?;
    let mut opts = DiffOptions::new();
    opts.include_untracked(true)
        .recurse_untracked_dirs(true)
        .show_untracked_content(true)
        .ignore_submodules(true);
    let mut diff = repo
        .diff_tree_to_workdir_with_index(Some(&base_tree), Some(&mut opts))
        .ok()?;
    let _ = diff.find_similar(None);
    let stats = diff.stats().ok()?;
    Some(ParentDiffStats {
        base_branch,
        files_changed: stats.files_changed(),
        stats: DiffStats {
            insertions: stats.insertions(),
            deletions: stats.deletions(),
        },
    })
}

pub fn get_parent_diff_stats() -> Option<ParentDiffStats> {
    let repo = Repository::open(".").ok()?;
    compute_parent_diff_stats(&repo)
}


pub fn simplify_hunk_header(text: &str, col_width: usize) -> String {
    let bar = "─".repeat(col_width * 2 + 1);
    if let Some(rest) = text.strip_prefix("@@")
        && let Some(end) = rest.find("@@")
    {
        let ctx = rest[end + 2..].trim();
        return if ctx.is_empty() {
            bar
        } else {
            format!("{bar} │ {ctx}")
        };
    }
    text.to_string()
}

pub fn diff_lineno_col_width(max_lineno: u32) -> usize {
    max_lineno.max(1).to_string().len().max(4)
}


pub fn has_unignored_diff_lines(
    repo: &Repository,
    head_tree: Option<&git2::Tree<'_>>,
    selected_path: Option<&str>,
    context_lines: u32,
) -> bool {
    let mut opts = DiffOptions::new();
    opts.include_untracked(true)
        .recurse_untracked_dirs(true)
        .show_untracked_content(true)
        .context_lines(context_lines)
        .ignore_whitespace(false);
    if let Some(path) = selected_path {
        let _ = opts.disable_pathspec_match(true).pathspec(path);
    }
    let Ok(diff) = repo.diff_tree_to_workdir_with_index(head_tree, Some(&mut opts)) else {
        return false;
    };
    let mut found = false;
    let _ = diff.print(DiffFormat::Patch, |_, _, line| {
        if matches!(line.origin(), '+' | '-') {
            found = true;
            false
        } else {
            true
        }
    });
    found
}


pub fn list_git_branches_for_diff(repo: &Repository) -> Vec<String> {
    let mut local_branches = Vec::new();
    let mut remote_branches = Vec::new();
    if let Ok(branches) = repo.branches(Some(git2::BranchType::Local)) {
        for (branch, _) in branches.flatten() {
            if let Ok(name) = branch.name() {
                local_branches.push(name.to_string());
            }
        }
    }
    if let Ok(branches) = repo.branches(Some(git2::BranchType::Remote)) {
        for (branch, _) in branches.flatten() {
            if let Ok(name) = branch.name()
                && !name.ends_with("/HEAD")
            {
                remote_branches.push(name.to_string());
            }
        }
    }
    local_branches.sort();
    remote_branches.sort();

    let default_name = resolve_default_base_branch(repo).map(|(n, _)| n);
    let mut result = Vec::new();
    if let Some(ref def) = default_name {
        result.push(def.clone());
    }
    for b in local_branches {
        if !result.contains(&b) {
            result.push(b);
        }
    }
    for b in remote_branches {
        if !result.contains(&b) {
            result.push(b);
        }
    }
    result
}

pub fn resolve_branch_target_oid(repo: &Repository, target: &str) -> Result<git2::Oid, String> {
    if let Ok(branch) = repo.find_branch(target, git2::BranchType::Local)
        && let Ok(commit) = branch.get().peel_to_commit()
    {
        return Ok(commit.id());
    }
    if let Ok(branch) = repo.find_branch(target, git2::BranchType::Remote)
        && let Ok(commit) = branch.get().peel_to_commit()
    {
        return Ok(commit.id());
    }
    repo.revparse_single(target)
        .and_then(|obj| obj.peel_to_commit())
        .map(|c| c.id())
        .map_err(|e| format!("Could not resolve target '{target}': {}", e.message()))
}


#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CommitLocation {
    LocalOnly,
    RemoteOnly,
    Both,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct HistoryEntry {
    pub hash: String,
    pub summary: String,
    pub has_body: bool,
    pub branch: String,
    pub date: String,
    pub author: String,
    pub location: CommitLocation,
    pub on_current_branch: bool,
}

pub fn format_git_time(time: &git2::Time) -> String {
    let local_secs = time.seconds() + (time.offset_minutes() as i64) * 60;
    let days = local_secs.div_euclid(86_400);
    let secs_of_day = local_secs.rem_euclid(86_400);
    let hour = secs_of_day / 3600;
    let minute = (secs_of_day % 3600) / 60;

    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + if m <= 2 { 1 } else { 0 };
    format!("{year:04}-{m:02}-{d:02} {hour:02}:{minute:02}")
}

pub fn normalize_ssh_web_host(host: &str) -> String {
    let trimmed = host.trim();
    for prefix in ["ssh.", "altssh."] {
        if let Some(rest) = trimmed
            .get(..prefix.len())
            .filter(|p| p.eq_ignore_ascii_case(prefix))
            .and_then(|_| trimmed.get(prefix.len()..))
            && rest.contains('.')
        {
            return rest.to_string();
        }
    }
    trimmed.to_string()
}

pub fn resolve_ssh_hostname_from_config(host: &str) -> Option<String> {
    if host.is_empty() || host.starts_with('-') {
        return None;
    }
    let output = Command::new("ssh")
        .args(["-G", host])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    for line in stdout.lines() {
        if let Some(resolved) = line.strip_prefix("hostname ") {
            let resolved = resolved.trim();
            if !resolved.is_empty() {
                return Some(resolved.to_string());
            }
        }
    }
    None
}

pub fn repo_web_url_from_remote_with_resolver<F>(
    remote_url: &str,
    resolve_ssh_host: F,
) -> Option<String>
where
    F: Fn(&str) -> Option<String>,
{
    let trimmed = remote_url.trim().trim_end_matches('/');
    let without_git = trimmed
        .strip_suffix(".git")
        .unwrap_or(trimmed)
        .trim_end_matches('/');

    if let Some((scheme, rest)) = without_git
        .strip_prefix("https://")
        .map(|r| ("https://", r))
        .or_else(|| without_git.strip_prefix("http://").map(|r| ("http://", r)))
    {
        let (authority, path) = match rest.split_once('/') {
            Some((auth, p)) => (auth, Some(p)),
            None => (rest, None),
        };
        let host_port = authority
            .rsplit_once('@')
            .map(|(_, h)| h)
            .unwrap_or(authority);
        if host_port.is_empty() {
            return None;
        }
        return match path {
            Some(p) if !p.is_empty() => Some(format!("{scheme}{host_port}/{p}")),
            _ => Some(format!("{scheme}{host_port}")),
        };
    }

    if let Some(rest) = without_git.strip_prefix("ssh://") {
        let host_and_path = rest.split_once('@').map(|(_, rhs)| rhs).unwrap_or(rest);
        let (host_port, path) = host_and_path.split_once('/')?;
        let host = host_port
            .split_once(':')
            .map(|(h, _)| h)
            .unwrap_or(host_port);
        if host.is_empty() || path.is_empty() {
            return None;
        }
        let resolved = resolve_ssh_host(host).unwrap_or_else(|| host.to_string());
        let web_host = normalize_ssh_web_host(&resolved);
        Some(format!("https://{web_host}/{path}"))
    } else if let Some((left, path)) = without_git.split_once(':') {
        let host = left.split_once('@').map(|(_, h)| h).unwrap_or(left);
        if host.is_empty() || path.is_empty() {
            return None;
        }
        let resolved = resolve_ssh_host(host).unwrap_or_else(|| host.to_string());
        let web_host = normalize_ssh_web_host(&resolved);
        Some(format!("https://{web_host}/{path}"))
    } else {
        None
    }
}

pub fn commit_web_url_from_base(base: &str, hash: &str) -> String {
    let host = base
        .strip_prefix("https://")
        .or_else(|| base.strip_prefix("http://"))
        .and_then(|s| s.split('/').next())
        .unwrap_or("")
        .to_ascii_lowercase();

    if host.contains("gitlab") {
        format!("{base}/-/commit/{hash}")
    } else if host.contains("bitbucket") {
        format!("{base}/commits/{hash}")
    } else {
        format!("{base}/commit/{hash}")
    }
}

pub fn commit_web_url_from_remote_with_resolver<F>(
    remote_url: &str,
    hash: &str,
    resolve_ssh_host: F,
) -> Option<String>
where
    F: Fn(&str) -> Option<String>,
{
    let base = repo_web_url_from_remote_with_resolver(remote_url, resolve_ssh_host)?;
    Some(commit_web_url_from_base(&base, hash))
}

#[cfg(test)]
pub fn commit_web_url_from_remote(remote_url: &str, hash: &str) -> Option<String> {
    commit_web_url_from_remote_with_resolver(remote_url, hash, |_| None)
}

pub fn get_repo_remote_url() -> Result<String, String> {
    let repo = Repository::open(".").map_err(|e| e.message().to_string())?;
    let upstream_remote = repo
        .head()
        .ok()
        .and_then(|h| h.name().ok().map(str::to_string))
        .and_then(|refname| repo.branch_upstream_remote(&refname).ok())
        .and_then(|buf| buf.as_str().ok().map(str::to_string));

    let remote_name = upstream_remote
        .or_else(|| {
            repo.find_remote("origin")
                .ok()
                .map(|_| "origin".to_string())
        })
        .or_else(|| {
            repo.remotes()
                .ok()
                .and_then(|r| r.get(0).ok().flatten().map(str::to_string))
        })
        .ok_or_else(|| "no git remote configured".to_string())?;

    let remote = repo
        .find_remote(&remote_name)
        .map_err(|e| e.message().to_string())?;
    let url = remote
        .url()
        .ok()
        .ok_or_else(|| format!("remote '{remote_name}' has no URL"))?;
    Ok(url.to_string())
}

pub fn get_repo_web_url() -> Result<String, String> {
    let url = get_repo_remote_url()?;
    repo_web_url_from_remote_with_resolver(&url, resolve_ssh_hostname_from_config)
        .ok_or_else(|| format!("unsupported remote URL: {url}"))
}

pub fn get_commit_web_url(hash: &str) -> Result<String, String> {
    let url = get_repo_remote_url()?;
    commit_web_url_from_remote_with_resolver(&url, hash, resolve_ssh_hostname_from_config)
        .ok_or_else(|| format!("unsupported remote URL: {url}"))
}

pub fn format_custom_commit_url(template: &str, hash: &str) -> String {
    let trimmed = template.trim();
    if trimmed.contains("{hash}") {
        trimmed.replace("{hash}", hash)
    } else {
        format!("{}/{hash}", trimmed.trim_end_matches('/'))
    }
}

pub fn resolve_repo_web_url<F>(custom_repo_url: Option<&str>, fallback: F) -> Result<String, String>
where
    F: FnOnce() -> Result<String, String>,
{
    if let Some(url) = custom_repo_url.map(str::trim).filter(|u| !u.is_empty()) {
        return Ok(url.trim_end_matches('/').to_string());
    }
    fallback()
}

pub fn resolve_commit_web_url<F>(
    custom_repo_url: Option<&str>,
    custom_commit_url: Option<&str>,
    hash: &str,
    fallback: F,
) -> Result<String, String>
where
    F: FnOnce(&str) -> Result<String, String>,
{
    if let Some(template) = custom_commit_url.map(str::trim).filter(|u| !u.is_empty()) {
        return Ok(format_custom_commit_url(template, hash));
    }
    if let Some(repo_url) = custom_repo_url.map(str::trim).filter(|u| !u.is_empty()) {
        return Ok(commit_web_url_from_base(
            repo_url.trim_end_matches('/'),
            hash,
        ));
    }
    fallback(hash)
}


pub fn format_history_status(entry: &HistoryEntry) -> String {
    format!("{} · {} · {}", entry.branch, entry.date, entry.author)
}


pub fn get_git_history(limit: usize, branch_only: bool) -> (Vec<HistoryEntry>, bool, usize) {
    let Ok(repo) = Repository::open(".") else {
        return (vec![], false, 0);
    };
    get_git_history_from_repo(&repo, limit, branch_only)
}

pub fn get_git_history_from_repo(
    repo: &Repository,
    limit: usize,
    branch_only: bool,
) -> (Vec<HistoryEntry>, bool, usize) {
    let Ok(head) = repo.head() else {
        return (vec![], false, 0);
    };
    let Some(head_oid) = head.target() else {
        return (vec![], false, 0);
    };

    let head_branch = head.shorthand().ok().unwrap_or("HEAD").to_string();
    let parent_base_oid = resolve_parent_branch(repo).map(|(_, oid)| oid);
    let mut upstream_name: Option<String> = None;
    let upstream_oid = if head.is_branch() {
        head.shorthand()
            .ok()
            .and_then(|name| repo.find_branch(name, git2::BranchType::Local).ok())
            .and_then(|branch| branch.upstream().ok())
            .and_then(|upstream| {
                upstream_name = upstream.name().ok().map(|s| s.to_string());
                upstream.get().target()
            })
    } else {
        None
    };

    let mut local_branches: Vec<(String, git2::Oid)> = Vec::new();
    if let Ok(branches) = repo.branches(Some(git2::BranchType::Local)) {
        for (branch, _) in branches.flatten() {
            if let (Ok(name), Some(oid)) = (branch.name(), branch.get().target()) {
                local_branches.push((name.to_string(), oid));
            }
        }
    }
    let default_base_name = resolve_default_base_branch(repo).map(|(name, _)| name);
    local_branches.sort_by(|(name_a, tip_a), (name_b, tip_b)| {
        if tip_a != tip_b {
            if repo.graph_descendant_of(*tip_b, *tip_a).unwrap_or(false) {
                return std::cmp::Ordering::Less;
            }
            if repo.graph_descendant_of(*tip_a, *tip_b).unwrap_or(false) {
                return std::cmp::Ordering::Greater;
            }
        }
        let a_is_default = default_base_name.as_deref() == Some(name_a.as_str());
        let b_is_default = default_base_name.as_deref() == Some(name_b.as_str());
        b_is_default
            .cmp(&a_is_default)
            .then_with(|| name_a.cmp(name_b))
    });

    let remote_tips: Vec<git2::Oid> = if let Some(u_oid) = upstream_oid {
        vec![u_oid]
    } else {
        match repo.branches(Some(git2::BranchType::Remote)) {
            Ok(branches) => branches
                .filter_map(|b| b.ok().and_then(|(branch, _)| branch.get().target()))
                .collect(),
            _ => {
                vec![]
            }
        }
    };

    let branch_commit_count = repo
        .revwalk()
        .ok()
        .map(|mut rw| {
            let _ = rw.push(head_oid);
            if let Some(base_oid) = parent_base_oid {
                let _ = rw.hide(base_oid);
            }
            rw.filter_map(Result::ok).count()
        })
        .unwrap_or(0);

    let Ok(mut revwalk) = repo.revwalk() else {
        return (vec![], false, branch_commit_count);
    };
    let _ = revwalk.set_sorting(git2::Sort::TOPOLOGICAL | git2::Sort::TIME);
    let _ = revwalk.push(head_oid);
    if let Some(u_oid) = upstream_oid {
        let _ = revwalk.push(u_oid);
    }
    if branch_only && let Some(base_oid) = parent_base_oid {
        let _ = revwalk.hide(base_oid);
    }

    let take_count = limit.saturating_add(1);
    let mut commits: Vec<(git2::Oid, git2::Commit)> = revwalk
        .take(take_count)
        .filter_map(|oid| {
            let oid = oid.ok()?;
            let commit = repo.find_commit(oid).ok()?;
            Some((oid, commit))
        })
        .collect();

    let has_more = commits.len() > limit;
    if has_more {
        commits.truncate(limit);
    }
    if commits.is_empty() {
        return (vec![], has_more, branch_commit_count);
    }

    let target_set: HashSet<git2::Oid> = commits.iter().map(|(oid, _)| *oid).collect();
    let min_time = commits
        .iter()
        .map(|(_, c)| c.time().seconds())
        .min()
        .unwrap_or(0);

    let local_reachable: Option<HashSet<git2::Oid>> =
        upstream_oid.map(|_| walk_reachable_targets(repo, &[head_oid], &target_set, min_time));
    let remote_reachable = walk_reachable_targets(repo, &remote_tips, &target_set, min_time);
    let base_reachable: Option<HashSet<git2::Oid>> = if branch_only {
        None
    } else {
        parent_base_oid
            .map(|base_oid| walk_reachable_targets(repo, &[base_oid], &target_set, min_time))
    };

    let branch_reachable: Vec<(&str, HashSet<git2::Oid>)> = local_branches
        .iter()
        .map(|(name, tip)| {
            (
                name.as_str(),
                walk_reachable_targets(repo, &[*tip], &target_set, min_time),
            )
        })
        .collect();

    let entries: Vec<HistoryEntry> = commits
        .into_iter()
        .map(|(oid, commit)| {
            let hash = commit.id().to_string();
            let summary = commit.summary().ok().flatten().unwrap_or("").to_string();
            let has_body = commit
                .body()
                .ok()
                .flatten()
                .is_some_and(|b| !b.trim().is_empty());
            let author = commit.author().name().unwrap_or("unknown").to_string();
            let date = format_git_time(&commit.time());
            let in_local = local_reachable
                .as_ref()
                .is_none_or(|set| set.contains(&oid));
            let in_remote = remote_reachable.contains(&oid);
            let location = match (in_local, in_remote) {
                (true, true) => CommitLocation::Both,
                (true, false) => CommitLocation::LocalOnly,
                (false, true) => CommitLocation::RemoteOnly,
                (false, false) => CommitLocation::LocalOnly,
            };
            let on_current_branch = base_reachable
                .as_ref()
                .is_none_or(|set| !set.contains(&oid));
            let matching_branches: Vec<&str> = branch_reachable
                .iter()
                .filter(|(_, set)| set.contains(&oid))
                .map(|(name, _)| *name)
                .collect();
            let branch = if !matching_branches.is_empty() {
                if matching_branches.len() <= 3 {
                    matching_branches.join(", ")
                } else {
                    format!(
                        "{} +{}",
                        matching_branches[..3].join(", "),
                        matching_branches.len() - 3
                    )
                }
            } else if location == CommitLocation::RemoteOnly {
                upstream_name.clone().unwrap_or_else(|| head_branch.clone())
            } else {
                head_branch.clone()
            };
            HistoryEntry {
                hash,
                summary,
                has_body,
                branch,
                date,
                author,
                location,
                on_current_branch,
            }
        })
        .collect();

    (entries, has_more, branch_commit_count)
}

pub fn walk_reachable_targets(
    repo: &Repository,
    tips: &[git2::Oid],
    targets: &HashSet<git2::Oid>,
    min_target_time: i64,
) -> HashSet<git2::Oid> {
    let mut found = HashSet::new();
    if tips.is_empty() || targets.is_empty() {
        return found;
    }
    let Ok(mut rw) = repo.revwalk() else {
        return found;
    };
    let _ = rw.set_sorting(git2::Sort::TOPOLOGICAL | git2::Sort::TIME);
    for &tip in tips {
        let _ = rw.push(tip);
    }
    let cutoff = min_target_time.saturating_sub(86_400 * 30);
    for oid in rw.flatten() {
        if targets.contains(&oid) {
            found.insert(oid);
            if found.len() == targets.len() {
                break;
            }
        }
        if let Ok(commit) = repo.find_commit(oid)
            && commit.time().seconds() < cutoff
        {
            break;
        }
    }
    found
}


pub fn diff_panel_title(ignore_whitespace: bool, diff_wrap: bool) -> &'static str {
    match (ignore_whitespace, diff_wrap) {
        (true, true) => "GIT DIFF [ignore-ws, wrap]",
        (true, false) => "GIT DIFF [ignore-ws]",
        (false, true) => "GIT DIFF [wrap]",
        (false, false) => "GIT DIFF",
    }
}

pub fn diff_modal_title(
    source: &DiffPreviewSource,
    current_branch: &str,
    target_branch: &str,
    ignore_whitespace: bool,
) -> String {
    match source {
        DiffPreviewSource::BranchVsTarget => {
            format!("BRANCH DIFF: {current_branch} vs {target_branch}")
        }
        DiffPreviewSource::CommitVsParent { .. } => {
            if ignore_whitespace {
                format!("COMMIT DIFF: {current_branch} vs parent [ignore-ws]")
            } else {
                format!("COMMIT DIFF: {current_branch} vs parent")
            }
        }
        DiffPreviewSource::CommitVsWorkingTree { .. } => {
            if ignore_whitespace {
                format!("COMMIT DIFF: {current_branch} vs working tree [ignore-ws]")
            } else {
                format!("COMMIT DIFF: {current_branch} vs working tree")
            }
        }
    }
}


pub fn push_git_args(force_with_lease: bool) -> &'static [&'static str] {
    if force_with_lease {
        &["push", "--force-with-lease"]
    } else {
        &["push"]
    }
}


pub fn is_relevant_path(path: &Path) -> bool {
    let mut components = path.components().map(|c| c.as_os_str());
    let mut in_git = false;
    let mut after_git: Vec<&std::ffi::OsStr> = Vec::new();

    for comp in &mut components {
        if in_git {
            after_git.push(comp);
        } else if comp == "target" || comp == "node_modules" || comp == ".DS_Store" {
            return false;
        } else if comp == ".git" {
            in_git = true;
        }
    }

    if !in_git {
        return true;
    }

    let relevant_slice = if after_git.first().and_then(|s| s.to_str()) == Some("worktrees") {
        // Linked worktrees store their state under .git/worktrees/<name>/{index,HEAD,MERGE_HEAD,refs}
        after_git.get(2..)
    } else {
        Some(after_git.as_slice())
    };

    matches!(
        relevant_slice
            .and_then(|s| s.first())
            .and_then(|s| s.to_str()),
        Some("index" | "HEAD" | "MERGE_HEAD" | "refs" | "packed-refs")
    )
}

pub fn is_relevant_git_event(event: &notify::Event) -> bool {
    if matches!(event.kind, EventKind::Access(_)) {
        return false;
    }
    event.paths.iter().any(|p| is_relevant_path(p))
}

pub fn start_git_watcher() -> Option<(RecommendedWatcher, Arc<AtomicBool>)> {
    let dirty = Arc::new(AtomicBool::new(false));
    let dirty_clone = Arc::clone(&dirty);

    let mut watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
        if let Ok(event) = res
            && is_relevant_git_event(&event)
        {
            dirty_clone.store(true, Ordering::Relaxed);
        }
    })
    .ok()?;

    watcher
        .watch(Path::new("."), RecursiveMode::Recursive)
        .ok()?;

    // In linked worktrees, `.git` is a file pointing outside `.` (to `<main>/.git/worktrees/<name>`),
    // so commits/stage changes won't emit events under `.`. Watch the worktree gitdir and shared refs too.
    if let Ok(repo) = Repository::open(".") {
        let cwd = std::env::current_dir()
            .ok()
            .and_then(|p| std::fs::canonicalize(p).ok());
        let git_dir =
            std::fs::canonicalize(repo.path()).unwrap_or_else(|_| repo.path().to_path_buf());
        let common_dir = std::fs::canonicalize(repo.commondir())
            .unwrap_or_else(|_| repo.commondir().to_path_buf());
        let inside_cwd = cwd.as_ref().is_some_and(|c| git_dir.starts_with(c));
        if !inside_cwd {
            let _ = watcher.watch(&git_dir, RecursiveMode::Recursive);
        }
        if common_dir != git_dir {
            let refs_dir = common_dir.join("refs");
            if refs_dir.exists() {
                let _ = watcher.watch(&refs_dir, RecursiveMode::Recursive);
            }
            let _ = watcher.watch(&common_dir, RecursiveMode::NonRecursive);
        }
    }

    Some((watcher, dirty))
}

