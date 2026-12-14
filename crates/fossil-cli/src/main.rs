use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use clap::{Parser, Subcommand, ValueEnum};
use fossil_core::analytics;
use fossil_core::archive;
use fossil_core::arena::SizeMetric;
use fossil_core::budget::{self, BudgetRules};
use fossil_core::classify::FileCategory;
use fossil_core::cleanup;
use fossil_core::grouping::{self, GroupBy, NodeItem, SortField};
use fossil_core::hygiene;
use fossil_core::ops;
use fossil_core::planner::{self, CleanupPlanOptions};
use fossil_core::report;
use fossil_core::scanner::{self, ScanOptions};
use fossil_core::snapshot;
use fossil_core::treemap;
use fossil_core::volumes;
use mimalloc::MiMalloc;
use serde_json::json;

#[global_allocator]
static GLOBAL: MiMalloc = MiMalloc;

#[derive(Parser)]
#[command(
    name = "fossil",
    version,
    about = "High-performance cross-platform disk usage analyzer CLI & MCP server"
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
enum CliMetric {
    Disk,
    Logical,
}

impl From<CliMetric> for SizeMetric {
    fn from(m: CliMetric) -> Self {
        match m {
            CliMetric::Disk => Self::Disk,
            CliMetric::Logical => Self::Logical,
        }
    }
}

#[derive(Clone, Copy, Debug, ValueEnum)]
enum CliGroupBy {
    Category,
    Extension,
    SizeTier,
    Age,
}

impl From<CliGroupBy> for GroupBy {
    fn from(g: CliGroupBy) -> Self {
        match g {
            CliGroupBy::Category => Self::Category,
            CliGroupBy::Extension => Self::Extension,
            CliGroupBy::SizeTier => Self::SizeTier,
            CliGroupBy::Age => Self::Age,
        }
    }
}

