use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub const PROTOCOL_VERSIONS: &[&str] = &["2025-06-18", "2025-03-26", "2024-11-05"];
pub const DEFAULT_PROTOCOL_VERSION: &str = "2024-11-05";

#[derive(Debug, Clone, Deserialize)]
pub struct JsonRpcRequest {
    #[allow(dead_code)]
    pub jsonrpc: Option<String>,
    #[serde(default)]
    pub id: Option<Value>,
    pub method: String,
    #[serde(default)]
    pub params: Option<Value>,
}

#[derive(Debug, Clone, Serialize)]
pub struct JsonRpcResponse {
    pub jsonrpc: &'static str,
    pub id: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<JsonRpcError>,
}

#[derive(Debug, Clone, Serialize)]
pub struct JsonRpcError {
    pub code: i32,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

impl JsonRpcResponse {
    #[must_use]
    pub fn ok(id: Value, result: Value) -> Self {
        Self {
            jsonrpc: "2.0",
            id,
            result: Some(result),
            error: None,
        }
    }

    #[must_use]
    pub fn err(id: Value, code: i32, message: impl Into<String>) -> Self {
        Self {
            jsonrpc: "2.0",
            id,
            result: None,
            error: Some(JsonRpcError {
                code,
                message: message.into(),
                data: None,
            }),
        }
    }
}

/// Negotiates protocol version against supported versions.
#[must_use]
pub fn negotiate_protocol_version(requested: Option<&str>) -> &'static str {
    if let Some(req) = requested {
        for &v in PROTOCOL_VERSIONS {
            if req == v {
                return v;
            }
        }
    }
    DEFAULT_PROTOCOL_VERSION
}

