use super::files::sha1 as hash;
use super::*;
use serde_json::json;
use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, Cursor, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use steppe::{Progress, Step};
use zip::{ZipWriter, write::SimpleFileOptions};

#[derive(Clone, Default)]
struct Recorder(Arc<Mutex<Vec<(u64, u64)>>>);

impl Progress for Recorder {
    fn update(&self, step: impl Step) {
        self.0.lock().unwrap().push((step.current(), step.total()));
    }
}

fn native_jar() -> Vec<u8> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for path in [
        "windows/x64/example.dll",
        "libopenal.so.1",
        "skip/ignored.dll",
        "META-INF/signed.dll",
        "module-info.class",
    ] {
        zip.start_file(path, SimpleFileOptions::default()).unwrap();
        zip.write_all(b"native").unwrap();
    }
    zip.finish().unwrap().into_inner()
}

#[test]
fn rejects_bad_client_then_reports_and_retries_library_and_asset_failures() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let addr = listener.local_addr().unwrap();
    let base = format!("http://{addr}");
    let asset_hash = hash(b"asset");
    let object = format!("{}/{asset_hash}", &asset_hash[..2]);
    let other_hash = hash(b"other");
    let other_object = format!("{}/{other_hash}", &other_hash[..2]);
    let asset = json!({"hash": asset_hash, "size": 5});
    let index = json!({
        "virtual": true, "map_to_resources": true,
        "objects": {
            "a/test.txt": asset, "b.txt": asset,
            "other.txt": {"hash": other_hash, "size": 5}
        }
    })
    .to_string()
    .into_bytes();
    let natives = native_jar();
    let file = |name: &str, data: &[u8]| json!({"url":format!("{base}/{name}"), "size":data.len(), "sha1":hash(data)});
    let mut library = file("library", b"library");
    library["path"] = json!("example/lib.jar");
    let mut classifier = file("native", &natives);
    classifier["path"] = json!("example/native.jar");
    let mut logging = file("logging", b"config");
    logging["id"] = json!("config.xml");
    let mut assets = file("index", &index);
    assets["id"] = json!("legacy");
    let version = json!({
        "id":"test", "downloads":{"client":file("client", b"client")},
        "assetIndex": assets, "logging":{"client":{"file":logging}},
        "libraries":[{
            "name":"example:lib:1",
            "downloads":{"artifact":library, "classifiers":{"native":classifier}},
            "natives":{"windows":"native", "linux":"native", "osx":"native"},
            "extract":{"exclude":["skip/"]}
        }]
    })
    .to_string()
    .into_bytes();
    let manifest = json!({
        "latest":{"release":"test", "snapshot":"test"},
        "versions":[{
            "id":"test", "type":"release", "url":format!("{base}/version"),
            "time":"now", "releaseTime":"now", "complianceLevel":1, "sha1":hash(&version)
        }]
    });
    let files = HashMap::from([
        ("/manifest".into(), manifest.to_string().into_bytes()),
        ("/version".into(), version.clone()),
        ("/client".into(), b"client".to_vec()),
        ("/index".into(), index.clone()),
        ("/library".into(), b"library".to_vec()),
        ("/logging".into(), b"config".to_vec()),
        ("/native".into(), natives),
        (format!("/objects/{object}"), b"asset".to_vec()),
        (format!("/objects/{other_object}"), b"other".to_vec()),
    ]);
    let asset_url = format!("/objects/{object}");
    let server = std::thread::spawn(move || {
        let mut hits = HashMap::new();
        for incoming in listener.incoming() {
            let mut socket = incoming.unwrap();
            let mut lines = BufReader::new(&socket).lines();
            let Some(Ok(request)) = lines.next() else {
                break;
            };
            let path = request.split_whitespace().nth(1).unwrap();
            for line in lines {
                if line.unwrap().is_empty() {
                    break;
                }
            }
            let count = hits.entry(path.to_owned()).or_insert(0);
            *count += 1;
            let (status, body): (_, &[u8]) = match (path, *count) {
                ("/client", 1) => ("200 OK", b"broken"),
                ("/library", 1) => ("404 Not Found", b""),
                ("/native", 1) => ("200 OK", b"broken"),
                (_, 1) if path == asset_url => ("200 OK", b"wrong"),
                _ => ("200 OK", &files[path]),
            };
            write!(
                socket,
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            )
            .unwrap();
            socket.write_all(body).unwrap();
        }
        hits
    });

    let root = tempfile::tempdir().unwrap();
    let paths = Paths {
        libraries: &root.path().join("libs"),
        natives: &root.path().join("native"),
        assets: &root.path().join("assets"),
        versions: &root.path().join("versions"),
    };
    let name = "生存服 1.0";
    let game = paths.versions.join(name);
    let run = |progress| {
        install(
            "test",
            name,
            &paths,
            progress,
            &format!("{base}/manifest"),
            &format!("{base}/objects"),
        )
    };
    let failed = Recorder::default();
    let error = run(failed.clone()).unwrap_err();
    assert!(error.to_string().contains("SHA-1 mismatch"));
    assert!(!game.join("生存服 1.0.jar").exists());
    assert!(!game.join("生存服 1.0.json").exists());
    let failure_steps = failed.0.lock().unwrap();
    let install_total = failure_steps[0].1;
    assert!(!failure_steps.contains(&(install_total, install_total)));

    // Failed replacements must not feed stale files to extraction or legacy copies.
    let native = paths.libraries.join("example/native.jar");
    let cached_object = paths.assets.join("objects").join(&object);
    for path in [&native, &cached_object] {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, b"stale").unwrap();
    }
    let progress = Recorder::default();
    let result = run(progress.clone()).unwrap();
    let steps = progress.0.lock().unwrap();
    assert_eq!(
        steps.iter().map(|step| step.0).collect::<Vec<_>>(),
        (0..=7).collect::<Vec<_>>()
    );
    let &(last, total) = steps.last().unwrap();
    assert_eq!(total, install_total);
    assert!(total > 1);
    assert_eq!(last, total);
    assert_eq!(result.version_json, game.join("生存服 1.0.json"));
    assert_eq!(result.client_jar, game.join("生存服 1.0.jar"));
    assert!(!game.join("test.json").exists());
    assert_eq!(result.asset_index, paths.assets.join("indexes/legacy.json"));
    assert_eq!(fs::read(result.version_json).unwrap(), version);
    assert_eq!(fs::read(result.client_jar).unwrap(), b"client");
    assert_eq!(fs::read(result.asset_index).unwrap(), index);
    let failures = result.failed_downloads;
    assert_eq!(failures.len(), 3);
    assert!(failures[&paths.libraries.join("example/lib.jar")].contains("404"));
    assert!(failures[&native].contains("SHA-1 mismatch"));
    assert!(failures[&cached_object].contains("SHA-1 mismatch"));
    assert!(!paths.libraries.join("example/lib.jar").exists());
    assert!(!paths.natives.join("example.dll").exists());
    for folder in [paths.assets.join("virtual/legacy"), game.join("resources")] {
        assert!(!folder.join("a/test.txt").exists());
        assert!(!folder.join("b.txt").exists());
        assert_eq!(fs::read(folder.join("other.txt")).unwrap(), b"other");
    }

    let retry = run(Recorder::default()).unwrap();
    assert!(retry.failed_downloads.is_empty());
    assert_eq!(
        fs::read(paths.libraries.join("example/lib.jar")).unwrap(),
        b"library"
    );
    assert_eq!(
        fs::read(paths.natives.join("example.dll")).unwrap(),
        b"native"
    );
    assert!(!paths.natives.join("skip/ignored.dll").exists());
    assert!(!paths.natives.join("ignored.dll").exists());
    assert!(!paths.natives.join("signed.dll").exists());
    assert!(!paths.natives.join("module-info.class").exists());
    assert_eq!(
        fs::read(paths.natives.join("libopenal.so.1")).unwrap(),
        b"native"
    );
    assert_eq!(
        fs::read(paths.assets.join("log_configs/config.xml")).unwrap(),
        b"config"
    );
    assert_eq!(
        fs::read(paths.assets.join("objects").join(&object)).unwrap(),
        b"asset"
    );
    for name in ["a/test.txt", "b.txt"] {
        for folder in [paths.assets.join("virtual/legacy"), game.join("resources")] {
            assert_eq!(fs::read(folder.join(name)).unwrap(), b"asset");
        }
    }
    run(Recorder::default()).unwrap();
    // The size is unchanged. The next run must still repair this cached object.
    fs::write(paths.assets.join("objects").join(&object), b"wrong").unwrap();
    run(Recorder::default()).unwrap();
    assert_eq!(
        fs::read(paths.assets.join("objects").join(&object)).unwrap(),
        b"asset"
    );
    drop(TcpStream::connect(addr).unwrap());
    let hits = server.join().unwrap();
    assert_eq!(hits["/version"], 2);
    assert_eq!(hits["/client"], 2);
    assert_eq!(hits["/library"], 2);
    assert_eq!(hits["/native"], 2);
    assert_eq!(hits["/index"], 1);
    assert_eq!(hits[&format!("/objects/{object}")], 3);
    assert_eq!(hits[&format!("/objects/{other_object}")], 1);
}