#[derive(Subcommand)]
enum Commands {
    /// Scan a directory and show storage summary, breakdown, and top entries
    Scan {
        path: PathBuf,
        #[arg(long)]
        json: bool,
        #[arg(long, default_value_t = 20)]
        top: usize,
        #[arg(long, value_enum, default_value_t = CliGroupBy::Category)]
        group: CliGroupBy,
        #[arg(long, value_enum, default_value_t = CliMetric::Disk)]
        metric: CliMetric,
        #[arg(long)]
        threads: Option<usize>,
        #[arg(long)]
        same_fs: bool,
        #[arg(long)]
        skip_hidden: bool,
        /// Repeatable directory/file names or path substrings to exclude
        #[arg(long = "exclude")]
        exclude: Vec<String>,
        /// Optional path to export a visual SVG treemap (e.g. ./storage.svg)
        #[arg(long)]
        export_svg: Option<PathBuf>,
    },
    /// Multi-core search for files matching a filename or path query
    Search {
        path: PathBuf,
        query: String,
        #[arg(long, default_value_t = 50)]
        limit: usize,
        #[arg(long)]
        category: Option<String>,
        #[arg(long)]
        ext: Option<String>,
        #[arg(long)]
        min_size: Option<u64>,
        #[arg(long, value_enum, default_value_t = CliMetric::Disk)]
        metric: CliMetric,
        #[arg(long)]
        threads: Option<usize>,
        #[arg(long)]
        json: bool,
    },
    /// Find the largest individual files under a path
    Largest {
        path: PathBuf,
        #[arg(long, default_value_t = 50)]
        limit: usize,
        #[arg(long)]
        category: Option<String>,
        #[arg(long)]
        ext: Option<String>,
        #[arg(long)]
        min_age_days: Option<u64>,
        #[arg(long, value_enum, default_value_t = CliMetric::Disk)]
        metric: CliMetric,
        #[arg(long)]
        threads: Option<usize>,
        #[arg(long)]
        json: bool,
    },
    /// Find regeneratable build, dependency, and cache bloat directories
    Bloat {
        path: PathBuf,
        #[arg(long, default_value_t = 50)]
        limit: usize,
        #[arg(long, value_enum, default_value_t = CliMetric::Disk)]
        metric: CliMetric,
        #[arg(long)]
        threads: Option<usize>,
        #[arg(long)]
        json: bool,
    },
    /// Find exact duplicate files using parallel size-bucketing and BLAKE3 hashing
    Duplicates {
        path: PathBuf,
        /// Minimum file size in bytes (default 1 MB)
        #[arg(long, default_value_t = 1_048_576)]
        min_size: u64,
        #[arg(long, default_value_t = 50)]
        limit: usize,
        #[arg(long)]
        threads: Option<usize>,
        #[arg(long)]
        json: bool,
    },
    /// Audit global developer and local AI caches (Xcode, Docker, Cargo, npm, Ollama, etc.)
    Caches {
        #[arg(long)]
        json: bool,
    },
    /// Save or list lightweight storage snapshots for tracking disk growth over time
    Snapshot {
        #[command(subcommand)]
        action: SnapshotAction,
    },
    /// Compare a saved snapshot against another snapshot or a live directory scan
    Diff {
        /// Baseline snapshot ID
        from_id: String,
        /// Newer snapshot ID or directory path to live-scan
        target: String,
        #[arg(long, default_value_t = 25)]
        limit: usize,
        #[arg(long)]
        json: bool,
    },
    /// Compress a file or folder into .tar.gz with optional safe Trash of the original
    Archive {
        path: PathBuf,
        #[arg(long)]
        output: Option<PathBuf>,
        /// Move original to OS Trash after verifying archive succeeded
        #[arg(long)]
        trash_original: bool,
        #[arg(long)]
        json: bool,
    },
    /// Generate a deduplicated, 3-tier risk-ranked cleanup plan (safe, review, caution)
    Plan {
        path: PathBuf,
        #[arg(long, default_value_t = 60)]
        stale_days: u64,
        #[arg(long, default_value_t = 100)]
        limit: usize,
        #[arg(long, value_enum, default_value_t = CliMetric::Disk)]
        metric: CliMetric,
        #[arg(long)]
        json: bool,
    },
    /// Find directories with the heaviest direct file size or direct file count
    Dirs {
        path: PathBuf,
        /// Sort by direct file count instead of direct bytes
        #[arg(long)]
        by_files: bool,
        #[arg(long, default_value_t = 30)]
        limit: usize,
        #[arg(long, value_enum, default_value_t = CliMetric::Disk)]
        metric: CliMetric,
        #[arg(long)]
        json: bool,
    },
    /// Compute a 0–100 Storage Health Score and grade (A–F) for a directory
    Health {
        path: PathBuf,
        #[arg(long, value_enum, default_value_t = CliMetric::Disk)]
        metric: CliMetric,
        #[arg(long)]
        json: bool,
    },
    /// Generate a self-contained offline HTML storage audit report (with embedded SVG treemap)
    Report {
        path: PathBuf,
        #[arg(short, long, default_value = "fossil-report.html")]
        output: PathBuf,
        #[arg(long, value_enum, default_value_t = CliMetric::Disk)]
        metric: CliMetric,
    },
    /// Show file age distribution, size distribution, cluster slack, and top extensions
    Analytics {
        path: PathBuf,
        #[arg(long, default_value_t = 15)]
        top_ext: usize,
        #[arg(long, value_enum, default_value_t = CliMetric::Disk)]
        metric: CliMetric,
        #[arg(long)]
        json: bool,
    },
    /// Evaluate storage budget thresholds (exits with code 2 on violation for CI/cron)
    Check {
        path: PathBuf,
        #[arg(long)]
        config: Option<PathBuf>,
        #[arg(long)]
        max_total: Option<String>,
        #[arg(long)]
        max_bloat: Option<String>,
        #[arg(long)]
        max_bloat_percent: Option<f64>,
        #[arg(long)]
        max_file: Option<String>,
        #[arg(long)]
        min_health: Option<u8>,
        #[arg(long)]
        min_free: Option<f64>,
        #[arg(long, value_enum, default_value_t = CliMetric::Disk)]
        metric: CliMetric,
        #[arg(long)]
        json: bool,
    },
    /// Export scan results in CSV, JSON, HTML, or SVG format
    Export {
        path: PathBuf,
        #[arg(short, long, value_enum, default_value_t = ExportFormat::Csv)]
        format: ExportFormat,
        #[arg(short, long)]
        output: PathBuf,
        #[arg(long, default_value_t = 500)]
        limit: usize,
        #[arg(long, value_enum, default_value_t = CliMetric::Disk)]
        metric: CliMetric,
    },
    /// List mounted volumes and quick targets
    Volumes {
        #[arg(long)]
        json: bool,
    },
    /// Move files or directories safely to the OS Trash / Recycle Bin
    Trash {
        #[arg(required = true)]
        paths: Vec<PathBuf>,
    },
    /// Reveal a file or folder in the native OS file manager
    Reveal { path: PathBuf },
    /// Model Context Protocol (MCP) server for Gemini, Claude, ChatGPT, and AI agents
    Mcp(McpArgs),
}

#[derive(ValueEnum, Clone, Copy, Debug)]
enum ExportFormat {
    Csv,
    Json,
    Html,
    Svg,
}

#[derive(clap::Args, Clone, Debug)]
pub struct McpArgs {
    #[command(subcommand)]
    pub subcommand: Option<McpSubcommands>,

