use super::invalid;
use crate::error::ZephyrError;
use regex::Regex;
use serde::Deserialize;
use std::{collections::HashMap, env::consts, process::Command, sync::LazyLock};

#[derive(Deserialize)]
pub(super) struct Rule {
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
    #[serde(rename = "versionRange")]
    version_range: Option<VersionRange>,
}

#[derive(Deserialize)]
struct VersionRange {
    min: Option<String>,
    max: Option<String>,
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
        // versionRange can distinguish individual Windows builds.
        let pattern = Regex::new(r"[0-9]+(?:\.[0-9]+)+").ok()?;
        return Some(pattern.find(&version)?.as_str().to_owned());
    }
    Some(version.trim().to_owned())
}

pub(super) fn normalized_arch(arch: &str) -> &str {
    match arch {
        "amd64" | "x64" | "64" => "x86_64",
        "i386" | "i686" | "32" => "x86",
        "arm64" => "aarch64",
        "arm32" => "arm",
        _ => arch,
    }
}

pub(super) fn allowed(rules: Option<&[Rule]>) -> Result<bool, ZephyrError> {
    allowed_on(rules, host_os(), consts::ARCH)
}

fn allowed_on(rules: Option<&[Rule]>, os: &str, arch: &str) -> Result<bool, ZephyrError> {
    static VERSION: LazyLock<Option<String>> = LazyLock::new(host_version);
    let Some(rules) = rules else { return Ok(true) };
    // A rule list starts denied. The last matching action wins, with all
    // optional launcher features disabled.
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
        if rule.os.version.is_some() || rule.os.version_range.is_some() {
            let version = VERSION
                .as_deref()
                .ok_or_else(|| invalid("unknown OS version"))?;
            if !rule.os.matches_version(os, version)? {
                continue;
            }
        }
        allow = matches!(rule.action, Action::Allow);
    }
    Ok(allow)
}

impl Os {
    fn matches_version(&self, os: &str, version: &str) -> Result<bool, ZephyrError> {
        if let Some(pattern) = &self.version {
            let regex = Regex::new(pattern)
                .map_err(|e| invalid(format!("invalid OS version rule: {e}")))?;
            // Older regex rules match Java's os.version, which omits the Windows build.
            let java_version = if os == "windows" {
                version
                    .match_indices('.')
                    .nth(1)
                    .map_or(version, |(i, _)| &version[..i])
            } else {
                version
            };
            if !regex.is_match(java_version) {
                return Ok(false);
            }
        }
        if let Some(range) = &self.version_range {
            // Adjacent ranges share a boundary, e.g. the G1 and ZGC defaults in 26.4.
            let current = version_numbers(version);
            if range
                .min
                .as_deref()
                .is_some_and(|min| current < version_numbers(min))
                || range
                    .max
                    .as_deref()
                    .is_some_and(|max| current >= version_numbers(max))
            {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

fn version_numbers(version: &str) -> Vec<u64> {
    version
        .split(|character: char| !character.is_ascii_digit())
        .filter_map(|part| part.parse().ok())
        .collect()
}

pub(super) fn host_os() -> &'static str {
    match consts::OS {
        "macos" => "osx",
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn windows_ranges_use_the_build_number_and_do_not_overlap() {
        let older: Os = serde_json::from_value(json!({
            "versionRange": {"max": "10.0.17134"}
        }))
        .unwrap();
        let newer: Os = serde_json::from_value(json!({
            "version": "^10[.]0$", "versionRange": {"min": "10.0.17134"}
        }))
        .unwrap();
        for (version, modern) in [
            ("10.0.9600", false),
            ("10.0.17134", true),
            ("10.0.19044.5247", true),
        ] {
            assert_eq!(older.matches_version("windows", version).unwrap(), !modern);
            assert_eq!(newer.matches_version("windows", version).unwrap(), modern);
        }
    }

    #[test]
    fn last_matching_rule_wins_with_features_disabled() {
        let rules: Vec<Rule> = serde_json::from_value(json!([
            {"action":"allow"},
            {"action":"disallow", "os":{"name":"windows"}},
            {"action":"allow", "os":{"name":"windows", "arch":"amd64"}},
            {"action":"disallow", "features":{"is_demo_user":true}}
        ]))
        .unwrap();
        assert!(allowed_on(None, "windows", "x86").unwrap());
        assert!(!allowed_on(Some(&[]), "windows", "x86").unwrap());
        assert!(!allowed_on(Some(&rules), "windows", "x86").unwrap());
        assert!(allowed_on(Some(&rules), "windows", "x86_64").unwrap());
        assert!(allowed_on(Some(&rules), "osx", "aarch64").unwrap());
    }
}
