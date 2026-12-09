use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use rayon::prelude::*;
use rustc_hash::FxHashMap;
use serde::Serialize;

use crate::arena::{FileArena, NodeFlags, NodeId, NodeKind, SizeMetric};
use crate::classify::bloat_dir_reason;

const PARTIAL_HASH_BYTES: usize = 4096;

#[derive(Clone, Debug, Serialize)]
pub struct DuplicateFileEntry {
    pub id: NodeId,
    pub name: String,
    pub path: String,
    pub disk_size: u64,
    pub logical_size: u64,
    pub modified_ts: i64,
}

#[derive(Clone, Debug, Serialize)]
pub struct DuplicateGroup {
    pub hash: String,
    pub size_bytes: u64,
    pub wasted_bytes: u64,
    pub files: Vec<DuplicateFileEntry>,
}

#[derive(Clone, Debug, Serialize)]
pub struct DuplicateReport {
    pub total_groups: usize,
    pub total_duplicate_files: usize,
    pub total_wasted_bytes: u64,
    pub groups: Vec<DuplicateGroup>,
}

#[derive(Clone, Debug, Serialize)]
pub struct DevCacheEntry {
    pub name: String,
    pub category: String,
    pub path: String,
    pub disk_size: u64,
    pub file_count: u64,
    pub cleanup_hint: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct DevCachesReport {
    pub total_bytes: u64,
    pub caches: Vec<DevCacheEntry>,
}

#[derive(Clone, Debug, Serialize)]
pub struct StaleProjectBloat {
    pub id: NodeId,
    pub name: String,
    pub bloat_path: String,
    pub project_path: String,
    pub bloat_reason: Option<String>,
    pub disk_size: u64,
    pub logical_size: u64,
    pub file_count: u32,
    pub days_since_activity: u64,
}

#[derive(Clone, Debug, Serialize)]
pub struct CloudPlaceholderEntry {
    pub id: NodeId,
    pub name: String,
    pub path: String,
    pub logical_size: u64,
    pub disk_size: u64,
    pub modified_ts: i64,
}

/// Two-stage parallel duplicate finder using size bucketing + partial/full BLAKE3 hashing.
#[must_use]
pub fn find_duplicate_files(
    arena: &FileArena,
    root_id: NodeId,
    min_size: u64,
    limit: usize,
) -> DuplicateReport {
    let candidates = collect_subtree_ids(arena, root_id);

    // Stage 1: Group regular, non-deleted, non-hardlink, non-cloud files by exact logical_size.
    let mut by_size: FxHashMap<u64, Vec<NodeId>> = FxHashMap::default();
    for id in candidates {
        let node = &arena.nodes[id as usize];
        if node.kind != NodeKind::File
            || node.is_deleted()
            || node.flags.contains(NodeFlags::HARDLINK_DUP)
            || node.flags.contains(NodeFlags::CLOUD_DATALESS)
            || node.logical_size < min_size
            || node.logical_size == 0
        {
            continue;
        }
        by_size.entry(node.logical_size).or_default().push(id);
    }

    let size_buckets: Vec<(u64, Vec<NodeId>)> = by_size
        .into_iter()
        .filter(|(_, ids)| ids.len() >= 2)
        .collect();

    if size_buckets.is_empty() {
        return DuplicateReport {
            total_groups: 0,
            total_duplicate_files: 0,
            total_wasted_bytes: 0,
            groups: Vec::new(),
        };
    }

    // Stage 2: Parallel partial hash (first 4 KiB + last 4 KiB) for size collisions.
    let partial_pairs: Vec<(NodeId, PathBuf, u64)> = size_buckets
        .into_iter()
        .flat_map(|(sz, ids)| ids.into_iter().map(move |id| (id, arena.full_path(id), sz)))
        .collect();

    let partial_hashed: Vec<(NodeId, PathBuf, u64, [u8; 32])> = partial_pairs
        .into_par_iter()
        .filter_map(|(id, path, sz)| hash_partial(&path, sz).map(|h| (id, path, sz, h)))
        .collect();

    type PartialBuckets = FxHashMap<(u64, [u8; 32]), Vec<(NodeId, PathBuf)>>;
    let mut by_partial: PartialBuckets = FxHashMap::default();
    for (id, path, sz, h) in partial_hashed {
        by_partial.entry((sz, h)).or_default().push((id, path));
    }

    // Stage 3: Full BLAKE3 hash only for partial-hash collisions.
    let full_candidates: Vec<(NodeId, PathBuf, u64)> = by_partial
        .into_iter()
        .filter(|(_, entries)| entries.len() >= 2)
        .flat_map(|((sz, _), entries)| entries.into_iter().map(move |(id, p)| (id, p, sz)))
        .collect();

    let full_hashed: Vec<(NodeId, PathBuf, u64, String)> = full_candidates
        .into_par_iter()
        .filter_map(|(id, path, sz)| hash_full(&path).map(|h| (id, path, sz, h)))
        .collect();

    let mut by_full: FxHashMap<(u64, String), Vec<(NodeId, PathBuf)>> = FxHashMap::default();
    for (id, path, sz, h) in full_hashed {
        by_full.entry((sz, h)).or_default().push((id, path));
    }

    let mut groups: Vec<DuplicateGroup> = by_full
        .into_iter()
        .filter(|(_, entries)| entries.len() >= 2)
        .map(|((sz, hash), entries)| {
            let mut files: Vec<DuplicateFileEntry> = entries
                .into_iter()
                .map(|(id, path)| {
                    let node = &arena.nodes[id as usize];
                    DuplicateFileEntry {
                        id,
                        name: arena.node_name(id).to_owned(),
                        path: path.to_string_lossy().into_owned(),
                        disk_size: node.disk_size,
                        logical_size: node.logical_size,
                        modified_ts: node.modified_ts,
                    }
                })
                .collect();
            // Sort newest first so index 0 is the most recent copy
            files.sort_unstable_by_key(|b| std::cmp::Reverse(b.modified_ts));
            let wasted_bytes = sz.saturating_mul(files.len().saturating_sub(1) as u64);
            DuplicateGroup {
                hash,
                size_bytes: sz,
                wasted_bytes,
                files,
            }
        })
        .collect();

    groups.sort_unstable_by_key(|b| std::cmp::Reverse(b.wasted_bytes));

    let total_groups = groups.len();
    let total_duplicate_files: usize = groups.iter().map(|g| g.files.len()).sum();
    let total_wasted_bytes: u64 = groups.iter().map(|g| g.wasted_bytes).sum();
    groups.truncate(limit);

    DuplicateReport {
        total_groups,
        total_duplicate_files,
        total_wasted_bytes,
        groups,
    }
}

/// Scans well-known global developer and local AI model caches on the current machine.
#[must_use]
pub fn scan_dev_caches() -> DevCachesReport {
    let Some(home) = home_dir() else {
        return DevCachesReport {
            total_bytes: 0,
            caches: Vec::new(),
        };
    };

    let candidates = known_dev_cache_paths(&home);
    let mut caches: Vec<DevCacheEntry> = candidates
        .into_par_iter()
        .filter(|(_, _, path, _)| path.exists())
        .filter_map(|(name, category, path, hint)| {
            let (disk_size, file_count) = fast_dir_size(&path);
            if disk_size == 0 && file_count == 0 {
                return None;
            }
            Some(DevCacheEntry {
                name: name.to_owned(),
                category: category.to_owned(),
                path: path.to_string_lossy().into_owned(),
                disk_size,
                file_count,
                cleanup_hint: hint.to_owned(),
            })
        })
        .collect();

    caches.sort_unstable_by_key(|b| std::cmp::Reverse(b.disk_size));
    let total_bytes: u64 = caches.iter().map(|c| c.disk_size).sum();

    DevCachesReport {
        total_bytes,
        caches,
    }
}

/// Finds regeneratable bloat directories belonging to projects with no recent source activity.
#[must_use]
pub fn find_stale_projects(
    arena: &FileArena,
    root_id: NodeId,
    min_age_days: u64,
    metric: SizeMetric,
    limit: usize,
) -> Vec<StaleProjectBloat> {
    let now_ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);