#[test]
fn install_requires_a_single_directory_name() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    for name in ["", ".", "..", "group/name", r"group\name", "../other"] {
        let error = install_vanilla("1.21.4", name, dir, dir, dir, dir).unwrap_err();
        assert!(
            error.to_string().contains("invalid Minecraft file name"),
            "{name:?}"
        );
    }
    assert!(dir.read_dir().unwrap().next().is_none());
}

#[test]
fn batches_count_unique_files_and_reject_conflicting_destinations() {
    let root = tempfile::tempdir().unwrap();
    let pool = DownloadPool::new();
    let cached = |i: usize| {
        let path = root.path().join(i.to_string());
        fs::write(&path, b"cached").unwrap();
        (
            path,
            Download {
                url: String::new(),
                sha1: hash(b"cached"),
                size: 6,
            },
        )
    };
    let mut files: Vec<_> = (0..130).chain([0, 1]).map(cached).collect();
    // Missing files with empty URLs fail in separate batches, even with a duplicate.
    fs::remove_file(&files[0].0).unwrap();
    fs::remove_file(&files[99].0).unwrap();
    let blocked = root.path().join("1/blocked");
    files[2].0 = blocked.clone();
    let mut batches = Vec::new();
    let failures =
        files::download(&pool, files, |done, total| batches.push((done, total))).unwrap();
    assert_eq!(failures.len(), 3);
    assert!(failures.contains_key(&blocked));
    for name in ["0", "99"] {
        assert!(failures[&root.path().join(name)].contains("URL"));
    }
    assert!(batches.len() >= 2);
    assert!(batches.windows(2).all(|pair| pair[0].0 < pair[1].0));
    assert_eq!(batches.last(), Some(&(130, 130)));

    let mut conflicting = cached(0);
    conflicting.1.sha1 = hash(b"change");
    let error = files::download(&pool, [cached(0), conflicting], |_, _| {}).unwrap_err();
    assert!(error.to_string().contains("conflicting downloads"));
    assert_eq!(fs::read(root.path().join("0")).unwrap(), b"cached");
}

