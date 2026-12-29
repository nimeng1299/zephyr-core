use serde_json::{Value, json};
use std::fs::{self, File};
use std::io::Write;
use std::path::Path;
use tempfile::tempdir;
use zephyr_core::minecraft::detect::{LoaderType, detect_version};
use zip::{ZipWriter, write::SimpleFileOptions};

fn jar(path: &Path, client: bool) {
    let mut archive = ZipWriter::new(File::create(path).unwrap());
    let options = SimpleFileOptions::default();
    archive.start_file("version.json", options).unwrap();
    archive.write_all(br#"{"id":"1.21.4"}"#).unwrap();
    if client {
        archive
            .start_file("net/minecraft/client/main/Main.class", options)
            .unwrap();
    }
    archive.finish().unwrap();
}

#[test]
fn requires_exact_directory_name_and_real_version_metadata() {
    let root = tempdir().unwrap();
    let dir = root.path().join("Pack");
    assert_eq!(detect_version(&dir).unwrap(), None);
    fs::create_dir(&dir).unwrap();
    let vanilla = json!({"id":"1.21.4","mainClass":"net.minecraft.client.main.Main"});
    fs::write(dir.join("pack.json"), vanilla.to_string()).unwrap();
    fs::write(dir.join("1.21.4.json"), vanilla.to_string()).unwrap();
    jar(&dir.join("1.21.4.jar"), true);
    assert_eq!(detect_version(&dir).unwrap(), None);
    fs::remove_file(dir.join("pack.json")).unwrap();

    jar(&dir.join("Pack.jar"), false);
    for contents in [
        r#"{"id":"1.21.4","type":"release"}"#,
        r#"{"id":"tool","mainClass":"com.mojang.tools.Main"}"#,
        "{bad json",
        "null",
    ] {
        fs::write(dir.join("Pack.json"), contents).unwrap();
        assert_eq!(detect_version(&dir).unwrap(), None);
    }
    assert!(!dir.join(".zephyr").exists());
}

#[test]
fn preserves_an_existing_file_at_the_cache_directory_path() {
    let root = tempdir().unwrap();
    let dir = root.path().join("Pack");
    fs::create_dir(&dir).unwrap();
    let conflict = dir.join(".zephyr");
    let path = dir.join("Pack.json");
    fs::write(&conflict, "keep me").unwrap();
    fs::write(&path, "{}").unwrap();
    assert_eq!(detect_version(&dir).unwrap(), None);

    let vanilla = json!({"id":"1.21.4","mainClass":"net.minecraft.client.main.Main"});
    fs::write(&path, vanilla.to_string()).unwrap();
    let err = detect_version(&dir).unwrap_err();
    assert!(err.to_string().contains(".zephyr"));
    assert_eq!(fs::read_to_string(conflict).unwrap(), "keep me");
}

#[test]
fn reads_named_install_and_refreshes_same_size_edits() {
    let root = tempdir().unwrap();
    let dir = root.path().join("生存服 1.0");
    fs::create_dir(&dir).unwrap();
    let path = dir.join("生存服 1.0.json");
    let metadata = json!({
        "id":"1.21.4", "downloads":{"client":{"url":"https://example.invalid/client.jar"}},
        "libraries":[], "assetIndex":{"id":"19"}
    });
    fs::write(&path, metadata.to_string()).unwrap();
    let first = detect_version(&dir).unwrap().unwrap();
    assert_eq!(first.loader, LoaderType::Vanilla);
    assert_eq!(first.minecraft_version.as_deref(), Some("1.21.4"));
    fs::write(&path, metadata.to_string().replace("1.21.4", "1.21.5")).unwrap();
    File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000))
        .unwrap();
    let second = detect_version(&dir).unwrap().unwrap();
    assert_eq!(second.minecraft_version.as_deref(), Some("1.21.5"));
}

