use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use fossil_core::analytics::{self, StorageAnalytics};
use fossil_core::archive::{self, ArchiveResult};
use fossil_core::arena::{FileArena, NodeId, ScanWarning, SizeMetric};
use fossil_core::classify::FileCategory;
use fossil_core::cleanup::{self, DevCachesReport, DuplicateReport};
use fossil_core::grouping::{self, GroupBy, GroupEntry, NodeItem, SortField};
use fossil_core::hygiene::{self, BrokenSymlinkEntry, EmptyDirEntry, HeavyDirEntry};
use fossil_core::ops;
use fossil_core::planner::{self, CleanupPlan, CleanupPlanOptions};
use fossil_core::report::{self, StorageHealthScore};
use fossil_core::scanner::{self, ScanOptions, ScanProgress};
use fossil_core::snapshot::{self, SnapshotDiff, SnapshotSummary};
use fossil_core::treemap;
use fossil_core::volumes::{self, QuickTarget, VolumeInfo};
use parking_lot::{Mutex, RwLock};
use serde::Serialize;
use tauri::State;
use tauri::ipc::{Channel, Response};

pub struct McpHttpHandle {
    pub stop_signal: Arc<AtomicBool>,
    pub url: String,
    pub token: String,
    pub port: u16,
    pub read_only: bool,
}

pub struct AppState {
    pub arena: Arc<RwLock<Option<FileArena>>>,
    pub cancel_token: RwLock<Option<Arc<AtomicBool>>>,
    pub mcp_http: Mutex<Option<McpHttpHandle>>,
}

