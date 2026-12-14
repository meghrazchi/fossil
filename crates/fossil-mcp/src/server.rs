use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use fossil_core::analytics;
use fossil_core::archive;
use fossil_core::arena::{FileArena, NodeFlags, NodeId, SizeMetric};
use fossil_core::budget::{self, BudgetRules};
use fossil_core::classify::{FileCategory, bloat_dir_reason};
use fossil_core::cleanup;
use fossil_core::grouping::{self, GroupBy, SortField};
use fossil_core::hygiene;
use fossil_core::ops;
use fossil_core::planner::{self, CleanupPlanOptions};
use fossil_core::report;
use fossil_core::scanner::{self, ScanOptions};
use fossil_core::snapshot;
use fossil_core::treemap;
use fossil_core::volumes;
use parking_lot::RwLock;
use serde_json::{Value, json};

use crate::protocol::{
    DEFAULT_PROTOCOL_VERSION, JsonRpcRequest, JsonRpcResponse, negotiate_protocol_version,
    prompt_definitions, resource_definitions, tool_definitions,
};

#[derive(Debug, Clone, Default)]
pub struct ServerSecurityPolicy {
    pub read_only: bool,
    pub allowed_dirs: Vec<PathBuf>,
}

impl ServerSecurityPolicy {
    #[must_use]
    pub fn new(read_only: bool, allowed_dirs: Vec<PathBuf>) -> Self {
        let canonical_allowed: Vec<PathBuf> = allowed_dirs
            .into_iter()
            .map(|p| expand_path(&p))
            .filter_map(|p| p.canonicalize().ok().or(Some(p)))
            .collect();

        Self {
            read_only,
            allowed_dirs: canonical_allowed,
        }
    }

    pub fn check_write_allowed(&self) -> Result<(), String> {
        if self.read_only {
            Err("Operation rejected: Fossil MCP server is running in read-only mode.".to_owned())
        } else {
            Ok(())
        }
    }

    pub fn check_path_allowed(&self, path: &Path) -> Result<PathBuf, String> {
        let expanded = expand_path(path);
        if self.allowed_dirs.is_empty() {
            return Ok(expanded);
        }

        let canonical = expanded.canonicalize().unwrap_or_else(|_| expanded.clone());

        for allowed in &self.allowed_dirs {
            if canonical.starts_with(allowed) {
                return Ok(expanded);
            }
        }

        Err(format!(
            "Access denied: Path '{}' is outside configured allowed directories: {:?}",
            path.display(),
            self.allowed_dirs
        ))
    }
}

pub struct McpServer {
    arena: Arc<RwLock<Option<FileArena>>>,
    cached_timestamp_ms: RwLock<u64>,
    cancel_token: Arc<AtomicBool>,
    policy: ServerSecurityPolicy,
    negotiated_version: RwLock<String>,
}

impl Default for McpServer {
    fn default() -> Self {
        Self::new(ServerSecurityPolicy::default())
    }
}

impl McpServer {
    #[must_use]
    pub fn new(policy: ServerSecurityPolicy) -> Self {
        Self::with_shared_arena(policy, Arc::new(RwLock::new(None)))
    }

    #[must_use]
    pub fn with_shared_arena(
        policy: ServerSecurityPolicy,
        arena: Arc<RwLock<Option<FileArena>>>,
    ) -> Self {
        Self {
            arena,
            cached_timestamp_ms: RwLock::new(0),
            cancel_token: Arc::new(AtomicBool::new(false)),
            policy,
            negotiated_version: RwLock::new(DEFAULT_PROTOCOL_VERSION.to_owned()),
        }
    }

