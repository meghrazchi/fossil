use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};

use crate::arena::{FileArena, NodeId};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SnapshotDirEntry {
    pub rel_path: String,
    pub disk_size: u64,
    pub logical_size: u64,
    pub file_count: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StorageSnapshot {
    pub id: String,
    pub label: Option<String>,
    pub root_path: String,
    pub created_at_epoch_ms: u64,
    pub total_disk_bytes: u64,
    pub total_logical_bytes: u64,
    pub total_files: u32,
    pub max_depth: usize,
    pub entries: Vec<SnapshotDirEntry>,
}

#[derive(Clone, Debug, Serialize)]
pub struct SnapshotSummary {
    pub id: String,
    pub label: Option<String>,
    pub root_path: String,
    pub created_at_epoch_ms: u64,
    pub total_disk_bytes: u64,
    pub total_logical_bytes: u64,
    pub total_files: u32,
    pub entries_count: usize,
}

#[derive(Clone, Debug, Serialize)]
pub struct DirDelta {
    pub rel_path: String,
    pub old_disk_bytes: u64,
    pub new_disk_bytes: u64,
    pub delta_disk_bytes: i64,
    pub old_files: u32,
    pub new_files: u32,
    pub delta_files: i64,
}

#[derive(Clone, Debug, Serialize)]
pub struct SnapshotDiff {
    pub from_id: String,
    pub to_id: String,
    pub root_path: String,
    pub elapsed_seconds: i64,
    pub old_disk_bytes: u64,
    pub new_disk_bytes: u64,
    pub delta_disk_bytes: i64,
    pub delta_logical_bytes: i64,
    pub delta_files: i64,
    pub top_grown: Vec<DirDelta>,
    pub top_shrunk: Vec<DirDelta>,
    pub newly_added: Vec<DirDelta>,
    pub removed: Vec<DirDelta>,
}

/// Returns the default directory where Fossil persists lightweight snapshots.
#[must_use]
pub fn default_snapshots_dir() -> PathBuf {
    #[cfg(target_os = "macos")]
    if let Ok(home) = std::env::var("HOME") {
        return PathBuf::from(home).join("Library/Caches/fossil/snapshots");
    }

    #[cfg(target_os = "windows")]
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        return PathBuf::from(local).join("fossil\\snapshots");
    }

    if let Ok(xdg) = std::env::var("XDG_CACHE_HOME") {
        return PathBuf::from(xdg).join("fossil/snapshots");
    }
    if let Ok(home) = std::env::var("HOME") {
        return PathBuf::from(home).join(".cache/fossil/snapshots");
    }
    std::env::temp_dir().join("fossil-snapshots")
}

/// Captures a compact in-memory snapshot from a scanned `FileArena`.
#[must_use]
pub fn build_snapshot(
    arena: &FileArena,
    root_id: NodeId,
    label: Option<String>,
    max_depth: usize,
    min_bytes: u64,
) -> StorageSnapshot {
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64);

    let root_node = &arena.nodes[root_id as usize];
    let root_path = if root_id == 0 {
        arena.root_path.clone()
    } else {
        arena.full_path(root_id)
    };
    let root_path_str = root_path.to_string_lossy().into_owned();

    // URL/filename-safe unique ID. The process-wide sequence number keeps IDs distinct when two
    // snapshots of the same root are taken within the same millisecond.
    static SNAPSHOT_SEQ: AtomicU64 = AtomicU64::new(0);
    let seq = SNAPSHOT_SEQ.fetch_add(1, Ordering::Relaxed);
    let hash_prefix =
        blake3::hash(format!("{root_path_str}:{now_ms}:{}:{seq}", std::process::id()).as_bytes())
            .to_hex();
    let id = format!("snap-{now_ms}-{}", &hash_prefix[..8]);

    let mut entries = Vec::new();
    let clamped_depth = max_depth.clamp(1, 8);
    collect_dir_entries(
        arena,
        root_id,
        &root_path,
        0,
        clamped_depth,
        min_bytes,
        &mut entries,
    );

    StorageSnapshot {
        id,
        label: label.filter(|s| !s.trim().is_empty()),
        root_path: root_path_str,
        created_at_epoch_ms: now_ms,
        total_disk_bytes: root_node.disk_size,
        total_logical_bytes: root_node.logical_size,
        total_files: root_node.file_count,
        max_depth: clamped_depth,
        entries,
    }
}

fn collect_dir_entries(
    arena: &FileArena,
    node_id: NodeId,
    base_root: &Path,
    depth: usize,
    max_depth: usize,
    min_bytes: u64,
    out: &mut Vec<SnapshotDirEntry>,
) {
    let node = &arena.nodes[node_id as usize];
    if !node.is_dir() || node.is_deleted() {
        return;
    }

    if depth > 0 && node.disk_size >= min_bytes {
        let full = arena.full_path(node_id);
        let rel = full
            .strip_prefix(base_root)
            .unwrap_or(&full)
            .to_string_lossy()
            .replace('\\', "/");
        if !rel.is_empty() {
            out.push(SnapshotDirEntry {
                rel_path: rel,
                disk_size: node.disk_size,
                logical_size: node.logical_size,
                file_count: node.file_count,
            });
        }
    }

    if depth >= max_depth {
        return;
    }

    for &cid in &node.children {
        if arena.nodes[cid as usize].is_dir() {
            collect_dir_entries(arena, cid, base_root, depth + 1, max_depth, min_bytes, out);
        }
    }
}

