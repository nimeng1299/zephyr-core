use super::files;
use std::fs::File;
use std::io::{self, BufReader};
use std::path::Path;
use zip::ZipArchive;

pub(super) fn extract(archive: &Path, natives: &Path, exclude: &[String]) -> io::Result<()> {
    let mut jar = ZipArchive::new(BufReader::new(File::open(archive)?))?;
    for i in 0..jar.len() {
        let mut entry = jar.by_index(i)?;
        if !entry.is_file() {
            continue;
        }
        let name = entry.name()?;
        if name.starts_with("META-INF/") || exclude.iter().any(|prefix| name.starts_with(prefix)) {
            continue;
        }
        // New LWJGL jars store binaries in OS/architecture subfolders. Java's
        // native search path points directly at the requested natives directory.
        let path = entry
            .enclosed_name()
            .ok_or_else(|| io::Error::other(format!("invalid entry: {name}")))?;
        let filename = path
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or_else(|| io::Error::other(format!("invalid entry: {name}")))?;
        let versioned_so = filename.rsplit_once(".so.").is_some_and(|(_, version)| {
            version
                .split('.')
                .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
        });
        if !versioned_so
            && ![".dll", ".dylib", ".jnilib", ".so"]
                .iter()
                .any(|ext| filename.ends_with(ext))
        {
            continue;
        }
        let target = files::child(natives, filename).map_err(io::Error::other)?;
        files::write(&target, &mut entry)?;
    }
    Ok(())
}
