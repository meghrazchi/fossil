use std::time::{SystemTime, UNIX_EPOCH};

use rustc_hash::FxHashSet;
use serde::Serialize;

use crate::arena::{FileArena, NodeFlags, NodeId, NodeKind, SizeMetric};
use crate::classify::FileCategory;
use crate::cleanup;
use crate::hygiene;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RiskTier {
    Safe,
    Review,
    Caution,
}

#[derive(Clone, Debug, Serialize)]
pub struct CleanupRecommendation {
    pub id: NodeId,
    pub name: String,
    pub path: String,
    pub kind: NodeKind,
    pub tier: RiskTier,
    pub reason: String,
    pub reclaimable_bytes: u64,
    pub file_count: u32,
}

#[derive(Clone, Debug, Serialize)]
pub struct CleanupPlan {
    pub total_reclaimable_bytes: u64,
    pub safe_bytes: u64,
    pub review_bytes: u64,
    pub caution_bytes: u64,
    pub total_items: usize,
    pub items: Vec<CleanupRecommendation>,
}

#[derive(Clone, Copy, Debug)]
pub struct CleanupPlanOptions {
    pub stale_project_days: u64,
    pub min_duplicate_bytes: u64,
    pub old_installer_days: u64,
    pub old_large_file_days: u64,
    pub old_large_file_min_bytes: u64,
    pub limit: usize,
    pub metric: SizeMetric,
}

impl Default for CleanupPlanOptions {
    fn default() -> Self {
        Self {
            stale_project_days: 60,
            min_duplicate_bytes: 1_048_576, // 1 MB
            old_installer_days: 90,
            old_large_file_days: 180,
            old_large_file_min_bytes: 262_144_000, // 250 MB
            limit: 100,
            metric: SizeMetric::Disk,
        }
    }
}