    /// Run in read-only mode (blocks trash and file manager reveal)
    #[arg(long, global = true)]
    pub read_only: bool,

    /// Restrict file system access to specific allowed directory paths
    #[arg(long = "allow-dir", global = true)]
    pub allow_dirs: Vec<PathBuf>,

    /// Start Streamable HTTP server instead of stdio (for ChatGPT and remote clients)
    #[arg(long)]
    pub http: bool,

    /// HTTP server bind address (e.g. 127.0.0.1:7742)
    #[arg(long, default_value = "127.0.0.1:7742")]
    pub addr: String,

    /// Bearer authentication token for HTTP transport (auto-generated if omitted)
    #[arg(long)]
    pub token: Option<String>,
}

#[derive(Subcommand, Clone, Debug)]
pub enum SnapshotAction {
    /// Save a lightweight directory-size snapshot
    Save {
        path: PathBuf,
        #[arg(long)]
        label: Option<String>,
        #[arg(long, default_value_t = 4)]
        max_depth: usize,
        #[arg(long, default_value_t = 1_048_576)]
        min_bytes: u64,
        #[arg(long)]
        json: bool,
    },
    /// List saved snapshots
    List {
        #[arg(long)]
        root: Option<String>,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand, Clone, Debug)]
pub enum McpSubcommands {
    /// Start the MCP server (stdio by default, or Streamable HTTP with --http)
    Serve {
        /// Start Streamable HTTP server instead of stdio
        #[arg(long)]
        http: bool,

        /// HTTP server bind address (e.g. 127.0.0.1:7742)
        #[arg(long, default_value = "127.0.0.1:7742")]
        addr: String,

        /// Bearer authentication token for HTTP transport
        #[arg(long)]
        token: Option<String>,
    },
    /// Auto-configure an AI assistant client (claude-desktop, claude-code, gemini, antigravity, codex, cursor, vscode, chatgpt)
    Install {
        /// Target AI client name
        client: String,
    },
    /// Remove Fossil MCP configuration from an AI assistant
    Uninstall {
        /// Target AI client name
        client: String,
    },
    /// Check configuration status for all supported AI assistant clients
    Status,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("Error: {err}");
            ExitCode::FAILURE
        }
    }
}