    let candidates = collect_subtree_ids(arena, root_id);
    let mut results = Vec::new();

    for id in candidates {
        let node = &arena.nodes[id as usize];
        if !node.is_dir()
            || node.is_deleted()
            || !node.flags.contains(NodeFlags::BLOAT_DIR)
            || node.parent == crate::arena::NONE_NODE
        {
            continue;
        }

        // Skip nested bloat directories inside another bloat directory
        if has_bloat_ancestor(arena, node.parent) {
            continue;
        }

        let project_id = node.parent;
        let latest_ts = project_latest_activity(arena, project_id);
        if latest_ts <= 0 || now_ts < latest_ts {
            continue;
        }
        let age_days = ((now_ts - latest_ts) / 86_400) as u64;
        if age_days < min_age_days {
            continue;
        }

        let name = arena.node_name(id).to_owned();
        let bloat_reason = bloat_dir_reason(&name).map(str::to_owned);
        results.push(StaleProjectBloat {
            id,
            name,
            bloat_path: arena.full_path(id).to_string_lossy().into_owned(),
            project_path: arena.full_path(project_id).to_string_lossy().into_owned(),
            bloat_reason,
            disk_size: node.disk_size,
            logical_size: node.logical_size,
            file_count: node.file_count,
            days_since_activity: age_days,
        });
    }