/// Builds a deduplicated, risk-tiered cleanup plan over the scanned `FileArena`.
/// Files inside an already-recommended directory (e.g. a stale `node_modules`) are never double-counted.
#[must_use]
pub fn build_cleanup_plan(
    arena: &FileArena,
    root_id: NodeId,
    opts: CleanupPlanOptions,
) -> CleanupPlan {
    let now_ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);

    let mut covered_dirs: FxHashSet<NodeId> = FxHashSet::default();
    let mut seen_nodes: FxHashSet<NodeId> = FxHashSet::default();
    let mut items: Vec<CleanupRecommendation> = Vec::new();

    // Tier 1 (Safe): Stale project bloat directories
    let stale = cleanup::find_stale_projects(
        arena,
        root_id,
        opts.stale_project_days,
        opts.metric,
        opts.limit,
    );
    for s in stale {
        if !seen_nodes.insert(s.id) {
            continue;
        }
        covered_dirs.insert(s.id);
        let bytes = match opts.metric {
            SizeMetric::Disk => s.disk_size,
            SizeMetric::Logical => s.logical_size,
        };
        let reason = format!(
            "Stale regeneratable {} (project untouched {} days)",
            s.bloat_reason.as_deref().unwrap_or("build/cache folder"),
            s.days_since_activity
        );
        items.push(CleanupRecommendation {
            id: s.id,
            name: s.name,
            path: s.bloat_path,
            kind: NodeKind::Directory,
            tier: RiskTier::Safe,
            reason,
            reclaimable_bytes: bytes,
            file_count: s.file_count,
        });
    }

    // Tier 1 (Safe): Empty directories
    let empties = hygiene::find_empty_dirs(arena, root_id, 50);
    for e in empties {
        if is_under_covered_dir(arena, e.id, &covered_dirs) || !seen_nodes.insert(e.id) {
            continue;
        }
        covered_dirs.insert(e.id);
        items.push(CleanupRecommendation {
            id: e.id,
            name: e.name,
            path: e.path,
            kind: NodeKind::Directory,
            tier: RiskTier::Safe,
            reason: "Empty directory (0 files)".to_owned(),
            reclaimable_bytes: 0,
            file_count: 0,
        });
    }

    // Tier 2 (Review): Exact duplicate files. Copies inside an already-recommended directory are
    // ignored, so the kept copy is always the newest one that survives the plan; otherwise
    // following the plan could delete every copy of the file.
    let dup_report =
        cleanup::find_duplicate_files(arena, root_id, opts.min_duplicate_bytes, opts.limit);
    for group in dup_report.groups {
        let mut survivors = group
            .files
            .iter()
            .filter(|f| !is_under_covered_dir(arena, f.id, &covered_dirs));
        let Some(keeper) = survivors.next() else {
            continue;
        };
        let newest_path = keeper.path.as_str();
        for dup in survivors {
            if !seen_nodes.insert(dup.id) {
                continue;
            }
            let bytes = match opts.metric {
                SizeMetric::Disk => dup.disk_size,
                SizeMetric::Logical => dup.logical_size,
            };
            items.push(CleanupRecommendation {
                id: dup.id,
                name: dup.name.clone(),
                path: dup.path.clone(),
                kind: NodeKind::File,
                tier: RiskTier::Review,
                reason: format!("Exact duplicate of {newest_path}"),
                reclaimable_bytes: bytes,
                file_count: 1,
            });
        }
    }

    // Tier 2 (Review) & Tier 3 (Caution): Old installers/archives & very large untouched files
    let installer_cutoff = now_ts - (opts.old_installer_days as i64 * 86_400);
    let large_cutoff = now_ts - (opts.old_large_file_days as i64 * 86_400);

    for id in 0..arena.nodes.len() as u32 {
        if !is_in_subtree(arena, id, root_id) {
            continue;
        }
        let node = &arena.nodes[id as usize];
        if node.kind != NodeKind::File
            || node.is_deleted()
            || node.flags.contains(NodeFlags::CLOUD_DATALESS)
            || node.flags.contains(NodeFlags::HARDLINK_DUP)
            || node.modified_ts <= 0
            || is_under_covered_dir(arena, id, &covered_dirs)
            || seen_nodes.contains(&id)
        {
            continue;
        }

        let size = node.size(opts.metric);
        let ext = arena.node_ext(id);
        let is_installer_or_archive =
            matches!(
                node.category,
                FileCategory::DiskImage | FileCategory::Archive
            ) || matches!(ext, "dmg" | "pkg" | "iso" | "msi" | "exe" | "deb" | "rpm");

        if is_installer_or_archive && size >= 10_485_760 && node.modified_ts <= installer_cutoff {
            let age_days = ((now_ts - node.modified_ts) / 86_400).max(0);
            seen_nodes.insert(id);
            items.push(CleanupRecommendation {
                id,
                name: arena.node_name(id).to_owned(),
                path: arena.full_path(id).to_string_lossy().into_owned(),
                kind: NodeKind::File,
                tier: RiskTier::Review,
                reason: format!("Old installer/archive untouched for {age_days} days"),
                reclaimable_bytes: size,
                file_count: 1,
            });
        } else if size >= opts.old_large_file_min_bytes && node.modified_ts <= large_cutoff {
            let age_days = ((now_ts - node.modified_ts) / 86_400).max(0);
            seen_nodes.insert(id);
            items.push(CleanupRecommendation {
                id,
                name: arena.node_name(id).to_owned(),
                path: arena.full_path(id).to_string_lossy().into_owned(),
                kind: NodeKind::File,
                tier: RiskTier::Caution,
                reason: format!("Large file untouched for {age_days} days"),
                reclaimable_bytes: size,
                file_count: 1,
            });
        }
    }

    // Sort by tier priority (Safe -> Review -> Caution) then descending by reclaimable_bytes
    items.sort_unstable_by(|a, b| {
        tier_rank(a.tier)
            .cmp(&tier_rank(b.tier))
            .then_with(|| b.reclaimable_bytes.cmp(&a.reclaimable_bytes))
    });

    let mut safe_bytes = 0u64;
    let mut review_bytes = 0u64;
    let mut caution_bytes = 0u64;
    for item in &items {
        match item.tier {
            RiskTier::Safe => safe_bytes = safe_bytes.saturating_add(item.reclaimable_bytes),
            RiskTier::Review => review_bytes = review_bytes.saturating_add(item.reclaimable_bytes),
            RiskTier::Caution => {
                caution_bytes = caution_bytes.saturating_add(item.reclaimable_bytes);
            }
        }
    }

    let total_items = items.len();
    let total_reclaimable_bytes = safe_bytes
        .saturating_add(review_bytes)
        .saturating_add(caution_bytes);
    items.truncate(opts.limit);

    CleanupPlan {
        total_reclaimable_bytes,
        safe_bytes,
        review_bytes,
        caution_bytes,
        total_items,
        items,
    }
}

fn tier_rank(tier: RiskTier) -> u8 {
    match tier {
        RiskTier::Safe => 0,
        RiskTier::Review => 1,
        RiskTier::Caution => 2,
    }
}

fn is_under_covered_dir(
    arena: &FileArena,
    mut id: NodeId,
    covered_dirs: &FxHashSet<NodeId>,
) -> bool {
    if covered_dirs.is_empty() {
        return false;
    }
    while id != crate::arena::NONE_NODE {
        if covered_dirs.contains(&id) {
            return true;
        }
        if id == 0 {
            break;
        }
        id = arena.nodes[id as usize].parent;
    }
    false
}