/// Persists a `StorageSnapshot` to `<dir>/<id>.json`.
pub fn save_snapshot_to_dir(dir: &Path, snap: &StorageSnapshot) -> Result<PathBuf, String> {
    fs::create_dir_all(dir).map_err(|e| {
        format!(
            "Failed to create snapshots directory {}: {e}",
            dir.display()
        )
    })?;
    let path = dir.join(format!("{}.json", snap.id));
    let json =
        serde_json::to_string(snap).map_err(|e| format!("Failed to serialize snapshot: {e}"))?;
    fs::write(&path, json)
        .map_err(|e| format!("Failed to write snapshot {}: {e}", path.display()))?;
    Ok(path)
}

/// Loads a `StorageSnapshot` by ID from `<dir>/<id>.json`.
pub fn load_snapshot_from_dir(dir: &Path, id: &str) -> Result<StorageSnapshot, String> {
    if id.contains('/') || id.contains('\\') || id.contains("..") {
        return Err(format!("Invalid snapshot ID: '{id}'"));
    }
    let path = dir.join(format!("{id}.json"));
    let raw = fs::read_to_string(&path)
        .map_err(|e| format!("Snapshot '{id}' not found at {}: {e}", path.display()))?;
    serde_json::from_str(&raw).map_err(|e| format!("Corrupt snapshot '{id}': {e}"))
}

/// Lists saved snapshots in `dir`, sorted newest-first, optionally filtered by `root_path`.
pub fn list_snapshots_in_dir(
    dir: &Path,
    root_filter: Option<&str>,
) -> Result<Vec<SnapshotSummary>, String> {
    if !dir.exists() {
        return Ok(Vec::new());
    }
    let mut list = Vec::new();
    let entries = fs::read_dir(dir)
        .map_err(|e| format!("Failed to read snapshots directory {}: {e}", dir.display()))?;

    for entry in entries.flatten() {
        let p = entry.path();
        if p.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let Ok(raw) = fs::read_to_string(&p) else {
            continue;
        };
        let Ok(snap) = serde_json::from_str::<StorageSnapshot>(&raw) else {
            continue;
        };
        if let Some(filter) = root_filter {
            let norm_f = filter.trim_end_matches(['/', '\\']);
            let norm_r = snap.root_path.trim_end_matches(['/', '\\']);
            if norm_f != norm_r {
                continue;
            }
        }
        list.push(SnapshotSummary {
            id: snap.id,
            label: snap.label,
            root_path: snap.root_path,
            created_at_epoch_ms: snap.created_at_epoch_ms,
            total_disk_bytes: snap.total_disk_bytes,
            total_logical_bytes: snap.total_logical_bytes,
            total_files: snap.total_files,
            entries_count: snap.entries.len(),
        });
    }

    list.sort_unstable_by_key(|s| std::cmp::Reverse(s.created_at_epoch_ms));
    Ok(list)
}

