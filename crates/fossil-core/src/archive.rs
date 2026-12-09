use std::fs::{self, File};
use std::path::{Path, PathBuf};

use flate2::Compression;
use flate2::write::GzEncoder;
use serde::Serialize;

use crate::ops;

#[derive(Clone, Debug, Serialize)]
pub struct ArchiveResult {
    pub source_path: String,
    pub archive_path: String,
    pub original_bytes: u64,
    pub archived_bytes: u64,
    pub saved_bytes: i64,
    pub compression_ratio: f64,
    pub trashed_original: bool,
}

/// Archives a file or directory to a `.tar.gz` file. When `trash_original` is `true`,
/// the source is safely moved to the OS Trash only after verifying the archive succeeded.
pub fn archive_path(
    source: &Path,
    output: Option<&Path>,
    trash_original: bool,
) -> Result<ArchiveResult, String> {
    if ops::is_protected_path(source) {
        return Err(format!(
            "Refusing to archive protected system path: {}",
            source.display()
        ));
    }
    if !source.exists() {
        return Err(format!("Path does not exist: {}", source.display()));
    }

    let archive_dest = match output {
        Some(p) => p.to_path_buf(),
        None => default_archive_dest(source)?,
    };

    if archive_dest.exists() {
        return Err(format!(
            "Archive destination already exists: {}",
            archive_dest.display()
        ));
    }

    if let Some(parent) = archive_dest.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create output directory: {e}"))?;
    }

    let original_bytes = compute_source_bytes(source);
    let base_name = source
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("archive");

    // Write `.tar.gz` and finalize completely before checking size or trashing source
    {
        let out_file = File::create(&archive_dest)
            .map_err(|e| format!("Failed to create archive {}: {e}", archive_dest.display()))?;
        let encoder = GzEncoder::new(out_file, Compression::default());
        let mut tar_builder = tar::Builder::new(encoder);
        tar_builder.follow_symlinks(false);

        if source.is_dir() {
            tar_builder
                .append_dir_all(base_name, source)
                .map_err(|e| format!("Failed archiving directory {}: {e}", source.display()))?;
        } else {
            tar_builder
                .append_path_with_name(source, base_name)
                .map_err(|e| format!("Failed archiving file {}: {e}", source.display()))?;
        }

        let encoder = tar_builder
            .into_inner()
            .map_err(|e| format!("Failed finalizing tar archive: {e}"))?;
        encoder
            .finish()
            .map_err(|e| format!("Failed finishing gzip stream: {e}"))?;
    }

    let archived_bytes = fs::metadata(&archive_dest)
        .map_err(|e| format!("Failed verifying archive {}: {e}", archive_dest.display()))?
        .len();

    if archived_bytes == 0 {
        return Err("Archive verification failed: output file is empty".to_owned());
    }

    let mut trashed = false;
    if trash_original {
        ops::trash_paths(&[source.to_path_buf()])?;
        trashed = true;
    }

    let saved_bytes = (original_bytes as i128 - archived_bytes as i128) as i64;
    let compression_ratio = if original_bytes == 0 {
        1.0
    } else {
        archived_bytes as f64 / original_bytes as f64
    };

    Ok(ArchiveResult {
        source_path: source.to_string_lossy().into_owned(),
        archive_path: archive_dest.to_string_lossy().into_owned(),
        original_bytes,
        archived_bytes,
        saved_bytes,
        compression_ratio,
        trashed_original: trashed,
    })
}

fn default_archive_dest(source: &Path) -> Result<PathBuf, String> {
    let parent = source
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let name = source
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| format!("Cannot derive archive name from {}", source.display()))?;
    Ok(parent.join(format!("{name}.tar.gz")))
}

fn compute_source_bytes(path: &Path) -> u64 {
    if path.is_file() {
        return fs::metadata(path).map_or(0, |m| m.len());
    }
    let mut total = 0u64;
    for entry in jwalk::WalkDir::new(path).skip_hidden(false).into_iter() {
        if let Ok(ent) = entry
            && ent.file_type().is_file()
            && let Ok(meta) = ent.metadata()
        {
            total = total.saturating_add(meta.len());
        }
    }
    total
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn archives_directory_and_compresses_data() {
        let dir = tempdir().unwrap();
        let src = dir.path().join("logs");
        fs::create_dir_all(&src).unwrap();
        // Highly compressible repeated text
        fs::write(
            src.join("app.log"),
            "INFO hello fossil archive test\n".repeat(500),
        )
        .unwrap();

        let res = archive_path(&src, None, false).unwrap();
        assert!(Path::new(&res.archive_path).exists());
        assert!(res.archived_bytes > 0);
        assert!(res.archived_bytes < res.original_bytes);
        assert!(!res.trashed_original);
        assert!(src.exists());
    }

    #[test]
    fn rejects_protected_paths() {
        let err = archive_path(Path::new("/"), None, false).unwrap_err();
        assert!(err.contains("protected"));
    }
}
