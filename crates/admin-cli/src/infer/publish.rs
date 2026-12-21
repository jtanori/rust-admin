//! Atomic publishing of a generated module.
//!
//! The module is rendered in full before anything touches the destination, then
//! staged in the destination directory and published with `persist_noclobber`
//! (a link-based publish that fails instead of replacing an existing file).
//! `--force` upgrades to an atomic replace of the explicitly named output only.

use std::io::Write;
use std::path::{Path, PathBuf};

/// Writes `source` to `destination`. Never leaves a partial destination behind:
/// the temporary staging file is created in the same directory and removed when
/// publishing fails.
pub fn publish(destination: &Path, source: &str, force: bool) -> Result<PathBuf, String> {
    if destination.is_dir() {
        return Err(format!(
            "{} is a directory; --out must name a file",
            destination.display()
        ));
    }
    let parent = match destination.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    };
    if !parent.is_dir() {
        return Err(format!(
            "{} does not exist; create the directory first",
            parent.display()
        ));
    }
    if !force && destination.exists() {
        return Err(format!(
            "{} already exists; pass --force to replace it",
            destination.display()
        ));
    }

    let mut temporary = tempfile::Builder::new()
        .prefix(".cargo-admin-infer-")
        .suffix(".rs")
        .tempfile_in(parent)
        .map_err(|error| format!("could not stage a file in {}: {error}", parent.display()))?;
    temporary
        .write_all(source.as_bytes())
        .and_then(|()| temporary.flush())
        .and_then(|()| temporary.as_file().sync_all())
        .map_err(|error| format!("could not write the staged module: {error}"))?;

    let published = if force {
        temporary.persist(destination)
    } else {
        temporary.persist_noclobber(destination)
    };
    published.map_err(|error| {
        if error.error.kind() == std::io::ErrorKind::AlreadyExists {
            format!(
                "{} already exists; pass --force to replace it",
                destination.display()
            )
        } else {
            format!(
                "could not publish {}: {}",
                destination.display(),
                error.error
            )
        }
    })?;
    Ok(destination.to_path_buf())
}

/// Files staged beside `directory`, for tests that assert cleanup.
#[cfg(test)]
fn staging_entries(directory: &Path) -> Vec<String> {
    std::fs::read_dir(directory)
        .map(|entries| {
            entries
                .filter_map(|entry| entry.ok())
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .filter(|name| name.starts_with(".cargo-admin-infer-"))
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn writes_a_new_file_and_leaves_no_staging_files() {
        let directory = tempfile::tempdir().unwrap();
        let destination = directory.path().join("customers.rs");
        publish(&destination, "pub struct Customers;\n", false).unwrap();
        assert_eq!(
            fs::read_to_string(&destination).unwrap(),
            "pub struct Customers;\n"
        );
        assert!(staging_entries(directory.path()).is_empty());
    }

    #[test]
    fn refuses_to_clobber_without_force() {
        let directory = tempfile::tempdir().unwrap();
        let destination = directory.path().join("customers.rs");
        fs::write(&destination, "original").unwrap();
        let error = publish(&destination, "replacement", false).unwrap_err();
        assert!(error.contains("already exists"));
        assert!(error.contains("--force"));
        assert_eq!(fs::read_to_string(&destination).unwrap(), "original");
        assert!(staging_entries(directory.path()).is_empty());
    }

    #[test]
    fn replaces_only_the_named_output_with_force() {
        let directory = tempfile::tempdir().unwrap();
        let destination = directory.path().join("customers.rs");
        let other = directory.path().join("invoices.rs");
        fs::write(&destination, "original").unwrap();
        fs::write(&other, "untouched").unwrap();
        publish(&destination, "replacement", true).unwrap();
        assert_eq!(fs::read_to_string(&destination).unwrap(), "replacement");
        assert_eq!(fs::read_to_string(&other).unwrap(), "untouched");
        assert!(staging_entries(directory.path()).is_empty());
    }

    #[test]
    fn missing_directory_is_reported_and_creates_nothing() {
        let directory = tempfile::tempdir().unwrap();
        let destination = directory.path().join("missing/customers.rs");
        let error = publish(&destination, "body", false).unwrap_err();
        assert!(error.contains("does not exist"));
        assert!(!directory.path().join("missing").exists());
        assert!(staging_entries(directory.path()).is_empty());
    }

    #[test]
    fn directories_are_rejected() {
        let directory = tempfile::tempdir().unwrap();
        let error = publish(directory.path(), "body", true).unwrap_err();
        assert!(error.contains("is a directory"));
    }
}