/// Returns definitions for all supported MCP tools including tool annotations.
#[must_use]
pub fn tool_definitions() -> Value {
    json!([
        {
            "name": "scan_directory",
            "description": "Scan a directory in parallel across all CPU cores, caching the index in memory for instant follow-up queries and returning storage totals plus top entries.",
            "annotations": {
                "readOnlyHint": true,
                "destructiveHint": false,
                "openWorldHint": false
            },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Directory path to scan (supports ~/ and environment variables)" },
                    "same_filesystem": { "type": "boolean", "description": "Stay on the same filesystem/mount (default true)" },
                    "skip_hidden": { "type": "boolean", "description": "Skip hidden dotfiles/directories (default false)" },
                    "threads": { "type": "integer", "minimum": 1, "description": "Optional worker thread count (defaults to all CPU cores)" },
                    "exclude": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Optional list of directory/file names or path substrings to exclude from scanning"
                    },
                    "metric": { "type": "string", "enum": ["disk", "logical"], "description": "Size metric (default disk)" }
                },
                "required": ["path"]
            }
        },
        {
            "name": "list_children",
            "description": "List direct children of a directory from the cached scan arena with pagination and sorting, without rescanning disk.",
            "annotations": {
                "readOnlyHint": true,
                "destructiveHint": false,
                "openWorldHint": false
            },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Directory path to list (defaults to cached root if omitted)" },
                    "sort_by": { "type": "string", "enum": ["size", "name", "files"], "description": "Sort order (default size)" },
                    "order": { "type": "string", "enum": ["desc", "asc"], "description": "Sort direction (default desc)" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 500, "description": "Maximum items to return (default 50)" },
                    "offset": { "type": "integer", "minimum": 0, "description": "Pagination offset (default 0)" },
                    "metric": { "type": "string", "enum": ["disk", "logical"] }
                }
            }
        },
        {
            "name": "search_files",
            "description": "Fast multi-core filename and path search over the scanned directory (auto-scans 'path' if no scan is cached).",
            "annotations": {
                "readOnlyHint": true,
                "destructiveHint": false,
                "openWorldHint": false
            },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Case-insensitive filename or path substring" },
                    "path": { "type": "string", "description": "Optional directory path (uses cached scan if omitted)" },
                    "category": { "type": "string", "description": "Optional category filter (video, disk_image, archive, build_artifact, image, audio, application, document, system_cache, other)" },
                    "ext": { "type": "string", "description": "Optional file extension filter (e.g. mp4, zip)" },
                    "min_size": { "type": "integer", "minimum": 0, "description": "Minimum file size in bytes" },
                    "max_size": { "type": "integer", "minimum": 0, "description": "Maximum file size in bytes" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 1000, "description": "Maximum results to return (default 50)" },
                    "metric": { "type": "string", "enum": ["disk", "logical"] }
                },
                "required": ["query"]
            }
        },
        {
            "name": "get_largest_files",
            "description": "Return the largest files sorted descending by size, with optional category, extension, and minimum age filters.",
            "annotations": {
                "readOnlyHint": true,
                "destructiveHint": false,
                "openWorldHint": false
            },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Optional directory path (uses cached scan if omitted)" },
                    "category": { "type": "string" },
                    "ext": { "type": "string" },
                    "min_age_days": { "type": "integer", "minimum": 0, "description": "Only include files not modified in at least N days" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 1000 },
                    "metric": { "type": "string", "enum": ["disk", "logical"] }
                }
            }
        },
        {
            "name": "get_group_summary",
            "description": "Group storage usage by category, extension, size_tier, or age across all CPU cores.",
            "annotations": {
                "readOnlyHint": true,
                "destructiveHint": false,
                "openWorldHint": false
            },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "group_by": { "type": "string", "enum": ["category", "extension", "size_tier", "age"] },
                    "path": { "type": "string", "description": "Optional directory path (uses cached scan if omitted)" },
                    "metric": { "type": "string", "enum": ["disk", "logical"] }
                },
                "required": ["group_by"]
            }
        },
        {
            "name": "get_bloat_dirs",
            "description": "Find regeneratable build, dependency, and cache directories (node_modules, target, DerivedData, .venv, etc.) sorted by size.",
            "annotations": {
                "readOnlyHint": true,
                "destructiveHint": false,
                "openWorldHint": false
            },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Optional directory path (uses cached scan if omitted)" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 1000 },
                    "metric": { "type": "string", "enum": ["disk", "logical"] }
                }
            }
        },
        {
            "name": "list_volumes",
            "description": "List mounted disks/volumes and common user quick targets with storage usage.",
            "annotations": {
                "readOnlyHint": true,
                "destructiveHint": false,
                "openWorldHint": false
            },
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        },
        {
            "name": "get_cache_status",
            "description": "Get status of the currently cached scan in memory (root path, node/file counts, memory usage, timestamp).",
            "annotations": {
                "readOnlyHint": true,
                "destructiveHint": false,
                "openWorldHint": false
            },
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        },
        {
            "name": "get_directory_tree",
            "description": "Return a depth-limited, size-pruned directory tree from the cached scan arena for an instant bird's-eye view of the heaviest branches in one tool call.",
            "annotations": {
                "readOnlyHint": true,
                "destructiveHint": false,
                "openWorldHint": false
            },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Optional directory path (uses cached scan root if omitted)" },
                    "max_depth": { "type": "integer", "minimum": 1, "maximum": 6, "description": "Maximum tree depth to expand (default 3)" },
                    "min_percent": { "type": "number", "minimum": 0.0, "maximum": 100.0, "description": "Skip entries smaller than this percentage of the inspected root (default 1.0)" },
                    "max_children": { "type": "integer", "minimum": 1, "maximum": 50, "description": "Maximum children per directory level (default 10)" },
                    "metric": { "type": "string", "enum": ["disk", "logical"], "description": "Size metric (default disk)" }
                }
            }
        },
        {
            "name": "get_path_details",
            "description": "Inspect detailed metadata for a specific file or folder in the cached scan (disk vs. logical size, file count, category, bloat reason, flags, modified time, and breadcrumbs).",
            "annotations": {
                "readOnlyHint": true,
                "destructiveHint": false,
                "openWorldHint": false
            },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Path to inspect (supports ~/ and relative paths)" },
                    "metric": { "type": "string", "enum": ["disk", "logical"] }
                },
                "required": ["path"]
            }
        },
        {
            "name": "get_scan_warnings",
            "description": "List permission-denied or skipped path warnings recorded during the last scan so you know if storage totals may be incomplete.",
            "annotations": {
                "readOnlyHint": true,
                "destructiveHint": false,
                "openWorldHint": false
            },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "offset": { "type": "integer", "minimum": 0, "description": "Pagination offset (default 0)" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 500, "description": "Maximum warnings to return (default 100)" }
                }
            }
        },
        {
            "name": "clear_cache",
            "description": "Clear the in-memory cached scan arena to release RAM.",
            "annotations": {
                "readOnlyHint": true,
                "destructiveHint": false,
                "openWorldHint": false
            },
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        },
        {
            "name": "find_duplicate_files",
            "description": "Find exact duplicate files using fast parallel size-bucketing and BLAKE3 hashing over the scanned directory, sorted descending by wasted bytes.",
            "annotations": {
                "readOnlyHint": true,
                "destructiveHint": false,
                "openWorldHint": false
            },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Optional directory path (uses cached scan if omitted)" },
                    "min_size": { "type": "integer", "minimum": 1, "description": "Minimum file size in bytes to check for duplicates (default 1048576 = 1 MB)" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 500, "description": "Maximum duplicate groups to return (default 50)" }
                }
            }
        },
        {
            "name": "get_dev_caches_summary",
            "description": "Audit global developer and local AI caches (Xcode DerivedData, CoreSimulator, Docker, Homebrew, Cargo, npm/pnpm, pip/uv, Ollama, HuggingFace) with sizes and cleanup hints.",
            "annotations": {
                "readOnlyHint": true,
                "destructiveHint": false,
                "openWorldHint": false
            },
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        },
        {
            "name": "find_stale_projects",
            "description": "Find regeneratable bloat directories (node_modules, target, .venv, etc.) inside projects with no source file activity for at least N days.",
            "annotations": {
                "readOnlyHint": true,
                "destructiveHint": false,
                "openWorldHint": false
            },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Optional directory path (uses cached scan if omitted)" },
                    "min_age_days": { "type": "integer", "minimum": 1, "description": "Minimum days since last project file modification (default 60)" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 500, "description": "Maximum stale project bloat dirs to return (default 50)" },
                    "metric": { "type": "string", "enum": ["disk", "logical"] }
                }
            }
        },
        {
            "name": "find_cloud_placeholders",
            "description": "List cloud-only placeholder files (iCloud/OneDrive offloaded stubs with 0 local disk bytes) sorted descending by logical size.",
            "annotations": {
                "readOnlyHint": true,
                "destructiveHint": false,
                "openWorldHint": false
            },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Optional directory path (uses cached scan if omitted)" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 500, "description": "Maximum placeholder files to return (default 50)" }
                }
            }
        },
        {
            "name": "save_snapshot",
            "description": "Save a lightweight directory-size snapshot of the cached/scanned directory to disk so future scans can be diffed to see what grew.",
            "annotations": {
                "readOnlyHint": false,
                "destructiveHint": false,
                "openWorldHint": false
            },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Optional directory path (uses cached scan if omitted)" },
                    "label": { "type": "string", "description": "Optional human-readable label (e.g. 'before-cleanup')" },
                    "max_depth": { "type": "integer", "minimum": 1, "maximum": 8, "description": "Directory depth to capture (default 4)" },
                    "min_bytes": { "type": "integer", "minimum": 0, "description": "Minimum directory size in bytes to record (default 1048576 = 1 MB)" }
                }
            }
        },
        {
            "name": "list_snapshots",
            "description": "List saved storage snapshots sorted newest-first, optionally filtered by root path.",
            "annotations": {
                "readOnlyHint": true,
                "destructiveHint": false,
                "openWorldHint": false
            },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "root_path": { "type": "string", "description": "Optional root path filter" }
                }
            }
        },
        {
            "name": "diff_snapshots",
            "description": "Compare two saved snapshots—or compare a saved snapshot against the live cached scan—to pinpoint which directories grew or shrank.",
            "annotations": {
                "readOnlyHint": true,
                "destructiveHint": false,
                "openWorldHint": false
            },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "from_snapshot_id": { "type": "string", "description": "Baseline snapshot ID to compare from" },
                    "to_snapshot_id": { "type": "string", "description": "Optional newer snapshot ID (if omitted, compares against the live cached scan)" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 200, "description": "Maximum directories per diff section (default 25)" }
                },
                "required": ["from_snapshot_id"]
            }
        },
        {
            "name": "archive_path",
            "description": "Compress a file or directory into a .tar.gz archive (protected system paths blocked), with optional verified Trash of the original and dry_run preview.",
            "annotations": {
                "readOnlyHint": false,
                "destructiveHint": true,
                "openWorldHint": false
            },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Source file or directory path to archive" },
                    "output_path": { "type": "string", "description": "Optional destination .tar.gz path (defaults to <path>.tar.gz)" },
                    "trash_original": { "type": "boolean", "description": "Move original to OS Trash after verifying archive succeeded (default false)" },
                    "dry_run": { "type": "boolean", "description": "Simulate archiving without writing files or trashing (default false)" }
                },
                "required": ["path"]
            }
        },
        {
            "name": "render_treemap_svg",
            "description": "Render a lightweight, self-contained dark-mode SVG treemap of the cached/scanned directory.",
            "annotations": {
                "readOnlyHint": true,
                "destructiveHint": false,
                "openWorldHint": false
            },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Optional directory path (uses cached scan if omitted)" },
                    "width": { "type": "number", "minimum": 200, "maximum": 4096, "description": "SVG width in pixels (default 1000)" },
                    "height": { "type": "number", "minimum": 120, "maximum": 4096, "description": "SVG height in pixels (default 600)" },
                    "max_depth": { "type": "integer", "minimum": 1, "maximum": 5, "description": "Nesting depth (default 3)" },
                    "metric": { "type": "string", "enum": ["disk", "logical"] }
                }
            }
        },
        {
            "name": "generate_cleanup_plan",
            "description": "Generate a deduplicated, 3-tier risk-ranked cleanup plan (safe, review, caution) combining stale bloat dirs, empty dirs, exact duplicates, old installers, and large untouched files with exact reclaimable bytes.",
            "annotations": {
                "readOnlyHint": true,
                "destructiveHint": false,
                "openWorldHint": false
            },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Optional directory path (uses cached scan if omitted)" },
                    "stale_project_days": { "type": "integer", "minimum": 1, "description": "Days untouched for stale project bloat (default 60)" },
                    "min_duplicate_bytes": { "type": "integer", "minimum": 1, "description": "Minimum file size for duplicate checks (default 1048576 = 1 MB)" },
                    "old_installer_days": { "type": "integer", "minimum": 1, "description": "Days untouched for old installers/archives (default 90)" },
                    "old_large_file_days": { "type": "integer", "minimum": 1, "description": "Days untouched for large files (default 180)" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 500, "description": "Maximum recommendations to return (default 100)" },
                    "metric": { "type": "string", "enum": ["disk", "logical"] }
                }
            }
        },
        {
            "name": "find_largest_dirs",
            "description": "Find directories with the largest direct file size or highest direct file count (immediately spots log/cache/screenshot floods that single-file queries miss).",
            "annotations": {
                "readOnlyHint": true,
                "destructiveHint": false,
                "openWorldHint": false
            },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Optional directory path (uses cached scan if omitted)" },
                    "sort_by_files": { "type": "boolean", "description": "Sort by direct file count instead of direct bytes (default false)" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 500, "description": "Maximum directories to return (default 30)" },
                    "metric": { "type": "string", "enum": ["disk", "logical"] }
                }
            }
        },
        {
            "name": "find_empty_dirs",
            "description": "Find empty directories (containing 0 files) under the scanned path for safe cleanup.",
            "annotations": {
                "readOnlyHint": true,
                "destructiveHint": false,
                "openWorldHint": false
            },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Optional directory path (uses cached scan if omitted)" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 500, "description": "Maximum empty directories to return (default 100)" }
                }
            }
        },
        {
            "name": "find_broken_symlinks",
            "description": "Find dangling symlinks whose target paths no longer exist on disk.",
            "annotations": {
                "readOnlyHint": true,
                "destructiveHint": false,
                "openWorldHint": false
            },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Optional directory path (uses cached scan if omitted)" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 500, "description": "Maximum broken symlinks to return (default 100)" }
                }
            }
        },
        {
            "name": "get_storage_health_score",
            "description": "Compute a 0–100 storage health score and grade (A–F) factoring in bloat ratio, old large files, volume free space pressure, empty directories, and scan warnings.",
            "annotations": {
                "readOnlyHint": true,
                "destructiveHint": false,
                "openWorldHint": false
            },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Optional directory path (uses cached scan if omitted)" },
                    "metric": { "type": "string", "enum": ["disk", "logical"] }
                }
            }
        },
        {
            "name": "export_html_report",
            "description": "Generate and write a self-contained, offline dark-mode HTML storage audit report (with KPI cards, health score, embedded SVG treemap, category chart, largest files, and bloat dirs) to disk.",
            "annotations": {
                "readOnlyHint": false,
                "destructiveHint": false,
                "openWorldHint": false
            },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "output_path": { "type": "string", "description": "Destination .html file path to write" },
                    "path": { "type": "string", "description": "Optional directory path (uses cached scan if omitted)" },
                    "metric": { "type": "string", "enum": ["disk", "logical"] }
                },
                "required": ["output_path"]
            }
        },
        {
            "name": "trash_paths",
            "description": "Safely move files or directories to the OS Trash / Recycle Bin (protected paths blocked) with optional dry-run preview and incremental cache update.",
            "annotations": {
                "readOnlyHint": false,
                "destructiveHint": true,
                "openWorldHint": false
            },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "paths": {
                        "type": "array",
                        "items": { "type": "string" },
                        "minItems": 1,
                        "description": "List of paths to move to OS Trash (supports ~/ and relative paths)"
                    },
                    "dry_run": {
                        "type": "boolean",
                        "description": "If true, simulates deletion and returns exact items and bytes that would be reclaimed without deleting anything"
                    }
                },
                "required": ["paths"]
            }
        },
        {
            "name": "get_storage_analytics",
            "description": "Compute file age distribution buckets, file size distribution with cluster slack overhead, and top file extensions over the scanned directory.",
            "annotations": {
                "readOnlyHint": true,
                "destructiveHint": false,
                "openWorldHint": false
            },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Optional directory path to scan or analyze (defaults to cached scan root)" },
                    "top_extensions": { "type": "integer", "minimum": 1, "maximum": 100, "description": "Number of top extensions to return (default 20)" },
                    "metric": { "type": "string", "enum": ["disk", "logical"] }
                }
            }
        },
        {
            "name": "check_storage_budget",
            "description": "Evaluate storage budget rules (max total size, max bloat, max single file size, minimum health score, minimum volume free space, or a .fossilbudget.toml file) against the scanned directory.",
            "annotations": {
                "readOnlyHint": true,
                "destructiveHint": false,
                "openWorldHint": false
            },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Optional directory path to scan or evaluate (defaults to cached scan root)" },
                    "config_path": { "type": "string", "description": "Optional path to a .fossilbudget.toml config file" },
                    "max_total": { "type": "string", "description": "Maximum total size (e.g. '50GB', '500MB')" },
                    "max_bloat": { "type": "string", "description": "Maximum regeneratable bloat size (e.g. '5GB')" },
                    "max_bloat_ratio_percent": { "type": "number", "description": "Maximum bloat percentage (0-100)" },
                    "max_single_file": { "type": "string", "description": "Maximum single file size (e.g. '100MB')" },
                    "min_health_score": { "type": "integer", "minimum": 0, "maximum": 100, "description": "Minimum Storage Health Score (0-100)" },
                    "min_free_percent": { "type": "number", "description": "Minimum free disk space percentage on the host volume" },
                    "metric": { "type": "string", "enum": ["disk", "logical"] }
                }
            }
        },
        {
            "name": "export_csv_report",
            "description": "Export top largest files from the scanned directory to an RFC-4180 CSV file for spreadsheet or BI analysis.",
            "annotations": {
                "readOnlyHint": false,
                "destructiveHint": false,
                "openWorldHint": false
            },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "output_path": { "type": "string", "description": "Destination .csv file path" },
                    "path": { "type": "string", "description": "Optional directory path to scan or export (defaults to cached scan root)" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 50000, "description": "Maximum number of files to export (default 500)" },
                    "metric": { "type": "string", "enum": ["disk", "logical"] }
                },
                "required": ["output_path"]
            }
        },
        {
            "name": "reveal_in_file_manager",
            "description": "Reveal a file or folder in the native OS file manager (Finder, Explorer, or xdg-open).",
            "annotations": {
                "readOnlyHint": true,
                "destructiveHint": false,
                "openWorldHint": false
            },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Path to reveal" }
                },
                "required": ["path"]
            }
        }
    ])
}

