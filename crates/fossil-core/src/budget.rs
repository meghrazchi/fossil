use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::arena::{FileArena, NodeId, SizeMetric};
use crate::grouping;
use crate::report::{self, format_bytes};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct BudgetRules {
    pub max_total_bytes: Option<u64>,
    pub max_bloat_bytes: Option<u64>,
    pub max_bloat_ratio_percent: Option<f64>,
    pub max_single_file_bytes: Option<u64>,
    pub min_health_score: Option<u8>,
    pub min_volume_free_percent: Option<f64>,
}

impl BudgetRules {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.max_total_bytes.is_none()
            && self.max_bloat_bytes.is_none()
            && self.max_bloat_ratio_percent.is_none()
            && self.max_single_file_bytes.is_none()
            && self.min_health_score.is_none()
            && self.min_volume_free_percent.is_none()
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct BudgetViolation {
    pub rule: String,
    pub limit_display: String,
    pub actual_display: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub offending_path: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct BudgetReport {
    pub root_path: String,
    pub passed: bool,
    pub rules_checked: usize,
    pub health_score: u8,
    pub total_bytes: u64,
    pub bloat_bytes: u64,
    pub violations: Vec<BudgetViolation>,
}

/// Parses human-readable byte sizes like `"500MB"`, `"10.5 GB"`, `"4KiB"`, `"1024"`.
pub fn parse_human_size(input: &str) -> Result<u64, String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err("Empty size value".to_owned());
    }

    let split_idx = trimmed
        .find(|c: char| !c.is_ascii_digit() && c != '.')
        .unwrap_or(trimmed.len());
    let num_str = trimmed[..split_idx].trim();
    let unit_str = trimmed[split_idx..].trim().to_ascii_uppercase();

    let num: f64 = num_str
        .parse()
        .map_err(|_| format!("Invalid numeric size: '{input}'"))?;
    if !num.is_finite() || num < 0.0 {
        return Err(format!("Size must be non-negative: '{input}'"));
    }

    let mult: f64 = match unit_str.as_str() {
        "" | "B" => 1.0,
        "K" | "KB" | "KIB" => 1024.0,
        "M" | "MB" | "MIB" => 1024.0 * 1024.0,
        "G" | "GB" | "GIB" => 1024.0 * 1024.0 * 1024.0,
        "T" | "TB" | "TIB" => 1024.0 * 1024.0 * 1024.0 * 1024.0,
        _ => return Err(format!("Unknown size unit '{unit_str}' in '{input}'")),
    };

    Ok((num * mult).round() as u64)
}

/// Loads a `.fossilbudget.toml` file (simple `key = value` format, `#` comments allowed).
pub fn load_budget_file(path: &Path) -> Result<BudgetRules, String> {
    let content = fs::read_to_string(path)
        .map_err(|e| format!("Failed to read budget file {}: {e}", path.display()))?;
    parse_budget_toml(&content)
}

/// Parses `.fossilbudget.toml` content into `BudgetRules`.
pub fn parse_budget_toml(content: &str) -> Result<BudgetRules, String> {
    let mut rules = BudgetRules::default();

    for (line_no, raw_line) in content.lines().enumerate() {
        let line = raw_line.split('#').next().unwrap_or("").trim();
        if line.is_empty() || line.starts_with('[') {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            return Err(format!(
                "Invalid budget config syntax at line {}",
                line_no + 1
            ));
        };
        let key = k.trim();
        let val = v.trim().trim_matches('"').trim_matches('\'');

        match key {
            "max_total" | "max_total_bytes" => {
                rules.max_total_bytes = Some(parse_human_size(val)?);
            }
            "max_bloat" | "max_bloat_bytes" => {
                rules.max_bloat_bytes = Some(parse_human_size(val)?);
            }
            "max_bloat_ratio_percent" | "max_bloat_percent" => {
                rules.max_bloat_ratio_percent = Some(
                    val.parse::<f64>()
                        .map_err(|_| format!("Invalid float for {key}: '{val}'"))?,
                );
            }
            "max_single_file" | "max_single_file_bytes" => {
                rules.max_single_file_bytes = Some(parse_human_size(val)?);
            }
            "min_health_score" | "min_health" => {
                rules.min_health_score = Some(
                    val.parse::<u8>()
                        .map_err(|_| format!("Invalid score (0-100) for {key}: '{val}'"))?,
                );
            }
            "min_volume_free_percent" | "min_free_percent" => {
                rules.min_volume_free_percent = Some(
                    val.parse::<f64>()
                        .map_err(|_| format!("Invalid float for {key}: '{val}'"))?,
                );
            }
            _ => {
                return Err(format!(
                    "Unknown budget rule '{key}' at line {}",
                    line_no + 1
                ));
            }
        }
    }

    Ok(rules)
}

