//! Reading inputs and writing results: stdin or files in, atomic `-i` in
//! place (with an optional backup), and how an input is named in messages.

use anyhow::{Context, Result};
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Write an in-place result atomically, optionally backing up the pre-edit
/// bytes first (`-i.SUFFIX` -> `PATH.SUFFIX`, sed/perl style; bare `-i` backs
/// nothing up).
///
/// Follows symlinks so editing a symlink updates its target rather than
/// replacing the link with a regular file. Writes to a unique sibling temp
/// file, preserves permissions, syncs, and renames into place so a crash or
/// signal never leaves a truncated config file.
pub(crate) fn write_in_place(p: &Path, suffix: &Option<String>, out: &str) -> Result<()> {
    let target = match fs::symlink_metadata(p) {
        Ok(meta) if meta.file_type().is_symlink() => {
            fs::canonicalize(p).with_context(|| format!("resolving symlink {}", p.display()))?
        }
        _ => p.to_path_buf(),
    };

    if let Some(suffix) = suffix.as_deref()
        && !suffix.is_empty()
    {
        let mut backup = p.as_os_str().to_os_string();
        backup.push(suffix);
        fs::copy(&target, PathBuf::from(&backup)).with_context(|| {
            format!(
                "backing up {} to {}",
                target.display(),
                backup.to_string_lossy()
            )
        })?;
    }

    let perms = fs::metadata(&target).ok().map(|m| m.permissions());
    let parent = match target.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => dir,
        _ => Path::new("."),
    };
    let pid = std::process::id();
    let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp_name = format!(
        ".{}.edikt.{pid}.{seq}.tmp",
        target
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("file")
    );
    let tmp_path = parent.join(tmp_name);

    let write_res = (|| -> Result<()> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)
            .with_context(|| format!("creating temp file {}", tmp_path.display()))?;
        if let Some(perms) = perms {
            let _ = file.set_permissions(perms);
        }
        file.write_all(out.as_bytes())
            .with_context(|| format!("writing temp file {}", tmp_path.display()))?;
        file.sync_all()
            .with_context(|| format!("syncing temp file {}", tmp_path.display()))?;
        Ok(())
    })();

    if let Err(e) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(e);
    }

    match fs::rename(&tmp_path, &target) {
        Ok(()) => Ok(()),
        #[cfg(windows)]
        Err(_) => {
            let _ = fs::remove_file(&tmp_path);
            fs::write(&target, out).with_context(|| format!("writing {}", target.display()))
        }
        #[cfg(not(windows))]
        Err(e) => {
            let _ = fs::remove_file(&tmp_path);
            Err(e).with_context(|| format!("replacing {}", target.display()))
        }
    }
}

/// Read each input as (path, contents). No files (or `-`) means stdin.
pub(crate) fn read_inputs(files: &[String]) -> Result<Vec<(Option<PathBuf>, String)>> {
    if files.is_empty() {
        return Ok(vec![(None, read_stdin()?)]);
    }
    let mut out = Vec::new();
    for f in files {
        if f == "-" {
            out.push((None, read_stdin()?));
        } else {
            let path = PathBuf::from(f);
            let src =
                fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
            out.push((Some(path), src));
        }
    }
    Ok(out)
}

pub(crate) fn read_stdin() -> Result<String> {
    let mut buf = String::new();
    std::io::stdin()
        .read_to_string(&mut buf)
        .context("reading stdin")?;
    Ok(buf)
}

pub(crate) fn display_path(path: Option<&Path>) -> String {
    match path {
        Some(p) => p.display().to_string(),
        None => "<stdin>".to_string(),
    }
}
