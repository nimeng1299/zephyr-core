use super::*;
use crate::minecraft::detect::{LoaderType, detect_version};
use serde_json::{Value, json};
use std::io::Cursor;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use tempfile::tempdir;
use zip::{ZipWriter, write::SimpleFileOptions};

const ID: &str = "1.20.1-forge-47.2.0";
const LIB: &str = "net/minecraftforge/forge/test/client.jar";

fn client() -> Value {
    json!({
        "id": ID,
        "inheritsFrom": "1.20.1",
        "mainClass": "cpw.mods.bootstraplauncher.BootstrapLauncher",
        "arguments": {"game": ["--launchTarget", "forgeclient", "--fml.forgeVersion", "47.2.0"]},
        "libraries": [{
            "name": "net.minecraftforge:forge:1.20.1-47.2.0:client",
            "downloads": {"artifact": {
                "url": "", "sha1": files::sha1(b"client"), "size": 6, "path": LIB
            }}
        }]
    })
}

fn installer(id: &str, version: Value) -> Vec<u8> {
    let manifest = json!({
        "minecraft": "1.20.1", "version": id, "json": "/data/version.json",
        "data": {
            "PATCHED": {"client": "[extra:processor:1:client]"},
            "PATCHED_SHA": {"client": format!("'{}'", files::sha1(b"patch"))}
        },
        "libraries": []
    });
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (path, data) in [
        ("install_profile.json", manifest),
        ("data/version.json", version),
    ] {
        zip.start_file(path, SimpleFileOptions::default()).unwrap();
        zip.write_all(data.to_string().as_bytes()).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

#[test]
fn builds_official_url_for_short_full_and_branched_versions() {
    let url = "https://maven.minecraftforge.net/net/minecraftforge/forge/1.20.1-47.2.0/forge-1.20.1-47.2.0-installer.jar";
    for build in ["47.2.0", "1.20.1-47.2.0"] {
        assert_eq!(forge_installer_url("1.20.1", build).unwrap(), url);
    }
    let legacy = "1.7.10-10.13.4.1614-1.7.10";
    assert_eq!(
        forge_installer_url("1.7.10", legacy).unwrap(),
        format!("{FORGE_MAVEN}/{legacy}/forge-{legacy}-installer.jar")
    );
    for build in [
        "",
        "../x",
        "abc%2fx",
        "?",
        "47#1",
        "1.20.1-",
        "1.19.4-45.0.0",
    ] {
        assert!(forge_installer_url("1.20.1", build).is_err(), "{build}");
    }
    assert!(forge_installer_url("../x", "47.2.0").is_err());
}

#[test]
fn rejects_collisions_and_traversal_before_java_or_network_access() {
    let root = tempdir().unwrap();
    let dir = root.path();
    for name in ["1.20.1", "a/b", r"a\b", "..", ""] {
        let error = install_forge("1.20.1", "47.2.0", name, "", dir, dir, dir, dir).unwrap_err();
        assert!(matches!(error, ZephyrError::MinecraftError(_)), "{error}");
    }
    assert!(dir.read_dir().unwrap().next().is_none());
}

#[test]
fn verifies_installer_before_replacing_the_cache() {
    let dir = tempdir().unwrap();
    let cache = dir.path().join("installer.jar");
    fs::write(&cache, "old").unwrap();
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let url = format!("http://{}/forge.jar", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let checksum = format!("{}\n", files::sha1(b"jar"));
        // A valid cache entry only needs a fresh checksum.
        for (path, body) in [
            ("/forge.jar.sha1", checksum.as_str()),
            ("/forge.jar", "bad"),
            ("/forge.jar.sha1", checksum.as_str()),
            ("/forge.jar", "jar"),
            ("/forge.jar.sha1", checksum.as_str()),
        ] {
            let (mut socket, _) = listener.accept().unwrap();
            let mut lines = BufReader::new(&socket).lines();
            assert_eq!(
                lines.next().unwrap().unwrap().split_whitespace().nth(1),
                Some(path)
            );
            for line in lines {
                if line.unwrap().is_empty() {
                    break;
                }
            }
            write!(
                socket,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        }
    });
    assert!(
        download_installer(&url, &cache)
            .unwrap_err()
            .to_string()
            .contains("SHA-1")
    );
    assert_eq!(fs::read(&cache).unwrap(), b"old");
    for _ in 0..2 {
        assert_eq!(download_installer(&url, &cache).unwrap(), b"jar");
    }
    server.join().unwrap();
    assert_eq!(fs::read(cache).unwrap(), b"jar");
}

#[test]
fn rejects_malformed_mismatched_and_unsafe_installer_profiles() {
    assert!(installer_profile(b"not a jar", "1.20.1").is_err());
    assert!(installer_profile(&installer(ID, client()), "1.21.4").is_err());
    assert!(installer_profile(&installer("../bad", client()), "1.20.1").is_err());
    for (key, value) in [
        ("id", "other"),
        ("inheritsFrom", "1.19.4"),
        ("mainClass", ""),
    ] {
        let mut version = client();
        version[key] = json!(value);
        assert!(installer_profile(&installer(ID, version), "1.20.1").is_err());
    }
}

#[test]
fn isolated_install_publishes_verified_libraries_and_an_inherited_profile_last() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let stage = root.join("staging");
    let libs = root.join("shared/dependencies");
    let game = root.join("games/生存 服");
    let target = game.join("生存 服.json");
    let launcher = root.join("launcher_profiles.json");
    fs::write(&launcher, b"existing settings").unwrap();

    let vanilla = InstalledVersion {
        version_json: root.join("games/1.20.1/1.20.1.json"),
        client_jar: root.join("games/1.20.1/1.20.1.jar"),
        asset_index: root.join("assets/indexes/5.json"),
        failed_downloads: Default::default(),
    };
    write(&vanilla.version_json, b"{}".as_slice()).unwrap();
    write(&vanilla.client_jar, b"vanilla".as_slice()).unwrap();
    write(&libs.join(LIB), b"broken".as_slice()).unwrap();
    let bytes = installer(ID, client());
    let profile = installer_profile(&bytes, "1.20.1").unwrap();
    prepare(&stage, &vanilla, &bytes, &profile, &libs).unwrap();
    assert_eq!(fs::read(stage.join("installer.jar")).unwrap(), bytes);
    assert!(stage.join("launcher_profiles.json").is_file());
    assert_eq!(
        fs::read(stage.join("versions/1.20.1/1.20.1.jar")).unwrap(),
        b"vanilla"
    );
    let staged_jar = stage.join("libraries").join(LIB);
    assert!(!staged_jar.exists());

    // Simulate the official installer emitting version.json before patching the client.
    let generated = stage.join(format!("versions/{ID}/{ID}.json"));
    write(&generated, client().to_string().as_bytes()).unwrap();
    let finish = || publish(&stage, &profile, &libs, &target);
    assert!(finish().is_err());
    assert!(!target.exists());
    write(&target, b"previous".as_slice()).unwrap();
    write(&staged_jar, b"broken".as_slice()).unwrap();
    assert!(finish().is_err());
    assert_eq!(fs::read(&target).unwrap(), b"previous");

    fs::write(&staged_jar, "client").unwrap();
    let patch = "extra/processor/1/processor-1-client.jar";
    let output = stage.join("libraries").join(patch);
    write(&output, b"wrong".as_slice()).unwrap();
    assert!(
        finish()
            .unwrap_err()
            .to_string()
            .contains("patched Forge client")
    );
    assert_eq!(fs::read(&target).unwrap(), b"previous");
    fs::write(output, b"patch").unwrap();
    assert_eq!(finish().unwrap(), None);
    assert_eq!(fs::read(&launcher).unwrap(), b"existing settings");
    assert_eq!(fs::read(libs.join(LIB)).unwrap(), b"client");
    assert_eq!(fs::read(libs.join(patch)).unwrap(), b"patch");
    assert_eq!(fs::read(&target).unwrap(), fs::read(&generated).unwrap());
    assert!(!root.join("games").join(ID).exists());
    let detected = detect_version(&game).unwrap().unwrap();
    assert_eq!(detected.id, ID);
    assert_eq!(detected.loader, LoaderType::Forge);
    assert_eq!(detected.minecraft_version.as_deref(), Some("1.20.1"));
    assert_eq!(detected.loader_version.as_deref(), Some("47.2.0"));

    let retry = root.join("retry");
    prepare(&retry, &vanilla, &bytes, &profile, &libs).unwrap();
    assert_eq!(
        fs::read(retry.join("libraries").join(LIB)).unwrap(),
        b"client"
    );
    fs::write(target.with_extension("jar"), b"standalone").unwrap();
    assert!(finish().is_err());
    assert_eq!(
        fs::read(target.with_extension("jar")).unwrap(),
        b"standalone"
    );
}

#[test]
#[ignore = "downloads official Forge installers to verify the manifest and client metadata"]
fn official_installer_metadata() -> InstallResult<()> {
    let root = tempdir().unwrap();
    for (minecraft, forge) in [
        ("1.12.2", "14.23.5.2860"),
        ("1.20.1", "47.2.0"),
        ("1.21.4", "54.1.0"),
    ] {
        let url = forge_installer_url(minecraft, forge)?;
        let data = download_installer(&url, &root.path().join("installer.jar"))?;
        let profile = installer_profile(&data, minecraft)?;
        assert_eq!(profile.version, format!("{minecraft}-forge-{forge}"));
        assert!(!profile.libraries.is_empty());
    }
    Ok(())
}
