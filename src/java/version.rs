use crate::error::ZephyrError;
use std::collections::HashSet;
use std::env;
use std::fmt;
use std::path::{Path, PathBuf};
use std::process::Command;

#[cfg(windows)]
const JAVA_EXECUTABLE: &str = "java.exe";
#[cfg(not(windows))]
const JAVA_EXECUTABLE: &str = "java";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct ParsedVersion {
    major: u32,
    minor: u32,
    patch: u32,
    update: Option<u32>,
    build: Option<u32>,
}

/// A Java runtime discovered on the host.
///
/// `version` is the version string reported by Java. The numeric fields are
/// provided for callers that need to compare releases. For old Java releases
/// such as `1.8.0_381`, `major` is `8` and `update` is `Some(381)`.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct JavaVersion {
    pub version: String,
    pub major: u32,
    pub minor: u32,
    pub patch: u32,
    pub update: Option<u32>,
    pub build: Option<u32>,
    pub path: PathBuf,
}

impl JavaVersion {
    /// Parse the output of `java -version` and associate it with `path`.
    ///
    /// Java writes this output to stderr on most implementations, so callers
    /// should pass stdout and stderr together when they invoke Java manually.
    pub fn from_output(output: &str, path: impl AsRef<Path>) -> Option<Self> {
        for line in output.lines() {
            let Some(token) = version_token(line) else {
                continue;
            };
            let Some(parsed) = parse_version_token(token) else {
                continue;
            };

            return Some(Self {
                version: token.to_owned(),
                major: parsed.major,
                minor: parsed.minor,
                patch: parsed.patch,
                update: parsed.update,
                build: parsed.build,
                path: path.as_ref().to_path_buf(),
            });
        }

        None
    }

    /// Parse a version string without requiring a complete `java -version`
    /// output block. This is useful for configuration values such as
    /// `17.0.10+7` or `1.8.0_381`.
    pub fn parse(version: &str) -> Option<Self> {
        let token = version
            .lines()
            .find_map(version_token)
            .unwrap_or_else(|| version.trim())
            .trim_matches(['"', '\'']);
        let parsed = parse_version_token(token)?;

        Some(Self {
            version: token.to_owned(),
            major: parsed.major,
            minor: parsed.minor,
            patch: parsed.patch,
            update: parsed.update,
            build: parsed.build,
            path: PathBuf::new(),
        })
    }

    /// Return the release number in a comparable form.
    pub fn release(&self) -> (u32, u32, u32, Option<u32>) {
        (self.major, self.minor, self.patch, self.update)
    }
}

impl fmt::Display for JavaVersion {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.version)
    }
}

/// Find Java installations available through `JAVA_HOME`, `JDK_HOME`, or the
/// current `PATH`, and query each one with `java -version`.
///
/// Discovery is intentionally conservative. It does not walk the whole file
/// system or depend on a platform-specific registry. Missing Java runtimes,
/// inaccessible paths, and malformed command output are skipped, so callers
/// receive an empty vector when Java is not installed.
pub fn get_java_versions() -> Vec<JavaVersion> {
    let candidates = java_candidates();
    let mut seen_paths = HashSet::new();
    let mut versions = Vec::new();

    for candidate in candidates {
        let identity = canonical_path(&candidate);
        if !seen_paths.insert(identity) {
            continue;
        }

        if let Some(version) = query_java(&candidate) {
            versions.push(version);
        }
    }

    // If PATH was unavailable or contained no usable executable, let the OS
    // resolve `java` in the same way a shell command would. This also handles
    // command resolvers that do not expose a regular file in PATH.
    if versions.is_empty() {
        let command = PathBuf::from(JAVA_EXECUTABLE);
        if let Some(version) = query_java(&command) {
            versions.push(version);
        }
    }

    versions.sort_by(|left, right| {
        left.release()
            .cmp(&right.release())
            .then_with(|| left.version.cmp(&right.version))
            .then_with(|| left.path.cmp(&right.path))
    });
    versions
}

