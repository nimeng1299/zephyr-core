use super::{Directories, profile::Profile};
use crate::account::Account;
use crate::error::ZephyrError;
use crate::minecraft::{detect::DetectedVersion, invalid, paths, rules};
use serde::Deserialize;
use std::env;
use std::path::Path;

#[derive(Default, Deserialize)]
pub(super) struct Arguments {
    #[serde(rename = "default-user-jvm", default)]
    default_user_jvm: Vec<Argument>,
    #[serde(default)]
    jvm: Vec<Argument>,
    #[serde(default)]
    game: Vec<Argument>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Argument {
    Plain(String),
    Conditional {
        rules: Option<Vec<rules::Rule>>,
        value: Values,
    },
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Values {
    One(String),
    Many(Vec<String>),
}

impl Arguments {
    pub(super) fn inherit(&mut self, mut parent: Self, replace_game: bool) {
        parent.default_user_jvm.append(&mut self.default_user_jvm);
        parent.jvm.append(&mut self.jvm);
        // Legacy minecraftArguments is a complete command line. Modern game arrays extend it.
        if replace_game {
            parent.game = std::mem::take(&mut self.game);
        } else {
            parent.game.append(&mut self.game);
        }
        *self = parent;
    }

    pub(super) fn legacy(&mut self, template: &str) -> Result<(), ZephyrError> {
        // Tokenize before substitution so spaces in paths and player names are preserved.
        let words = shlex::split(template).ok_or_else(|| invalid("invalid minecraftArguments"))?;
        self.game
            .splice(..0, words.into_iter().map(Argument::Plain));
        Ok(())
    }
}

fn select(arguments: &[Argument]) -> Result<Vec<&str>, ZephyrError> {
    let mut result = Vec::new();
    for argument in arguments {
        match argument {
            Argument::Plain(value) => result.push(value.as_str()),
            Argument::Conditional { rules, value } if rules::allowed(rules.as_deref())? => {
                match value {
                    Values::One(value) => result.push(value),
                    Values::Many(values) => result.extend(values.iter().map(String::as_str)),
                }
            }
            _ => {}
        }
    }
    Ok(result)
}

fn require_file(path: &Path) -> Result<(), ZephyrError> {
    if !path.is_file() {
        return Err(invalid(format!(
            "missing Minecraft file: {}",
            path.display()
        )));
    }
    Ok(())
}

fn classpath(profile: &Profile, libraries: &Path) -> Result<String, ZephyrError> {
    require_file(&profile.client)?;
    let mut files = Vec::new();
    for lib in &profile.libraries {
        if let Some(entry) = lib.classpath_entry(libraries)? {
            require_file(&entry)?;
            files.push(entry);
        }
    }
    files.push(profile.client.clone());
    env::join_paths(files)
        .map_err(|e| invalid(format!("invalid classpath: {e}")))?
        .into_string()
        .map_err(|_| invalid("classpath must be valid UTF-8"))
}

fn text(path: &Path) -> Result<&str, ZephyrError> {
    path.to_str()
        .ok_or_else(|| invalid(format!("path must be valid UTF-8: {}", path.display())))
}

pub(super) fn build(
    profile: &Profile,
    version: &DetectedVersion,
    account: &Account,
    dirs: &Directories,
) -> Result<Vec<String>, ZephyrError> {
    let main = profile
        .main_class
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| invalid("missing mainClass in launch profile"))?;
    let classpath = classpath(profile, &dirs.libraries)?;
    let index = profile
        .asset_index
        .as_ref()
        .map(|i| i.id.as_str())
        .or(profile.assets.as_deref())
        .unwrap_or("legacy");
    paths::check_name(index)?;
    let virtual_assets = dirs.assets.join("virtual").join(index);
    let Account::Offline(player) = account;
    let uuid = player.uuid.replace('-', "");
    let expand = |template: &str| -> Result<String, ZephyrError> {
        // A substituted value may itself contain a literal placeholder.
        let mut rest = template;
        let mut result = String::new();
        while let Some((prefix, tail)) = rest.split_once("${") {
            let (key, suffix) = tail
                .split_once('}')
                .ok_or_else(|| invalid(format!("invalid argument: {template}")))?;
            result.push_str(prefix);
            result.push_str(match key {
                "auth_player_name" => &player.username,
                "auth_uuid" => &uuid,
                "auth_access_token" | "auth_session" => "0",
                "auth_xuid" | "clientid" => "",
                "user_type" => "legacy",
                "user_properties" | "profile_properties" => "{}",
                "version_name" => &version.id,
                "version_type" => version.version_type.as_deref().unwrap_or("release"),
                "game_directory" => text(&dirs.game)?,
                "assets_root" => text(&dirs.assets)?,
                "assets_index_name" => index,
                "game_assets" => text(&virtual_assets)?,
                "natives_directory" => text(&dirs.natives)?,
                "library_directory" => text(&dirs.libraries)?,
                "classpath" => &classpath,
                "classpath_separator" => {
                    if cfg!(windows) {
                        ";"
                    } else {
                        ":"
                    }
                }
                "launcher_name" => env!("CARGO_PKG_NAME"),
                "launcher_version" => env!("CARGO_PKG_VERSION"),
                _ => return Err(invalid(format!("unsupported launch placeholder: {key}"))),
            });
            rest = suffix;
        }
        result.push_str(rest);
        Ok(result)
    };

    let mut jvm = select(&profile.arguments.default_user_jvm)?;
    jvm.extend(select(&profile.arguments.jvm)?);
    if !jvm
        .iter()
        .any(|arg| arg.starts_with("-Djava.library.path="))
    {
        jvm.push("-Djava.library.path=${natives_directory}");
    }
    if !jvm
        .iter()
        .any(|arg| matches!(*arg, "-cp" | "-classpath" | "--class-path"))
    {
        jvm.extend(["-cp", "${classpath}"]);
    }
    let mut args = jvm.into_iter().map(expand).collect::<Result<Vec<_>, _>>()?;
    if let Some(log) = profile.logging.as_ref().and_then(|l| l.client.as_ref()) {
        paths::check_name(&log.file.id)?;
        let config = paths::child(&dirs.assets, &format!("log_configs/{}", log.file.id))?;
        require_file(&config)?;
        args.push(log.argument.replace("${path}", text(&config)?));
    }
    args.push(main.to_owned());
    for argument in select(&profile.arguments.game)? {
        args.push(expand(argument)?);
    }
    Ok(args)
}
