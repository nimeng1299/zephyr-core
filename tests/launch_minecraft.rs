use serde_json::json;
use std::fs::{self, File};
use std::io::Write;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};
use tempfile::tempdir;
use zephyr_core::account::Account;
use zephyr_core::java::version::get_java_versions;
use zephyr_core::minecraft::{detect::detect_version, launch::launch_minecraft};
use zip::{ZipWriter, write::SimpleFileOptions};

#[test]
fn launches_renamed_client_with_test_user_and_separate_logs() {
    let javac = format!("javac{}", std::env::consts::EXE_SUFFIX);
    let Some(jdk) = get_java_versions()
        .into_iter()
        .rev()
        .find(|jdk| jdk.path.with_file_name(&javac).is_file())
    else {
        eprintln!("Skipping Java client test because no JDK was found");
        return;
    };

    let root = tempdir().unwrap();
    let game = root.path().join("versions/My Pack");
    let libraries = root.path().join("libraries");
    let assets = root.path().join("assets");
    let natives = game.join("natives");
    for dir in [&libraries, &assets, &natives] {
        fs::create_dir_all(dir).unwrap();
    }

    // Use a tiny, offline client to check the actual JVM argument boundaries and working directory.
    let source = r#"
        package net.minecraft.client.main;
        import java.io.File;
        public class Main {
            public static void main(String[] args) throws Exception {
                File cwd = new File(".").getCanonicalFile();
                if (args.length != 3 || !new File(args[2]).getCanonicalFile().equals(cwd))
                    throw new AssertionError(java.util.Arrays.toString(args));
                System.out.println(args[0] + " " + args[1]);
                System.err.println(System.getProperty("test.marker"));
            }
        }
    "#;
    fs::write(root.path().join("Main.java"), source).unwrap();
    let status = Command::new(jdk.path.with_file_name(javac))
        .current_dir(root.path())
        .arg("Main.java")
        .status()
        .unwrap();
    assert!(status.success());
    let mut jar = ZipWriter::new(File::create(game.join("My Pack.jar")).unwrap());
    jar.start_file(
        "net/minecraft/client/main/Main.class",
        SimpleFileOptions::default(),
    )
    .unwrap();
    jar.write_all(&fs::read(root.path().join("Main.class")).unwrap())
        .unwrap();
    jar.finish().unwrap();

    let profile = json!({
        "id": "1.21.4",
        "mainClass": "net.minecraft.client.main.Main",
        "libraries": [],
        "arguments": {
            "jvm": ["-Dtest.marker=from stderr", "-cp", "${classpath}"],
            "game": ["${auth_player_name}", "${version_name}", "${game_directory}"]
        }
    });
    fs::write(game.join("My Pack.json"), profile.to_string()).unwrap();
    let version = detect_version(&game).unwrap().unwrap();
    let account = Account::test_user().unwrap();
    let now = || {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis()
    };
    let launch = || {
        let start = now();
        let mut process =
            launch_minecraft(&jdk.path, &version, &account, &libraries, &natives, &assets).unwrap();
        let status = process.child.wait().unwrap();
        let path = process.log_path;
        assert_eq!(path.parent().unwrap(), version.path.join(".zephyr/logs"));
        assert_eq!(path.extension().unwrap(), "log");
        let stamp = path
            .file_stem()
            .unwrap()
            .to_str()
            .unwrap()
            .parse::<u128>()
            .unwrap();
        assert!((start..=now()).contains(&stamp));
        let log = fs::read_to_string(&path).unwrap();
        assert!(status.success(), "{status}: {log}");
        assert!(log.contains("Alex 1.21.4"), "{log}");
        assert!(log.contains("from stderr"), "{log}");
        path
    };
    assert_ne!(launch(), launch());
}

fn rejected_launch(profile: serde_json::Value) -> String {
    let root = tempdir().unwrap();
    let game = root.path().join("versions/Pack");
    fs::create_dir_all(&game).unwrap();
    fs::write(game.join("Pack.json"), profile.to_string()).unwrap();
    File::create(game.join("Pack.jar")).unwrap();
    let version = detect_version(&game).unwrap().unwrap();
    let error = launch_minecraft(
        root.path().join("unused-jdk"),
        &version,
        &Account::test_user().unwrap(),
        root.path().join("libraries"),
        game.join("natives"),
        root.path().join("assets"),
    )
    .unwrap_err();
    assert!(!game.join(".zephyr/logs").exists());
    error.to_string()
}

#[test]
fn reports_missing_library_before_starting_java() {
    let error = rejected_launch(json!({
        "id": "1.21.4",
        "mainClass": "net.minecraft.client.main.Main",
        "libraries": [{"downloads": {"artifact": {"path": "example/required.jar"}}}]
    }));
    assert!(
        error.contains("missing") && error.contains("required.jar"),
        "{error}"
    );
}

#[test]
fn rejects_parent_outside_versions_directory() {
    let error = rejected_launch(json!({
        "id": "Pack",
        "inheritsFrom": "../outside",
        "libraries": []
    }));
    assert!(
        error.contains("invalid") && error.contains("../outside"),
        "{error}"
    );
}