#[test]
fn reads_merged_profile_with_bom_and_keeps_missing_versions_unknown() {
    let root = tempdir().unwrap();
    let dir = root.path().join("Pack");
    fs::create_dir(&dir).unwrap();
    let path = dir.join("Pack.json");
    let merged = json!({"id":"Pack","patches":[
        {"id":"game","version":"1.20.1"},
        {"id":"fabric","version":"0.16.10"}
    ]});
    fs::write(&path, format!("\u{feff}{merged}")).unwrap();
    let info = detect_version(&dir).unwrap().unwrap();
    assert_eq!(info.minecraft_version.as_deref(), Some("1.20.1"));
    assert_eq!(info.loader, LoaderType::Fabric);
    assert_eq!(info.loader_version.as_deref(), Some("0.16.10"));

    let partial =
        json!({"id":"Pack","mainClass":"net.fabricmc.loader.impl.launch.knot.KnotClient"});
    fs::write(&path, partial.to_string()).unwrap();
    let info = detect_version(&dir).unwrap().unwrap();
    assert_eq!(info.loader, LoaderType::Fabric);
    assert_eq!(info.minecraft_version, None);
    assert_eq!(info.loader_version, None);
}

#[test]
fn restores_missing_paths_and_updates_moved_directories_on_cache_hits() {
    let root = tempdir().unwrap();
    let dir = root.path().join("Pack");
    fs::create_dir(&dir).unwrap();
    jar(&dir.join("Pack.jar"), true);
    let version = detect_version(&dir).unwrap().unwrap();
    assert_eq!(version.path, dir);
    assert!(version.path.is_absolute());

    let path = dir.join(".zephyr/version.json");
    let mut cache: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    cache["version"].as_object_mut().unwrap().remove("path");
    cache["version"]["id"] = json!("cached");
    fs::write(&path, cache.to_string()).unwrap();
    assert_eq!(detect_version(&dir).unwrap().unwrap().path, dir);

    let moved = root.path().join("new/Pack");
    fs::create_dir(moved.parent().unwrap()).unwrap();
    fs::rename(&dir, &moved).unwrap();
    let version = detect_version(&moved).unwrap().unwrap();
    assert_eq!(version.id, "cached");
    assert_eq!(version.path, moved);
    let bytes = fs::read(moved.join(".zephyr/version.json")).unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&bytes).unwrap()["version"],
        json!(version)
    );
}

#[test]
fn caches_vanilla_and_refreshes_changed_or_broken_data() {
    let root = tempdir().unwrap();
    let dir = root.path().join("25w01a");
    fs::create_dir(&dir).unwrap();
    let profile = dir.join("25w01a.json");
    let cache = dir.join(".zephyr/version.json");
    let vanilla =
        json!({"id":"25w01a", "type":"snapshot", "mainClass":"net.minecraft.client.main.Main"});
    fs::write(&profile, vanilla.to_string()).unwrap();
    let version = detect_version(&dir).unwrap().unwrap();
    assert_eq!(version.path, dir);
    assert_eq!(version.minecraft_version.as_deref(), Some("25w01a"));
    assert_eq!(version.version_type.as_deref(), Some("snapshot"));
    assert_eq!(version.loader, LoaderType::Vanilla);
    assert_eq!(version.loader_version, None);

    let mut cached: Value = serde_json::from_slice(&fs::read(&cache).unwrap()).unwrap();
    assert_eq!(cached["version"], json!(version));
    // A unique marker proves a hit reads the saved result instead of re-parsing.
    cached["version"]["id"] = json!("from cache");
    fs::write(&cache, cached.to_string()).unwrap();
    assert_eq!(detect_version(&dir).unwrap().unwrap().id, "from cache");
    cached["schema"] = json!(0);
    fs::write(&cache, cached.to_string()).unwrap();
    assert_eq!(detect_version(&dir).unwrap().unwrap(), version);
    fs::write(&cache, "{").unwrap();
    assert_eq!(detect_version(&dir).unwrap().unwrap(), version);
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(&cache).unwrap()).unwrap()["version"],
        json!(version)
    );

    let fabric = json!({"id":"fabric", "inheritsFrom":"25w01a", "libraries":[{"name":"net.fabricmc:fabric-loader:0.16.10"}]});
    fs::write(&profile, fabric.to_string()).unwrap();
    let updated = detect_version(&dir).unwrap().unwrap();
    assert_eq!(updated.loader, LoaderType::Fabric);
    assert_eq!(updated.loader_version.as_deref(), Some("0.16.10"));
    fs::remove_file(&profile).unwrap();
    assert_eq!(detect_version(&dir).unwrap(), None);
}

