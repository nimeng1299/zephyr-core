use super::invalid;
use crate::error::ZephyrError;
use std::path::{Path, PathBuf};
use std::{fs, io};

pub(super) fn check_name(name: &str) -> Result<(), ZephyrError> {
    if name.is_empty() || name.contains(['/', '\\', ':', '\0']) || name.ends_with(['.', ' ']) {
        return Err(invalid(format!("invalid Minecraft file name: {name:?}")));
    }
    Ok(())
}

/// Only accept relative slash-separated metadata paths, including on Windows.
pub(super) fn child(root: &Path, relative: &str) -> Result<PathBuf, ZephyrError> {
    let mut path = root.to_owned();
    for part in relative.split('/') {
        check_name(part)?;
        path.push(part);
        if path.is_symlink() {
            return Err(invalid(format!("unexpected symlink: {}", path.display())));
        }
    }
    Ok(path)
}

// A pre-existing link or Windows junction must not redirect our writes.
pub(super) fn ensure_directory(path: &Path) -> io::Result<()> {
    if let Err(e) = fs::create_dir(path)
        && (e.kind() != io::ErrorKind::AlreadyExists || !is_real_directory(path)?)
    {
        return Err(io::Error::new(e.kind(), format!("{}: {e}", path.display())));
    }
    Ok(())
}

pub(super) fn is_real_directory(path: &Path) -> io::Result<bool> {
    let meta = match path.symlink_metadata() {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e),
    };
    #[cfg(windows)]
    let linked = std::os::windows::fs::MetadataExt::file_attributes(&meta) & 0x400 != 0;
    #[cfg(not(windows))]
    let linked = meta.is_symlink();
    Ok(meta.is_dir() && !linked)
}

// Loader profiles can specify just group:artifact:version[:classifier][@extension].
pub(super) fn maven_path(coordinate: &str) -> Result<String, ZephyrError> {
    let (name, ext) = coordinate.split_once('@').unwrap_or((coordinate, "jar"));
    let parts: Vec<_> = name.split(':').collect();
    let [group, artifact, version, rest @ ..] = parts.as_slice() else {
        return Err(invalid(format!("invalid library coordinate: {coordinate}")));
    };
    if rest.len() > 1 || parts.iter().any(|s| s.is_empty()) || ext.is_empty() {
        return Err(invalid(format!("invalid library coordinate: {coordinate}")));
    }
    let group = group.replace('.', "/");
    let suffix = rest.first().map(|s| format!("-{s}")).unwrap_or_default();
    Ok(format!(
        "{group}/{artifact}/{version}/{artifact}-{version}{suffix}.{ext}"
    ))
}
