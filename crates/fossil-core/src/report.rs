use std::fmt::Write;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;

use crate::arena::{FileArena, NodeId, SizeMetric};
use crate::grouping::{self, GroupBy};
use crate::hygiene;
use crate::treemap;
use crate::volumes;

#[derive(Clone, Debug, Serialize)]
pub struct StorageHealthScore {
    pub score: u8,
    pub grade: String,
    pub root_path: String,
    pub total_disk_bytes: u64,
    pub total_files: u32,
    pub bloat_bytes: u64,
    pub bloat_percent: f64,
    pub empty_dirs_count: usize,
    pub warnings_count: usize,
    pub volume_free_percent: Option<f64>,
    pub highlights: Vec<String>,
}

/// Computes a 0–100 Storage Health Score and grade (`A`–`F`) over the scanned `FileArena`.
#[must_use]
pub fn compute_storage_health(
    arena: &FileArena,
    root_id: NodeId,
    metric: SizeMetric,
) -> StorageHealthScore {
    let root_node = &arena.nodes[root_id as usize];
    let total_bytes = root_node.size(metric);
    let root_path = if root_id == 0 {
        arena.root_path.to_string_lossy().into_owned()
    } else {
        arena.full_path(root_id).to_string_lossy().into_owned()
    };

    let bloat_dirs = grouping::get_bloat_dirs(arena, root_id, metric, 200);
    let bloat_bytes: u64 = bloat_dirs
        .iter()
        .map(|d| match metric {
            SizeMetric::Disk => d.disk_size,
            SizeMetric::Logical => d.logical_size,
        })
        .sum();
    let bloat_percent = if total_bytes == 0 {
        0.0
    } else {
        ((bloat_bytes as f64 / total_bytes as f64) * 100.0).clamp(0.0, 100.0)
    };

    let empties = hygiene::find_empty_dirs(arena, root_id, 200);
    let empty_dirs_count = empties.len();
    let warnings_count = arena.warnings.len();

    // Check volume free-space pressure for the mount containing `root_path`
    let volume_free_percent = detect_volume_free_percent(&root_path);

    let mut score: f64 = 100.0;
    let mut highlights = Vec::new();

    // 1. Bloat ratio penalty (up to -35 pts)
    let bloat_penalty = (bloat_percent * 1.1).min(35.0);
    score -= bloat_penalty;
    if bloat_bytes > 0 {
        highlights.push(format!(
            "{} ({:.1}%) in {} regeneratable bloat folder(s)",
            format_bytes(bloat_bytes),
            bloat_percent,
            bloat_dirs.len()
        ));
    }

    // 2. Old large files (> 100 MB untouched >= 180 days) penalty (up to -25 pts)
    let (_, old_large) =
        grouping::get_largest_files(arena, root_id, metric, None, None, None, Some(180), 0, 50);
    let old_large_bytes: u64 = old_large
        .iter()
        .map(|f| match metric {
            SizeMetric::Disk => f.disk_size,
            SizeMetric::Logical => f.logical_size,
        })
        .filter(|&sz| sz >= 104_857_600)
        .sum();
    if old_large_bytes > 0 && total_bytes > 0 {
        let old_pct = (old_large_bytes as f64 / total_bytes as f64) * 100.0;
        score -= (old_pct * 0.8).min(25.0);
        highlights.push(format!(
            "{} in large files untouched for 180+ days",
            format_bytes(old_large_bytes)
        ));
    }

    // 3. Volume free space pressure (up to -25 pts if < 20% free)
    if let Some(free_pct) = volume_free_percent
        && free_pct < 20.0
    {
        let pressure = ((20.0 - free_pct) / 20.0) * 25.0;
        score -= pressure.min(25.0);
        highlights.push(format!(
            "Low free disk space on volume ({free_pct:.1}% free)"
        ));
    }

    // 4. Empty directories & permission warnings (up to -15 pts)
    if empty_dirs_count >= 10 {
        score -= ((empty_dirs_count as f64 / 20.0) * 5.0).min(5.0);
        highlights.push(format!("{empty_dirs_count} empty directories detected"));
    }
    if warnings_count > 0 {
        score -= ((warnings_count as f64 / 50.0) * 10.0).min(10.0);
        highlights.push(format!(
            "{warnings_count} path(s) skipped due to permissions"
        ));
    }

    if highlights.is_empty() {
        highlights.push("Storage looks clean and well-organized!".to_owned());
    }

    let final_score = score.round().clamp(0.0, 100.0) as u8;
    let grade = match final_score {
        90..=100 => "A",
        80..=89 => "B",
        70..=79 => "C",
        55..=69 => "D",
        _ => "F",
    }
    .to_owned();

    StorageHealthScore {
        score: final_score,
        grade,
        root_path,
        total_disk_bytes: root_node.disk_size,
        total_files: root_node.file_count,
        bloat_bytes,
        bloat_percent: (bloat_percent * 10.0).round() / 10.0,
        empty_dirs_count,
        warnings_count,
        volume_free_percent: volume_free_percent.map(|v| (v * 10.0).round() / 10.0),
        highlights,
    }
}