    #[must_use]
    pub fn cancel_token(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.cancel_token)
    }

    #[must_use]
    pub fn policy(&self) -> &ServerSecurityPolicy {
        &self.policy
    }

    /// Processes a single JSON-RPC 2.0 request line, returning `Some(json_line)` for requests
    /// or `None` for notifications (requests without `id`).
    pub fn handle_line(&self, line: &str) -> Option<String> {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return None;
        }

        let req: JsonRpcRequest = match serde_json::from_str(trimmed) {
            Ok(r) => r,
            Err(e) => {
                let resp = JsonRpcResponse::err(Value::Null, -32700, format!("Parse error: {e}"));
                return serde_json::to_string(&resp).ok();
            }
        };

        // Handle notifications
        if req.id.is_none() {
            self.handle_notification(&req.method, req.params.unwrap_or(Value::Null));
            return None;
        }

        let id = req.id.unwrap_or(Value::Null);
        let resp = self.dispatch(id, &req.method, req.params.unwrap_or(Value::Null));
        serde_json::to_string(&resp).ok()
    }

    fn handle_notification(&self, method: &str, _params: Value) {
        match method {
            "notifications/initialized" => {
                // Client confirmed initialization.
            }
            "notifications/cancelled" => {
                self.cancel_token.store(true, Ordering::SeqCst);
            }
            _ => {}
        }
    }

    pub fn dispatch(&self, id: Value, method: &str, params: Value) -> JsonRpcResponse {
        match method {
            "initialize" => {
                let requested_ver = params.get("protocolVersion").and_then(Value::as_str);
                let negotiated = negotiate_protocol_version(requested_ver);
                *self.negotiated_version.write() = negotiated.to_owned();

                JsonRpcResponse::ok(
                    id,
                    json!({
                        "protocolVersion": negotiated,
                        "capabilities": {
                            "tools": { "listChanged": false },
                            "resources": { "subscribe": false, "listChanged": false },
                            "prompts": { "listChanged": false }
                        },
                        "serverInfo": {
                            "name": "fossil",
                            "version": env!("CARGO_PKG_VERSION")
                        }
                    }),
                )
            }
            "ping" => JsonRpcResponse::ok(id, json!({})),
            "tools/list" => JsonRpcResponse::ok(id, json!({ "tools": tool_definitions() })),
            "tools/call" => self.handle_tool_call(id, &params),
            "resources/list" => {
                JsonRpcResponse::ok(id, json!({ "resources": resource_definitions() }))
            }
            "resources/read" => self.handle_resource_read(id, &params),
            "prompts/list" => JsonRpcResponse::ok(id, json!({ "prompts": prompt_definitions() })),
            "prompts/get" => self.handle_prompt_get(id, &params),
            _ => JsonRpcResponse::err(id, -32601, format!("Method not found: {method}")),
        }
    }

    fn handle_tool_call(&self, id: Value, params: &Value) -> JsonRpcResponse {
        let Some(name) = params.get("name").and_then(Value::as_str) else {
            return JsonRpcResponse::err(id, -32602, "Missing required 'name' in tools/call");
        };
        let args = params
            .get("arguments")
            .cloned()
            .unwrap_or_else(|| json!({}));

        match self.execute_tool(name, &args) {
            Ok((summary_text, structured)) => {
                let json_text =
                    serde_json::to_string_pretty(&structured).unwrap_or_else(|_| "{}".to_owned());
                let combined_text = format!("{summary_text}\n\n```json\n{json_text}\n```");

                JsonRpcResponse::ok(
                    id,
                    json!({
                        "content": [
                            {
                                "type": "text",
                                "text": combined_text
                            }
                        ],
                        "structuredContent": structured,
                        "isError": false
                    }),
                )
            }
            Err(err_msg) => JsonRpcResponse::ok(
                id,
                json!({
                    "content": [{ "type": "text", "text": format!("Error: {err_msg}") }],
                    "isError": true
                }),
            ),
        }
    }

    fn execute_tool(&self, name: &str, args: &Value) -> Result<(String, Value), String> {
        match name {
            "scan_directory" => self.tool_scan_directory(args),
            "list_children" => self.tool_list_children(args),
            "search_files" => self.tool_search_files(args),
            "get_largest_files" => self.tool_get_largest_files(args),
            "get_group_summary" => self.tool_get_group_summary(args),
            "get_bloat_dirs" => self.tool_get_bloat_dirs(args),
            "list_volumes" => self.tool_list_volumes(),
            "get_cache_status" => self.tool_get_cache_status(),
            "get_directory_tree" => self.tool_get_directory_tree(args),
            "get_path_details" => self.tool_get_path_details(args),
            "get_scan_warnings" => self.tool_get_scan_warnings(args),
            "clear_cache" => self.tool_clear_cache(),
            "find_duplicate_files" => self.tool_find_duplicate_files(args),
            "get_dev_caches_summary" => self.tool_get_dev_caches_summary(),
            "find_stale_projects" => self.tool_find_stale_projects(args),
            "find_cloud_placeholders" => self.tool_find_cloud_placeholders(args),
            "save_snapshot" => self.tool_save_snapshot(args),
            "list_snapshots" => self.tool_list_snapshots(args),
            "diff_snapshots" => self.tool_diff_snapshots(args),
            "archive_path" => self.tool_archive_path(args),
            "render_treemap_svg" => self.tool_render_treemap_svg(args),
            "generate_cleanup_plan" => self.tool_generate_cleanup_plan(args),
            "find_largest_dirs" => self.tool_find_largest_dirs(args),
            "find_empty_dirs" => self.tool_find_empty_dirs(args),
            "find_broken_symlinks" => self.tool_find_broken_symlinks(args),
            "get_storage_health_score" => self.tool_get_storage_health_score(args),
            "export_html_report" => self.tool_export_html_report(args),
            "get_storage_analytics" => self.tool_get_storage_analytics(args),
            "check_storage_budget" => self.tool_check_storage_budget(args),
            "export_csv_report" => self.tool_export_csv_report(args),
            "trash_paths" => self.tool_trash_paths(args),
            "reveal_in_file_manager" => self.tool_reveal(args),
            _ => Err(format!("Unknown tool: {name}")),
        }
    }

    fn handle_resource_read(&self, id: Value, params: &Value) -> JsonRpcResponse {
        let Some(uri) = params.get("uri").and_then(Value::as_str) else {
            return JsonRpcResponse::err(id, -32602, "Missing required 'uri' in resources/read");
        };

        match uri {
            "fossil://volumes" => {
                let vols = volumes::list_volumes();
                let targets = volumes::list_quick_targets();
                let payload = json!({
                    "volumes": vols,
                    "quick_targets": targets
                });
                JsonRpcResponse::ok(
                    id,
                    json!({
                        "contents": [{
                            "uri": uri,
                            "mimeType": "application/json",
                            "text": serde_json::to_string_pretty(&payload).unwrap_or_default()
                        }]
                    }),
                )
            }
            "fossil://cache/summary" => {
                let guard = self.arena.read();
                let ts = *self.cached_timestamp_ms.read();
                let payload = if let Some(ref arena) = *guard {
                    json!({
                        "cached": true,
                        "scanned_at_epoch_ms": ts,
                        "root_path": arena.root_path.to_string_lossy(),
                        "root_name": arena.node_name(0),
                        "total_disk_bytes": arena.nodes[0].disk_size,
                        "total_logical_bytes": arena.nodes[0].logical_size,
                        "total_files": arena.nodes[0].file_count,
                        "total_nodes": arena.nodes.len(),
                        "backend_used": arena.backend_used
                    })
                } else {
                    json!({
                        "cached": false,
                        "message": "No scan cached in memory. Run scan_directory first."
                    })
                };
                JsonRpcResponse::ok(
                    id,
                    json!({
                        "contents": [{
                            "uri": uri,
                            "mimeType": "application/json",
                            "text": serde_json::to_string_pretty(&payload).unwrap_or_default()
                        }]
                    }),
                )
            }
            _ => JsonRpcResponse::err(id, -32602, format!("Resource not found: {uri}")),
        }
    }

    fn handle_prompt_get(&self, id: Value, params: &Value) -> JsonRpcResponse {
        let Some(name) = params.get("name").and_then(Value::as_str) else {
            return JsonRpcResponse::err(id, -32602, "Missing required 'name' in prompts/get");
        };
        let args = params
            .get("arguments")
            .cloned()
            .unwrap_or_else(|| json!({}));

        match name {
            "audit-disk-space" => {
                let target = args.get("path").and_then(Value::as_str).unwrap_or("~");
                let metric = args.get("metric").and_then(Value::as_str).unwrap_or("disk");
                JsonRpcResponse::ok(
                    id,
                    json!({
                        "description": format!("Perform disk space audit for {target}"),
                        "messages": [
                            {
                                "role": "user",
                                "content": {
                                    "type": "text",
                                    "text": format!(
                                        "Please audit the storage usage of '{target}' using Fossil MCP tools.\n\
                                         1. First call `scan_directory` with path='{target}' and metric='{metric}'.\n\
                                         2. Call `get_group_summary` grouped by 'category' and 'extension' to identify major space consumers.\n\
                                         3. Call `get_bloat_dirs` to discover regeneratable caches or dependency folders.\n\
                                         4. Call `get_largest_files` (limit=20) to spotlight individual large files.\n\
                                         5. Provide a clear summary and actionable cleanup recommendations with dry-run options."
                                    )
                                }
                            }
                        ]
                    }),
                )
            }
            "clean-dev-bloat" => {
                let target = args.get("path").and_then(Value::as_str).unwrap_or(".");
                let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(25);
                JsonRpcResponse::ok(
                    id,
                    json!({
                        "description": format!("Analyze regeneratable developer bloat in {target}"),
                        "messages": [
                            {
                                "role": "user",
                                "content": {
                                    "type": "text",
                                    "text": format!(
                                        "Please analyze regeneratable build artifacts and dependency bloat in '{target}'.\n\
                                         1. Call `get_bloat_dirs` with path='{target}' and limit={limit}.\n\
                                         2. Group by category and compute total reclaimable disk space.\n\
                                         3. Recommend safe cleanup steps (e.g. `cargo clean`, `npm/pnpm/yarn clean`, or `trash_paths` with dry_run=true)."
                                    )
                                }
                            }
                        ]
                    }),
                )
            }
            "find-old-large-files" => {
                let target = args
                    .get("path")
                    .and_then(Value::as_str)
                    .unwrap_or("~/Downloads");
                let min_age = args
                    .get("min_age_days")
                    .and_then(Value::as_u64)
                    .unwrap_or(90);
                let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(25);
                JsonRpcResponse::ok(
                    id,
                    json!({
                        "description": format!("Find large untouched files in {target}"),
                        "messages": [
                            {
                                "role": "user",
                                "content": {
                                    "type": "text",
                                    "text": format!(
                                        "Please find large files in '{target}' that have not been modified in at least {min_age} days.\n\
                                         1. Call `get_largest_files` with path='{target}', min_age_days={min_age}, and limit={limit}.\n\
                                         2. Highlight any installer (.dmg, .pkg, .iso, .exe), archive (.zip, .tar, .tgz), or video files.\n\
                                         3. Show their size and last modified age, and ask before moving any to Trash."
                                    )
                                }
                            }
                        ]
                    }),
                )
            }
            "smart-cleanup-plan" => {
                let target = args.get("path").and_then(Value::as_str).unwrap_or("~");
                let stale_days = args
                    .get("stale_project_days")
                    .and_then(Value::as_u64)
                    .unwrap_or(60);
                JsonRpcResponse::ok(
                    id,
                    json!({
                        "description": format!("Generate tiered cleanup plan for {target}"),
                        "messages": [
                            {
                                "role": "user",
                                "content": {
                                    "type": "text",
                                    "text": format!(
                                        "Please run a smart storage cleanup plan for '{target}'.\n\
                                         1. Call `generate_cleanup_plan` with path='{target}' and stale_project_days={stale_days}.\n\
                                         2. Present findings grouped by risk tier (`safe`, `review`, `caution`) with exact reclaimable bytes.\n\
                                         3. Ask which tier or items I want to clean, then run `trash_paths` with `dry_run=true` first to confirm."
                                    )
                                }
                            }
                        ]
                    }),
                )
            }
            "storage-deep-dive" => {
                let target = args.get("path").and_then(Value::as_str).unwrap_or("~");
                JsonRpcResponse::ok(
                    id,
                    json!({
                        "description": format!("Comprehensive storage deep dive for {target}"),
                        "messages": [
                            {
                                "role": "user",
                                "content": {
                                    "type": "text",
                                    "text": format!(
                                        "Please perform a comprehensive storage deep dive on '{target}' using Fossil MCP tools.\n\
                                         1. Call `scan_directory` with path='{target}'.\n\
                                         2. Call `get_storage_health_score` to assess overall health and volume free-space pressure.\n\
                                         3. Call `get_storage_analytics` to inspect file age distribution, size distribution, cluster slack, and top extensions.\n\
                                         4. Call `generate_cleanup_plan` to surface prioritized safe/review/caution reclaim opportunities.\n\
                                         5. Summarize key findings and ask before executing any cleanup or export."
                                    )
                                }
                            }
                        ]
                    }),
                )
            }
            _ => JsonRpcResponse::err(id, -32602, format!("Unknown prompt: {name}")),
        }
    }

    fn scan_and_cache(
        &self,
        path: PathBuf,
        same_filesystem: bool,
        skip_hidden: bool,
        threads: Option<usize>,
        exclude_patterns: Vec<String>,
    ) -> Result<(), String> {
        self.cancel_token.store(false, Ordering::SeqCst);
        let options = ScanOptions {
            same_filesystem,
            skip_hidden,
            threads,
            exclude_patterns,
        };
        let arena = scanner::scan_directory(path, &options, &self.cancel_token, |_| {})?;
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64);

        *self.cached_timestamp_ms.write() = now_ms;
        *self.arena.write() = Some(arena);
        Ok(())
    }

    fn resolve_arena_root(&self, path_arg: Option<&str>) -> Result<NodeId, String> {
        if let Some(p_str) = path_arg {
            let target = self.policy.check_path_allowed(Path::new(p_str))?;
            {
                let guard = self.arena.read();
                if let Some(ref arena) = *guard {
                    if paths_match(&arena.root_path, &target) {
                        return Ok(0);
                    }
                    if let Some(sub_id) = arena.find_node_by_path(&target) {
                        return Ok(sub_id);
                    }
                    if let (Ok(canon_root), Ok(canon_target)) =
                        (arena.root_path.canonicalize(), target.canonicalize())
                    {
                        if canon_root == canon_target {
                            return Ok(0);
                        }
                        if let Some(sub_id) = arena.find_node_by_path(&canon_target) {
                            return Ok(sub_id);
                        }
                    }
                }
            }
            self.scan_and_cache(target, true, false, None, Vec::new())?;
            return Ok(0);
        }

        if self.arena.read().is_some() {
            Ok(0)
        } else {
            Err("No scanned directory in cache. Call scan_directory first or provide a 'path' argument.".to_owned())
        }
    }

    fn tool_scan_directory(&self, args: &Value) -> Result<(String, Value), String> {
        let path_str = args
            .get("path")
            .and_then(Value::as_str)
            .ok_or("Missing required argument: 'path'")?;
        let target_path = self.policy.check_path_allowed(Path::new(path_str))?;
        let same_filesystem = args
            .get("same_filesystem")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let skip_hidden = args
            .get("skip_hidden")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let threads = args
            .get("threads")
            .and_then(Value::as_u64)
            .map(|t| t as usize);
        let exclude_patterns: Vec<String> = args
            .get("exclude")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        let metric = parse_metric(args.get("metric").and_then(Value::as_str))?;

        self.scan_and_cache(
            target_path,
            same_filesystem,
            skip_hidden,
            threads,
            exclude_patterns,
        )?;

        let guard = self.arena.read();
        let arena = guard.as_ref().ok_or("Scan failed to populate cache")?;
        let (_, top_children) = grouping::get_children(
            arena,
            0,
            metric,
            match metric {
                SizeMetric::Disk => SortField::DiskSize,
                SizeMetric::Logical => SortField::LogicalSize,
            },
            true,
            None,
            None,
            0,
            15,
        );

        let root_node = &arena.nodes[0];
        let summary_text = format!(
            "Scanned: '{}' ({} files, {} nodes) in {} ms [{}]\nTotal Storage: {} disk / {} logical",
            arena.root_path.display(),
            root_node.file_count,
            arena.nodes.len(),
            arena.scan_duration_ms,
            arena.backend_used,
            format_bytes(root_node.disk_size),
            format_bytes(root_node.logical_size)
        );

        let payload = json!({
            "root_id": 0,
            "root_path": arena.root_path.to_string_lossy(),
            "root_name": arena.node_name(0),
            "total_disk_bytes": root_node.disk_size,
            "total_logical_bytes": root_node.logical_size,
            "total_files": root_node.file_count,
            "total_nodes": arena.nodes.len(),
            "warnings_count": arena.warnings.len(),
            "scan_duration_ms": arena.scan_duration_ms,
            "backend_used": arena.backend_used,
            "top_children": top_children
        });

        Ok((summary_text, payload))
    }

    fn tool_list_children(&self, args: &Value) -> Result<(String, Value), String> {
        let path_arg = args.get("path").and_then(Value::as_str);
        let sort_by_str = args
            .get("sort_by")
            .and_then(Value::as_str)
            .unwrap_or("size");
        let order_str = args.get("order").and_then(Value::as_str).unwrap_or("desc");
        let limit = args
            .get("limit")
            .and_then(Value::as_u64)
            .map_or(50, |l| l as usize)
            .min(500);
        let offset = args
            .get("offset")
            .and_then(Value::as_u64)
            .map_or(0, |o| o as usize);
        let metric = parse_metric(args.get("metric").and_then(Value::as_str))?;

        let root_id = self.resolve_arena_root(path_arg)?;
        let guard = self.arena.read();
        let arena = guard.as_ref().ok_or("No scanned directory in cache")?;

        let sort_field = match sort_by_str {
            "name" => SortField::Name,
            "files" => SortField::FileCount,
            _ => match metric {
                SizeMetric::Disk => SortField::DiskSize,
                SizeMetric::Logical => SortField::LogicalSize,
            },
        };
        let descending = order_str.eq_ignore_ascii_case("desc");

        let (total_children, items) = grouping::get_children(
            arena, root_id, metric, sort_field, descending, None, None, offset, limit,
        );

        let parent_path = if root_id == 0 {
            arena.root_path.to_string_lossy().into_owned()
        } else {
            arena.full_path(root_id).to_string_lossy().into_owned()
        };

        let summary_text = format!(
            "Directory: '{}' has {} entries (showing {}..{})",
            parent_path,
            total_children,
            offset + 1,
            (offset + items.len()).min(total_children)
        );

        let payload = json!({
            "parent_path": parent_path,
            "total_children": total_children,
            "offset": offset,
            "limit": limit,
            "items": items
        });

        Ok((summary_text, payload))
    }

    fn tool_search_files(&self, args: &Value) -> Result<(String, Value), String> {
        let query = args
            .get("query")
            .and_then(Value::as_str)
            .ok_or("Missing required argument: 'query'")?;
        let path = args.get("path").and_then(Value::as_str);
        let category = parse_category(args.get("category").and_then(Value::as_str))?;
        let ext = args.get("ext").and_then(Value::as_str);
        let min_size = args.get("min_size").and_then(Value::as_u64);
        let max_size = args.get("max_size").and_then(Value::as_u64);
        let limit = args
            .get("limit")
            .and_then(Value::as_u64)
            .map_or(50, |l| l as usize)
            .min(1000);
        let metric = parse_metric(args.get("metric").and_then(Value::as_str))?;

        let root_id = self.resolve_arena_root(path)?;
        let guard = self.arena.read();
        let arena = guard.as_ref().ok_or("No scanned directory in cache")?;
        let (total, items) = grouping::search_files(
            arena, root_id, query, category, ext, min_size, max_size, metric, limit,
        );

        let summary_text = format!(
            "Search for '{}': found {} matching files (showing top {})",
            query,
            total,
            items.len()
        );

        let payload = json!({
            "total": total,
            "items": items
        });

        Ok((summary_text, payload))
    }

    fn tool_get_largest_files(&self, args: &Value) -> Result<(String, Value), String> {
        let path = args.get("path").and_then(Value::as_str);
        let category = parse_category(args.get("category").and_then(Value::as_str))?;
        let ext = args.get("ext").and_then(Value::as_str);
        let min_age_days = args.get("min_age_days").and_then(Value::as_u64);
        let limit = args
            .get("limit")
            .and_then(Value::as_u64)
            .map_or(50, |l| l as usize)
            .min(1000);
        let metric = parse_metric(args.get("metric").and_then(Value::as_str))?;

        let root_id = self.resolve_arena_root(path)?;
        let guard = self.arena.read();
        let arena = guard.as_ref().ok_or("No scanned directory in cache")?;
        let (total, items) = grouping::get_largest_files(
            arena,
            root_id,
            metric,
            category,
            ext,
            None,
            min_age_days,
            0,
            limit,
        );

        let summary_text = format!(
            "Largest files: {} matching files (showing top {})",
            total,
            items.len()
        );

        let payload = json!({
            "total": total,
            "items": items
        });

        Ok((summary_text, payload))
    }

    fn tool_get_group_summary(&self, args: &Value) -> Result<(String, Value), String> {
        let group_str = args
            .get("group_by")
            .and_then(Value::as_str)
            .ok_or("Missing required argument: 'group_by'")?;
        let group_by = GroupBy::from_key(group_str).ok_or_else(|| {
            format!(
                "Invalid group_by '{group_str}'; expected category, extension, size_tier, or age"
            )
        })?;
        let path = args.get("path").and_then(Value::as_str);
        let metric = parse_metric(args.get("metric").and_then(Value::as_str))?;

        let root_id = self.resolve_arena_root(path)?;
        let guard = self.arena.read();
        let arena = guard.as_ref().ok_or("No scanned directory in cache")?;
        let groups = grouping::get_group_summary(arena, root_id, group_by, metric);

        let summary_text = format!(
            "Group breakdown by '{}': {} groups found",
            group_str,
            groups.len()
        );

        let payload = json!({
            "group_by": group_str,
            "groups": groups
        });

        Ok((summary_text, payload))
    }

    fn tool_get_bloat_dirs(&self, args: &Value) -> Result<(String, Value), String> {
        let path = args.get("path").and_then(Value::as_str);
        let limit = args
            .get("limit")
            .and_then(Value::as_u64)
            .map_or(50, |l| l as usize)
            .min(1000);
        let metric = parse_metric(args.get("metric").and_then(Value::as_str))?;

        let root_id = self.resolve_arena_root(path)?;
        let guard = self.arena.read();
        let arena = guard.as_ref().ok_or("No scanned directory in cache")?;
        let dirs = grouping::get_bloat_dirs(arena, root_id, metric, limit);

        let total_bloat_bytes: u64 = dirs
            .iter()
            .map(|d| match metric {
                SizeMetric::Disk => d.disk_size,
                SizeMetric::Logical => d.logical_size,
            })
            .sum();

        let summary_text = format!(
            "Found {} regeneratable bloat directories totaling {}",
            dirs.len(),
            format_bytes(total_bloat_bytes)
        );

        let payload = json!({
            "dirs": dirs,
            "total_bloat_bytes": total_bloat_bytes
        });

        Ok((summary_text, payload))
    }

    fn tool_list_volumes(&self) -> Result<(String, Value), String> {
        let vols = volumes::list_volumes();
        let targets = volumes::list_quick_targets();

        let summary_text = format!(
            "Found {} mounted volumes and {} quick targets",
            vols.len(),
            targets.len()
        );

        let payload = json!({
            "volumes": vols,
            "quick_targets": targets
        });

        Ok((summary_text, payload))
    }

    fn tool_get_cache_status(&self) -> Result<(String, Value), String> {
        let guard = self.arena.read();
        let ts = *self.cached_timestamp_ms.read();

        if let Some(ref arena) = *guard {
            let summary_text = format!(
                "Cached root: '{}' ({} files, {} nodes, {} ms scan)",
                arena.root_path.display(),
                arena.nodes[0].file_count,
                arena.nodes.len(),
                arena.scan_duration_ms
            );

            let payload = json!({
                "cached": true,
                "scanned_at_epoch_ms": ts,
                "root_path": arena.root_path.to_string_lossy(),
                "total_files": arena.nodes[0].file_count,
                "total_nodes": arena.nodes.len(),
                "total_disk_bytes": arena.nodes[0].disk_size,
                "total_logical_bytes": arena.nodes[0].logical_size,
                "backend_used": arena.backend_used,
                "warnings_count": arena.warnings.len()
            });

            Ok((summary_text, payload))
        } else {
            let summary_text = "No directory is currently scanned in memory cache.".to_owned();
            let payload = json!({
                "cached": false
            });
            Ok((summary_text, payload))
        }
    }

    fn tool_get_directory_tree(&self, args: &Value) -> Result<(String, Value), String> {
        let path = args.get("path").and_then(Value::as_str);
        let max_depth = args
            .get("max_depth")
            .and_then(Value::as_u64)
            .map_or(3, |d| d as usize)
            .clamp(1, 6);
        let min_percent = args
            .get("min_percent")
            .and_then(Value::as_f64)
            .unwrap_or(1.0)
            .clamp(0.0, 100.0);
        let max_children = args
            .get("max_children")
            .and_then(Value::as_u64)
            .map_or(10, |c| c as usize)
            .clamp(1, 50);
        let metric = parse_metric(args.get("metric").and_then(Value::as_str))?;

        let root_id = self.resolve_arena_root(path)?;
        let guard = self.arena.read();
        let arena = guard.as_ref().ok_or("No scanned directory in cache")?;

        let total_size = arena.nodes[root_id as usize].size(metric);
        let min_bytes = ((total_size as f64) * (min_percent / 100.0)) as u64;
        let tree = build_tree_node(
            arena,
            root_id,
            metric,
            total_size,
            min_bytes,
            0,
            max_depth,
            max_children,
        );

        let root_path = if root_id == 0 {
            arena.root_path.to_string_lossy().into_owned()
        } else {
            arena.full_path(root_id).to_string_lossy().into_owned()
        };

        let summary_text = format!(
            "Directory tree for '{}' (total: {}, max_depth: {}, min_percent: {:.1}%)",
            root_path,
            format_bytes(total_size),
            max_depth,
            min_percent
        );

        let payload = json!({
            "root_path": root_path,
            "total_bytes": total_size,
            "max_depth": max_depth,
            "min_percent": min_percent,
            "tree": tree
        });

        Ok((summary_text, payload))
    }

    fn tool_get_path_details(&self, args: &Value) -> Result<(String, Value), String> {
        let path_str = args
            .get("path")
            .and_then(Value::as_str)
            .ok_or("Missing required argument: 'path'")?;
        let metric = parse_metric(args.get("metric").and_then(Value::as_str))?;
        let target = self.policy.check_path_allowed(Path::new(path_str))?;

        let guard = self.arena.read();
        let arena = guard
            .as_ref()
            .ok_or("No scanned directory in cache. Call scan_directory first.")?;

        let node_id = if paths_match(&arena.root_path, &target) {
            0
        } else if let Some(id) = arena.find_node_by_path(&target) {
            id
        } else if let Ok(canon) = target.canonicalize() {
            if let Ok(canon_root) = arena.root_path.canonicalize()
                && canon == canon_root
            {
                0
            } else {
                arena
                    .find_node_by_path(&canon)
                    .ok_or_else(|| format!("Path not found in cached scan: {}", target.display()))?
            }
        } else {
            return Err(format!(
                "Path not found in cached scan: {}",
                target.display()
            ));
        };

        let node = &arena.nodes[node_id as usize];
        let full_path = arena.full_path(node_id).to_string_lossy().into_owned();
        let name = arena.node_name(node_id).to_owned();
        let ext = arena.node_ext(node_id).to_owned();
        let bloat_reason = if node.flags.contains(NodeFlags::BLOAT_DIR) {
            bloat_dir_reason(&name).map(str::to_owned)
        } else {
            None
        };
        let breadcrumbs: Vec<String> = arena
            .breadcrumbs(node_id)
            .into_iter()
            .map(|(_, label)| label)
            .collect();

        let root_size = arena.nodes[0].size(metric).max(1);
        let percent_of_root = (node.size(metric) as f64 / root_size as f64) * 100.0;

        let summary_text = format!(
            "Path: '{}' ({:?}, {} disk / {} logical, {:.1}% of root, {} files)",
            full_path,
            node.kind,
            format_bytes(node.disk_size),
            format_bytes(node.logical_size),
            percent_of_root,
            node.file_count
        );

        let payload = json!({
            "node_id": node_id,
            "name": name,
            "path": full_path,
            "kind": node.kind,
            "category": node.category,
            "ext": if ext.is_empty() { Value::Null } else { Value::String(ext) },
            "disk_size": node.disk_size,
            "logical_size": node.logical_size,
            "percent_of_root": percent_of_root,
            "file_count": node.file_count,
            "direct_children_count": node.children.len(),
            "modified_ts": node.modified_ts,
            "is_bloat_dir": node.flags.contains(NodeFlags::BLOAT_DIR),
            "bloat_reason": bloat_reason,
            "is_cloud_dataless": node.flags.contains(NodeFlags::CLOUD_DATALESS),
            "is_hardlink_dup": node.flags.contains(NodeFlags::HARDLINK_DUP),
            "is_hidden": node.flags.contains(NodeFlags::HIDDEN),
            "has_permission_err": node.flags.contains(NodeFlags::PERMISSION_ERR),
            "breadcrumbs": breadcrumbs
        });

        Ok((summary_text, payload))
    }

    fn tool_get_scan_warnings(&self, args: &Value) -> Result<(String, Value), String> {
        let offset = args
            .get("offset")
            .and_then(Value::as_u64)
            .map_or(0, |o| o as usize);
        let limit = args
            .get("limit")
            .and_then(Value::as_u64)
            .map_or(100, |l| l as usize)
            .clamp(1, 500);

        let guard = self.arena.read();
        let arena = guard
            .as_ref()
            .ok_or("No scanned directory in cache. Call scan_directory first.")?;

        let total = arena.warnings.len();
        let items: Vec<_> = arena
            .warnings
            .iter()
            .skip(offset)
            .take(limit)
            .cloned()
            .collect();

        let summary_text = if total == 0 {
            "No scan warnings recorded; all scanned paths were readable.".to_owned()
        } else {
            format!(
                "Scan recorded {total} warning(s) (showing {}..{}).",
                offset + 1,
                (offset + items.len()).min(total)
            )
        };

        let payload = json!({
            "total": total,
            "offset": offset,
            "limit": limit,
            "warnings": items
        });

        Ok((summary_text, payload))
    }

    fn tool_clear_cache(&self) -> Result<(String, Value), String> {
        let had_cache = self.arena.write().take().is_some();
        *self.cached_timestamp_ms.write() = 0;

        let summary_text = if had_cache {
            "Cleared cached scan arena from memory.".to_owned()
        } else {
            "Cache was already empty.".to_owned()
        };

        let payload = json!({
            "cleared": had_cache
        });

        Ok((summary_text, payload))
    }

    fn tool_find_duplicate_files(&self, args: &Value) -> Result<(String, Value), String> {
        let path = args.get("path").and_then(Value::as_str);
        let min_size = args
            .get("min_size")
            .and_then(Value::as_u64)
            .unwrap_or(1_048_576);
        let limit = args
            .get("limit")
            .and_then(Value::as_u64)
            .map_or(50, |l| l as usize)
            .clamp(1, 500);

        let root_id = self.resolve_arena_root(path)?;
        let guard = self.arena.read();
        let arena = guard.as_ref().ok_or("No scanned directory in cache")?;

        let report = cleanup::find_duplicate_files(arena, root_id, min_size, limit);
        let summary_text = format!(
            "Found {} duplicate group(s) ({} files) wasting {} (min_size: {})",
            report.total_groups,
            report.total_duplicate_files,
            format_bytes(report.total_wasted_bytes),
            format_bytes(min_size)
        );
        let payload = serde_json::to_value(&report).map_err(|e| e.to_string())?;
        Ok((summary_text, payload))
    }

    fn tool_get_dev_caches_summary(&self) -> Result<(String, Value), String> {
        let report = cleanup::scan_dev_caches();
        let summary_text = format!(
            "Found {} global developer/AI cache(s) totaling {}",
            report.caches.len(),
            format_bytes(report.total_bytes)
        );
        let payload = serde_json::to_value(&report).map_err(|e| e.to_string())?;
        Ok((summary_text, payload))
    }

    fn tool_find_stale_projects(&self, args: &Value) -> Result<(String, Value), String> {
        let path = args.get("path").and_then(Value::as_str);
        let min_age_days = args
            .get("min_age_days")
            .and_then(Value::as_u64)
            .unwrap_or(60);
        let limit = args
            .get("limit")
            .and_then(Value::as_u64)
            .map_or(50, |l| l as usize)
            .clamp(1, 500);
        let metric = parse_metric(args.get("metric").and_then(Value::as_str))?;

        let root_id = self.resolve_arena_root(path)?;
        let guard = self.arena.read();
        let arena = guard.as_ref().ok_or("No scanned directory in cache")?;

        let stale = cleanup::find_stale_projects(arena, root_id, min_age_days, metric, limit);
        let total_bytes: u64 = stale
            .iter()
            .map(|s| match metric {
                SizeMetric::Disk => s.disk_size,
                SizeMetric::Logical => s.logical_size,
            })
            .sum();

        let summary_text = format!(
            "Found {} stale project bloat dir(s) untouched for >= {} days totaling {}",
            stale.len(),
            min_age_days,
            format_bytes(total_bytes)
        );
        let payload = json!({
            "min_age_days": min_age_days,
            "total_reclaimable_bytes": total_bytes,
            "projects": stale
        });
        Ok((summary_text, payload))
    }

    fn tool_find_cloud_placeholders(&self, args: &Value) -> Result<(String, Value), String> {
        let path = args.get("path").and_then(Value::as_str);
        let limit = args
            .get("limit")
            .and_then(Value::as_u64)
            .map_or(50, |l| l as usize)
            .clamp(1, 500);

        let root_id = self.resolve_arena_root(path)?;
        let guard = self.arena.read();
        let arena = guard.as_ref().ok_or("No scanned directory in cache")?;

        let items = cleanup::find_cloud_placeholders(arena, root_id, limit);
        let total_logical: u64 = items.iter().map(|i| i.logical_size).sum();

        let summary_text = format!(
            "Found {} cloud-only placeholder file(s) totaling {} logical (0 local disk bytes)",
            items.len(),
            format_bytes(total_logical)
        );
        let payload = json!({
            "total_placeholders": items.len(),
            "total_logical_bytes": total_logical,
            "items": items
        });
        Ok((summary_text, payload))
    }

    fn tool_save_snapshot(&self, args: &Value) -> Result<(String, Value), String> {
        let path = args.get("path").and_then(Value::as_str);
        let label = args.get("label").and_then(Value::as_str).map(str::to_owned);
        let max_depth = args
            .get("max_depth")
            .and_then(Value::as_u64)
            .map_or(4, |d| d as usize);
        let min_bytes = args
            .get("min_bytes")
            .and_then(Value::as_u64)
            .unwrap_or(1_048_576);

        let root_id = self.resolve_arena_root(path)?;
        let guard = self.arena.read();
        let arena = guard.as_ref().ok_or("No scanned directory in cache")?;

        let snap = snapshot::build_snapshot(arena, root_id, label, max_depth, min_bytes);
        let dir = snapshot::default_snapshots_dir();
        let saved_path = snapshot::save_snapshot_to_dir(&dir, &snap)?;

        let summary_text = format!(
            "Saved snapshot '{}' for '{}' ({} disk, {} dirs recorded)",
            snap.id,
            snap.root_path,
            format_bytes(snap.total_disk_bytes),
            snap.entries.len()
        );
        let payload = json!({
            "id": snap.id,
            "label": snap.label,
            "root_path": snap.root_path,
            "created_at_epoch_ms": snap.created_at_epoch_ms,
            "total_disk_bytes": snap.total_disk_bytes,
            "total_logical_bytes": snap.total_logical_bytes,
            "total_files": snap.total_files,
            "entries_count": snap.entries.len(),
            "snapshot_file": saved_path.to_string_lossy()
        });
        Ok((summary_text, payload))
    }

    fn tool_list_snapshots(&self, args: &Value) -> Result<(String, Value), String> {
        let root_filter = args
            .get("root_path")
            .and_then(Value::as_str)
            .map(|p| expand_path(Path::new(p)).to_string_lossy().into_owned());
        let dir = snapshot::default_snapshots_dir();
        let snapshots = snapshot::list_snapshots_in_dir(&dir, root_filter.as_deref())?;

        let summary_text = format!("Found {} saved snapshot(s).", snapshots.len());
        let payload = json!({
            "total": snapshots.len(),
            "snapshots": snapshots
        });
        Ok((summary_text, payload))
    }

    fn tool_diff_snapshots(&self, args: &Value) -> Result<(String, Value), String> {
        let from_id = args
            .get("from_snapshot_id")
            .and_then(Value::as_str)
            .ok_or("Missing required argument: 'from_snapshot_id'")?;
        let to_id = args.get("to_snapshot_id").and_then(Value::as_str);
        let limit = args
            .get("limit")
            .and_then(Value::as_u64)
            .map_or(25, |l| l as usize)
            .clamp(1, 200);

        let dir = snapshot::default_snapshots_dir();
        let old_snap = snapshot::load_snapshot_from_dir(&dir, from_id)?;
        let new_snap = if let Some(tid) = to_id {
            snapshot::load_snapshot_from_dir(&dir, tid)?
        } else {
            let guard = self.arena.read();
            let arena = guard.as_ref().ok_or(
                "No live scan in cache. Pass 'to_snapshot_id' or run scan_directory first.",
            )?;
            snapshot::build_snapshot(
                arena,
                0,
                Some("live-scan".to_owned()),
                old_snap.max_depth,
                0,
            )
        };

        let diff = snapshot::diff_snapshots(&old_snap, &new_snap, limit);
        let sign = if diff.delta_disk_bytes >= 0 { "+" } else { "-" };
        let summary_text = format!(
            "Diff '{}' -> '{}': {}{} disk ({} grown, {} shrunk, {} added, {} removed)",
            diff.from_id,
            diff.to_id,
            sign,
            format_bytes(diff.delta_disk_bytes.unsigned_abs()),
            diff.top_grown.len(),
            diff.top_shrunk.len(),
            diff.newly_added.len(),
            diff.removed.len()
        );
        let payload = serde_json::to_value(&diff).map_err(|e| e.to_string())?;
        Ok((summary_text, payload))
    }

    fn tool_archive_path(&self, args: &Value) -> Result<(String, Value), String> {
        self.policy.check_write_allowed()?;

        let path_str = args
            .get("path")
            .and_then(Value::as_str)
            .ok_or("Missing required argument: 'path'")?;
        let source = self.policy.check_path_allowed(Path::new(path_str))?;
        let output = match args.get("output_path").and_then(Value::as_str) {
            Some(out_str) => Some(self.policy.check_path_allowed(Path::new(out_str))?),
            None => None,
        };
        let trash_original = args
            .get("trash_original")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let dry_run = args
            .get("dry_run")
            .and_then(Value::as_bool)
            .unwrap_or(false);

        if ops::is_protected_path(&source) {
            return Err(format!(
                "Refusing to archive protected system path: {}",
                source.display()
            ));
        }

        if dry_run {
            let summary_text = format!(
                "[DRY RUN] Would archive '{}' to .tar.gz (trash_original={trash_original})",
                source.display()
            );
            let payload = json!({
                "dry_run": true,
                "source_path": source.to_string_lossy(),
                "output_path": output.as_ref().map(|p| p.to_string_lossy().into_owned()),
                "trash_original": trash_original
            });
            return Ok((summary_text, payload));
        }

        let res = archive::archive_path(&source, output.as_deref(), trash_original)?;
        if res.trashed_original
            && let Some(ref mut arena) = *self.arena.write()
            && let Some(id) = arena.find_node_by_path(&source)
        {
            arena.mark_deleted(id);
        }

        let summary_text = format!(
            "Archived '{}' -> '{}' ({} -> {}, ratio {:.1}%, trashed_original={})",
            res.source_path,
            res.archive_path,
            format_bytes(res.original_bytes),
            format_bytes(res.archived_bytes),
            res.compression_ratio * 100.0,
            res.trashed_original
        );
        let payload = serde_json::to_value(&res).map_err(|e| e.to_string())?;
        Ok((summary_text, payload))
    }

    fn tool_render_treemap_svg(&self, args: &Value) -> Result<(String, Value), String> {
        let path = args.get("path").and_then(Value::as_str);
        let width = args.get("width").and_then(Value::as_f64).unwrap_or(1000.0) as f32;
        let height = args.get("height").and_then(Value::as_f64).unwrap_or(600.0) as f32;
        let max_depth = args
            .get("max_depth")
            .and_then(Value::as_u64)
            .map_or(3, |d| d as u8);
        let metric = parse_metric(args.get("metric").and_then(Value::as_str))?;

        let root_id = self.resolve_arena_root(path)?;
        let guard = self.arena.read();
        let arena = guard.as_ref().ok_or("No scanned directory in cache")?;

        let svg = treemap::render_treemap_svg(arena, root_id, width, height, metric, max_depth);
        let summary_text = format!(
            "Rendered SVG treemap ({:.0}x{:.0}, {} bytes) for '{}'",
            width,
            height,
            svg.len(),
            arena.full_path(root_id).display()
        );
        let payload = json!({
            "width": width,
            "height": height,
            "svg_bytes": svg.len(),
            "svg": svg
        });
        Ok((summary_text, payload))
    }

    fn tool_generate_cleanup_plan(&self, args: &Value) -> Result<(String, Value), String> {
        let path = args.get("path").and_then(Value::as_str);
        let metric = parse_metric(args.get("metric").and_then(Value::as_str))?;
        let defaults = CleanupPlanOptions::default();
        let opts = CleanupPlanOptions {
            stale_project_days: args
                .get("stale_project_days")
                .and_then(Value::as_u64)
                .unwrap_or(defaults.stale_project_days),
            min_duplicate_bytes: args
                .get("min_duplicate_bytes")
                .and_then(Value::as_u64)
                .unwrap_or(defaults.min_duplicate_bytes),
            old_installer_days: args
                .get("old_installer_days")
                .and_then(Value::as_u64)
                .unwrap_or(defaults.old_installer_days),
            old_large_file_days: args
                .get("old_large_file_days")
                .and_then(Value::as_u64)
                .unwrap_or(defaults.old_large_file_days),
            old_large_file_min_bytes: defaults.old_large_file_min_bytes,
            limit: args
                .get("limit")
                .and_then(Value::as_u64)
                .map_or(defaults.limit, |l| l as usize)
                .clamp(1, 500),
            metric,
        };

        let root_id = self.resolve_arena_root(path)?;
        let guard = self.arena.read();
        let arena = guard.as_ref().ok_or("No scanned directory in cache")?;

        let plan = planner::build_cleanup_plan(arena, root_id, opts);
        let summary_text = format!(
            "Cleanup plan: {} recommendation(s) totaling {} reclaimable (Safe: {}, Review: {}, Caution: {})",
            plan.total_items,
            format_bytes(plan.total_reclaimable_bytes),
            format_bytes(plan.safe_bytes),
            format_bytes(plan.review_bytes),
            format_bytes(plan.caution_bytes)
        );
        let payload = serde_json::to_value(&plan).map_err(|e| e.to_string())?;
        Ok((summary_text, payload))
    }

    fn tool_find_largest_dirs(&self, args: &Value) -> Result<(String, Value), String> {
        let path = args.get("path").and_then(Value::as_str);
        let sort_by_files = args
            .get("sort_by_files")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let limit = args
            .get("limit")
            .and_then(Value::as_u64)
            .map_or(30, |l| l as usize)
            .clamp(1, 500);
        let metric = parse_metric(args.get("metric").and_then(Value::as_str))?;

        let root_id = self.resolve_arena_root(path)?;
        let guard = self.arena.read();
        let arena = guard.as_ref().ok_or("No scanned directory in cache")?;

        let dirs = hygiene::find_largest_dirs(arena, root_id, metric, sort_by_files, limit);
        let summary_text = format!(
            "Found {} heaviest direct-content directories (sorted by {})",
            dirs.len(),
            if sort_by_files { "file count" } else { "size" }
        );
        let payload = json!({
            "sort_by_files": sort_by_files,
            "dirs": dirs
        });
        Ok((summary_text, payload))
    }

    fn tool_find_empty_dirs(&self, args: &Value) -> Result<(String, Value), String> {
        let path = args.get("path").and_then(Value::as_str);
        let limit = args
            .get("limit")
            .and_then(Value::as_u64)
            .map_or(100, |l| l as usize)
            .clamp(1, 500);

        let root_id = self.resolve_arena_root(path)?;
        let guard = self.arena.read();
        let arena = guard.as_ref().ok_or("No scanned directory in cache")?;

        let dirs = hygiene::find_empty_dirs(arena, root_id, limit);
        let summary_text = format!("Found {} empty directory(ies).", dirs.len());
        let payload = json!({
            "total": dirs.len(),
            "dirs": dirs
        });
        Ok((summary_text, payload))
    }

    fn tool_find_broken_symlinks(&self, args: &Value) -> Result<(String, Value), String> {
        let path = args.get("path").and_then(Value::as_str);
        let limit = args
            .get("limit")
            .and_then(Value::as_u64)
            .map_or(100, |l| l as usize)
            .clamp(1, 500);

        let root_id = self.resolve_arena_root(path)?;
        let guard = self.arena.read();
        let arena = guard.as_ref().ok_or("No scanned directory in cache")?;

        let links = hygiene::find_broken_symlinks(arena, root_id, limit);
        let summary_text = format!("Found {} broken symlink(s).", links.len());
        let payload = json!({
            "total": links.len(),
            "links": links
        });
        Ok((summary_text, payload))
    }

    fn tool_get_storage_health_score(&self, args: &Value) -> Result<(String, Value), String> {
        let path = args.get("path").and_then(Value::as_str);
        let metric = parse_metric(args.get("metric").and_then(Value::as_str))?;

        let root_id = self.resolve_arena_root(path)?;
        let guard = self.arena.read();
        let arena = guard.as_ref().ok_or("No scanned directory in cache")?;

        let health = report::compute_storage_health(arena, root_id, metric);
        let summary_text = format!(
            "Storage Health Score for '{}': {}/100 (Grade {}) — {} bloat ({:.1}%)",
            health.root_path,
            health.score,
            health.grade,
            format_bytes(health.bloat_bytes),
            health.bloat_percent
        );
        let payload = serde_json::to_value(&health).map_err(|e| e.to_string())?;
        Ok((summary_text, payload))
    }

    fn tool_export_html_report(&self, args: &Value) -> Result<(String, Value), String> {
        self.policy.check_write_allowed()?;

        let out_str = args
            .get("output_path")
            .and_then(Value::as_str)
            .ok_or("Missing required argument: 'output_path'")?;
        let out_path = self.policy.check_path_allowed(Path::new(out_str))?;
        let path = args.get("path").and_then(Value::as_str);
        let metric = parse_metric(args.get("metric").and_then(Value::as_str))?;

        let root_id = self.resolve_arena_root(path)?;
        let guard = self.arena.read();
        let arena = guard.as_ref().ok_or("No scanned directory in cache")?;

        let html = report::render_html_report(arena, root_id, metric);
        if let Some(parent) = out_path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("Failed creating output directory: {e}"))?;
        }
        std::fs::write(&out_path, &html)
            .map_err(|e| format!("Failed writing HTML report {}: {e}", out_path.display()))?;

        let summary_text = format!(
            "Exported standalone HTML storage report ({}) to '{}'",
            format_bytes(html.len() as u64),
            out_path.display()
        );
        let payload = json!({
            "output_path": out_path.to_string_lossy(),
            "report_bytes": html.len()
        });
        Ok((summary_text, payload))
    }

    fn tool_get_storage_analytics(&self, args: &Value) -> Result<(String, Value), String> {
        let path = args.get("path").and_then(Value::as_str);
        let metric = parse_metric(args.get("metric").and_then(Value::as_str))?;
        let top_ext = args
            .get("top_extensions")
            .and_then(Value::as_u64)
            .map_or(20, |v| v as usize)
            .clamp(1, 100);

        let root_id = self.resolve_arena_root(path)?;
        let guard = self.arena.read();
        let arena = guard.as_ref().ok_or("No scanned directory in cache")?;

        let stats = analytics::compute_storage_analytics(arena, root_id, metric, top_ext);
        let top_ext_label = stats
            .top_extensions
            .first()
            .map_or("none", |e| e.extension.as_str());
        let summary_text = format!(
            "Storage analytics for '{}': {} files across {} dirs ({} disk / {} logical, {} slack [{:.1}%]), top ext: {}",
            stats.root_path,
            stats.total_files,
            stats.total_dirs,
            format_bytes(stats.total_disk_bytes),
            format_bytes(stats.total_logical_bytes),
            format_bytes(stats.total_slack_bytes),
            stats.slack_percent,
            top_ext_label
        );
        let payload = serde_json::to_value(&stats).map_err(|e| e.to_string())?;
        Ok((summary_text, payload))
    }

    fn tool_check_storage_budget(&self, args: &Value) -> Result<(String, Value), String> {
        let path = args.get("path").and_then(Value::as_str);
        let metric = parse_metric(args.get("metric").and_then(Value::as_str))?;

        let mut rules = if let Some(cfg) = args.get("config_path").and_then(Value::as_str) {
            let cfg_path = self.policy.check_path_allowed(Path::new(cfg))?;
            budget::load_budget_file(&cfg_path)?
        } else {
            BudgetRules::default()
        };

        if let Some(s) = args.get("max_total").and_then(Value::as_str) {
            rules.max_total_bytes = Some(budget::parse_human_size(s)?);
        }
        if let Some(s) = args.get("max_bloat").and_then(Value::as_str) {
            rules.max_bloat_bytes = Some(budget::parse_human_size(s)?);
        }
        if let Some(v) = args.get("max_bloat_ratio_percent").and_then(Value::as_f64) {
            rules.max_bloat_ratio_percent = Some(v);
        }
        if let Some(s) = args.get("max_single_file").and_then(Value::as_str) {
            rules.max_single_file_bytes = Some(budget::parse_human_size(s)?);
        }
        if let Some(v) = args.get("min_health_score").and_then(Value::as_u64) {
            rules.min_health_score = Some(v.min(100) as u8);
        }
        if let Some(v) = args.get("min_free_percent").and_then(Value::as_f64) {
            rules.min_volume_free_percent = Some(v);
        }

        let root_id = self.resolve_arena_root(path)?;
        let guard = self.arena.read();
        let arena = guard.as_ref().ok_or("No scanned directory in cache")?;

        let result = budget::evaluate_budget(arena, root_id, metric, &rules);
        let summary_text = if result.passed {
            format!(
                "Storage budget PASSED for '{}' ({} rule(s) checked, health {}/100)",
                result.root_path, result.rules_checked, result.health_score
            )
        } else {
            format!(
                "Storage budget FAILED for '{}' ({} violation(s) across {} rule(s))",
                result.root_path,
                result.violations.len(),
                result.rules_checked
            )
        };
        let payload = serde_json::to_value(&result).map_err(|e| e.to_string())?;
        Ok((summary_text, payload))
    }

    fn tool_export_csv_report(&self, args: &Value) -> Result<(String, Value), String> {
        self.policy.check_write_allowed()?;

        let out_str = args
            .get("output_path")
            .and_then(Value::as_str)
            .ok_or("Missing required argument: 'output_path'")?;
        let out_path = self.policy.check_path_allowed(Path::new(out_str))?;
        let path = args.get("path").and_then(Value::as_str);
        let metric = parse_metric(args.get("metric").and_then(Value::as_str))?;
        let limit = args
            .get("limit")
            .and_then(Value::as_u64)
            .map_or(500, |v| v as usize)
            .clamp(1, 50_000);

        let root_id = self.resolve_arena_root(path)?;
        let guard = self.arena.read();
        let arena = guard.as_ref().ok_or("No scanned directory in cache")?;

        let csv = report::render_csv_report(arena, root_id, metric, limit);
        if let Some(parent) = out_path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("Failed creating output directory: {e}"))?;
        }
        std::fs::write(&out_path, &csv)
            .map_err(|e| format!("Failed writing CSV report {}: {e}", out_path.display()))?;

        let summary_text = format!(
            "Exported CSV storage report ({}) to '{}'",
            format_bytes(csv.len() as u64),
            out_path.display()
        );
        let payload = json!({
            "output_path": out_path.to_string_lossy(),
            "report_bytes": csv.len()
        });
        Ok((summary_text, payload))
    }

    fn tool_trash_paths(&self, args: &Value) -> Result<(String, Value), String> {
        self.policy.check_write_allowed()?;

        let raw_paths = args
            .get("paths")
            .and_then(Value::as_array)
            .ok_or("Missing required array argument: 'paths'")?;
        let dry_run = args
            .get("dry_run")
            .and_then(Value::as_bool)
            .unwrap_or(false);

        let mut paths = Vec::with_capacity(raw_paths.len());
        for val in raw_paths {
            let s = val
                .as_str()
                .ok_or("All entries in 'paths' must be strings")?;
            let checked_path = self.policy.check_path_allowed(Path::new(s))?;
            paths.push(checked_path);
        }
        if paths.is_empty() {
            return Err("'paths' must not be empty".to_owned());
        }

        // Verify protected path guard
        for p in &paths {
            if ops::is_protected_path(p) {
                return Err(format!(
                    "Refusing to delete protected system path: {}",
                    p.display()
                ));
            }
        }

        let mut estimated_disk = 0u64;
        let mut estimated_logical = 0u64;

        if dry_run {
            let guard = self.arena.read();
            for p in &paths {
                if let Some(ref arena) = *guard
                    && let Some(id) = arena.find_node_by_path(p)
                {
                    estimated_disk =
                        estimated_disk.saturating_add(arena.nodes[id as usize].disk_size);
                    estimated_logical =
                        estimated_logical.saturating_add(arena.nodes[id as usize].logical_size);
                    continue;
                }
                if let Ok(meta) = p.metadata() {
                    estimated_disk = estimated_disk.saturating_add(meta.len());
                    estimated_logical = estimated_logical.saturating_add(meta.len());
                }
            }

            let summary_text = format!(
                "[DRY RUN] Would move {} item(s) to Trash, reclaiming approximately {} disk / {} logical",
                paths.len(),
                format_bytes(estimated_disk),
                format_bytes(estimated_logical)
            );

            let payload = json!({
                "dry_run": true,
                "paths_count": paths.len(),
                "estimated_reclaimed_disk_bytes": estimated_disk,
                "estimated_reclaimed_logical_bytes": estimated_logical,
                "paths": paths.iter().map(|p| p.to_string_lossy().into_owned()).collect::<Vec<_>>()
            });

            return Ok((summary_text, payload));
        }

        ops::trash_paths(&paths)?;

        let mut reclaimed_disk = 0u64;
        let mut reclaimed_logical = 0u64;
        if let Some(ref mut arena) = *self.arena.write() {
            for p in &paths {
                if let Some(id) = arena.find_node_by_path(p) {
                    let (d, l, _) = arena.mark_deleted(id);
                    reclaimed_disk = reclaimed_disk.saturating_add(d);
                    reclaimed_logical = reclaimed_logical.saturating_add(l);
                }
            }
        }

        let summary_text = format!(
            "Safely moved {} item(s) to OS Trash, reclaimed {} disk / {} logical",
            paths.len(),
            format_bytes(reclaimed_disk),
            format_bytes(reclaimed_logical)
        );

        let payload = json!({
            "dry_run": false,
            "trashed_count": paths.len(),
            "reclaimed_disk_bytes": reclaimed_disk,
            "reclaimed_logical_bytes": reclaimed_logical,
            "paths": paths.iter().map(|p| p.to_string_lossy().into_owned()).collect::<Vec<_>>()
        });

        Ok((summary_text, payload))
    }

    fn tool_reveal(&self, args: &Value) -> Result<(String, Value), String> {
        self.policy.check_write_allowed()?;

        let path_str = args
            .get("path")
            .and_then(Value::as_str)
            .ok_or("Missing required argument: 'path'")?;
        let path = self.policy.check_path_allowed(Path::new(path_str))?;
        ops::reveal_in_file_manager(&path)?;

        let summary_text = format!("Revealed in file manager: {}", path.display());
        let payload = json!({ "revealed": path.to_string_lossy() });
        Ok((summary_text, payload))
    }
}