#[test]
fn rejects_unsafe_names_and_malformed_hashes() {
    let root = tempfile::tempdir().unwrap();
    for path in [
        "",
        ".",
        "..",
        "../x",
        "a/../../x",
        "/x",
        "C:/x",
        r"..\x",
        "x:y",
        "a/.. /x",
    ] {
        assert!(files::child(root.path(), path).is_err(), "{path}");
    }
    for hash in ["", "a", "ééé", &"/".repeat(40)] {
        assert!(files::check_hash(hash).is_err());
    }
    assert_eq!(hash(b"abc"), "a9993e364706816aba3e25717850c26c9cd0d89d");
}

#[test]
fn rejects_native_paths_escaping_the_archive() {
    let root = tempfile::tempdir().unwrap();
    let archive = root.path().join("test.jar");
    let mut zip = ZipWriter::new(fs::File::create(&archive).unwrap());
    zip.start_file("../escape.dll", SimpleFileOptions::default())
        .unwrap();
    zip.write_all(b"no").unwrap();
    drop(zip.finish().unwrap());
    assert!(natives::extract(&archive, &root.path().join("natives"), &[]).is_err());
    assert!(!root.path().join("escape.dll").exists());
}

#[test]
#[ignore = "accesses Mojang metadata and downloads one LWJGL native archive per version"]
fn official_metadata_and_natives() -> InstallResult<()> {
    let root = tempfile::tempdir().unwrap();
    let pool =
        DownloadPool::with_settings(DownloadSettings::new().with_timeout(Duration::from_secs(30)));
    let manifest = MinecraftVersions::get_minecraft_versions()?;
    for id in ["1.12.2", "1.21.4", manifest.latest.release.as_str()] {
        let entry = manifest.versions.iter().find(|e| e.id == id).unwrap();
        let (version, _) = metadata(&pool, entry, &root.path().join(format!("{id}.json")))?;
        let artifacts = libraries::select(version.libraries)?;
        let native = artifacts
            .into_iter()
            .find(|a| a.path.starts_with("org/lwjgl/") && a.extract.is_some())
            .unwrap();
        let jar = files::child(root.path(), &native.path)?;
        let index = root.path().join(format!("{}.json", version.asset_index.id));
        files::download_required(
            &pool,
            [
                (jar.clone(), native.download),
                (index.clone(), version.asset_index.download),
            ],
        )?;
        let natives_dir = root.path().join(id);
        natives::extract(&jar, &natives_dir, &native.extract.unwrap()).unwrap();
        assert!(natives_dir.read_dir().unwrap().next().is_some());
        let assets: assets::AssetIndex = serde_json::from_slice(&fs::read(index).unwrap()).unwrap();
        assert!(!assets.objects.is_empty());
        eprintln!(
            "{id}: {} assets, extracted {}",
            assets.objects.len(),
            native.path
        );
    }
    Ok(())
}