fn is_in_subtree(arena: &FileArena, mut id: NodeId, root_id: NodeId) -> bool {
    if root_id == 0 {
        return true;
    }
    while id != crate::arena::NONE_NODE {
        if id == root_id {
            return true;
        }
        if id == 0 {
            break;
        }
        id = arena.nodes[id as usize].parent;
    }
    false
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
    fn builds_deduplicated_tiered_cleanup_plan() {
        let dir = tempdir().unwrap();
        let proj = dir.path().join("stale_proj");
        let nm = proj.join("node_modules");
        fs::create_dir_all(&nm).unwrap();
        fs::write(proj.join("app.js"), "console.log(1);").unwrap();
        // Duplicate files inside node_modules should NOT be double-counted outside the bloat dir!
        let dup_bytes = vec![b'Q'; 4096];
        fs::write(nm.join("dup_inside_1.js"), &dup_bytes).unwrap();
        fs::write(nm.join("dup_inside_2.js"), &dup_bytes).unwrap();

        // Real standalone duplicate outside node_modules
        fs::write(dir.path().join("copy1.bin"), &dup_bytes).unwrap();
        fs::write(dir.path().join("copy2.bin"), &dup_bytes).unwrap();

        let cancel = Arc::new(AtomicBool::new(false));
        let mut arena = scan_directory(
            dir.path().to_path_buf(),
            &ScanOptions::default(),
            &cancel,
            |_| {},
        )
        .unwrap();

        let old_ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64
            - (100 * 86_400);
        for node in &mut arena.nodes {
            node.modified_ts = old_ts;
        }

        let plan = build_cleanup_plan(
            &arena,
            0,
            CleanupPlanOptions {
                stale_project_days: 60,
                min_duplicate_bytes: 1024,
                metric: SizeMetric::Logical,
                ..Default::default()
            },
        );

        assert!(plan.safe_bytes >= 8192);
        assert_eq!(plan.review_bytes, 4096); // Only one standalone duplicate copy
        assert!(
            plan.items
                .iter()
                .any(|i| i.tier == RiskTier::Safe && i.name == "node_modules")
        );
        assert!(plan.items.iter().any(|i| i.tier == RiskTier::Review));
        // Ensure files inside node_modules were deduplicated out
        assert!(!plan.items.iter().any(|i| i.name.starts_with("dup_inside_")));
    }

    #[test]
    fn keeps_a_surviving_copy_when_newest_duplicate_is_in_recommended_dir() {
        let dir = tempdir().unwrap();
        let nm = dir.path().join("stale_proj").join("node_modules");
        fs::create_dir_all(&nm).unwrap();
        fs::write(dir.path().join("stale_proj").join("app.js"), "x").unwrap();
        let bytes = vec![b'Z'; 4096];
        fs::write(nm.join("inside.bin"), &bytes).unwrap();
        fs::write(dir.path().join("outside1.bin"), &bytes).unwrap();
        fs::write(dir.path().join("outside2.bin"), &bytes).unwrap();

        let cancel = Arc::new(AtomicBool::new(false));
        let mut arena = scan_directory(
            dir.path().to_path_buf(),
            &ScanOptions::default(),
            &cancel,
            |_| {},
        )
        .unwrap();

        let old_ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64
            - (100 * 86_400);
        // Make the copy inside node_modules the newest one, so it would be picked as the keeper.
        let inside_ids: Vec<usize> = (0..arena.nodes.len())
            .filter(|&i| arena.node_name(i as NodeId) == "inside.bin")
            .collect();
        assert_eq!(inside_ids.len(), 1);
        for node in &mut arena.nodes {
            node.modified_ts = old_ts;
        }
        arena.nodes[inside_ids[0]].modified_ts = old_ts + 86_400;

        let plan = build_cleanup_plan(
            &arena,
            0,
            CleanupPlanOptions {
                stale_project_days: 60,
                min_duplicate_bytes: 1024,
                metric: SizeMetric::Logical,
                ..Default::default()
            },
        );

        assert!(
            plan.items
                .iter()
                .any(|i| i.tier == RiskTier::Safe && i.name == "node_modules")
        );
        let outside_dups: Vec<_> = plan
            .items
            .iter()
            .filter(|i| i.name.starts_with("outside"))
            .collect();
        assert_eq!(outside_dups.len(), 1, "one outside copy must be kept");
        assert_eq!(plan.review_bytes, 4096);
    }
}