/// Returns definitions for all supported MCP resources.
#[must_use]
pub fn resource_definitions() -> Value {
    json!([
        {
            "uri": "fossil://volumes",
            "name": "Mounted Storage Volumes",
            "description": "Current mounted storage disks, volumes, and common user target folders with disk space metrics.",
            "mimeType": "application/json"
        },
        {
            "uri": "fossil://cache/summary",
            "name": "Cached Scan Summary",
            "description": "Summary metadata of the currently scanned and cached directory tree in memory.",
            "mimeType": "application/json"
        }
    ])
}

/// Returns definitions for all supported MCP prompts.
#[must_use]
pub fn prompt_definitions() -> Value {
    json!([
        {
            "name": "audit-disk-space",
            "description": "Perform an end-to-end disk space audit of a folder or drive, identifying top hogs, category distribution, and reclaimable space.",
            "arguments": [
                {
                    "name": "path",
                    "description": "Directory path to audit (e.g. ~, ~/Projects, /Volumes/External)",
                    "required": false
                },
                {
                    "name": "metric",
                    "description": "Size metric (disk or logical)",
                    "required": false
                }
            ]
        },
        {
            "name": "clean-dev-bloat",
            "description": "Scan and analyze regeneratable developer bloat (node_modules, target, .venv, DerivedData, build caches) with safe dry-run preview.",
            "arguments": [
                {
                    "name": "path",
                    "description": "Root project directory (e.g. ~/Projects)",
                    "required": false
                },
                {
                    "name": "limit",
                    "description": "Maximum number of bloat directories to return",
                    "required": false
                }
            ]
        },
        {
            "name": "find-old-large-files",
            "description": "Identify large files that have not been modified for an extended period of time (e.g. old installers, videos, archives).",
            "arguments": [
                {
                    "name": "path",
                    "description": "Directory to inspect (e.g. ~/Downloads)",
                    "required": false
                },
                {
                    "name": "min_age_days",
                    "description": "Minimum untouched age in days (default: 90)",
                    "required": false
                },
                {
                    "name": "limit",
                    "description": "Maximum files to list (default: 25)",
                    "required": false
                }
            ]
        },
        {
            "name": "smart-cleanup-plan",
            "description": "Run a unified, risk-tiered cleanup plan (safe, review, caution) and walk the user through safe dry-run Trash confirmation.",
            "arguments": [
                {
                    "name": "path",
                    "description": "Directory to analyze (e.g. ~, ~/Projects, ~/Downloads)",
                    "required": false
                },
                {
                    "name": "stale_project_days",
                    "description": "Minimum days untouched for stale project bloat (default: 60)",
                    "required": false
                }
            ]
        },
        {
            "name": "storage-deep-dive",
            "description": "Run a comprehensive storage deep dive combining health score, age/size/extension analytics, budget check, and tiered cleanup plan.",
            "arguments": [
                {
                    "name": "path",
                    "description": "Directory to analyze (e.g. ~, ~/Projects)",
                    "required": false
                }
            ]
        }
    ])
}