/// Computes directory-level growth and shrinkage between two `StorageSnapshot`s.
#[must_use]
pub fn diff_snapshots(old: &StorageSnapshot, new: &StorageSnapshot, limit: usize) -> SnapshotDiff {
    let mut old_map: FxHashMap<&str, &SnapshotDirEntry> = FxHashMap::default();
    for e in &old.entries {
        old_map.insert(e.rel_path.as_str(), e);
    }

    let mut new_map: FxHashMap<&str, &SnapshotDirEntry> = FxHashMap::default();
    for e in &new.entries {
        new_map.insert(e.rel_path.as_str(), e);
    }

    let mut grown = Vec::new();
    let mut shrunk = Vec::new();
    let mut newly_added = Vec::new();
    let mut removed = Vec::new();

    for (rel, new_e) in &new_map {
        if let Some(old_e) = old_map.get(rel) {
            let delta = (new_e.disk_size as i128 - old_e.disk_size as i128) as i64;
            let delta_files = i64::from(new_e.file_count) - i64::from(old_e.file_count);
            if delta > 0 {
                grown.push(DirDelta {
                    rel_path: (*rel).to_owned(),
                    old_disk_bytes: old_e.disk_size,
                    new_disk_bytes: new_e.disk_size,
                    delta_disk_bytes: delta,
                    old_files: old_e.file_count,
                    new_files: new_e.file_count,
                    delta_files,
                });
            } else if delta < 0 {
                shrunk.push(DirDelta {
                    rel_path: (*rel).to_owned(),
                    old_disk_bytes: old_e.disk_size,
                    new_disk_bytes: new_e.disk_size,
                    delta_disk_bytes: delta,
                    old_files: old_e.file_count,
                    new_files: new_e.file_count,
                    delta_files,
                });
            }
        } else {
            let entry = DirDelta {
                rel_path: (*rel).to_owned(),
                old_disk_bytes: 0,
                new_disk_bytes: new_e.disk_size,
                delta_disk_bytes: new_e.disk_size as i64,
                old_files: 0,
                new_files: new_e.file_count,
                delta_files: i64::from(new_e.file_count),
            };
            newly_added.push(entry.clone());
            if entry.delta_disk_bytes > 0 {
                grown.push(entry);
            }
        }
    }

    for (rel, old_e) in &old_map {
        if !new_map.contains_key(rel) {
            let entry = DirDelta {
                rel_path: (*rel).to_owned(),
                old_disk_bytes: old_e.disk_size,
                new_disk_bytes: 0,
                delta_disk_bytes: -(old_e.disk_size as i64),
                old_files: old_e.file_count,
                new_files: 0,
                delta_files: -i64::from(old_e.file_count),
            };
            removed.push(entry.clone());
            if entry.delta_disk_bytes < 0 {
                shrunk.push(entry);
            }
        }
    }

    grown.sort_unstable_by_key(|d| std::cmp::Reverse(d.delta_disk_bytes));
    shrunk.sort_unstable_by_key(|d| d.delta_disk_bytes);
    newly_added.sort_unstable_by_key(|d| std::cmp::Reverse(d.new_disk_bytes));
    removed.sort_unstable_by_key(|d| std::cmp::Reverse(d.old_disk_bytes));

    grown.truncate(limit);
    shrunk.truncate(limit);
    newly_added.truncate(limit);
    removed.truncate(limit);

    let elapsed_seconds =
        ((new.created_at_epoch_ms as i128 - old.created_at_epoch_ms as i128) / 1000) as i64;

    SnapshotDiff {
        from_id: old.id.clone(),
        to_id: new.id.clone(),
        root_path: new.root_path.clone(),
        elapsed_seconds,
        old_disk_bytes: old.total_disk_bytes,
        new_disk_bytes: new.total_disk_bytes,
        delta_disk_bytes: (new.total_disk_bytes as i128 - old.total_disk_bytes as i128) as i64,
        delta_logical_bytes: (new.total_logical_bytes as i128 - old.total_logical_bytes as i128)
            as i64,
        delta_files: i64::from(new.total_files) - i64::from(old.total_files),
        top_grown: grown,
        top_shrunk: shrunk,
        newly_added,
        removed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;
    use tempfile::tempdir;

    use crate::scanner::{ScanOptions, scan_directory};

    #[test]
    fn snapshot_save_load_and_diff_detects_growth_and_removal() {
        let work = tempdir().unwrap();
        let snap_store = tempdir().unwrap();

        let dir_a = work.path().join("alpha");
        let dir_b = work.path().join("beta");
        fs::create_dir_all(&dir_a).unwrap();
        fs::create_dir_all(&dir_b).unwrap();
        fs::write(dir_a.join("a.bin"), vec![b'1'; 4096]).unwrap();
        fs::write(dir_b.join("b.bin"), vec![b'2'; 8192]).unwrap();

        let cancel = Arc::new(AtomicBool::new(false));
        let arena1 = scan_directory(
            work.path().to_path_buf(),
            &ScanOptions::default(),
            &cancel,
            |_| {},
        )
        .unwrap();
        let snap1 = build_snapshot(&arena1, 0, Some("before".to_owned()), 4, 0);
        save_snapshot_to_dir(snap_store.path(), &snap1).unwrap();

        // Grow alpha, remove beta, add gamma
        fs::write(dir_a.join("a2.bin"), vec![b'1'; 16_384]).unwrap();
        fs::remove_dir_all(&dir_b).unwrap();
        let dir_c = work.path().join("gamma");
        fs::create_dir_all(&dir_c).unwrap();
        fs::write(dir_c.join("c.bin"), vec![b'3'; 12_288]).unwrap();

        let arena2 = scan_directory(
            work.path().to_path_buf(),
            &ScanOptions::default(),
            &cancel,
            |_| {},
        )
        .unwrap();
        let snap2 = build_snapshot(&arena2, 0, Some("after".to_owned()), 4, 0);
        save_snapshot_to_dir(snap_store.path(), &snap2).unwrap();

        let loaded1 = load_snapshot_from_dir(snap_store.path(), &snap1.id).unwrap();
        let listed = list_snapshots_in_dir(snap_store.path(), None).unwrap();
        assert_eq!(listed.len(), 2);

        let diff = diff_snapshots(&loaded1, &snap2, 20);
        assert!(diff.top_grown.iter().any(|d| d.rel_path == "alpha"));
        assert!(diff.newly_added.iter().any(|d| d.rel_path == "gamma"));
        assert!(diff.removed.iter().any(|d| d.rel_path == "beta"));
    }
}
