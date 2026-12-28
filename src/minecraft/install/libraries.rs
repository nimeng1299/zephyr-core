use super::{Download, InstallResult, invalid};
use regex::Regex;
use serde::Deserialize;
use std::{collections::HashMap, env::consts, process::Command, sync::LazyLock};

#[derive(Deserialize)]
pub(super) struct Library {
    name: String,
    downloads: Downloads,
    rules: Option<Vec<Rule>>,
    #[serde(default)]
    natives: HashMap<String, String>,
    #[serde(default)]
    extract: Extraction,
}

#[derive(Deserialize)]
struct Downloads {
    artifact: Option<Artifact>,
    #[serde(default)]
    classifiers: HashMap<String, Artifact>,
}

#[derive(Deserialize)]
pub(super) struct Artifact {
    pub path: String,
    #[serde(flatten)]
    pub download: Download,
    #[serde(skip)]
    pub extract: Option<Vec<String>>,
}

#[derive(Default, Deserialize)]
struct Extraction {
    #[serde(default)]
    exclude: Vec<String>,
}

#[derive(Deserialize)]
struct Rule {
    action: Action,
    #[serde(default)]
    os: Os,
    #[serde(default)]
    features: HashMap<String, bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Action {
    Allow,
    Disallow,
}

#[derive(Default, Deserialize)]
struct Os {
    name: Option<String>,
    arch: Option<String>,
    version: Option<String>,
}

fn host_version() -> Option<String> {
    #[cfg(windows)]
    let output = {
        use std::os::windows::process::CommandExt;
        Command::new("cmd.exe")
            .args(["/D", "/C", "ver"])
            .creation_flags(0x08000000) // CREATE_NO_WINDOW
            .output()
    };
    #[cfg(target_os = "macos")]
    let output = Command::new("sw_vers").arg("-productVersion").output();
    #[cfg(not(any(windows, target_os = "macos")))]
    let output = Command::new("uname").arg("-r").output();

    let output = output.ok().filter(|o| o.status.success())?;
    let version = String::from_utf8_lossy(&output.stdout);
    if cfg!(windows) {
        // Java's os.version uses only major.minor on Windows.
        let pattern = Regex::new(r"[0-9]+\.[0-9]+").ok()?;
        return Some(pattern.find(&version)?.as_str().to_owned());
    }
    Some(version.trim().to_owned())
}

fn normalized_arch(arch: &str) -> &str {
    match arch {
        "amd64" | "x64" | "64" => "x86_64",
        "i386" | "i686" | "32" => "x86",
        "arm64" => "aarch64",
        "arm32" => "arm",
        _ => arch,
    }
}

fn allowed(rules: Option<&[Rule]>, os: &str, arch: &str) -> InstallResult<bool> {
    static VERSION: LazyLock<Option<String>> = LazyLock::new(host_version);
    let Some(rules) = rules else { return Ok(true) };
    // A rule list starts denied. The last matching action wins, with all
    // optional launcher features disabled for a standard vanilla install.
    let mut allow = false;
    for rule in rules {
        if rule.os.name.as_deref().is_some_and(|name| name != os)
            || rule
                .os
                .arch
                .as_deref()
                .is_some_and(|a| normalized_arch(a) != arch)
            || rule.features.values().any(|&required| required)
        {
            continue;
        }
        if let Some(pattern) = &rule.os.version {
            let regex = Regex::new(pattern)
                .map_err(|e| invalid(format!("invalid library OS version rule: {e}")))?;
            let version = VERSION
                .as_deref()
                .ok_or_else(|| invalid("unknown OS version"))?;
            if !regex.is_match(version) {
                continue;
            }
        }
        allow = matches!(rule.action, Action::Allow);
    }
    Ok(allow)
}

fn is_host_native(name: &str, os: &str, arch: &str) -> bool {
    let Some(classifier) = name
        .split(':')
        .nth(3)
        .and_then(|c| c.strip_prefix("natives-"))
    else {
        return false;
    };
    let (platform, cpu) = classifier.split_once('-').unwrap_or((classifier, "x86_64"));
    let platform = if platform == "macos" { "osx" } else { platform };
    platform == os && normalized_arch(cpu) == arch
}

fn host_os() -> &'static str {
    match consts::OS {
        "macos" => "osx",
        other => other,
    }
}