impl Default for AppState {
    fn default() -> Self {
        Self {
            arena: Arc::new(RwLock::new(None)),
            cancel_token: RwLock::new(None),
            mcp_http: Mutex::new(None),
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct ScanSummary {
    pub root_id: NodeId,
    pub root_path: String,
    pub root_name: String,
    pub total_disk_bytes: u64,
    pub total_logical_bytes: u64,
    pub total_files: u32,
    pub total_nodes: usize,
    pub warnings_count: usize,
    pub scan_duration_ms: u64,
}

#[derive(Clone, Debug, Serialize)]
pub struct PagedNodes {
    pub total: usize,
    pub items: Vec<NodeItem>,
}

#[derive(Clone, Debug, Serialize)]
pub struct BreadcrumbItem {
    pub id: NodeId,
    pub name: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct DeleteResult {
    pub deleted_count: usize,
    pub reclaimed_disk_bytes: u64,
    pub reclaimed_logical_bytes: u64,
    pub errors: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct VolumesPayload {
    pub volumes: Vec<VolumeInfo>,
    pub quick_targets: Vec<QuickTarget>,
}

#[tauri::command]
pub fn get_volumes() -> VolumesPayload {
    VolumesPayload {
        volumes: volumes::list_volumes(),
        quick_targets: volumes::list_quick_targets(),
    }
}

#[tauri::command]
pub async fn start_scan(
    path: String,
    same_filesystem: Option<bool>,
    skip_hidden: Option<bool>,
    on_progress: Channel<ScanProgress>,
    state: State<'_, AppState>,
) -> Result<ScanSummary, String> {
    // Cancel any existing scan before starting a new one
    if let Some(prev) = state.cancel_token.write().take() {
        prev.store(true, Ordering::Relaxed);
    }

    let cancel = Arc::new(AtomicBool::new(false));
    *state.cancel_token.write() = Some(Arc::clone(&cancel));

    let options = ScanOptions {
        same_filesystem: same_filesystem.unwrap_or(true),
        skip_hidden: skip_hidden.unwrap_or(false),
        threads: None,
        exclude_patterns: Vec::new(),
    };

    let target = PathBuf::from(path);
    let arena = tauri::async_runtime::spawn_blocking(move || {
        scanner::scan_directory(target, &options, &cancel, |progress| {
            let _ = on_progress.send(progress);
        })
    })
    .await
    .map_err(|e| format!("Scanner task failed: {e}"))??;

    let summary = ScanSummary {
        root_id: 0,
        root_path: arena.root_path.to_string_lossy().into_owned(),
        root_name: arena.node_name(0).to_owned(),
        total_disk_bytes: arena.nodes[0].disk_size,
        total_logical_bytes: arena.nodes[0].logical_size,
        total_files: arena.nodes[0].file_count,
        total_nodes: arena.nodes.len(),
        warnings_count: arena.warnings.len(),
        scan_duration_ms: arena.scan_duration_ms,
    };

    *state.arena.write() = Some(arena);
    *state.cancel_token.write() = None;

    Ok(summary)
}

#[tauri::command]
pub fn cancel_scan(state: State<'_, AppState>) {
    if let Some(token) = state.cancel_token.read().as_ref() {
        token.store(true, Ordering::Relaxed);
    }
}

#[tauri::command]
pub fn get_treemap_layout(
    root_id: NodeId,
    width: f32,
    height: f32,
    metric: SizeMetric,
    category_filter: Option<FileCategory>,
    max_depth: Option<u8>,
    state: State<'_, AppState>,
) -> Response {
    let guard = state.arena.read();
    let Some(arena) = guard.as_ref() else {
        return Response::new(Vec::<u8>::new());
    };
    let bytes = treemap::compute_treemap_binary(
        arena,
        root_id,
        width,
        height,
        metric,
        category_filter,
        max_depth.unwrap_or(3),
    );
    Response::new(bytes)
}

#[tauri::command]
pub fn get_node_details(
    node_id: NodeId,
    metric: SizeMetric,
    state: State<'_, AppState>,
) -> Result<NodeItem, String> {
    let guard = state.arena.read();
    let arena = guard.as_ref().ok_or("No active scan")?;
    let node = arena.nodes.get(node_id as usize).ok_or("Invalid node id")?;
    let parent_size = arena
        .nodes
        .get(node.parent as usize)
        .map_or(node.size(metric), |p| p.size(metric));
    Ok(grouping::build_node_item(
        arena,
        node_id,
        parent_size,
        metric,
    ))
}

#[tauri::command]
pub fn get_node_names(node_ids: Vec<NodeId>, state: State<'_, AppState>) -> Vec<String> {
    let guard = state.arena.read();
    let Some(arena) = guard.as_ref() else {
        return Vec::new();
    };
    node_ids
        .into_iter()
        .map(|id| arena.node_name(id).to_owned())
        .collect()
}

#[tauri::command]
pub fn get_breadcrumbs(node_id: NodeId, state: State<'_, AppState>) -> Vec<BreadcrumbItem> {
    let guard = state.arena.read();
    let Some(arena) = guard.as_ref() else {
        return Vec::new();
    };
    arena
        .breadcrumbs(node_id)
        .into_iter()
        .map(|(id, name)| BreadcrumbItem { id, name })
        .collect()
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub fn get_children(
    parent_id: NodeId,
    metric: SizeMetric,
    sort_by: SortField,
    descending: bool,
    category_filter: Option<FileCategory>,
    search: Option<String>,
    offset: usize,
    limit: usize,
    state: State<'_, AppState>,
) -> PagedNodes {
    let guard = state.arena.read();
    let Some(arena) = guard.as_ref() else {
        return PagedNodes {
            total: 0,
            items: Vec::new(),
        };
    };
    let (total, items) = grouping::get_children(
        arena,
        parent_id,
        metric,
        sort_by,
        descending,
        category_filter,
        search.as_deref(),
        offset,
        limit.min(500),
    );
    PagedNodes { total, items }
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub fn get_largest_files(
    root_id: NodeId,
    metric: SizeMetric,
    category_filter: Option<FileCategory>,
    ext_filter: Option<String>,
    search: Option<String>,
    min_age_days: Option<u64>,
    offset: usize,
    limit: usize,
    state: State<'_, AppState>,
) -> PagedNodes {
    let guard = state.arena.read();
    let Some(arena) = guard.as_ref() else {
        return PagedNodes {
            total: 0,
            items: Vec::new(),
        };
    };
    let (total, items) = grouping::get_largest_files(
        arena,
        root_id,
        metric,
        category_filter,
        ext_filter.as_deref(),
        search.as_deref(),
        min_age_days,
        offset,
        limit.min(500),
    );
    PagedNodes { total, items }
}

#[tauri::command]
pub fn get_group_summary(
    root_id: NodeId,
    group_by: GroupBy,
    metric: SizeMetric,
    state: State<'_, AppState>,
) -> Vec<GroupEntry> {
    let guard = state.arena.read();
    let Some(arena) = guard.as_ref() else {
        return Vec::new();
    };
    grouping::get_group_summary(arena, root_id, group_by, metric)
}

#[tauri::command]
pub fn get_bloat_dirs(
    root_id: NodeId,
    metric: SizeMetric,
    limit: Option<usize>,
    state: State<'_, AppState>,
) -> Vec<NodeItem> {
    let guard = state.arena.read();
    let Some(arena) = guard.as_ref() else {
        return Vec::new();
    };
    grouping::get_bloat_dirs(arena, root_id, metric, limit.unwrap_or(100))
}

#[tauri::command]
pub fn get_scan_warnings(
    offset: usize,
    limit: usize,
    state: State<'_, AppState>,
) -> Vec<ScanWarning> {
    let guard = state.arena.read();
    let Some(arena) = guard.as_ref() else {
        return Vec::new();
    };
    arena
        .warnings
        .iter()
        .skip(offset)
        .take(limit.min(500))
        .cloned()
        .collect()
}

#[tauri::command]
pub fn reveal_in_file_manager(node_id: NodeId, state: State<'_, AppState>) -> Result<(), String> {
    let guard = state.arena.read();
    let arena = guard.as_ref().ok_or("No active scan")?;
    let path = arena.full_path(node_id);
    ops::reveal_in_file_manager(&path)
}

#[tauri::command]
pub fn trash_nodes(
    node_ids: Vec<NodeId>,
    state: State<'_, AppState>,
) -> Result<DeleteResult, String> {
    let mut guard = state.arena.write();
    let arena = guard.as_mut().ok_or("No active scan")?;

    let mut deleted_count = 0usize;
    let mut reclaimed_disk = 0u64;
    let mut reclaimed_logical = 0u64;
    let mut errors = Vec::new();

    for id in node_ids {
        let path = arena.full_path(id);
        match ops::trash_paths(&[path]) {
            Ok(()) => {
                let (d, l, _) = arena.mark_deleted(id);
                deleted_count += 1;
                reclaimed_disk = reclaimed_disk.saturating_add(d);
                reclaimed_logical = reclaimed_logical.saturating_add(l);
            }
            Err(err) => errors.push(err),
        }
    }

    Ok(DeleteResult {
        deleted_count,
        reclaimed_disk_bytes: reclaimed_disk,
        reclaimed_logical_bytes: reclaimed_logical,
        errors,
    })
}

#[tauri::command]
pub fn delete_nodes_permanently(
    node_ids: Vec<NodeId>,
    state: State<'_, AppState>,
) -> Result<DeleteResult, String> {
    let mut guard = state.arena.write();
    let arena = guard.as_mut().ok_or("No active scan")?;

    let mut deleted_count = 0usize;
    let mut reclaimed_disk = 0u64;
    let mut reclaimed_logical = 0u64;
    let mut errors = Vec::new();

    for id in node_ids {
        let path = arena.full_path(id);
        match ops::delete_permanently(&path) {
            Ok(()) => {
                let (d, l, _) = arena.mark_deleted(id);
                deleted_count += 1;
                reclaimed_disk = reclaimed_disk.saturating_add(d);
                reclaimed_logical = reclaimed_logical.saturating_add(l);
            }
            Err(err) => errors.push(err),
        }
    }

    Ok(DeleteResult {
        deleted_count,
        reclaimed_disk_bytes: reclaimed_disk,
        reclaimed_logical_bytes: reclaimed_logical,
        errors,
    })
}

#[derive(Clone, Debug, Serialize)]
pub struct McpClientStatus {
    pub key: String,
    pub name: String,
    pub is_configured: bool,
    pub config_path: Option<String>,
}

#[tauri::command]
pub fn get_mcp_client_statuses() -> Vec<McpClientStatus> {
    fossil_mcp::check_status()
        .into_iter()
        .map(|(target, is_conf, path)| {
            let key = match target {
                fossil_mcp::ClientTarget::ClaudeDesktop => "claude-desktop",
                fossil_mcp::ClientTarget::ClaudeCode => "claude-code",
                fossil_mcp::ClientTarget::Gemini => "gemini",
                fossil_mcp::ClientTarget::Antigravity => "antigravity",
                fossil_mcp::ClientTarget::Codex => "codex",
                fossil_mcp::ClientTarget::Cursor => "cursor",
                fossil_mcp::ClientTarget::VSCode => "vscode",
                fossil_mcp::ClientTarget::ChatGPT => "chatgpt",
            };
            McpClientStatus {
                key: key.to_string(),
                name: target.display_name().to_string(),
                is_configured: is_conf,
                config_path: path.map(|p| p.display().to_string()),
            }
        })
        .collect()
}

#[tauri::command]
pub fn install_mcp_client(client: String) -> Result<String, String> {
    let target = fossil_mcp::ClientTarget::parse(&client)
        .ok_or_else(|| format!("Unknown client '{client}'"))?;
    fossil_mcp::install_client(target)
}

#[tauri::command]
pub fn uninstall_mcp_client(client: String) -> Result<String, String> {
    let target = fossil_mcp::ClientTarget::parse(&client)
        .ok_or_else(|| format!("Unknown client '{client}'"))?;
    fossil_mcp::uninstall_client(target)
}

#[tauri::command]
pub fn get_app_version() -> String {
    env!("CARGO_PKG_VERSION").to_owned()
}

#[derive(Clone, Debug, Serialize)]
pub struct McpHttpStatus {
    pub running: bool,
    pub url: Option<String>,
    pub token: Option<String>,
    pub port: u16,
    pub read_only: bool,
}

#[tauri::command]
pub fn get_mcp_http_status(state: State<'_, AppState>) -> McpHttpStatus {
    let guard = state.mcp_http.lock();
    if let Some(ref handle) = *guard {
        McpHttpStatus {
            running: true,
            url: Some(handle.url.clone()),
            token: Some(handle.token.clone()),
            port: handle.port,
            read_only: handle.read_only,
        }
    } else {
        McpHttpStatus {
            running: false,
            url: None,
            token: None,
            port: 7742,
            read_only: true,
        }
    }
}

#[tauri::command]
pub fn start_mcp_http_server(
    port: Option<u16>,
    read_only: Option<bool>,
    state: State<'_, AppState>,
) -> Result<McpHttpStatus, String> {
    let mut guard = state.mcp_http.lock();
    if let Some(ref existing) = *guard {
        return Ok(McpHttpStatus {
            running: true,
            url: Some(existing.url.clone()),
            token: Some(existing.token.clone()),
            port: existing.port,
            read_only: existing.read_only,
        });
    }

    let listen_port = port.unwrap_or(7742);
    let ro = read_only.unwrap_or(true);
    let bind_addr: std::net::SocketAddr = format!("127.0.0.1:{listen_port}")
        .parse()
        .map_err(|e| format!("Invalid bind port {listen_port}: {e}"))?;

    // Verify port is bindable before spawning the background thread
    std::net::TcpListener::bind(bind_addr)
        .map_err(|e| format!("Port {listen_port} is unavailable: {e}"))?;

    let token = fossil_mcp::generate_auth_token();
    let url = format!("http://127.0.0.1:{listen_port}/mcp");
    let stop_signal = Arc::new(AtomicBool::new(false));
    let stop_clone = Arc::clone(&stop_signal);

    let policy = fossil_mcp::ServerSecurityPolicy::new(ro, vec![]);
    let mcp_server = Arc::new(fossil_mcp::McpServer::with_shared_arena(
        policy,
        Arc::clone(&state.arena),
    ));
    let options = fossil_mcp::HttpOptions {
        bind_addr,
        token: Some(token.clone()),
        allowed_hosts: vec![
            "127.0.0.1".to_owned(),
            "localhost".to_owned(),
            "::1".to_owned(),
        ],
        allowed_origins: vec!["*".to_owned()],
    };

    std::thread::spawn(move || {
        if let Err(err) = fossil_mcp::run_http_server(mcp_server, options, stop_clone) {
            eprintln!("Embedded Fossil MCP HTTP server stopped with error: {err}");
        }
    });

    *guard = Some(McpHttpHandle {
        stop_signal,
        url: url.clone(),
        token: token.clone(),
        port: listen_port,
        read_only: ro,
    });

    Ok(McpHttpStatus {
        running: true,
        url: Some(url),
        token: Some(token),
        port: listen_port,
        read_only: ro,
    })
}

#[tauri::command]
pub fn stop_mcp_http_server(state: State<'_, AppState>) -> McpHttpStatus {
    let mut guard = state.mcp_http.lock();
    if let Some(handle) = guard.take() {
        handle.stop_signal.store(true, Ordering::Relaxed);
        McpHttpStatus {
            running: false,
            url: None,
            token: None,
            port: handle.port,
            read_only: handle.read_only,
        }
    } else {
        McpHttpStatus {
            running: false,
            url: None,
            token: None,
            port: 7742,
            read_only: true,
        }
    }
}

#[tauri::command]
pub async fn find_duplicate_files(
    root_id: NodeId,
    min_size: Option<u64>,
    limit: Option<usize>,
    state: State<'_, AppState>,
) -> Result<DuplicateReport, String> {
    let arena_arc = Arc::clone(&state.arena);
    let min_sz = min_size.unwrap_or(1_048_576);
    let lim = limit.unwrap_or(50);
    tauri::async_runtime::spawn_blocking(move || {
        let guard = arena_arc.read();
        let arena = guard.as_ref().ok_or("No active scan")?;
        Ok(cleanup::find_duplicate_files(arena, root_id, min_sz, lim))
    })
    .await
    .map_err(|e| format!("Duplicate scan task failed: {e}"))?
}

#[tauri::command]
pub async fn get_dev_caches() -> Result<DevCachesReport, String> {
    tauri::async_runtime::spawn_blocking(cleanup::scan_dev_caches)
        .await
        .map_err(|e| format!("Dev cache scan failed: {e}"))
}

#[tauri::command]
pub fn save_snapshot(
    label: Option<String>,
    state: State<'_, AppState>,
) -> Result<SnapshotSummary, String> {
    let guard = state.arena.read();
    let arena = guard.as_ref().ok_or("No active scan")?;
    let snap = snapshot::build_snapshot(arena, 0, label, 4, 1_048_576);
    let dir = snapshot::default_snapshots_dir();
    snapshot::save_snapshot_to_dir(&dir, &snap)?;
    Ok(SnapshotSummary {
        id: snap.id,
        label: snap.label,
        root_path: snap.root_path,
        created_at_epoch_ms: snap.created_at_epoch_ms,
        total_disk_bytes: snap.total_disk_bytes,
        total_logical_bytes: snap.total_logical_bytes,
        total_files: snap.total_files,
        entries_count: snap.entries.len(),
    })
}

#[tauri::command]
pub fn list_snapshots(root_path: Option<String>) -> Result<Vec<SnapshotSummary>, String> {
    let dir = snapshot::default_snapshots_dir();
    snapshot::list_snapshots_in_dir(&dir, root_path.as_deref())
}

#[tauri::command]
pub fn diff_snapshot_with_current(
    from_snapshot_id: String,
    limit: Option<usize>,
    state: State<'_, AppState>,
) -> Result<SnapshotDiff, String> {
    let dir = snapshot::default_snapshots_dir();
    let old = snapshot::load_snapshot_from_dir(&dir, &from_snapshot_id)?;
    let guard = state.arena.read();
    let arena = guard.as_ref().ok_or("No active scan")?;
    let current = snapshot::build_snapshot(arena, 0, Some("current".to_owned()), old.max_depth, 0);
    Ok(snapshot::diff_snapshots(
        &old,
        &current,
        limit.unwrap_or(25),
    ))
}

#[tauri::command]
pub async fn archive_node(
    node_id: NodeId,
    trash_original: bool,
    state: State<'_, AppState>,
) -> Result<ArchiveResult, String> {
    let path = {
        let guard = state.arena.read();
        let arena = guard.as_ref().ok_or("No active scan")?;
        arena.full_path(node_id)
    };
    let res = tauri::async_runtime::spawn_blocking(move || {
        archive::archive_path(&path, None, trash_original)
    })
    .await
    .map_err(|e| format!("Archive task failed: {e}"))??;

    if res.trashed_original
        && let Some(ref mut arena) = *state.arena.write()
    {
        arena.mark_deleted(node_id);
    }
    Ok(res)
}

#[tauri::command]
pub fn export_treemap_svg(
    root_id: NodeId,
    metric: SizeMetric,
    output_path: String,
    state: State<'_, AppState>,
) -> Result<String, String> {
    let guard = state.arena.read();
    let arena = guard.as_ref().ok_or("No active scan")?;
    let svg = treemap::render_treemap_svg(arena, root_id, 1280.0, 760.0, metric, 3);
    std::fs::write(&output_path, svg)
        .map_err(|e| format!("Failed writing SVG to {output_path}: {e}"))?;
    Ok(output_path)
}

#[tauri::command]
pub async fn generate_cleanup_plan(
    root_id: NodeId,
    metric: SizeMetric,
    stale_project_days: Option<u64>,
    state: State<'_, AppState>,
) -> Result<CleanupPlan, String> {
    let arena_arc = Arc::clone(&state.arena);
    let opts = CleanupPlanOptions {
        stale_project_days: stale_project_days.unwrap_or(60),
        metric,
        ..Default::default()
    };
    tauri::async_runtime::spawn_blocking(move || {
        let guard = arena_arc.read();
        let arena = guard.as_ref().ok_or("No active scan")?;
        Ok(planner::build_cleanup_plan(arena, root_id, opts))
    })
    .await
    .map_err(|e| format!("Cleanup plan failed: {e}"))?
}

#[tauri::command]
pub fn find_largest_dirs(
    root_id: NodeId,
    metric: SizeMetric,
    sort_by_files: Option<bool>,
    limit: Option<usize>,
    state: State<'_, AppState>,
) -> Result<Vec<HeavyDirEntry>, String> {
    let guard = state.arena.read();
    let arena = guard.as_ref().ok_or("No active scan")?;
    Ok(hygiene::find_largest_dirs(
        arena,
        root_id,
        metric,
        sort_by_files.unwrap_or(false),
        limit.unwrap_or(50),
    ))
}

#[tauri::command]
pub fn find_empty_dirs(
    root_id: NodeId,
    limit: Option<usize>,
    state: State<'_, AppState>,
) -> Result<Vec<EmptyDirEntry>, String> {
    let guard = state.arena.read();
    let arena = guard.as_ref().ok_or("No active scan")?;
    Ok(hygiene::find_empty_dirs(
        arena,
        root_id,
        limit.unwrap_or(100),
    ))
}

#[tauri::command]
pub async fn find_broken_symlinks(
    root_id: NodeId,
    limit: Option<usize>,
    state: State<'_, AppState>,
) -> Result<Vec<BrokenSymlinkEntry>, String> {
    let arena_arc = Arc::clone(&state.arena);
    let lim = limit.unwrap_or(100);
    tauri::async_runtime::spawn_blocking(move || {
        let guard = arena_arc.read();
        let arena = guard.as_ref().ok_or("No active scan")?;
        Ok(hygiene::find_broken_symlinks(arena, root_id, lim))
    })
    .await
    .map_err(|e| format!("Broken symlink scan failed: {e}"))?
}

#[tauri::command]
pub fn get_storage_health_score(
    root_id: NodeId,
    metric: SizeMetric,
    state: State<'_, AppState>,
) -> Result<StorageHealthScore, String> {
    let guard = state.arena.read();
    let arena = guard.as_ref().ok_or("No active scan")?;
    Ok(report::compute_storage_health(arena, root_id, metric))
}

#[tauri::command]
pub fn export_html_report(
    root_id: NodeId,
    metric: SizeMetric,
    output_path: String,
    state: State<'_, AppState>,
) -> Result<String, String> {
    let guard = state.arena.read();
    let arena = guard.as_ref().ok_or("No active scan")?;
    let html = report::render_html_report(arena, root_id, metric);
    std::fs::write(&output_path, html)
        .map_err(|e| format!("Failed writing HTML report to {output_path}: {e}"))?;
    Ok(output_path)
}

#[tauri::command]
pub fn get_storage_analytics(
    root_id: NodeId,
    metric: SizeMetric,
    top_extensions: Option<usize>,
    state: State<'_, AppState>,
) -> Result<StorageAnalytics, String> {
    let guard = state.arena.read();
    let arena = guard.as_ref().ok_or("No active scan")?;
    Ok(analytics::compute_storage_analytics(
        arena,
        root_id,
        metric,
        top_extensions.unwrap_or(20),
    ))
}

#[tauri::command]
pub fn export_csv_report(
    root_id: NodeId,
    metric: SizeMetric,
    output_path: String,
    limit: Option<usize>,
    state: State<'_, AppState>,
) -> Result<String, String> {
    let guard = state.arena.read();
    let arena = guard.as_ref().ok_or("No active scan")?;
    let csv = report::render_csv_report(arena, root_id, metric, limit.unwrap_or(1000));
    std::fs::write(&output_path, csv)
        .map_err(|e| format!("Failed writing CSV report to {output_path}: {e}"))?;
    Ok(output_path)
}