pub fn expand_path(p: &Path) -> PathBuf {
    let s = p.to_string_lossy();
    if (s == "~" || s.starts_with("~/") || s.starts_with("~\\"))
        && let Some(home) = home_dir()
    {
        if s == "~" {
            return home;
        }
        return home.join(&s[2..]);
    }
    p.to_path_buf()
}

fn home_dir() -> Option<PathBuf> {
    std::env::var("HOME")
        .ok()
        .or_else(|| std::env::var("USERPROFILE").ok())
        .map(PathBuf::from)
}

fn paths_match(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    let sa = a.to_string_lossy();
    let sb = b.to_string_lossy();
    sa.trim_end_matches(['/', '\\']) == sb.trim_end_matches(['/', '\\'])
}

fn parse_metric(raw: Option<&str>) -> Result<SizeMetric, String> {
    match raw.map(str::trim).map(str::to_ascii_lowercase).as_deref() {
        None | Some("disk") => Ok(SizeMetric::Disk),
        Some("logical") => Ok(SizeMetric::Logical),
        Some(other) => Err(format!(
            "Invalid metric '{other}'; expected disk or logical"
        )),
    }
}

fn parse_category(raw: Option<&str>) -> Result<Option<FileCategory>, String> {
    let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    FileCategory::from_key(s)
        .map(Some)
        .ok_or_else(|| format!("Unknown file category: '{s}'"))
}