fn run(cli: Cli) -> Result<(), String> {
    match cli.command {
        Commands::Scan {
            path,
            json: as_json,
            top,
            group,
            metric,
            threads,
            same_fs,
            skip_hidden,
            exclude,
            export_svg,
        } => {
            let m: SizeMetric = metric.into();
            let g: GroupBy = group.into();
            let arena = scan_path_with_excludes(path, same_fs, skip_hidden, threads, exclude)?;
            if let Some(svg_path) = export_svg {
                let svg = treemap::render_treemap_svg(&arena, 0, 1200.0, 720.0, m, 3);
                std::fs::write(&svg_path, svg)
                    .map_err(|e| format!("Failed writing SVG {}: {e}", svg_path.display()))?;
                if !as_json {
                    println!("Exported SVG treemap to {}", svg_path.display());
                }
            }
            let (_, top_items) = grouping::get_children(
                &arena,
                0,
                m,
                match m {
                    SizeMetric::Disk => SortField::DiskSize,
                    SizeMetric::Logical => SortField::LogicalSize,
                },
                true,
                None,
                None,
                0,
                top,
            );
            let groups = grouping::get_group_summary(&arena, 0, g, m);

            if as_json {
                let payload = json!({
                    "root_path": arena.root_path.to_string_lossy(),
                    "total_disk_bytes": arena.nodes[0].disk_size,
                    "total_logical_bytes": arena.nodes[0].logical_size,
                    "total_files": arena.nodes[0].file_count,
                    "total_nodes": arena.nodes.len(),
                    "warnings_count": arena.warnings.len(),
                    "scan_duration_ms": arena.scan_duration_ms,
                    "backend_used": arena.backend_used,
                    "groups": groups,
                    "top_children": top_items
                });
                println!(
                    "{}",
                    serde_json::to_string_pretty(&payload).map_err(|e| e.to_string())?
                );
            } else {
                println!(
                    "Scanned: {} ({} files, {} nodes) in {} ms [{}]",
                    arena.root_path.display(),
                    arena.nodes[0].file_count,
                    arena.nodes.len(),
                    arena.scan_duration_ms,
                    arena.backend_used
                );
                println!(
                    "Total:   {} disk / {} logical",
                    format_bytes(arena.nodes[0].disk_size),
                    format_bytes(arena.nodes[0].logical_size)
                );
                if !arena.warnings.is_empty() {
                    println!("Warnings: {}", arena.warnings.len());
                }
                println!("\nBreakdown:");
                for entry in &groups {
                    let sz = match m {
                        SizeMetric::Disk => entry.disk_size,
                        SizeMetric::Logical => entry.logical_size,
                    };
                    println!(
                        "  {:<24} {:>10}  ({:>5.1}%, {} files)",
                        entry.label,
                        format_bytes(sz),
                        entry.percent,
                        entry.file_count
                    );
                }
                if !top_items.is_empty() {
                    println!("\nTop Entries:");
                    print_items(&top_items, m);
                }
            }
            Ok(())
        }
        Commands::Search {
            path,
            query,
            limit,
            category,
            ext,
            min_size,
            metric,
            threads,
            json: as_json,
        } => {
            let m: SizeMetric = metric.into();
            let cat = parse_category_flag(category.as_deref())?;
            let arena = scan_path(path, true, false, threads)?;
            let (total, items) = grouping::search_files(
                &arena,
                0,
                &query,
                cat,
                ext.as_deref(),
                min_size,
                None,
                m,
                limit,
            );
            if as_json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({ "total": total, "items": items }))
                        .map_err(|e| e.to_string())?
                );
            } else {
                println!(
                    "Found {total} matching files (showing {}, backend: {}):",
                    items.len(),
                    arena.backend_used
                );
                print_items(&items, m);
            }
            Ok(())
        }
        Commands::Largest {
            path,
            limit,
            category,
            ext,
            min_age_days,
            metric,
            threads,
            json: as_json,
        } => {
            let m: SizeMetric = metric.into();
            let cat = parse_category_flag(category.as_deref())?;
            let arena = scan_path(path, true, false, threads)?;
            let (total, items) = grouping::get_largest_files(
                &arena,
                0,
                m,
                cat,
                ext.as_deref(),
                None,
                min_age_days,
                0,
                limit,
            );
            if as_json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({ "total": total, "items": items }))
                        .map_err(|e| e.to_string())?
                );
            } else {
                println!(
                    "Largest files ({} of {total} total, backend: {}):",
                    items.len(),
                    arena.backend_used
                );
                print_items(&items, m);
            }
            Ok(())
        }
        Commands::Bloat {
            path,
            limit,
            metric,
            threads,
            json: as_json,
        } => {
            let m: SizeMetric = metric.into();
            let arena = scan_path(path, true, false, threads)?;
            let dirs = grouping::get_bloat_dirs(&arena, 0, m, limit);
            if as_json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({ "dirs": dirs }))
                        .map_err(|e| e.to_string())?
                );
            } else if dirs.is_empty() {
                println!("No bloat directories detected.");
            } else {
                println!("Bloat directories ({}):", dirs.len());
                for d in &dirs {
                    let sz = match m {
                        SizeMetric::Disk => d.disk_size,
                        SizeMetric::Logical => d.logical_size,
                    };
                    let reason = d.bloat_reason.as_deref().unwrap_or("");
                    println!("  {:>10}  {}  ({reason})", format_bytes(sz), d.path);
                }
            }
            Ok(())
        }
        Commands::Duplicates {
            path,
            min_size,
            limit,
            threads,
            json: as_json,
        } => {
            let arena = scan_path(path, true, false, threads)?;
            let report = cleanup::find_duplicate_files(&arena, 0, min_size, limit);
            if as_json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?
                );
            } else if report.groups.is_empty() {
                println!(
                    "No duplicate files found (min_size: {}).",
                    format_bytes(min_size)
                );
            } else {
                println!(
                    "Found {} duplicate group(s) ({} files) wasting {}:",
                    report.total_groups,
                    report.total_duplicate_files,
                    format_bytes(report.total_wasted_bytes)
                );
                for group in &report.groups {
                    println!(
                        "\n  {} each ({} wasted, {} copies) [{}]:",
                        format_bytes(group.size_bytes),
                        format_bytes(group.wasted_bytes),
                        group.files.len(),
                        &group.hash[..12.min(group.hash.len())]
                    );
                    for f in &group.files {
                        println!("    - {}", f.path);
                    }
                }
            }
            Ok(())
        }
        Commands::Caches { json: as_json } => {
            let report = cleanup::scan_dev_caches();
            if as_json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?
                );
            } else if report.caches.is_empty() {
                println!("No known global developer or AI caches detected.");
            } else {
                println!(
                    "Global Developer & AI Caches ({} found, {} total):",
                    report.caches.len(),
                    format_bytes(report.total_bytes)
                );
                for c in &report.caches {
                    println!(
                        "  {:>10}  {:<26} [{}] {}",
                        format_bytes(c.disk_size),
                        c.name,
                        c.category,
                        c.path
                    );
                    println!("              Hint: {}", c.cleanup_hint);
                }
            }
            Ok(())
        }
        Commands::Snapshot { action } => match action {
            SnapshotAction::Save {
                path,
                label,
                max_depth,
                min_bytes,
                json: as_json,
            } => {
                let arena = scan_path(path, true, false, None)?;
                let snap = snapshot::build_snapshot(&arena, 0, label, max_depth, min_bytes);
                let dir = snapshot::default_snapshots_dir();
                let saved = snapshot::save_snapshot_to_dir(&dir, &snap)?;
                if as_json {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&json!({
                            "id": snap.id,
                            "label": snap.label,
                            "root_path": snap.root_path,
                            "total_disk_bytes": snap.total_disk_bytes,
                            "entries_count": snap.entries.len(),
                            "snapshot_file": saved.to_string_lossy()
                        }))
                        .map_err(|e| e.to_string())?
                    );
                } else {
                    println!(
                        "Saved snapshot {} for {} ({}, {} dirs)\nFile: {}",
                        snap.id,
                        snap.root_path,
                        format_bytes(snap.total_disk_bytes),
                        snap.entries.len(),
                        saved.display()
                    );
                }
                Ok(())
            }
            SnapshotAction::List {
                root,
                json: as_json,
            } => {
                let dir = snapshot::default_snapshots_dir();
                let snaps = snapshot::list_snapshots_in_dir(&dir, root.as_deref())?;
                if as_json {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&snaps).map_err(|e| e.to_string())?
                    );
                } else if snaps.is_empty() {
                    println!("No snapshots saved yet. Run `fossil snapshot save <path>` first.");
                } else {
                    println!("Saved Snapshots ({}):", snaps.len());
                    for s in &snaps {
                        let lbl = s.label.as_deref().unwrap_or("-");
                        println!(
                            "  {:<28} {:>10}  [{lbl}] {}",
                            s.id,
                            format_bytes(s.total_disk_bytes),
                            s.root_path
                        );
                    }
                }
                Ok(())
            }
        },
        Commands::Diff {
            from_id,
            target,
            limit,
            json: as_json,
        } => {
            let dir = snapshot::default_snapshots_dir();
            let old = snapshot::load_snapshot_from_dir(&dir, &from_id)?;
            let new = if let Ok(loaded) = snapshot::load_snapshot_from_dir(&dir, &target) {
                loaded
            } else {
                let arena = scan_path(PathBuf::from(&target), true, false, None)?;
                snapshot::build_snapshot(&arena, 0, Some("live".to_owned()), old.max_depth, 0)
            };
            let diff = snapshot::diff_snapshots(&old, &new, limit);
            if as_json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&diff).map_err(|e| e.to_string())?
                );
            } else {
                let sign = if diff.delta_disk_bytes >= 0 { "+" } else { "-" };
                println!(
                    "Diff {} -> {}: {}{} disk",
                    diff.from_id,
                    diff.to_id,
                    sign,
                    format_bytes(diff.delta_disk_bytes.unsigned_abs())
                );
                if !diff.top_grown.is_empty() {
                    println!("\nTop Grown:");
                    for d in &diff.top_grown {
                        println!(
                            "  +{:>9}  {}",
                            format_bytes(d.delta_disk_bytes.unsigned_abs()),
                            d.rel_path
                        );
                    }
                }
                if !diff.top_shrunk.is_empty() {
                    println!("\nTop Shrunk:");
                    for d in &diff.top_shrunk {
                        println!(
                            "  -{:>9}  {}",
                            format_bytes(d.delta_disk_bytes.unsigned_abs()),
                            d.rel_path
                        );
                    }
                }
            }
            Ok(())
        }
        Commands::Archive {
            path,
            output,
            trash_original,
            json: as_json,
        } => {
            let res = archive::archive_path(&path, output.as_deref(), trash_original)?;
            if as_json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&res).map_err(|e| e.to_string())?
                );
            } else {
                println!(
                    "Archived {} -> {} ({} -> {}, {:.1}%, trashed_original={})",
                    res.source_path,
                    res.archive_path,
                    format_bytes(res.original_bytes),
                    format_bytes(res.archived_bytes),
                    res.compression_ratio * 100.0,
                    res.trashed_original
                );
            }
            Ok(())
        }
        Commands::Plan {
            path,
            stale_days,
            limit,
            metric,
            json: as_json,
        } => {
            let m: SizeMetric = metric.into();
            let arena = scan_path(path, true, false, None)?;
            let plan = planner::build_cleanup_plan(
                &arena,
                0,
                CleanupPlanOptions {
                    stale_project_days: stale_days,
                    limit,
                    metric: m,
                    ..Default::default()
                },
            );
            if as_json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&plan).map_err(|e| e.to_string())?
                );
            } else if plan.items.is_empty() {
                println!("No cleanup recommendations found.");
            } else {
                println!(
                    "Cleanup Plan ({} items, {} reclaimable — Safe: {}, Review: {}, Caution: {}):",
                    plan.total_items,
                    format_bytes(plan.total_reclaimable_bytes),
                    format_bytes(plan.safe_bytes),
                    format_bytes(plan.review_bytes),
                    format_bytes(plan.caution_bytes)
                );
                for item in &plan.items {
                    println!(
                        "  [{:<7}] {:>10}  {}  ({})",
                        format!("{:?}", item.tier).to_uppercase(),
                        format_bytes(item.reclaimable_bytes),
                        item.path,
                        item.reason
                    );
                }
            }
            Ok(())
        }
        Commands::Dirs {
            path,
            by_files,
            limit,
            metric,
            json: as_json,
        } => {
            let m: SizeMetric = metric.into();
            let arena = scan_path(path, true, false, None)?;
            let dirs = hygiene::find_largest_dirs(&arena, 0, m, by_files, limit);
            if as_json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&dirs).map_err(|e| e.to_string())?
                );
            } else {
                println!("Heaviest Direct-Content Directories ({}):", dirs.len());
                for d in &dirs {
                    let sz = match m {
                        SizeMetric::Disk => d.direct_disk_bytes,
                        SizeMetric::Logical => d.direct_logical_bytes,
                    };
                    println!(
                        "  {:>10}  {:>7} files  {}",
                        format_bytes(sz),
                        d.direct_file_count,
                        d.path
                    );
                }
            }
            Ok(())
        }
        Commands::Health {
            path,
            metric,
            json: as_json,
        } => {
            let m: SizeMetric = metric.into();
            let arena = scan_path(path, true, false, None)?;
            let health = report::compute_storage_health(&arena, 0, m);
            if as_json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&health).map_err(|e| e.to_string())?
                );
            } else {
                println!(
                    "Storage Health: {}/100 (Grade {}) — {}",
                    health.score, health.grade, health.root_path
                );
                for h in &health.highlights {
                    println!("  • {h}");
                }
            }
            Ok(())
        }
        Commands::Report {
            path,
            output,
            metric,
        } => {
            let m: SizeMetric = metric.into();
            let arena = scan_path(path, true, false, None)?;
            let html = report::render_html_report(&arena, 0, m);
            std::fs::write(&output, &html)
                .map_err(|e| format!("Failed writing report {}: {e}", output.display()))?;
            println!(
                "Exported HTML storage report ({}) to {}",
                format_bytes(html.len() as u64),
                output.display()
            );
            Ok(())
        }
        Commands::Analytics {
            path,
            top_ext,
            metric,
            json: as_json,
        } => {
            let m: SizeMetric = metric.into();
            let arena = scan_path(path, true, false, None)?;
            let stats = analytics::compute_storage_analytics(&arena, 0, m, top_ext);
            if as_json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&stats).map_err(|e| e.to_string())?
                );
            } else {
                println!("Storage Analytics — {}", stats.root_path);
                println!(
                    "  Files: {}  |  Dirs: {}  |  Disk: {}  |  Logical: {}  |  Slack: {} ({:.1}%)",
                    stats.total_files,
                    stats.total_dirs,
                    format_bytes(stats.total_disk_bytes),
                    format_bytes(stats.total_logical_bytes),
                    format_bytes(stats.total_slack_bytes),
                    stats.slack_percent
                );
                println!("\nFile Age Distribution:");
                for b in &stats.age_buckets {
                    let bytes = match m {
                        SizeMetric::Disk => b.disk_bytes,
                        SizeMetric::Logical => b.logical_bytes,
                    };
                    let bar = "#".repeat(((b.percent / 100.0) * 24.0).round() as usize);
                    println!(
                        "  {:<12} {:>9} ({:>5.1}%)  [{:<24}]  {} files",
                        b.label,
                        format_bytes(bytes),
                        b.percent,
                        bar,
                        b.file_count
                    );
                }
                println!("\nFile Size Distribution:");
                for b in &stats.size_buckets {
                    let bytes = match m {
                        SizeMetric::Disk => b.disk_bytes,
                        SizeMetric::Logical => b.logical_bytes,
                    };
                    let bar = "#".repeat(((b.percent / 100.0) * 24.0).round() as usize);
                    println!(
                        "  {:<12} {:>9} ({:>5.1}%)  [{:<24}]  {} files  (slack {})",
                        b.label,
                        format_bytes(bytes),
                        b.percent,
                        bar,
                        b.file_count,
                        format_bytes(b.slack_bytes)
                    );
                }
                println!("\nTop Extensions:");
                for e in &stats.top_extensions {
                    let bytes = match m {
                        SizeMetric::Disk => e.disk_bytes,
                        SizeMetric::Logical => e.logical_bytes,
                    };
                    println!(
                        "  {:<14} {:>9} ({:>5.1}%)  {} files",
                        e.extension,
                        format_bytes(bytes),
                        e.percent,
                        e.file_count
                    );
                }
            }
            Ok(())
        }
        Commands::Check {
            path,
            config,
            max_total,
            max_bloat,
            max_bloat_percent,
            max_file,
            min_health,
            min_free,
            metric,
            json: as_json,
        } => {
            let m: SizeMetric = metric.into();
            let mut rules = if let Some(cfg_path) = config {
                budget::load_budget_file(&cfg_path)?
            } else {
                let auto_cfg = path.join(".fossilbudget.toml");
                if auto_cfg.is_file() {
                    budget::load_budget_file(&auto_cfg)?
                } else {
                    BudgetRules::default()
                }
            };
            if let Some(s) = max_total {
                rules.max_total_bytes = Some(budget::parse_human_size(&s)?);
            }
            if let Some(s) = max_bloat {
                rules.max_bloat_bytes = Some(budget::parse_human_size(&s)?);
            }
            if let Some(v) = max_bloat_percent {
                rules.max_bloat_ratio_percent = Some(v);
            }
            if let Some(s) = max_file {
                rules.max_single_file_bytes = Some(budget::parse_human_size(&s)?);
            }
            if let Some(v) = min_health {
                rules.min_health_score = Some(v);
            }
            if let Some(v) = min_free {
                rules.min_volume_free_percent = Some(v);
            }
            if rules.is_empty() {
                return Err("No budget rules specified (pass flags like --max-total, --min-health, --min-free, or provide .fossilbudget.toml)".to_owned());
            }

            let arena = scan_path(path, true, false, None)?;
            let result = budget::evaluate_budget(&arena, 0, m, &rules);
            if as_json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&result).map_err(|e| e.to_string())?
                );
            } else if result.passed {
                println!(
                    "PASS: Storage budget met for {} ({} rule(s) checked, health {}/100)",
                    result.root_path, result.rules_checked, result.health_score
                );
            } else {
                println!(
                    "FAIL: {} budget violation(s) for {} ({} rule(s) checked):",
                    result.violations.len(),
                    result.root_path,
                    result.rules_checked
                );
                for v in &result.violations {
                    println!("  ✗ [{}] {}", v.rule, v.message);
                }
            }
            if !result.passed {
                std::process::exit(2);
            }
            Ok(())
        }
        Commands::Export {
            path,
            format,
            output,
            limit,
            metric,
        } => {
            let m: SizeMetric = metric.into();
            let arena = scan_path(path, true, false, None)?;
            let content = match format {
                ExportFormat::Csv => report::render_csv_report(&arena, 0, m, limit),
                ExportFormat::Html => report::render_html_report(&arena, 0, m),
                ExportFormat::Svg => treemap::render_treemap_svg(&arena, 0, 1200.0, 720.0, m, 3),
                ExportFormat::Json => {
                    let health = report::compute_storage_health(&arena, 0, m);
                    let stats = analytics::compute_storage_analytics(&arena, 0, m, 25);
                    let (_, files) =
                        grouping::get_largest_files(&arena, 0, m, None, None, None, None, 0, limit);
                    serde_json::to_string_pretty(&json!({
                        "health": health,
                        "analytics": stats,
                        "largest_files": files
                    }))
                    .map_err(|e| e.to_string())?
                }
            };
            std::fs::write(&output, &content)
                .map_err(|e| format!("Failed writing export {}: {e}", output.display()))?;
            println!(
                "Exported {:?} report ({}) to {}",
                format,
                format_bytes(content.len() as u64),
                output.display()
            );
            Ok(())
        }
        Commands::Volumes { json: as_json } => {
            let vols = volumes::list_volumes();
            let targets = volumes::list_quick_targets();
            if as_json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({
                        "volumes": vols,
                        "quick_targets": targets
                    }))
                    .map_err(|e| e.to_string())?
                );
            } else {
                println!("Volumes:");
                for v in &vols {
                    println!(
                        "  {:<18} {:<24} {:>10} used / {:>10} total ({})",
                        v.name,
                        v.mount_point,
                        format_bytes(v.used_bytes),
                        format_bytes(v.total_bytes),
                        v.fs_type
                    );
                }
            }
            Ok(())
        }
        Commands::Trash { paths } => {
            ops::trash_paths(&paths)?;
            println!("Moved {} item(s) to Trash.", paths.len());
            Ok(())
        }
        Commands::Reveal { path } => ops::reveal_in_file_manager(&path),
        Commands::Mcp(args) => run_mcp_command(args),
    }
}

