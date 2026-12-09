use std::fs;

use rayon::prelude::*;
use serde::Serialize;

use crate::arena::{FileArena, NodeFlags, NodeId, NodeKind, SizeMetric};

#[derive(Clone, Debug, Serialize)]
pub struct HeavyDirEntry {
    pub id: NodeId,
    pub name: String,
    pub path: String,
    pub direct_disk_bytes: u64,
    pub direct_logical_bytes: u64,
    pub direct_file_count: u32,
    pub total_disk_bytes: u64,
    pub total_file_count: u32,
    pub is_bloat_dir: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct EmptyDirEntry {
    pub id: NodeId,
    pub name: String,
    pub path: String,
    pub modified_ts: i64,
}

#[derive(Clone, Debug, Serialize)]
pub struct BrokenSymlinkEntry {
    pub id: NodeId,
    pub name: String,
    pub path: String,
    pub target: Option<String>,
}

/// Finds directories with the largest **direct** file size or **direct** file count
/// (i.e. files directly inside that folder, spotting log/cache/screenshot floods that
/// `get_largest_files` misses).
#[must_use]
pub fn find_largest_dirs(
    arena: &FileArena,
    root_id: NodeId,
    metric: SizeMetric,
    sort_by_files: bool,
    limit: usize,
) -> Vec<HeavyDirEntry> {
    let ids = collect_subtree_ids(arena, root_id);

    let mut dirs: Vec<HeavyDirEntry> = ids
        .into_par_iter()
        .filter_map(|id| {
            let node = &arena.nodes[id as usize];
            if !node.is_dir() || node.is_deleted() || node.children.is_empty() {
                return None;
            }
            let mut direct_disk = 0u64;
            let mut direct_logical = 0u64;
            let mut direct_files = 0u32;

            for &cid in &node.children {
                let child = &arena.nodes[cid as usize];
                if !child.is_deleted() && child.kind == NodeKind::File {
                    direct_disk = direct_disk.saturating_add(child.disk_size);
                    direct_logical = direct_logical.saturating_add(child.logical_size);
                    direct_files = direct_files.saturating_add(1);
                }
            }

            if direct_files == 0 {
                return None;
            }

            Some(HeavyDirEntry {
                id,
                name: arena.node_name(id).to_owned(),
                path: arena.full_path(id).to_string_lossy().into_owned(),
                direct_disk_bytes: direct_disk,
                direct_logical_bytes: direct_logical,
                direct_file_count: direct_files,
                total_disk_bytes: node.disk_size,
                total_file_count: node.file_count,
                is_bloat_dir: node.flags.contains(NodeFlags::BLOAT_DIR),
            })
        })
        .collect();

    if sort_by_files {
        dirs.par_sort_unstable_by(|a, b| {
            b.direct_file_count
                .cmp(&a.direct_file_count)
                .then_with(|| b.direct_disk_bytes.cmp(&a.direct_disk_bytes))
        });
    } else {
        dirs.par_sort_unstable_by(|a, b| {
            let sa = match metric {
                SizeMetric::Disk => a.direct_disk_bytes,
                SizeMetric::Logical => a.direct_logical_bytes,
            };
            let sb = match metric {
                SizeMetric::Disk => b.direct_disk_bytes,
                SizeMetric::Logical => b.direct_logical_bytes,
            };
            sb.cmp(&sa)
        });
    }

    dirs.truncate(limit);
    dirs
}

/// Finds empty directories (folders containing zero files anywhere inside them and no permission errors).
/// Returns top-most empty subtrees first so removing them cleans nested empty dirs in one go.
#[must_use]
pub fn find_empty_dirs(arena: &FileArena, root_id: NodeId, limit: usize) -> Vec<EmptyDirEntry> {
    let ids = collect_subtree_ids(arena, root_id);
    let mut results = Vec::new();

    for id in ids {
        if id == root_id {
            continue;
        }
        let node = &arena.nodes[id as usize];
        if !node.is_dir()
            || node.is_deleted()
            || node.file_count > 0
            || node.flags.contains(NodeFlags::PERMISSION_ERR)
        {
            continue;
        }

        // Skip if parent is also an empty dir (avoid listing nested children when parent is empty)
        if node.parent != crate::arena::NONE_NODE && node.parent != root_id {
            let parent = &arena.nodes[node.parent as usize];
            if parent.is_dir()
                && !parent.is_deleted()
                && parent.file_count == 0
                && !parent.flags.contains(NodeFlags::PERMISSION_ERR)
            {
                continue;
            }
        }

        results.push(EmptyDirEntry {
            id,
            name: arena.node_name(id).to_owned(),
            path: arena.full_path(id).to_string_lossy().into_owned(),
            modified_ts: node.modified_ts,
        });
        if results.len() >= limit {
            break;
        }
    }

    results
}

/// Finds dangling symlinks (`NodeKind::Symlink`) whose target no longer exists on disk.
#[must_use]
pub fn find_broken_symlinks(
    arena: &FileArena,
    root_id: NodeId,
    limit: usize,
) -> Vec<BrokenSymlinkEntry> {
    let ids = collect_subtree_ids(arena, root_id);

    let mut broken: Vec<BrokenSymlinkEntry> = ids
        .into_par_iter()
        .filter_map(|id| {
            let node = &arena.nodes[id as usize];
            if node.is_deleted() || node.kind != NodeKind::Symlink {
                return None;
            }
            let full = arena.full_path(id);
            // `fs::metadata` follows symlinks: Err(NotFound) means dangling symlink
            if fs::metadata(&full).is_ok() {
                return None;
            }
            let target = fs::read_link(&full)
                .ok()
                .map(|t| t.to_string_lossy().into_owned());
            Some(BrokenSymlinkEntry {
                id,
                name: arena.node_name(id).to_owned(),
                path: full.to_string_lossy().into_owned(),
                target,
            })
        })
        .collect();

    broken.truncate(limit);
    broken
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;
    use tempfile::tempdir;

    use crate::scanner::{ScanOptions, scan_directory};

    #[test]
    fn finds_largest_dirs_and_empty_dirs() {
        let dir = tempdir().unwrap();
        let logs = dir.path().join("many_logs");
        let empty = dir.path().join("empty_parent").join("nested_empty");
        fs::create_dir_all(&logs).unwrap();
        fs::create_dir_all(&empty).unwrap();

        for i in 0..10 {
            fs::write(logs.join(format!("log_{i}.txt")), vec![b'a'; 2048]).unwrap();
        }

        let cancel = Arc::new(AtomicBool::new(false));
        let arena = scan_directory(
            dir.path().to_path_buf(),
            &ScanOptions::default(),
            &cancel,
            |_| {},
        )
        .unwrap();

        let heavy = find_largest_dirs(&arena, 0, SizeMetric::Logical, true, 10);
        assert_eq!(heavy.len(), 1);
        assert_eq!(heavy[0].name, "many_logs");
        assert_eq!(heavy[0].direct_file_count, 10);
        assert_eq!(heavy[0].direct_logical_bytes, 20_480);

        let empties = find_empty_dirs(&arena, 0, 10);
        assert_eq!(empties.len(), 1);
        assert_eq!(empties[0].name, "empty_parent");
    }

    #[cfg(unix)]
    #[test]
    fn finds_broken_symlinks() {
        let dir = tempdir().unwrap();
        let valid_target = dir.path().join("real.txt");
        fs::write(&valid_target, "ok").unwrap();
        std::os::unix::fs::symlink(&valid_target, dir.path().join("good_link")).unwrap();
        std::os::unix::fs::symlink(
            dir.path().join("does_not_exist.txt"),
            dir.path().join("dangling_link"),
        )
        .unwrap();

        let cancel = Arc::new(AtomicBool::new(false));
        let arena = scan_directory(
            dir.path().to_path_buf(),
            &ScanOptions::default(),
            &cancel,
            |_| {},
        )
        .unwrap();

        let broken = find_broken_symlinks(&arena, 0, 10);
        assert_eq!(broken.len(), 1);
        assert_eq!(broken[0].name, "dangling_link");
    }
}
