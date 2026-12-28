use super::{Download, InstallResult, Paths, files, invalid};
use crate::api::download::DownloadPool;
use serde::Deserialize;
use std::collections::HashMap;
use std::fs::File;
use std::io::BufReader;
use std::path::Path;

#[derive(Deserialize)]
pub(super) struct AssetIndex {
    pub(super) objects: HashMap<String, Object>,
    #[serde(default, rename = "virtual")]
    virtual_assets: bool,
    #[serde(default)]
    map_to_resources: bool,
}

#[derive(Deserialize)]
pub(super) struct Object {
    hash: String,
    size: u64,
}

pub(super) fn install(
    pool: &DownloadPool,
    paths: &Paths<'_>,
    index: &Path,
    id: &str,
    base: &str,
    on_batch: impl FnMut(usize, usize),
) -> InstallResult<()> {
    let file = File::open(index).map_err(|e| invalid(format!("{}: {e}", index.display())))?;
    let index: AssetIndex = serde_json::from_reader(BufReader::new(file))
        .map_err(|e| invalid(format!("invalid asset index {id}: {e}")))?;
    let objects = files::child(paths.assets, "objects")?;
    let mut downloads = Vec::with_capacity(index.objects.len());
    let mut copies = Vec::new();
    for (name, object) in index.objects {
        let hash = object.hash;
        files::check_hash(&hash)?;
        let relative = format!("{}/{hash}", &hash[..2]);
        let source = files::child(&objects, &relative)?;
        // Legacy indexes can refer to a single object by multiple logical names.
        if index.virtual_assets {
            let target = files::child(paths.assets, &format!("virtual/{id}/{name}"))?;
            copies.push((source.clone(), target));
        }
        if index.map_to_resources {
            let target = files::child(paths.game, &format!("resources/{name}"))?;
            copies.push((source.clone(), target));
        }
        downloads.push((
            source,
            Download {
                url: format!("{base}/{relative}"),
                size: object.size,
                sha1: hash,
            },
        ));
    }
    files::download(pool, downloads, on_batch)?;
    for (source, target) in copies {
        File::open(source)
            .and_then(|file| files::write(&target, file))
            .map_err(|e| invalid(format!("{}: {e}", target.display())))?;
    }
    Ok(())
}
