use std::time::{SystemTime, UNIX_EPOCH};

use rustc_hash::FxHashMap;
use serde::Serialize;

use crate::arena::{FileArena, NodeId, NodeKind, SizeMetric};

#[derive(Clone, Debug, Serialize)]
pub struct AgeBucket {
    pub label: String,
    pub min_days: u64,
    pub max_days: Option<u64>,
    pub file_count: u64,
    pub logical_bytes: u64,
    pub disk_bytes: u64,
    pub percent: f64,
}

#[derive(Clone, Debug, Serialize)]
pub struct SizeBucket {
    pub label: String,
    pub min_bytes: u64,
    pub max_bytes: Option<u64>,
    pub file_count: u64,
    pub logical_bytes: u64,
    pub disk_bytes: u64,
    pub slack_bytes: u64,
    pub percent: f64,
}

#[derive(Clone, Debug, Serialize)]
pub struct ExtensionStat {
    pub extension: String,
    pub file_count: u64,
    pub logical_bytes: u64,
    pub disk_bytes: u64,
    pub percent: f64,
}

#[derive(Clone, Debug, Serialize)]
pub struct StorageAnalytics {
    pub root_path: String,
    pub metric: SizeMetric,
    pub total_files: u64,
    pub total_dirs: u64,
    pub total_logical_bytes: u64,
    pub total_disk_bytes: u64,
    pub total_slack_bytes: u64,
    pub slack_percent: f64,
    pub age_buckets: Vec<AgeBucket>,
    pub size_buckets: Vec<SizeBucket>,
    pub top_extensions: Vec<ExtensionStat>,
}

const AGE_SPECS: &[(&str, u64, Option<u64>)] = &[
    ("< 7 days", 0, Some(7)),
    ("7–30 days", 7, Some(30)),
    ("30–90 days", 30, Some(90)),
    ("90–365 days", 90, Some(365)),
    ("1–3 years", 365, Some(1095)),
    ("> 3 years", 1095, None),
    ("Unknown", 0, None),
];

const SIZE_SPECS: &[(&str, u64, Option<u64>)] = &[
    ("< 4 KB", 0, Some(4 * 1024)),
    ("4 KB–64 KB", 4 * 1024, Some(64 * 1024)),
    ("64 KB–1 MB", 64 * 1024, Some(1024 * 1024)),
    ("1–10 MB", 1024 * 1024, Some(10 * 1024 * 1024)),
    ("10–100 MB", 10 * 1024 * 1024, Some(100 * 1024 * 1024)),
    ("100 MB–1 GB", 100 * 1024 * 1024, Some(1024 * 1024 * 1024)),
    ("> 1 GB", 1024 * 1024 * 1024, None),
];