    results.sort_unstable_by(|a, b| {
        let sa = match metric {
            SizeMetric::Disk => a.disk_size,
            SizeMetric::Logical => a.logical_size,
        };
        let sb = match metric {
            SizeMetric::Disk => b.disk_size,
            SizeMetric::Logical => b.logical_size,
        };
        sb.cmp(&sa)
    });
    results.truncate(limit);
    results
}

/// Lists cloud-only placeholder files (`CLOUD_DATALESS`, e.g. iCloud/OneDrive offloaded files).
#[must_use]
pub fn find_cloud_placeholders(
    arena: &FileArena,
    root_id: NodeId,
    limit: usize,
) -> Vec<CloudPlaceholderEntry> {
    let candidates = collect_subtree_ids(arena, root_id);
    let mut items: Vec<CloudPlaceholderEntry> = candidates
        .into_par_iter()
        .filter_map(|id| {
            let node = &arena.nodes[id as usize];
            if node.is_deleted() || !node.flags.contains(NodeFlags::CLOUD_DATALESS) {
                return None;
            }
            Some(CloudPlaceholderEntry {
                id,
                name: arena.node_name(id).to_owned(),
                path: arena.full_path(id).to_string_lossy().into_owned(),
                logical_size: node.logical_size,
                disk_size: node.disk_size,
                modified_ts: node.modified_ts,
            })
        })
        .collect();

    items.par_sort_unstable_by(|a, b| b.logical_size.cmp(&a.logical_size));
    items.truncate(limit);
    items
}

fn collect_subtree_ids(arena: &FileArena, root_id: NodeId) -> Vec<NodeId> {
    if root_id == 0 {
        return (0..arena.nodes.len() as u32).collect();
    }
    let mut out = Vec::new();
    let mut stack = vec![root_id];
    while let Some(id) = stack.pop() {
        let node = &arena.nodes[id as usize];
        if node.is_deleted() {
            continue;
        }
        out.push(id);
        for &child in &node.children {
            stack.push(child);
        }
    }
    out
}

fn hash_partial(path: &Path, file_size: u64) -> Option<[u8; 32]> {
    let mut file = File::open(path).ok()?;
    let mut hasher = blake3::Hasher::new();
    let mut buf = [0u8; PARTIAL_HASH_BYTES];

    let n = file.read(&mut buf).ok()?;
    hasher.update(&buf[..n]);

    if file_size > (PARTIAL_HASH_BYTES as u64) * 2
        && file
            .seek(SeekFrom::End(-(PARTIAL_HASH_BYTES as i64)))
            .is_ok()
        && let Ok(tail_n) = file.read(&mut buf)
    {
        hasher.update(&buf[..tail_n]);
    }

    Some(*hasher.finalize().as_bytes())
}