/// Validate and load one Java installation from a JDK home, a Java
/// executable path, or a command name available through `PATH`.
pub fn get_java_version(path: impl AsRef<Path>) -> Result<JavaVersion, ZephyrError> {
    let requested = path.as_ref();
    if requested.as_os_str().is_empty() {
        return Err(ZephyrError::JavaError(
            "Java path cannot be empty".to_owned(),
        ));
    }

    let executable = java_executable_path(requested);
    let output = Command::new(&executable)
        .arg("-version")
        .output()
        .map_err(|error| {
            ZephyrError::JavaError(format!(
                "failed to run Java '{}': {error}",
                executable.display()
            ))
        })?;

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let mut combined = String::with_capacity(stdout.len() + stderr.len() + 1);
    combined.push_str(&stdout);
    combined.push('\n');
    combined.push_str(&stderr);

    JavaVersion::from_output(&combined, &executable).ok_or_else(|| {
        let details = combined.trim();
        let message = if details.is_empty() {
            format!(
                "Java '{}' did not return a recognizable version",
                executable.display()
            )
        } else {
            format!(
                "Java '{}' returned an unrecognized version: {details}",
                executable.display()
            )
        };
        ZephyrError::JavaError(message)
    })
}

pub(crate) fn java_executable_path(path: &Path) -> PathBuf {
    if path.is_file() {
        return path.to_path_buf();
    }

    if path.is_dir() {
        return java_executable_in_directory(path);
    }

    // A bare `java` or `java.exe` should be resolved by the operating system
    // through PATH. Other non-existent paths are treated as JDK home paths so
    // the resulting error points at the expected `bin/java` location.
    if is_java_command(path) {
        path.to_path_buf()
    } else {
        java_executable_in_directory(path)
    }
}

fn java_executable_in_directory(directory: &Path) -> PathBuf {
    if directory
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("bin"))
    {
        directory.join(JAVA_EXECUTABLE)
    } else {
        directory.join("bin").join(JAVA_EXECUTABLE)
    }
}

fn is_java_command(path: &Path) -> bool {
    path.file_name().is_some_and(|name| {
        name.eq_ignore_ascii_case("java") || name.eq_ignore_ascii_case("java.exe")
    })
}

fn java_candidates() -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    let mut seen = HashSet::new();

    for variable in ["JAVA_HOME", "JDK_HOME"] {
        let Some(home) = env::var_os(variable).filter(|value| !value.is_empty()) else {
            continue;
        };
        let home = PathBuf::from(home);
        let bin = if home.file_name().is_some_and(|name| name == "bin") {
            home
        } else {
            home.join("bin")
        };
        add_candidate(bin.join(JAVA_EXECUTABLE), &mut candidates, &mut seen);
    }

    if let Some(path) = env::var_os("PATH") {
        for directory in env::split_paths(&path) {
            add_candidate(directory.join(JAVA_EXECUTABLE), &mut candidates, &mut seen);
        }
    }

    candidates
}

fn add_candidate(path: PathBuf, candidates: &mut Vec<PathBuf>, seen: &mut HashSet<PathBuf>) {
    // Avoid spawning a process for every non-existent PATH entry. Keep the
    // path itself rather than only its canonical form because canonicalization
    // fails for command resolvers and for paths that disappear between checks.
    if !path.is_file() {
        return;
    }

    let identity = canonical_path(&path);
    if seen.insert(identity) {
        candidates.push(path);
    }
}

fn canonical_path(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

fn query_java(path: &Path) -> Option<JavaVersion> {
    get_java_version(path).ok()
}

fn version_token(line: &str) -> Option<&str> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return None;
    }

    let lower = trimmed.to_ascii_lowercase();
    if let Some(index) = lower.find("version") {
        let prefix = lower[..index].trim_end();
        if prefix.ends_with("java") || prefix.ends_with("openjdk") {
            return first_token(trimmed[index + "version".len()..].trim_start());
        }
    }

    // `java --version` uses lines such as `openjdk 21.0.4 ...`, without the
    // word `version`.
    let mut fields = trimmed.split_whitespace();
    let command = fields.next()?.to_ascii_lowercase();
    if command == "java" || command == "openjdk" {
        return first_token(fields.next()?);
    }

    None
}