#[test]
fn reads_client_jar_and_notices_added_or_removed_profile() {
    let root = tempdir().unwrap();
    let dir = root.path().join("我的整合包");
    fs::create_dir(&dir).unwrap();
    jar(&dir.join("我的整合包.jar"), true);
    let vanilla = detect_version(&dir).unwrap().unwrap();
    assert_eq!(vanilla.minecraft_version.as_deref(), Some("1.21.4"));
    assert_eq!(vanilla.loader, LoaderType::Vanilla);
    let path = dir.join("我的整合包.json");
    let profile =
        json!({"id":"custom", "libraries":[{"name":"net.fabricmc:fabric-loader:0.16.10"}]});
    fs::write(&path, profile.to_string()).unwrap();
    let modded = detect_version(&dir).unwrap().unwrap();
    assert_eq!(modded.id, "custom");
    assert_eq!(modded.minecraft_version, vanilla.minecraft_version);
    assert_eq!(modded.loader, LoaderType::Fabric);
    fs::remove_file(path).unwrap();
    assert_eq!(detect_version(&dir).unwrap().unwrap(), vanilla);
}

#[test]
fn separates_game_and_loader_versions_in_merged_or_inherited_profiles() {
    let cases = [
        (
            json!({"libraries":[{"name":"net.minecraftforge:forge:1.20.1-47.2.0:universal"}]}),
            LoaderType::Forge,
            "1.20.1",
            "47.2.0",
        ),
        (
            json!({"libraries":[{"name":"net.minecraftforge:forge:1.7.10-10.13.4.1614-1.7.10"}]}),
            LoaderType::Forge,
            "1.7.10",
            "10.13.4.1614",
        ),
        (
            json!({"libraries":[{"name":"net.neoforged:forge:1.20.1-47.1.79"}]}),
            LoaderType::NeoForge,
            "1.20.1",
            "47.1.79",
        ),
        (
            json!({"inheritsFrom":"1.21.1","libraries":[{"name":"net.neoforged:neoforge:21.1.80"}]}),
            LoaderType::NeoForge,
            "1.21.1",
            "21.1.80",
        ),
        (
            json!({"arguments":{"game":["--fml.mcVersion","1.21.4","--fml.neoForgeVersion","21.4.20-beta"]}}),
            LoaderType::NeoForge,
            "1.21.4",
            "21.4.20-beta",
        ),
        (
            json!({"minecraftArguments":"--fml.mcVersion 1.16.5 --fml.forgeVersion 36.2.42"}),
            LoaderType::Forge,
            "1.16.5",
            "36.2.42",
        ),
        (
            json!({"libraries":[{"name":"net.fabricmc:fabric-loader:0.16.10"},{"name":"net.fabricmc:intermediary:1.20.4"}]}),
            LoaderType::Fabric,
            "1.20.4",
            "0.16.10",
        ),
        (
            json!({"inheritsFrom":"1.20.1", "libraries":[{"name":"org.quiltmc:quilt-loader:0.26.3"},{"name":"net.fabricmc:intermediary:1.20.1"}]}),
            LoaderType::Quilt,
            "1.20.1",
            "0.26.3",
        ),
        (
            json!({"jar":"1.12.2", "libraries":[{"name":"com.mumfrey:liteloader:1.12.2-SNAPSHOT"}]}),
            LoaderType::LiteLoader,
            "1.12.2",
            "1.12.2-SNAPSHOT",
        ),
        (
            json!({"libraries":[{"name":"optifine:OptiFine:1.20.1_HD_U_I6"}]}),
            LoaderType::OptiFine,
            "1.20.1",
            "1.20.1_HD_U_I6",
        ),
    ];
    let root = tempdir().unwrap();
    for (index, (mut profile, loader, game, build)) in cases.into_iter().enumerate() {
        let dir = root.path().join(index.to_string());
        fs::create_dir(&dir).unwrap();
        profile["id"] = json!("custom");
        fs::write(dir.join(format!("{index}.json")), profile.to_string()).unwrap();
        let version = detect_version(&dir).unwrap().unwrap();
        assert_eq!(version.loader, loader, "{profile}");
        assert_eq!(
            version.minecraft_version.as_deref(),
            Some(game),
            "{profile}"
        );
        assert_eq!(version.loader_version.as_deref(), Some(build), "{profile}");
    }
}
