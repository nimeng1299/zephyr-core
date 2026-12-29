//! File integrity, cache reuse and publication of completed downloads.
use super::{Download, InstallResult, invalid};
use crate::api::download::DownloadPool;
use aws_lc_rs::digest::{self, Context, SHA1_FOR_LEGACY_USE_ONLY};
use std::collections::{BTreeMap, btree_map::Entry};
use std::fmt::Write as _;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use tempfile::{NamedTempFile, TempPath};

pub(super) fn check_name(name: &str) -> InstallResult<()> {
    if name.is_empty() || name.contains(['/', '\\', ':', '\0']) || name.ends_with(['.', ' ']) {
        return Err(invalid(format!("invalid Minecraft file name: {name:?}")));
    }
    Ok(())
}

/// Only accept relative slash-separated metadata paths, including on Windows.
pub(super) fn child(root: &Path, relative: &str) -> InstallResult<PathBuf> {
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

pub(super) fn check_hash(hash: &str) -> InstallResult<()> {
    if hash.len() != 40 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(invalid(format!("invalid SHA-1: {hash:?}")));
    }
    Ok(())
}

// SHA-1 is the checksum specified by Mojang's version and asset manifests.
fn hex(digest: digest::Digest) -> String {
    let mut hex = String::with_capacity(40);
    for byte in digest.as_ref() {
        write!(hex, "{byte:02x}").unwrap();
    }
    hex
}

pub(super) fn sha1(bytes: &[u8]) -> String {
    hex(digest::digest(&SHA1_FOR_LEGACY_USE_ONLY, bytes))
}

fn matches_file(path: &Path, download: &Download) -> io::Result<bool> {
    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e),
    };
    if file.metadata()?.len() != download.size {
        return Ok(false);
    }
    let mut digest = Context::new(&SHA1_FOR_LEGACY_USE_ONLY);
    let mut buf = [0; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        digest.update(&buf[..n]);
    }
    Ok(hex(digest.finish()).eq_ignore_ascii_case(&download.sha1))
}

fn temporary(path: &Path) -> io::Result<NamedTempFile> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("missing parent directory"))?;
    fs::create_dir_all(parent)?;
    NamedTempFile::new_in(parent)
}

/// Write in the destination directory so replacing an existing file is atomic.
pub(super) fn write(path: &Path, mut input: impl Read) -> io::Result<()> {
    let mut temp = temporary(path)?;
    io::copy(&mut input, &mut temp)?;
    temp.persist(path)?;
    Ok(())
}

fn prepare(path: &Path, file: &Download) -> io::Result<Option<TempPath>> {
    if matches_file(path, file)? {
        return Ok(None);
    }
    // The pool opens and truncates its destination. Give it only a temporary path.
    Ok(Some(temporary(path)?.into_temp_path()))
}

/// The client and asset index must be available before installation can continue.
pub(super) fn download_required(
    pool: &DownloadPool,
    files: impl IntoIterator<Item = (PathBuf, Download)>,
) -> InstallResult<()> {
    let failures = download(pool, files, |_, _| {})?;
    if let Some((path, error)) = failures.into_iter().next() {
        return Err(invalid(format!("download {}: {error}", path.display())));
    }
    Ok(())
}

/// Invalid metadata aborts the batch. Individual file failures are returned by path.
/// Keep the number of pending temporary files bounded even for large asset indexes.
/// The private pool returns results in the same order as the scheduled paths.
pub(super) fn download(
    pool: &DownloadPool,
    files: impl IntoIterator<Item = (PathBuf, Download)>,
    mut on_batch: impl FnMut(usize, usize),
) -> InstallResult<BTreeMap<PathBuf, String>> {
    let mut unique = BTreeMap::<_, Download>::new();
    for (path, file) in files {
        check_hash(&file.sha1)?;
        match unique.entry(path) {
            Entry::Vacant(entry) => {
                entry.insert(file);
            }
            Entry::Occupied(entry) => {
                let prev = entry.get();
                if prev.sha1 != file.sha1 || prev.size != file.size {
                    return Err(invalid(format!(
                        "conflicting downloads for {}",
                        entry.key().display()
                    )));
                }
            }
        }
    }
    const BATCH: usize = 64;
    let total = unique.len();
    let mut failures = BTreeMap::new();
    while !unique.is_empty() {
        let mut targets = Vec::new();
        for _ in 0..BATCH {
            let Some((path, file)) = unique.pop_first() else {
                break;
            };
            let temp = match prepare(&path, &file) {
                Ok(None) => continue,
                Ok(Some(temp)) => temp,
                Err(error) => {
                    failures.insert(path, error.to_string());
                    continue;
                }
            };
            targets.push(path.clone());
            pool.add_file_task(
                file.url.clone(),
                temp.to_path_buf(),
                move |_| -> io::Result<()> {
                    if !matches_file(&temp, &file)? {
                        return Err(io::Error::other("size or SHA-1 mismatch"));
                    }
                    temp.persist(path)?;
                    Ok(())
                },
            );
        }
        for (path, (_, result)) in targets.into_iter().zip(pool.download_results()) {
            if let Err(error) = result {
                failures.insert(path, error.to_string());
            }
        }
        if total > BATCH {
            on_batch(total - unique.len(), total);
        }
    }
    Ok(failures)
}