fn run_mcp_command(args: McpArgs) -> Result<(), String> {
    match args.subcommand {
        Some(McpSubcommands::Install { client }) => {
            let target = fossil_mcp::ClientTarget::parse(&client).ok_or_else(|| {
                format!(
                    "Unknown AI client '{client}'. Supported targets: claude-desktop, claude-code, gemini, antigravity, codex, cursor, vscode, chatgpt"
                )
            })?;
            let msg = fossil_mcp::install_client(target)?;
            println!("{msg}");
            Ok(())
        }
        Some(McpSubcommands::Uninstall { client }) => {
            let target = fossil_mcp::ClientTarget::parse(&client).ok_or_else(|| {
                format!(
                    "Unknown AI client '{client}'. Supported targets: claude-desktop, claude-code, gemini, antigravity, codex, cursor, vscode, chatgpt"
                )
            })?;
            let msg = fossil_mcp::uninstall_client(target)?;
            println!("{msg}");
            Ok(())
        }
        Some(McpSubcommands::Status) => {
            let statuses = fossil_mcp::check_status();
            println!("Fossil MCP Client Configuration Status:\n");
            for (target, is_configured, path) in statuses {
                let status_str = if is_configured {
                    "✓ Configured"
                } else {
                    "✗ Not Configured"
                };
                let path_str = path
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|| "N/A".to_owned());
                println!(
                    "  {:<24} {:<18} ({path_str})",
                    target.display_name(),
                    status_str
                );
            }
            println!("\nRun 'fossil mcp install <client>' to configure an assistant.");
            Ok(())
        }
        Some(McpSubcommands::Serve { http, addr, token }) => {
            run_mcp_server(args.read_only, args.allow_dirs, http, addr, token)
        }
        None => run_mcp_server(
            args.read_only,
            args.allow_dirs,
            args.http,
            args.addr,
            args.token,
        ),
    }
}

