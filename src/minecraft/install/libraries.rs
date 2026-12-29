use super::{Download, InstallResult, invalid};
use crate::minecraft::rules::{Rule, allowed, host_os, normalized_arch};
use serde::Deserialize;
use std::{collections::HashMap, env::consts};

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

pub(super) fn select(libraries: Vec<Library>) -> InstallResult<Vec<Artifact>> {
    let os = host_os();
    let mut selected = Vec::new();
    for mut library in libraries {
        if !allowed(library.rules.as_deref())? {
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
