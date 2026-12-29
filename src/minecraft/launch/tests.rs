use super::*;
use crate::minecraft::detect::detect_version;
use serde_json::{Value, json};
use std::fs;
use tempfile::tempdir;

fn install_profile(root: &Path, name: &str, data: Value) -> PathBuf {
    let game = root.join("versions").join(name);
    fs::create_dir_all(&game).unwrap();
    fs::write(game.join(format!("{name}.json")), data.to_string()).unwrap();
    game
}

fn arguments_for(root: &Path, game: &Path) -> Vec<String> {
    let version = detect_version(game).unwrap().unwrap();
    let dirs = Directories {
        game: version.path.clone(),
        libraries: root.join("libraries"),
        natives: game.join("natives"),
        assets: root.join("assets"),
    };
    let profile = profile::load(game).unwrap();
    arguments::build(&profile, &version, &Account::test_user().unwrap(), &dirs).unwrap()
}

#[test]
fn inherits_client_and_filters_libraries_and_arguments() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let parent = install_profile(
        root,
        "1.21.4",
        json!({
            "mainClass": "net.minecraft.client.main.Main",
            "assetIndex": {"id": "19"},
            "logging": {"client": {"file": {"id": "client.xml"}, "argument": "-Dlog=${path}"}},
            "libraries": [
                {"downloads": {"artifact": {"path": "example/base.jar"}}},
                {"downloads": {"classifiers": {}}},
                {"name": "absent:library:1", "rules": [{"action": "disallow"}]}
            ],
            "arguments": {
                "default-user-jvm": [{"value": ["-Xmx2G"]}],
                "jvm": ["-cp", "${classpath}", "-Djava.library.path=${natives_directory}"],
                "game": [
                    "--username", "${auth_player_name}", "--uuid", "${auth_uuid}",
                    {"rules": [{"action": "allow", "features": {"is_demo_user": true}}], "value": "--demo"},
                    {"rules": [{"action": "allow"}], "value": ["--assetIndex", "${assets_index_name}"]}
                ]
            }
        }),
    );
    let game = install_profile(
        root,
        "我的 Pack",
        json!({
            "id": "custom", "inheritsFrom": "1.21.4", "mainClass": "example.Loader",
            "libraries": [{"name": "com.example:loader:2:client"}],
            "arguments": {"jvm": ["-Dloader=true"], "game": ["--version", "${version_name}"]}
        }),
    );
    let loader = root.join("libraries/com/example/loader/2/loader-2-client.jar");
    let base = root.join("libraries/example/base.jar");
    let client = parent.join("1.21.4.jar");
    let log = root.join("assets/log_configs/client.xml");
    for path in [&loader, &base, &client, &log] {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        File::create(path).unwrap();
    }
    let args = arguments_for(root, &game);
    assert_eq!(&args[..2], ["-Xmx2G", "-cp"]);
    assert_eq!(
        std::env::split_paths(&args[2]).collect::<Vec<_>>(),
        [loader, base, client]
    );
    assert_eq!(
        args[3],
        format!("-Djava.library.path={}", game.join("natives").display())
    );
    assert_eq!(args[4], "-Dloader=true");
    assert_eq!(Path::new(args[5].strip_prefix("-Dlog=").unwrap()), log);
    assert_eq!(
        &args[6..],
        [
            "example.Loader",
            "--username",
            "Alex",
            "--uuid",
            "36532b5ec4423dbba24cc7e55d0f979a",
            "--assetIndex",
            "19",
            "--version",
            "custom"
        ]
    );
}

#[test]
fn legacy_child_replaces_game_arguments_and_preserves_quoted_values() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let parent = install_profile(
        root,
        "1.12.2",
        json!({
            "mainClass": "net.minecraft.client.main.Main",
            "minecraftArguments": "--username ${auth_player_name} --parent"
        }),
    );
    let jar = parent.join("1.12.2.jar");
    File::create(&jar).unwrap();
    let game = install_profile(
        root,
        "Old Pack",
        json!({
            "id": "custom", "inheritsFrom": "1.12.2", "libraries": [],
            "minecraftArguments": "--username ${auth_player_name} --gameDir ${game_directory} --label \"two words\""
        }),
    );
    let args = arguments_for(root, &game);
    assert_eq!(
        args[0],
        format!("-Djava.library.path={}", game.join("natives").display())
    );
    assert_eq!(args[1], "-cp");
    assert_eq!(Path::new(&args[2]), jar);
    assert_eq!(
        &args[3..],
        [
            "net.minecraft.client.main.Main",
            "--username",
            "Alex",
            "--gameDir",
            game.to_str().unwrap(),
            "--label",
            "two words"
        ]
    );
}

#[test]
fn concurrent_launches_keep_each_log_intact() {
    use std::io::Write;
    use std::sync::Barrier;
    use std::thread;

    let game = tempdir().unwrap();
    let start = &Barrier::new(4);
    let dir = game.path();
    thread::scope(|scope| {
        let logs: Vec<_> = (0..4)
            .map(|id| {
                scope.spawn(move || {
                    start.wait();
                    let (path, mut file) = create_log(dir).unwrap();
                    file.write_all(&[id]).unwrap();
                    path
                })
            })
            .collect();
        for (id, log) in logs.into_iter().enumerate() {
            let path = log.join().unwrap();
            assert_eq!(fs::read(path).unwrap(), [id as u8]);
        }
    });
    assert_eq!(fs::read_dir(dir.join(".zephyr/logs")).unwrap().count(), 4);
}

#[test]
fn log_directory_conflict_preserves_the_existing_file() {
    let game = tempdir().unwrap();
    fs::create_dir(game.path().join(".zephyr")).unwrap();
    let path = game.path().join(".zephyr/logs");
    fs::write(&path, "keep").unwrap();
    assert!(create_log(game.path()).is_err());
    assert_eq!(fs::read_to_string(path).unwrap(), "keep");
}