fn run_mcp_server(
    read_only: bool,
    allow_dirs: Vec<PathBuf>,
    use_http: bool,
    addr: String,
    token: Option<String>,
) -> Result<(), String> {
    let policy = fossil_mcp::ServerSecurityPolicy::new(read_only, allow_dirs);
    let server = Arc::new(fossil_mcp::McpServer::new(policy));

    if use_http {
        let bind_addr = addr
            .parse()
            .map_err(|e| format!("Invalid HTTP bind address '{addr}': {e}"))?;
        let options = fossil_mcp::HttpOptions {
            bind_addr,
            token,
            allowed_hosts: vec![
                "127.0.0.1".to_owned(),
                "localhost".to_owned(),
                "::1".to_owned(),
            ],
            allowed_origins: vec!["*".to_owned()],
        };
        let stop_signal = Arc::new(AtomicBool::new(false));
        fossil_mcp::run_http_server(server, options, stop_signal)
    } else {
        fossil_mcp::run_stdio_server(server)
    }
}

fn scan_path(
    path: PathBuf,
    same_filesystem: bool,
    skip_hidden: bool,
    threads: Option<usize>,
) -> Result<fossil_core::arena::FileArena, String> {
    scan_path_with_excludes(path, same_filesystem, skip_hidden, threads, Vec::new())
}

fn scan_path_with_excludes(
    path: PathBuf,
    same_filesystem: bool,
    skip_hidden: bool,
    threads: Option<usize>,
    exclude_patterns: Vec<String>,
) -> Result<fossil_core::arena::FileArena, String> {
    let cancel = Arc::new(AtomicBool::new(false));
    let options = ScanOptions {
        same_filesystem,
        skip_hidden,
        threads,
        exclude_patterns,
    };
    scanner::scan_directory(path, &options, &cancel, |_| {})
}

fn parse_category_flag(raw: Option<&str>) -> Result<Option<FileCategory>, String> {
    let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    FileCategory::from_key(s)
        .map(Some)
        .ok_or_else(|| format!("Unknown category '{s}'"))
}

fn print_items(items: &[NodeItem], metric: SizeMetric) {
    for item in items {
        let sz = match metric {
            SizeMetric::Disk => item.disk_size,
            SizeMetric::Logical => item.logical_size,
        };
        println!("  {:>10}  {}", format_bytes(sz), item.path);
    }
}

fn format_bytes(bytes: u64) -> String {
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