/// Evaluates `BudgetRules` against a scanned `FileArena`.
#[must_use]
pub fn evaluate_budget(
    arena: &FileArena,
    root_id: NodeId,
    metric: SizeMetric,
    rules: &BudgetRules,
) -> BudgetReport {
    let health = report::compute_storage_health(arena, root_id, metric);
    let total_bytes = arena.nodes[root_id as usize].size(metric);
    let bloat_bytes = health.bloat_bytes;

    let mut rules_checked = 0usize;
    let mut violations = Vec::new();

    if let Some(max_total) = rules.max_total_bytes {
        rules_checked += 1;
        if total_bytes > max_total {
            violations.push(BudgetViolation {
                rule: "max_total_bytes".to_owned(),
                limit_display: format_bytes(max_total),
                actual_display: format_bytes(total_bytes),
                message: format!(
                    "Total size {} exceeds budget limit {}",
                    format_bytes(total_bytes),
                    format_bytes(max_total)
                ),
                offending_path: Some(health.root_path.clone()),
            });
        }
    }

    if let Some(max_bloat) = rules.max_bloat_bytes {
        rules_checked += 1;
        if bloat_bytes > max_bloat {
            violations.push(BudgetViolation {
                rule: "max_bloat_bytes".to_owned(),
                limit_display: format_bytes(max_bloat),
                actual_display: format_bytes(bloat_bytes),
                message: format!(
                    "Regeneratable bloat {} exceeds budget limit {}",
                    format_bytes(bloat_bytes),
                    format_bytes(max_bloat)
                ),
                offending_path: None,
            });
        }
    }

    if let Some(max_bloat_pct) = rules.max_bloat_ratio_percent {
        rules_checked += 1;
        if health.bloat_percent > max_bloat_pct {
            violations.push(BudgetViolation {
                rule: "max_bloat_ratio_percent".to_owned(),
                limit_display: format!("{max_bloat_pct:.1}%"),
                actual_display: format!("{:.1}%", health.bloat_percent),
                message: format!(
                    "Bloat ratio {:.1}% exceeds limit {:.1}%",
                    health.bloat_percent, max_bloat_pct
                ),
                offending_path: None,
            });
        }
    }

    if let Some(max_file) = rules.max_single_file_bytes {
        rules_checked += 1;
        let (_, largest) =
            grouping::get_largest_files(arena, root_id, metric, None, None, None, None, 0, 1);
        if let Some(top) = largest.first() {
            let top_sz = match metric {
                SizeMetric::Disk => top.disk_size,
                SizeMetric::Logical => top.logical_size,
            };
            if top_sz > max_file {
                violations.push(BudgetViolation {
                    rule: "max_single_file_bytes".to_owned(),
                    limit_display: format_bytes(max_file),
                    actual_display: format_bytes(top_sz),
                    message: format!(
                        "Largest file '{}' ({}) exceeds single-file limit {}",
                        top.name,
                        format_bytes(top_sz),
                        format_bytes(max_file)
                    ),
                    offending_path: Some(top.path.clone()),
                });
            }
        }
    }

    if let Some(min_score) = rules.min_health_score {
        rules_checked += 1;
        if health.score < min_score {
            violations.push(BudgetViolation {
                rule: "min_health_score".to_owned(),
                limit_display: format!("{min_score}/100"),
                actual_display: format!("{}/100 ({})", health.score, health.grade),
                message: format!(
                    "Storage health score {}/100 is below minimum {min_score}/100",
                    health.score
                ),
                offending_path: None,
            });
        }
    }

    if let Some(min_free) = rules.min_volume_free_percent {
        rules_checked += 1;
        if let Some(actual_free) = health.volume_free_percent
            && actual_free < min_free
        {
            violations.push(BudgetViolation {
                rule: "min_volume_free_percent".to_owned(),
                limit_display: format!("{min_free:.1}%"),
                actual_display: format!("{actual_free:.1}%"),
                message: format!(
                    "Volume free space {actual_free:.1}% is below minimum {min_free:.1}%"
                ),
                offending_path: Some(health.root_path.clone()),
            });
        }
    }

    BudgetReport {
        root_path: health.root_path,
        passed: violations.is_empty(),
        rules_checked,
        health_score: health.score,
        total_bytes,
        bloat_bytes,
        violations,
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
    fn parses_human_sizes_and_toml() {
        assert_eq!(parse_human_size("512").unwrap(), 512);
        assert_eq!(parse_human_size("4KB").unwrap(), 4096);
        assert_eq!(parse_human_size("2.5 MB").unwrap(), 2_621_440);
        assert_eq!(parse_human_size("1GB").unwrap(), 1_073_741_824);

        let rules = parse_budget_toml(
            r#"
            # Example budget
            max_total = "10GB"
            max_single_file = "50MB"
            min_health_score = 80
            min_free_percent = 15.0
            "#,
        )
        .unwrap();
        assert_eq!(rules.max_total_bytes, Some(10 * 1_073_741_824));
        assert_eq!(rules.max_single_file_bytes, Some(50 * 1_048_576));
        assert_eq!(rules.min_health_score, Some(80));
        assert_eq!(rules.min_volume_free_percent, Some(15.0));
    }

    #[test]
    fn evaluates_passing_and_failing_budgets() {
        let dir = tempdir().unwrap();
        let nm = dir.path().join("node_modules");
        fs::create_dir_all(&nm).unwrap();
        fs::write(nm.join("dep.js"), vec![b'a'; 10_000]).unwrap();
        fs::write(dir.path().join("big.dat"), vec![b'b'; 20_000]).unwrap();

        let cancel = Arc::new(AtomicBool::new(false));
        let arena = scan_directory(
            dir.path().to_path_buf(),
            &ScanOptions::default(),
            &cancel,
            |_| {},
        )
        .unwrap();

        let pass_rules = BudgetRules {
            max_total_bytes: Some(1_000_000),
            max_single_file_bytes: Some(50_000),
            ..Default::default()
        };
        let pass_report = evaluate_budget(&arena, 0, SizeMetric::Logical, &pass_rules);
        assert!(pass_report.passed);
        assert_eq!(pass_report.rules_checked, 2);

        let fail_rules = BudgetRules {
            max_total_bytes: Some(15_000),
            max_bloat_bytes: Some(5_000),
            max_single_file_bytes: Some(15_000),
            ..Default::default()
        };
        let fail_report = evaluate_budget(&arena, 0, SizeMetric::Logical, &fail_rules);
        assert!(!fail_report.passed);
        assert_eq!(fail_report.violations.len(), 3);
    }
}