/// Renders a zero-dependency, self-contained offline dark-mode HTML storage audit report.
#[must_use]
pub fn render_html_report(arena: &FileArena, root_id: NodeId, metric: SizeMetric) -> String {
    let health = compute_storage_health(arena, root_id, metric);
    let svg = treemap::render_treemap_svg(arena, root_id, 1120.0, 480.0, metric, 3);
    let categories = grouping::get_group_summary(arena, root_id, GroupBy::Category, metric);
    let (_, largest) =
        grouping::get_largest_files(arena, root_id, metric, None, None, None, None, 0, 25);
    let bloat = grouping::get_bloat_dirs(arena, root_id, metric, 20);

    let root_node = &arena.nodes[root_id as usize];
    let now_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());

    let grade_color = match health.grade.as_str() {
        "A" | "B" => "#10b981",
        "C" => "#f59e0b",
        _ => "#f43f5e",
    };

    let mut html = String::with_capacity(svg.len() + 16_384);
    let _ = write!(
        html,
        r##"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width, initial-scale=1" />
<title>Fossil Storage Report — {title}</title>
<style>
  :root {{ color-scheme: dark; }}
  body {{ margin: 0; background: #09090b; color: #f4f4f5; font-family: system-ui, -apple-system, sans-serif; line-height: 1.5; }}
  .wrap {{ max-width: 1180px; margin: 0 auto; padding: 32px 24px 64px; }}
  h1 {{ margin: 0 0 6px; font-size: 24px; }}
  h2 {{ margin: 32px 0 12px; font-size: 15px; text-transform: uppercase; letter-spacing: .06em; color: #a1a1aa; }}
  .sub {{ color: #a1a1aa; font-size: 13px; font-family: ui-monospace, SFMono-Regular, monospace; word-break: break-all; }}
  .grid {{ display: grid; grid-template-columns: repeat(auto-fit, minmax(210px, 1fr)); gap: 12px; margin-top: 20px; }}
  .card {{ background: #18181b; border: 1px solid #27272a; border-radius: 12px; padding: 14px 16px; }}
  .k {{ font-size: 11px; color: #a1a1aa; text-transform: uppercase; letter-spacing: .05em; }}
  .v {{ font-size: 22px; font-weight: 700; margin-top: 4px; font-variant-numeric: tabular-nums; }}
  .svg-box {{ background: #111113; border: 1px solid #27272a; border-radius: 12px; padding: 12px; overflow-x: auto; }}
  .svg-box svg {{ max-width: 100%; height: auto; display: block; }}
  table {{ width: 100%; border-collapse: collapse; background: #18181b; border: 1px solid #27272a; border-radius: 12px; overflow: hidden; font-size: 13px; }}
  th, td {{ padding: 8px 12px; border-bottom: 1px solid #27272a; text-align: left; }}
  th {{ background: #111113; color: #a1a1aa; font-size: 11px; text-transform: uppercase; }}
  td.num, th.num {{ text-align: right; font-variant-numeric: tabular-nums; font-family: ui-monospace, monospace; white-space: nowrap; }}
  td.path {{ font-family: ui-monospace, monospace; font-size: 12px; color: #d4d4d8; word-break: break-all; }}
  .bar-bg {{ background: #27272a; height: 8px; border-radius: 99px; overflow: hidden; width: 160px; }}
  .bar-fill {{ background: #06b6d4; height: 100%; }}
  ul.hi {{ margin: 12px 0 0; padding-left: 20px; color: #d4d4d8; font-size: 13px; }}
  footer {{ margin-top: 40px; color: #71717a; font-size: 12px; text-align: center; }}
</style>
</head>
<body>
<div class="wrap">
  <h1>Fossil Storage Audit Report</h1>
  <div class="sub">{root_esc}</div>

  <div class="grid">
    <div class="card"><div class="k">Health Score</div><div class="v" style="color:{grade_color}">{score}/100 ({grade})</div></div>
    <div class="card"><div class="k">Total Disk Usage</div><div class="v">{disk_str}</div></div>
    <div class="card"><div class="k">Logical Size</div><div class="v">{logical_str}</div></div>
    <div class="card"><div class="k">Total Files</div><div class="v">{files}</div></div>
    <div class="card"><div class="k">Reclaimable Bloat</div><div class="v" style="color:#f59e0b">{bloat_str}</div></div>
  </div>
  <ul class="hi">
"##,
        title = html_escape(&health.root_path),
        root_esc = html_escape(&health.root_path),
        grade_color = grade_color,
        score = health.score,
        grade = html_escape(&health.grade),
        disk_str = format_bytes(root_node.disk_size),
        logical_str = format_bytes(root_node.logical_size),
        files = root_node.file_count,
        bloat_str = format_bytes(health.bloat_bytes),
    );

    for h in &health.highlights {
        let _ = writeln!(html, "    <li>{}</li>", html_escape(h));
    }

    let _ = write!(
        html,
        r##"  </ul>

  <h2>Visual Storage Treemap</h2>
  <div class="svg-box">{svg}</div>

  <h2>Breakdown by Category</h2>
  <table>
    <thead><tr><th>Category</th><th>Share</th><th class="num">Files</th><th class="num">Size</th></tr></thead>
    <tbody>
"##
    );

    for c in &categories {
        let sz = match metric {
            SizeMetric::Disk => c.disk_size,
            SizeMetric::Logical => c.logical_size,
        };
        let _ = writeln!(
            html,
            r##"      <tr><td>{label}</td><td><div class="bar-bg"><div class="bar-fill" style="width:{pct:.1}%"></div></div></td><td class="num">{fc}</td><td class="num">{sz} ({pct:.1}%)</td></tr>"##,
            label = html_escape(&c.label),
            pct = c.percent.min(100.0),
            fc = c.file_count,
            sz = format_bytes(sz),
        );
    }

    html.push_str(
        r##"    </tbody>
  </table>

  <h2>Top Largest Files</h2>
  <table>
    <thead><tr><th>Path</th><th class="num">Disk</th><th class="num">Logical</th></tr></thead>
    <tbody>
"##,
    );

    for f in &largest {
        let _ = writeln!(
            html,
            r##"      <tr><td class="path">{p}</td><td class="num">{d}</td><td class="num">{l}</td></tr>"##,
            p = html_escape(&f.path),
            d = format_bytes(f.disk_size),
            l = format_bytes(f.logical_size),
        );
    }

    html.push_str(
        r##"    </tbody>
  </table>
"##,
    );

    if !bloat.is_empty() {
        html.push_str(
            r##"
  <h2>Heavy Regeneratable Bloat Directories</h2>
  <table>
    <thead><tr><th>Path</th><th>Reason</th><th class="num">Size</th></tr></thead>
    <tbody>
"##,
        );
        for b in &bloat {
            let sz = match metric {
                SizeMetric::Disk => b.disk_size,
                SizeMetric::Logical => b.logical_size,
            };
            let _ = writeln!(
                html,
                r##"      <tr><td class="path">{p}</td><td>{r}</td><td class="num">{s}</td></tr>"##,
                p = html_escape(&b.path),
                r = html_escape(b.bloat_reason.as_deref().unwrap_or("Build/cache folder")),
                s = format_bytes(sz),
            );
        }
        html.push_str("    </tbody>\n  </table>\n");
    }

    let _ = write!(
        html,
        r##"  <footer>Generated by Fossil v{} &middot; Unix timestamp {}</footer>
</div>
</body>
</html>
"##,
        env!("CARGO_PKG_VERSION"),
        now_secs
    );

    html
}

fn detect_volume_free_percent(root_path: &str) -> Option<f64> {
    let vols = volumes::list_volumes();
    let mut best_match: Option<(usize, f64)> = None;
    for v in vols {
        if v.total_bytes == 0 || v.mount_point.is_empty() {
            continue;
        }
        if root_path.starts_with(&v.mount_point) {
            let len = v.mount_point.len();
            let free_pct = (v.available_bytes as f64 / v.total_bytes as f64) * 100.0;
            if best_match.is_none_or(|(best_len, _)| len > best_len) {
                best_match = Some((len, free_pct));
            }
        }
    }
    best_match.map(|(_, pct)| pct)
}

fn html_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

pub(crate) fn format_bytes(bytes: u64) -> String {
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

/// Renders an RFC-4180 CSV report of the largest files in the scanned subtree.
#[must_use]
pub fn render_csv_report(
    arena: &FileArena,
    root_id: NodeId,
    metric: SizeMetric,
    limit: usize,
) -> String {
    let (_, files) = grouping::get_largest_files(
        arena,
        root_id,
        metric,
        None,
        None,
        None,
        None,
        0,
        limit.clamp(1, 50_000),
    );

    let mut out = String::with_capacity(files.len() * 96 + 128);
    out.push_str(
        "rank,kind,name,path,logical_bytes,disk_bytes,category,extension,modified_epoch\r\n",
    );

    for (idx, f) in files.iter().enumerate() {
        let ext = f
            .name
            .rsplit_once('.')
            .map(|(_, e)| e.to_ascii_lowercase())
            .unwrap_or_default();
        let _ = write!(
            out,
            "{},file,{},{},{},{},{},{},{}\r\n",
            idx + 1,
            csv_escape(&f.name),
            csv_escape(&f.path),
            f.logical_size,
            f.disk_size,
            csv_escape(f.category.as_key()),
            csv_escape(&ext),
            f.modified_ts,
        );
    }

    out
}

fn csv_escape(field: &str) -> String {
    if field.contains([',', '"', '\r', '\n']) {
        let mut out = String::with_capacity(field.len() + 2);
        out.push('"');
        for ch in field.chars() {
            if ch == '"' {
                out.push_str("\"\"");
            } else {
                out.push(ch);
            }
        }
        out.push('"');
        out
    } else {
        field.to_owned()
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
    fn computes_health_score_and_renders_safe_html_report() {
        let dir = tempdir().unwrap();
        let nm = dir.path().join("node_modules");
        fs::create_dir_all(&nm).unwrap();
        fs::write(nm.join("bundle.js"), vec![b'a'; 8192]).unwrap();
        fs::write(dir.path().join("clip & 'test'.mp4"), vec![b'b'; 4096]).unwrap();

        let cancel = Arc::new(AtomicBool::new(false));
        let arena = scan_directory(
            dir.path().to_path_buf(),
            &ScanOptions::default(),
            &cancel,
            |_| {},
        )
        .unwrap();

        let health = compute_storage_health(&arena, 0, SizeMetric::Logical);
        assert!(health.score <= 100);
        assert!(health.bloat_bytes >= 8192);

        let html = render_html_report(&arena, 0, SizeMetric::Logical);
        assert!(html.contains("<!DOCTYPE html>"));
        assert!(html.contains("<svg "));
        // Verify XSS / HTML escaping on cross-platform filenames and full entity set
        assert!(html.contains("clip &amp; &#39;test&#39;.mp4"));
        assert!(!html.contains("clip & 'test'.mp4"));
        assert_eq!(
            html_escape("clip_<test>\"&'.mp4"),
            "clip_&lt;test&gt;&quot;&amp;&#39;.mp4"
        );

        let csv = render_csv_report(&arena, 0, SizeMetric::Logical, 50);
        assert!(csv.starts_with(
            "rank,kind,name,path,logical_bytes,disk_bytes,category,extension,modified_epoch\r\n"
        ));
        assert!(csv.contains("bundle.js"));
        assert_eq!(csv_escape("a,b\"c"), "\"a,b\"\"c\"");
    }
}