fn hash_full(path: &Path) -> Option<String> {
    let mut file = File::open(path).ok()?;
    let mut hasher = blake3::Hasher::new();
    let mut buf = [0u8; 65_536];
    loop {
        let n = file.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Some(hasher.finalize().to_hex().to_string())
}

fn has_bloat_ancestor(arena: &FileArena, mut id: NodeId) -> bool {
    while id != crate::arena::NONE_NODE {
        let node = &arena.nodes[id as usize];
        if node.flags.contains(NodeFlags::BLOAT_DIR) {
            return true;
        }
        if id == 0 {
            break;
        }
        id = node.parent;
    }
    false
}

fn project_latest_activity(arena: &FileArena, project_id: NodeId) -> i64 {
    let mut latest = arena.nodes[project_id as usize].modified_ts;
    let mut stack = vec![project_id];
    while let Some(id) = stack.pop() {
        let node = &arena.nodes[id as usize];
        if node.is_deleted() || node.flags.contains(NodeFlags::BLOAT_DIR) {
            continue;
        }
        if node.kind == NodeKind::File && node.modified_ts > latest {
            latest = node.modified_ts;
        }
        for &child in &node.children {
            stack.push(child);
        }
    }
    latest
}

fn home_dir() -> Option<PathBuf> {
    std::env::var("HOME")
        .ok()
        .or_else(|| std::env::var("USERPROFILE").ok())
        .map(PathBuf::from)
}

fn fast_dir_size(path: &Path) -> (u64, u64) {
    let mut total_bytes = 0u64;
    let mut file_count = 0u64;
    for entry in jwalk::WalkDir::new(path).skip_hidden(false).into_iter() {
        if let Ok(ent) = entry
            && ent.file_type().is_file()
            && let Ok(meta) = ent.metadata()
        {
            total_bytes = total_bytes.saturating_add(meta.len());
            file_count = file_count.saturating_add(1);
        }
    }
    (total_bytes, file_count)
}

fn known_dev_cache_paths(home: &Path) -> Vec<(&'static str, &'static str, PathBuf, &'static str)> {
    #[allow(unused_mut)]
    let mut list = vec![
        (
            "Cargo Registry Cache",
            "Rust",
            home.join(".cargo/registry"),
            "Run `cargo cache -a` or safely delete ~/.cargo/registry/cache",
        ),
        (
            "Cargo Git Checkouts",
            "Rust",
            home.join(".cargo/git"),
            "Safe to delete; Cargo re-fetches on next build",
        ),
        (
            "npm Cache",
            "JavaScript",
            home.join(".npm"),
            "Run `npm cache clean --force`",
        ),
        (
            "pnpm Global Store",
            "JavaScript",
            home.join(".local/share/pnpm/store"),
            "Run `pnpm store prune`",
        ),
        (
            "Bun Cache",
            "JavaScript",
            home.join(".bun/install/cache"),
            "Run `bun pm cache rm`",
        ),
        (
            "Gradle Cache",
            "JVM",
            home.join(".gradle/caches"),
            "Safe to clear unused Gradle caches",
        ),
        (
            "Maven Repository",
            "JVM",
            home.join(".m2/repository"),
            "Safe to prune old Maven artifacts",
        ),
        (
            "Ollama Models",
            "Local AI",
            home.join(".ollama/models"),
            "Run `ollama list` and `ollama rm <model>` for unused weights",
        ),
        (
            "HuggingFace Hub Cache",
            "Local AI",
            home.join(".cache/huggingface"),
            "Run `huggingface-cli delete-cache`",
        ),
        (
            "LM Studio Models",
            "Local AI",
            home.join(".cache/lm-studio/models"),
            "Remove unused GGUF/MLX weights in LM Studio",
        ),
        (
            "uv Python Cache",
            "Python",
            home.join(".cache/uv"),
            "Run `uv cache clean`",
        ),
        (
            "pip Cache",
            "Python",
            home.join(".cache/pip"),
            "Run `pip cache purge`",
        ),
    ];

    #[cfg(target_os = "macos")]
    {
        list.extend([
            (
                "Xcode DerivedData",
                "Apple / Xcode",
                home.join("Library/Developer/Xcode/DerivedData"),
                "Safe to trash; Xcode regenerates build intermediates",
            ),
            (
                "Xcode iOS DeviceSupport",
                "Apple / Xcode",
                home.join("Library/Developer/Xcode/iOS DeviceSupport"),
                "Remove old iOS version symbols you no longer debug",
            ),
            (
                "Xcode CoreSimulator",
                "Apple / Xcode",
                home.join("Library/Developer/CoreSimulator"),
                "Run `xcrun simctl delete unavailable`",
            ),
            (
                "Homebrew Cache",
                "Package Manager",
                home.join("Library/Caches/Homebrew"),
                "Run `brew cleanup --prune=all`",
            ),
            (
                "Docker Desktop Data",
                "Containers",
                home.join("Library/Containers/com.docker.docker/Data"),
                "Run `docker system prune -a --volumes`",
            ),
            (
                "pnpm Store (macOS)",
                "JavaScript",
                home.join("Library/pnpm/store"),
                "Run `pnpm store prune`",
            ),
            (
                "pip Cache (macOS)",
                "Python",
                home.join("Library/Caches/pip"),
                "Run `pip cache purge`",
            ),
            (
                "Yarn Cache (macOS)",
                "JavaScript",
                home.join("Library/Caches/Yarn"),
                "Run `yarn cache clean`",
            ),
        ]);
    }

    #[cfg(target_os = "windows")]
    {
        if let Ok(local_app) = std::env::var("LOCALAPPDATA") {
            let local = PathBuf::from(local_app);
            list.extend([
                (
                    "pip Cache (Windows)",
                    "Python",
                    local.join("pip\\Cache"),
                    "Run `pip cache purge`",
                ),
                (
                    "pnpm Store (Windows)",
                    "JavaScript",
                    local.join("pnpm\\store"),
                    "Run `pnpm store prune`",
                ),
                (
                    "Docker Desktop WSL Data",
                    "Containers",
                    local.join("Docker\\wsl"),
                    "Run `docker system prune -a`",
                ),
            ]);
        }
    }

    list
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;
    use tempfile::tempdir;

    use crate::scanner::{ScanOptions, scan_directory};

    #[test]
    fn detects_exact_duplicates_and_ignores_unique_files() {
        let dir = tempdir().unwrap();
        let payload_a = vec![b'X'; 12_000];
        let payload_b = vec![b'Y'; 12_000]; // Same size, different bytes!

        fs::write(dir.path().join("dup1.bin"), &payload_a).unwrap();
        fs::write(dir.path().join("dup2.bin"), &payload_a).unwrap();
        fs::write(dir.path().join("unique_same_size.bin"), &payload_b).unwrap();
        fs::write(dir.path().join("tiny.txt"), b"hi").unwrap();

        let cancel = Arc::new(AtomicBool::new(false));
        let arena = scan_directory(
            dir.path().to_path_buf(),
            &ScanOptions::default(),
            &cancel,
            |_| {},
        )
        .unwrap();

        let report = find_duplicate_files(&arena, 0, 1024, 50);
        assert_eq!(report.total_groups, 1);
        assert_eq!(report.total_duplicate_files, 2);
        assert_eq!(report.total_wasted_bytes, 12_000);
        assert_eq!(report.groups[0].files.len(), 2);
    }

    #[test]
    fn detects_stale_project_bloat_and_cloud_placeholders() {
        let dir = tempdir().unwrap();
        let proj = dir.path().join("old_app");
        let nm = proj.join("node_modules");
        fs::create_dir_all(&nm).unwrap();
        fs::write(proj.join("index.js"), "console.log('old');").unwrap();
        fs::write(nm.join("dep.js"), vec![b'z'; 4096]).unwrap();

        let cancel = Arc::new(AtomicBool::new(false));
        let mut arena = scan_directory(
            dir.path().to_path_buf(),
            &ScanOptions::default(),
            &cancel,
            |_| {},
        )
        .unwrap();

        // Backdate all nodes by 120 days to simulate a stale project
        let old_ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64
            - (120 * 86_400);
        for node in &mut arena.nodes {
            node.modified_ts = old_ts;
        }

        let stale = find_stale_projects(&arena, 0, 60, SizeMetric::Logical, 20);
        assert_eq!(stale.len(), 1);
        assert_eq!(stale[0].name, "node_modules");
        assert!(stale[0].days_since_activity >= 119);

        // Simulate a cloud placeholder flag
        let idx_node = arena.find_node_by_path(&proj.join("index.js")).unwrap();
        arena.nodes[idx_node as usize]
            .flags
            .insert(NodeFlags::CLOUD_DATALESS);
        let cloud = find_cloud_placeholders(&arena, 0, 20);
        assert_eq!(cloud.len(), 1);
        assert_eq!(cloud[0].name, "index.js");
    }
}