pub(super) fn select(libraries: Vec<Library>) -> InstallResult<Vec<Artifact>> {
    let os = host_os();
    let mut selected = Vec::new();
    for mut library in libraries {
        if !allowed(library.rules.as_deref(), os, consts::ARCH)? {
            continue;
        }
        // Recent versions put native JARs on the classpath. Multiple CPU
        // variants can share an OS rule, but only unpack the host variant.
        if let Some(mut artifact) = library.downloads.artifact {
            if is_host_native(&library.name, os, consts::ARCH) {
                artifact.extract = Some(library.extract.exclude.clone());
            }
            selected.push(artifact);
        }
        // Legacy native classifiers can appear alongside a regular artifact.
        if let Some(template) = library.natives.get(os) {
            let key = template.replace("${arch}", &usize::BITS.to_string());
            let mut native =
                library.downloads.classifiers.remove(&key).ok_or_else(|| {
                    invalid(format!("missing classifier {key} for {}", library.name))
                })?;
            native.extract = Some(library.extract.exclude);
            selected.push(native);
        }
    }
    Ok(selected)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn last_matching_rule_wins_with_features_disabled() {
        let rules: Vec<Rule> = serde_json::from_value(json!([
            {"action":"allow"},
            {"action":"disallow", "os":{"name":"windows"}},
            {"action":"allow", "os":{"name":"windows", "arch":"amd64"}},
            {"action":"disallow", "features":{"is_demo_user":true}}
        ]))
        .unwrap();
        assert!(allowed(None, "windows", "x86").unwrap());
        assert!(!allowed(Some(&[]), "windows", "x86").unwrap());
        assert!(!allowed(Some(&rules), "windows", "x86").unwrap());
        assert!(allowed(Some(&rules), "windows", "x86_64").unwrap());
        assert!(allowed(Some(&rules), "osx", "aarch64").unwrap());
    }

    #[test]
    fn modern_native_classifiers_distinguish_platform_and_cpu() {
        let mac = "org.lwjgl:lwjgl:3.3.3:natives-macos-arm64";
        assert!(is_host_native(mac, "osx", "aarch64"));
        assert!(!is_host_native(mac, "linux", "aarch64"));
        assert!(!is_host_native(mac, "osx", "x86_64"));
        let windows = "org.lwjgl:lwjgl:3.3.3:natives-windows";
        assert!(is_host_native(windows, "windows", "x86_64"));
        assert!(!is_host_native(windows, "windows", "x86"));
    }

    #[test]
    fn legacy_classifier_is_selected_in_addition_to_regular_jar() {
        let file = json!({"url":"https://example.invalid", "path":"test.jar", "sha1":"", "size":1});
        let key = format!("native-{}", usize::BITS);
        let libraries = serde_json::from_value(json!([{
            "name":"example:test:1",
            "downloads":{"artifact":file, "classifiers":{(key):file}},
            "natives":{(host_os()):"native-${arch}"},
            "extract":{"exclude":["META-INF/"]}
        }]))
        .unwrap();
        let files = select(libraries).unwrap();
        assert_eq!(files.len(), 2);
        assert_eq!(files[0].extract, None);
        assert_eq!(files[1].extract, Some(vec!["META-INF/".to_owned()]));
    }

    #[test]
    fn missing_required_classifier_is_an_error() {
        let libraries = serde_json::from_value(json!([{
            "name":"example:test:1",
            "downloads":{"classifiers":{}},
            "natives":{(host_os()):"missing-native"}
        }]))
        .unwrap();
        let error = select(libraries).err().unwrap();
        assert!(error.to_string().contains("missing-native"));
    }
}
