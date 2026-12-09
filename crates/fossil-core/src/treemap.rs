use crate::arena::{FileArena, NodeId, NodeKind, SizeMetric};
use crate::classify::FileCategory;

/// Binary record layout (32 bytes per rectangle, little-endian):
/// - bytes 0..4:   f32 x
/// - bytes 4..8:   f32 y
/// - bytes 8..12:  f32 w
/// - bytes 12..16: f32 h
/// - bytes 16..20: u32 `node_id`
/// - bytes 20..28: u64 size
/// - byte 28:      u8 category
/// - byte 29:      u8 depth
/// - byte 30:      u8 kind (0=file, 1=dir, 2=symlink, 3=other)
/// - byte 31:      u8 flags (bit 0 = `is_bloat`)
pub const RECT_STRIDE: usize = 32;
const MAX_RECTS: usize = 12_000;
const MIN_RECT_DIM: f32 = 2.0;
const HEADER_HEIGHT: f32 = 18.0;
const PAD: f32 = 1.5;

#[derive(Clone, Copy)]
struct Rect {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

#[derive(Clone, Copy)]
struct Item {
    id: NodeId,
    size: u64,
}

/// Computes a squarified treemap layout in Rust and returns a compact binary `Vec<u8>` buffer
/// for zero-parse decoding on the Canvas frontend.
#[must_use]
pub fn compute_treemap_binary(
    arena: &FileArena,
    root_id: NodeId,
    width: f32,
    height: f32,
    metric: SizeMetric,
    category_filter: Option<FileCategory>,
    max_depth: u8,
) -> Vec<u8> {
    if width < 4.0 || height < 4.0 || arena.nodes.get(root_id as usize).is_none() {
        return Vec::new();
    }

    let mut out = Vec::with_capacity(4096 * RECT_STRIDE);
    let bounds = Rect {
        x: 0.0,
        y: 0.0,
        w: width,
        h: height,
    };

    layout_children(
        arena,
        root_id,
        bounds,
        0,
        max_depth.clamp(1, 5),
        metric,
        category_filter,
        &mut out,
    );

    out
}

#[allow(clippy::too_many_arguments)]
fn layout_children(
    arena: &FileArena,
    parent_id: NodeId,
    bounds: Rect,
    depth: u8,
    max_depth: u8,
    metric: SizeMetric,
    category_filter: Option<FileCategory>,
    out: &mut Vec<u8>,
) {
    if out.len() / RECT_STRIDE >= MAX_RECTS || bounds.w < MIN_RECT_DIM || bounds.h < MIN_RECT_DIM {
        return;
    }

    let parent = &arena.nodes[parent_id as usize];
    if parent.children.is_empty() {
        return;
    }

    let mut items: Vec<Item> = Vec::with_capacity(parent.children.len().min(512));
    let mut total_size: u64 = 0;

    for &cid in &parent.children {
        let child = &arena.nodes[cid as usize];
        if child.is_deleted() {
            continue;
        }
        if let Some(cat) = category_filter
            && !child.is_dir()
            && child.category != cat
        {
            continue;
        }
        let sz = child.size(metric);
        if sz == 0 {
            continue;
        }
        total_size = total_size.saturating_add(sz);
        items.push(Item { id: cid, size: sz });
    }

    if total_size == 0 || items.is_empty() {
        return;
    }

    // Ensure descending order for squarification (already sorted for Disk, re-sort for Logical)
    if metric == SizeMetric::Logical && items.len() > 1 {
        items.sort_unstable_by_key(|b| std::cmp::Reverse(b.size));
    }

    squarify(
        arena,
        &items,
        total_size,
        bounds,
        depth,
        max_depth,
        metric,
        category_filter,
        out,
    );
}

#[allow(clippy::too_many_arguments)]
fn squarify(
    arena: &FileArena,
    items: &[Item],
    mut remaining_size: u64,
    mut bounds: Rect,
    depth: u8,
    max_depth: u8,
    metric: SizeMetric,
    category_filter: Option<FileCategory>,
    out: &mut Vec<u8>,
) {
    let mut idx = 0;
    while idx < items.len() && remaining_size > 0 && out.len() / RECT_STRIDE < MAX_RECTS {
        if bounds.w < MIN_RECT_DIM || bounds.h < MIN_RECT_DIM {
            break;
        }

        let horizontal = bounds.w >= bounds.h;
        let short_side = if horizontal { bounds.h } else { bounds.w };
        let total_area = bounds.w * bounds.h;
        let scale = total_area / remaining_size as f32;

        let mut row_end = idx + 1;
        let mut row_sum = items[idx].size;
        let mut best_worst = worst_aspect(
            items[idx..row_end].iter().map(|i| i.size as f32 * scale),
            row_sum as f32 * scale,
            short_side,
        );

        while row_end < items.len() {
            let next_sum = row_sum + items[row_end].size;
            let next_worst = worst_aspect(
                items[idx..=row_end].iter().map(|i| i.size as f32 * scale),
                next_sum as f32 * scale,
                short_side,
            );
            if next_worst <= best_worst {
                row_sum = next_sum;
                best_worst = next_worst;
                row_end += 1;
            } else {
                break;
            }
        }

        let row_area = row_sum as f32 * scale;
        let row_thickness = (row_area / short_side).max(0.0);

        let mut offset = 0.0f32;
        for item in &items[idx..row_end] {
            if out.len() / RECT_STRIDE >= MAX_RECTS {
                break;
            }
            let frac = item.size as f32 / row_sum as f32;
            let len = frac * short_side;
            let rect = if horizontal {
                Rect {
                    x: bounds.x,
                    y: bounds.y + offset,
                    w: row_thickness,
                    h: len,
                }
            } else {
                Rect {
                    x: bounds.x + offset,
                    y: bounds.y,
                    w: len,
                    h: row_thickness,
                }
            };
            offset += len;

            if rect.w < MIN_RECT_DIM || rect.h < MIN_RECT_DIM {
                continue;
            }

            let node = &arena.nodes[item.id as usize];
            push_rect(
                out,
                rect,
                item.id,
                item.size,
                node.category as u8,
                depth,
                node.kind,
                node.flags.bits() as u8,
            );

            // Recurse into large enough directories to show nested structure
            if node.kind == NodeKind::Directory
                && depth + 1 < max_depth
                && rect.w > 28.0
                && rect.h > HEADER_HEIGHT + 14.0
            {
                let inner = Rect {
                    x: rect.x + PAD,
                    y: rect.y + HEADER_HEIGHT,
                    w: rect.w - PAD * 2.0,
                    h: rect.h - HEADER_HEIGHT - PAD,
                };
                layout_children(
                    arena,
                    item.id,
                    inner,
                    depth + 1,
                    max_depth,
                    metric,
                    category_filter,
                    out,
                );
            }
        }

        // Shrink remaining bounds
        if horizontal {
            bounds.x += row_thickness;
            bounds.w = (bounds.w - row_thickness).max(0.0);
        } else {
            bounds.y += row_thickness;
            bounds.h = (bounds.h - row_thickness).max(0.0);
        }

        remaining_size = remaining_size.saturating_sub(row_sum);
        idx = row_end;
    }
}

#[inline]
fn worst_aspect(areas: impl Iterator<Item = f32>, sum_area: f32, side: f32) -> f32 {
    if sum_area <= 0.0 || side <= 0.0 {
        return f32::INFINITY;
    }
    let s2 = side * side;
    let sum2 = sum_area * sum_area;
    let mut worst = 0.0f32;
    for a in areas {
        if a <= 0.0 {
            continue;
        }
        let r1 = (s2 * a) / sum2;
        let r2 = sum2 / (s2 * a);
        let ratio = r1.max(r2);
        if ratio > worst {
            worst = ratio;
        }
    }
    worst
}

#[inline]
#[allow(clippy::too_many_arguments)]
fn push_rect(
    out: &mut Vec<u8>,
    r: Rect,
    node_id: NodeId,
    size: u64,
    category: u8,
    depth: u8,
    kind: NodeKind,
    flags: u8,
) {
    out.extend_from_slice(&r.x.to_le_bytes());
    out.extend_from_slice(&r.y.to_le_bytes());
    out.extend_from_slice(&r.w.to_le_bytes());
    out.extend_from_slice(&r.h.to_le_bytes());
    out.extend_from_slice(&node_id.to_le_bytes());
    out.extend_from_slice(&size.to_le_bytes());
    out.push(category);
    out.push(depth);
    out.push(kind as u8);
    out.push(flags);
}

/// Renders a self-contained dark-mode SVG treemap from `compute_treemap_binary`
/// with category colors, labels on sufficiently large blocks, and hover tooltips.
#[must_use]
pub fn render_treemap_svg(
    arena: &FileArena,
    root_id: NodeId,
    width: f32,
    height: f32,
    metric: SizeMetric,
    max_depth: u8,
) -> String {
    use std::fmt::Write;

    let w = width.clamp(200.0, 4096.0);
    let h = height.clamp(120.0, 4096.0);
    let bytes = compute_treemap_binary(arena, root_id, w, h, metric, None, max_depth);

    let mut svg = String::with_capacity(bytes.len() * 4 + 512);
    let _ = writeln!(
        svg,
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {w:.0} {h:.0}" width="{w:.0}" height="{h:.0}" style="background:#09090b;font-family:system-ui,-apple-system,sans-serif">"##
    );

    for chunk in bytes.as_chunks::<RECT_STRIDE>().0 {
        let x = f32::from_le_bytes(chunk[0..4].try_into().unwrap());
        let y = f32::from_le_bytes(chunk[4..8].try_into().unwrap());
        let rw = f32::from_le_bytes(chunk[8..12].try_into().unwrap());
        let rh = f32::from_le_bytes(chunk[12..16].try_into().unwrap());
        let node_id = u32::from_le_bytes(chunk[16..20].try_into().unwrap());
        let size = u64::from_le_bytes(chunk[20..28].try_into().unwrap());
        let cat_idx = chunk[28];
        let kind = chunk[30];

        let fill = if kind == NodeKind::Directory as u8 {
            "#18181b"
        } else {
            category_hex_color(cat_idx)
        };
        let stroke = if kind == NodeKind::Directory as u8 {
            "#3f3f46"
        } else {
            "#09090b"
        };

        let name = xml_escape(arena.node_name(node_id));
        let full_path = xml_escape(&arena.full_path(node_id).to_string_lossy());
        let size_label = format_svg_bytes(size);

        let _ = write!(
            svg,
            r##"<g><title>{full_path} ({size_label})</title><rect x="{x:.1}" y="{y:.1}" width="{rw:.1}" height="{rh:.1}" rx="2" fill="{fill}" stroke="{stroke}" stroke-width="1" fill-opacity="0.88"/>"##
        );

        if rw >= 64.0 && rh >= 22.0 {
            let max_chars = ((rw - 10.0) / 6.5).max(4.0) as usize;
            let raw_name = arena.node_name(node_id);
            let truncated = if raw_name.chars().count() > max_chars {
                let mut s: String = raw_name.chars().take(max_chars.saturating_sub(1)).collect();
                s.push('…');
                xml_escape(&s)
            } else {
                name
            };
            let tx = x + 5.0;
            let ty = y + 14.0;
            let _ = write!(
                svg,
                r##"<text x="{tx:.1}" y="{ty:.1}" fill="#fafafa" font-size="11" font-weight="600">{truncated}</text>"##
            );
            if rh >= 36.0 && kind != NodeKind::Directory as u8 {
                let ty2 = y + 28.0;
                let _ = write!(
                    svg,
                    r##"<text x="{tx:.1}" y="{ty2:.1}" fill="#e4e4e7" font-size="10" opacity="0.85">{size_label}</text>"##
                );
            }
        }

        svg.push_str("</g>\n");
    }

    svg.push_str("</svg>\n");
    svg
}

fn category_hex_color(cat: u8) -> &'static str {
    match cat {
        0 => "#ef4444", // video
        1 => "#f97316", // disk_image
        2 => "#f59e0b", // archive
        3 => "#10b981", // build_artifact
        4 => "#06b6d4", // image
        5 => "#3b82f6", // audio
        6 => "#6366f1", // application
        7 => "#a855f7", // document
        8 => "#ec4899", // system_cache
        _ => "#64748b", // other
    }
}

fn xml_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

fn format_svg_bytes(bytes: u64) -> String {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::arena::NodeFlags;
    use std::path::PathBuf;

    #[test]
    fn computes_binary_treemap_rects() {
        let mut arena = FileArena::new(PathBuf::from("/tmp/root"));
        arena.push_node(0, "a.mp4", NodeKind::File, 600, 600, 0, NodeFlags::empty());
        arena.push_node(0, "b.zip", NodeKind::File, 400, 400, 0, NodeFlags::empty());
        arena.finalize();

        let bytes = compute_treemap_binary(&arena, 0, 800.0, 600.0, SizeMetric::Disk, None, 2);
        assert_eq!(bytes.len(), 2 * RECT_STRIDE);

        let svg = render_treemap_svg(&arena, 0, 800.0, 600.0, SizeMetric::Disk, 2);
        assert!(svg.starts_with("<svg "));
        assert!(svg.contains("a.mp4"));
        assert!(svg.contains("</svg>"));
    }
}
