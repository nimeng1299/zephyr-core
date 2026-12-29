use serde_json::Value;
use std::fs::File;
use std::io::{self, BufReader, Read};
use std::path::Path;
use zip::ZipArchive;

/// Modern client JARs carry the original game ID even after a launcher renames them.
pub(super) fn client_version(path: &Path) -> io::Result<Option<String>> {
    const LIMIT: u64 = 64 * 1024;
    let Ok(mut jar) = ZipArchive::new(BufReader::new(File::open(path)?)) else {
        return Ok(None);
    };
    if jar
        .index_for_name("net/minecraft/client/main/Main.class")
        .is_none()
    {
        return Ok(None);
    }
    let Ok(entry) = jar.by_name("version.json") else {
        return Ok(None);
    };
    // Bound actual decompressed data, even if the ZIP size field is incorrect.
    let mut data = Vec::new();
    if entry.take(LIMIT + 1).read_to_end(&mut data).is_err() || data.len() as u64 > LIMIT {
        return Ok(None);
    }
    let Ok(version) = serde_json::from_slice::<Value>(&data) else {
        return Ok(None);
    };
    Ok(version["id"]
        .as_str()
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(str::to_owned))
}