fn first_token(value: &str) -> Option<&str> {
    let value = value.trim_start();
    if let Some(value) = value.strip_prefix('"') {
        return value.split('"').next().filter(|token| !token.is_empty());
    }
    if let Some(value) = value.strip_prefix('\'') {
        return value.split('\'').next().filter(|token| !token.is_empty());
    }
    value.split_whitespace().next()
}

fn parse_version_token(token: &str) -> Option<ParsedVersion> {
    let token = token.trim().trim_matches(['"', '\'']);
    if token.is_empty() {
        return None;
    }

    let (release, build) = match token.split_once('+') {
        Some((release, build)) => (release, parse_leading_number(build)),
        None => (token, None),
    };

    let (release, update) = match release.split_once('_') {
        Some((release, update)) => (release, parse_leading_number(update)),
        None => {
            // Some tools abbreviate Java 8 as `8u381`.
            let position = release.find(['u', 'U']);
            match position {
                Some(position) => (
                    &release[..position],
                    parse_leading_number(&release[position + 1..]),
                ),
                None => (release, None),
            }
        }
    };

    let numbers: Vec<u32> = release
        .split('.')
        .filter_map(parse_leading_number)
        .collect();
    if numbers.is_empty() {
        return None;
    }

    let legacy = numbers[0] == 1 && numbers.len() > 1;
    let offset = usize::from(legacy);
    let major = numbers.get(offset).copied()?;
    let minor = numbers.get(offset + 1).copied().unwrap_or(0);
    let patch = numbers.get(offset + 2).copied().unwrap_or(0);

    Some(ParsedVersion {
        major,
        minor,
        patch,
        update,
        build,
    })
}

fn parse_leading_number(value: &str) -> Option<u32> {
    let digits: String = value
        .chars()
        .take_while(|character| character.is_ascii_digit())
        .collect();
    if digits.is_empty() {
        None
    } else {
        digits.parse().ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    pub fn test_java_versions() {
        let modern = JavaVersion::from_output(
            "openjdk version \"21.0.4\" 2024-07-16 LTS\nOpenJDK Runtime Environment (build 21.0.4+7-LTS)",
            "C:/Java/jdk-21/bin/java.exe",
        )
        .expect("modern Java output should be parsed");
        assert_eq!(modern.version, "21.0.4");
        assert_eq!(modern.release(), (21, 0, 4, None));
        assert_eq!(modern.build, None);

        let legacy = JavaVersion::from_output(
            "java version \"1.8.0_381\"\nJava(TM) SE Runtime Environment",
            "java",
        )
        .expect("legacy Java output should be parsed");
        assert_eq!(legacy.release(), (8, 0, 0, Some(381)));

        let early_access = JavaVersion::parse("17.0.10+7-LTS").expect("version should parse");
        assert_eq!(early_access.release(), (17, 0, 10, None));
        assert_eq!(early_access.build, Some(7));
        let from_block = JavaVersion::parse("openjdk version \"17.0.10\" 2024-01-16")
            .expect("a complete version output line should parse");
        assert_eq!(from_block.release(), (17, 0, 10, None));
        assert!(JavaVersion::parse("this is not a version").is_none());
    }

    #[test]
    fn get_versions_does_not_panic_without_java() {
        // Discovery is allowed to return an empty vector on machines without
        // Java. The assertion keeps this test independent of the host setup.
        let _ = get_java_versions();
    }

    #[test]
    fn add_java_version_accepts_an_available_java() {
        let candidates = java_candidates();
        let Some(path) = candidates.first() else {
            return;
        };

        let version = get_java_version(path).expect("a discovered Java should be usable");
        assert!(version.major > 0);
        assert_eq!(version.path, *path);
    }

    #[test]
    fn add_java_version_rejects_an_empty_path() {
        let error = get_java_version("").expect_err("an empty path must be rejected");
        assert!(error.to_string().contains("cannot be empty"));
    }
}