pub fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut val = bytes as f64;
    let mut unit = 0usize;
    while val >= 1024.0 && unit + 1 < UNITS.len() {
        val /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{val:.1} {}", UNITS[unit])
    }
}

#[allow(clippy::too_many_arguments)]
fn build_tree_node(
    arena: &FileArena,
    node_id: NodeId,
    metric: SizeMetric,
    root_total: u64,
    min_bytes: u64,
    depth: usize,
    max_depth: usize,
    max_children: usize,
) -> Value {
    let node = &arena.nodes[node_id as usize];
    let size = node.size(metric);
    let percent = if root_total == 0 {
        0.0
    } else {
        (size as f64 / root_total as f64) * 100.0
    };

    let mut obj = json!({
        "name": arena.node_name(node_id),
        "path": arena.full_path(node_id).to_string_lossy(),
        "kind": node.kind,
        "size_bytes": size,
        "size_human": format_bytes(size),
        "percent": (percent * 10.0).round() / 10.0,
        "file_count": node.file_count,
        "is_bloat_dir": node.flags.contains(NodeFlags::BLOAT_DIR),
    });

    if node.is_dir() && depth < max_depth && !node.children.is_empty() {
        let mut child_ids: Vec<NodeId> = node
            .children
            .iter()
            .copied()
            .filter(|&cid| {
                let c = &arena.nodes[cid as usize];
                !c.is_deleted() && c.size(metric) >= min_bytes
            })
            .collect();

        child_ids.sort_unstable_by(|&a, &b| {
            arena.nodes[b as usize]
                .size(metric)
                .cmp(&arena.nodes[a as usize].size(metric))
        });

        let omitted = child_ids.len().saturating_sub(max_children);
        child_ids.truncate(max_children);

        let children: Vec<Value> = child_ids
            .into_iter()
            .map(|cid| {
                build_tree_node(
                    arena,
                    cid,
                    metric,
                    root_total,
                    min_bytes,
                    depth + 1,
                    max_depth,
                    max_children,
                )
            })
            .collect();

        if let Some(map) = obj.as_object_mut() {
            map.insert("children".to_owned(), Value::Array(children));
            if omitted > 0 {
                map.insert("omitted_children".to_owned(), json!(omitted));
            }
        }
    }

    obj
}