/// Computes file age distribution, file size distribution, cluster slack, and top extensions
/// over the subtree rooted at `root_id`.
#[must_use]
pub fn compute_storage_analytics(
    arena: &FileArena,
    root_id: NodeId,
    metric: SizeMetric,
    top_ext_limit: usize,
) -> StorageAnalytics {
    let now_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);

    let root_path = if root_id == 0 {
        arena.root_path.to_string_lossy().into_owned()
    } else {
        arena.full_path(root_id).to_string_lossy().into_owned()
    };

    let mut age_counts = [0u64; 7];
    let mut age_logical = [0u64; 7];
    let mut age_disk = [0u64; 7];

    let mut size_counts = [0u64; 7];
    let mut size_logical = [0u64; 7];
    let mut size_disk = [0u64; 7];

    let mut ext_map: FxHashMap<u16, (u64, u64, u64)> = FxHashMap::default();

    let mut total_files: u64 = 0;
    let mut total_dirs: u64 = 0;
    let mut total_logical_bytes: u64 = 0;
    let mut total_disk_bytes: u64 = 0;

    let mut stack = vec![root_id];
    while let Some(id) = stack.pop() {
        let Some(node) = arena.nodes.get(id as usize) else {
            continue;
        };
        if node.is_deleted() {
            continue;
        }

        if node.kind == NodeKind::Directory {
            if id != root_id {
                total_dirs += 1;
            }
            for &child in &node.children {
                stack.push(child);
            }
            continue;
        }

        if node.kind != NodeKind::File {
            continue;
        }

        total_files += 1;
        total_logical_bytes = total_logical_bytes.saturating_add(node.logical_size);
        total_disk_bytes = total_disk_bytes.saturating_add(node.disk_size);

        // Age bucket
        let age_idx = if node.modified_ts <= 0 {
            6
        } else {
            let age_days = (now_secs.saturating_sub(node.modified_ts)).max(0) / 86_400;
            match age_days {
                0..=6 => 0,
                7..=29 => 1,
                30..=89 => 2,
                90..=364 => 3,
                365..=1094 => 4,
                _ => 5,
            }
        };
        age_counts[age_idx] += 1;
        age_logical[age_idx] = age_logical[age_idx].saturating_add(node.logical_size);
        age_disk[age_idx] = age_disk[age_idx].saturating_add(node.disk_size);

        // Size bucket (based on chosen metric)
        let sz = node.size(metric);
        let size_idx = if sz < 4 * 1024 {
            0
        } else if sz < 64 * 1024 {
            1
        } else if sz < 1024 * 1024 {
            2
        } else if sz < 10 * 1024 * 1024 {
            3
        } else if sz < 100 * 1024 * 1024 {
            4
        } else if sz < 1024 * 1024 * 1024 {
            5
        } else {
            6
        };
        size_counts[size_idx] += 1;
        size_logical[size_idx] = size_logical[size_idx].saturating_add(node.logical_size);
        size_disk[size_idx] = size_disk[size_idx].saturating_add(node.disk_size);

        // Extension stats
        let entry = ext_map.entry(node.ext_id).or_insert((0, 0, 0));
        entry.0 += 1;
        entry.1 = entry.1.saturating_add(node.logical_size);
        entry.2 = entry.2.saturating_add(node.disk_size);
    }

    let denom = match metric {
        SizeMetric::Disk => total_disk_bytes,
        SizeMetric::Logical => total_logical_bytes,
    };

    let age_buckets: Vec<AgeBucket> = AGE_SPECS
        .iter()
        .enumerate()
        .filter(|(i, _)| *i < 6 || age_counts[*i] > 0)
        .map(|(i, &(label, min_days, max_days))| {
            let bucket_bytes = match metric {
                SizeMetric::Disk => age_disk[i],
                SizeMetric::Logical => age_logical[i],
            };
            AgeBucket {
                label: label.to_owned(),
                min_days,
                max_days,
                file_count: age_counts[i],
                logical_bytes: age_logical[i],
                disk_bytes: age_disk[i],
                percent: pct(bucket_bytes, denom),
            }
        })
        .collect();

    let size_buckets: Vec<SizeBucket> = SIZE_SPECS
        .iter()
        .enumerate()
        .map(|(i, &(label, min_bytes, max_bytes))| {
            let bucket_bytes = match metric {
                SizeMetric::Disk => size_disk[i],
                SizeMetric::Logical => size_logical[i],
            };
            SizeBucket {
                label: label.to_owned(),
                min_bytes,
                max_bytes,
                file_count: size_counts[i],
                logical_bytes: size_logical[i],
                disk_bytes: size_disk[i],
                slack_bytes: size_disk[i].saturating_sub(size_logical[i]),
                percent: pct(bucket_bytes, denom),
            }
        })
        .collect();

    let mut ext_list: Vec<ExtensionStat> = ext_map
        .into_iter()
        .map(|(ext_id, (count, logical, disk))| {
            let raw = arena
                .extensions
                .get(ext_id as usize)
                .map_or("", String::as_str);
            let extension = if raw.is_empty() {
                "(no ext)".to_owned()
            } else {
                format!(".{raw}")
            };
            let bytes = match metric {
                SizeMetric::Disk => disk,
                SizeMetric::Logical => logical,
            };
            ExtensionStat {
                extension,
                file_count: count,
                logical_bytes: logical,
                disk_bytes: disk,
                percent: pct(bytes, denom),
            }
        })
        .collect();

    ext_list.sort_by(|a, b| {
        let sa = match metric {
            SizeMetric::Disk => a.disk_bytes,
            SizeMetric::Logical => a.logical_bytes,
        };
        let sb = match metric {
            SizeMetric::Disk => b.disk_bytes,
            SizeMetric::Logical => b.logical_bytes,
        };
        sb.cmp(&sa).then_with(|| b.file_count.cmp(&a.file_count))
    });
    ext_list.truncate(top_ext_limit.max(1));

    let total_slack_bytes = total_disk_bytes.saturating_sub(total_logical_bytes);
    let slack_percent = if total_disk_bytes == 0 {
        0.0
    } else {
        (total_slack_bytes as f64 / total_disk_bytes as f64) * 100.0
    };

    StorageAnalytics {
        root_path,
        metric,
        total_files,
        total_dirs,
        total_logical_bytes,
        total_disk_bytes,
        total_slack_bytes,
        slack_percent,
        age_buckets,
        size_buckets,
        top_extensions: ext_list,
    }
}

fn pct(part: u64, total: u64) -> f64 {
    if total == 0 {
        0.0
    } else {
        ((part as f64 / total as f64) * 100.0).clamp(0.0, 100.0)
    }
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
    fn computes_age_size_slack_and_extensions() {
        let dir = tempdir().unwrap();
        fs::write(dir.path().join("tiny.txt"), b"hi").unwrap();
        fs::write(dir.path().join("medium.rs"), vec![b'x'; 8_000]).unwrap();
        fs::write(dir.path().join("archive.bin"), vec![b'z'; 100_000]).unwrap();
        fs::write(dir.path().join("README"), b"no ext").unwrap();

        let cancel = Arc::new(AtomicBool::new(false));
        let arena = scan_directory(
            dir.path().to_path_buf(),
            &ScanOptions::default(),
            &cancel,
            |_| {},
        )
        .unwrap();

        let stats = compute_storage_analytics(&arena, 0, SizeMetric::Logical, 10);
        assert_eq!(stats.total_files, 4);
        assert_eq!(stats.total_logical_bytes, 2 + 8_000 + 100_000 + 6);
        // Freshly written files should land in "< 7 days"
        assert_eq!(stats.age_buckets[0].file_count, 4);
        // Size buckets: 2 tiny (<4KB), 1 in 4KB-64KB, 1 in 64KB-1MB
        assert_eq!(stats.size_buckets[0].file_count, 2);
        assert_eq!(stats.size_buckets[1].file_count, 1);
        assert_eq!(stats.size_buckets[2].file_count, 1);
        // Top extension should be .bin
        assert_eq!(stats.top_extensions[0].extension, ".bin");
        assert!(
            stats
                .top_extensions
                .iter()
                .any(|e| e.extension == "(no ext)")
        );
    }
}
