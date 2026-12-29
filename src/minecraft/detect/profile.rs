use super::{DetectedVersion, LoaderType};
use regex::Regex;
use serde_json::Value;
use std::path::Path;
use std::sync::LazyLock;

fn text(value: &Value) -> Option<&str> {
    value.as_str().map(str::trim).filter(|s| !s.is_empty())
}

fn game_id(id: &str) -> Option<&str> {
    // A custom instance name must not become the reported Minecraft version.
    static GAME_ID: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?x)^(?:
            [0-9]+\.[0-9]+(?:\.[0-9]+)?
                (?:-(?:pre|rc|snapshot)-?[0-9]+|\x20(?:Pre-Release|Release\x20Candidate)\x20[0-9]+)?
            | [0-9]{2}w[0-9]{2}[a-z]+
            | [abc][0-9]+\.[0-9]+[a-z0-9_.-]*
            | (?:rd|inf)-[0-9]+
        )$",
        )
        .unwrap()
    });
    GAME_ID.is_match(id).then_some(id)
}

pub(super) fn identify(root: &Value, directory: &Path) -> Option<DetectedVersion> {
    let id = text(&root["id"])?;
    let parent = text(&root["inheritsFrom"]);
    let main = text(&root["mainClass"]).unwrap_or_default();
    let components = Components::parse(root);
    let args: Vec<_> = match root["arguments"]["game"].as_array() {
        Some(game) => game.iter().filter_map(text).collect(),
        None => text(&root["minecraftArguments"])
            .unwrap_or_default()
            .split_whitespace()
            .collect(),
    };
    let argument = |key: &str| {
        args.windows(2)
            .find(|pair| pair[0] == key && !pair[1].starts_with("--"))
            .map(|pair| pair[1])
    };
    let neo = argument("--fml.neoForgeVersion").or(components.neo);
    let forge = argument("--fml.forgeVersion").or(components.forge);
    let target = argument("--launchTarget").unwrap_or_default();
    let tweak = argument("--tweakClass").unwrap_or_default();
    let (loader, version) = if neo.is_some() || target.starts_with("neoforge") {
        (LoaderType::NeoForge, neo)
    } else if forge.is_some() || target.starts_with("forge") || tweak.ends_with(".FMLTweaker") {
        (LoaderType::Forge, forge)
    } else if components.quilt.is_some() || main.starts_with("org.quiltmc.loader.") {
        (LoaderType::Quilt, components.quilt)
    } else if components.fabric.is_some() || main.starts_with("net.fabricmc.loader.") {
        (LoaderType::Fabric, components.fabric)
    } else if components.lite.is_some() || tweak.ends_with(".LiteLoaderTweaker") {
        (LoaderType::LiteLoader, components.lite)
    } else if components.optifine.is_some() || tweak.ends_with(".OptiFineTweaker") {
        (LoaderType::OptiFine, components.optifine)
    } else if matches!(
        main,
        "net.minecraft.client.main.Main"
            | "net.minecraft.client.Minecraft"
            | "com.mojang.minecraft.Minecraft"
            | "com.mojang.rubydung.RubyDung"
    ) {
        (LoaderType::Vanilla, None)
    } else if (parent.is_some() && (!main.is_empty() || root["libraries"].is_array()))
        || (root["downloads"]["client"].is_object() && root["libraries"].is_array())
        || main == "net.minecraft.launchwrapper.Launch"
    {
        (
            if main.is_empty() {
                LoaderType::Vanilla
            } else {
                LoaderType::Unknown
            },
            None,
        )
    } else {
        // An arbitrary JSON file with an id (or just a matching name) is not a version.
        return None;
    };

    // Launchers often replace id with the local instance name. Neither assets nor
    // assetIndex.id is a game version: multiple patches can share an asset index.
    let minecraft_version = argument("--fml.mcVersion")
        .or_else(|| text(&root["clientVersion"]))
        .or(components.minecraft)
        .or(parent)
        .or_else(|| text(&root["jar"]))
        .or_else(|| game_id(id));

    Some(DetectedVersion {
        path: directory.to_owned(),
        id: id.to_owned(),
        minecraft_version: minecraft_version.map(str::to_owned),
        loader,
        loader_version: version.map(str::to_owned),
        version_type: text(&root["type"]).map(str::to_owned),
    })
}

#[derive(Default)]
struct Components<'a> {
    minecraft: Option<&'a str>,
    forge: Option<&'a str>,
    neo: Option<&'a str>,
    fabric: Option<&'a str>,
    quilt: Option<&'a str>,
    lite: Option<&'a str>,
    optifine: Option<&'a str>,
}

impl<'a> Components<'a> {
    fn parse(root: &'a Value) -> Self {
        let mut result = Self::default();
        // HMCL records merged components in patches even when libraries are absent.
        for patch in root["patches"].as_array().into_iter().flatten() {
            let Some(version) = text(&patch["version"]) else {
                continue;
            };
            match text(&patch["id"]) {
                Some("game" | "net.minecraft") => result.minecraft = Some(version),
                Some("forge") => result.forge = Some(version),
                Some("neoforge") => result.neo = Some(version),
                Some("fabric") => result.fabric = Some(version),
                Some("quilt") => result.quilt = Some(version),
                Some("liteloader") => result.lite = Some(version),
                Some("optifine") => result.optifine = Some(version),
                _ => {}
            }
        }
        let Some(entries) = root["libraries"].as_array() else {
            return result;
        };
        for name in entries.iter().filter_map(|lib| text(&lib["name"])) {
            // Maven coordinates may end in a classifier such as ":universal".
            let mut parts = name.split(':');
            let (Some(group), Some(artifact), Some(version)) =
                (parts.next(), parts.next(), parts.next())
            else {
                continue;
            };
            if version.is_empty() {
                continue;
            }
            match (group, artifact) {
                ("net.fabricmc", "intermediary")
                | ("org.quiltmc", "hashed")
                | ("net.minecraft", "client") => result.minecraft = Some(version),
                ("net.fabricmc", "fabric-loader") => result.fabric = Some(version),
                ("org.quiltmc", "quilt-loader") => result.quilt = Some(version),
                ("net.neoforged", "neoforge") => result.neo = Some(version),
                ("net.minecraftforge" | "net.neoforged", "forge")
                | ("net.minecraftforge", "fmlloader") => {
                    // Early NeoForge and Forge use <game>-<loader>[-<game>].
                    let loader = match version.split_once('-') {
                        Some((game, build)) if !game.is_empty() && !build.is_empty() => {
                            result.minecraft = Some(game);
                            build
                                .strip_suffix(game)
                                .and_then(|s| s.strip_suffix('-'))
                                .unwrap_or(build)
                        }
                        _ => version,
                    };
                    if group == "net.neoforged" {
                        result.neo = Some(loader);
                    } else {
                        result.forge = Some(loader);
                    }
                }
                ("com.mumfrey", "liteloader") => result.lite = Some(version),
                ("optifine", "OptiFine") => {
                    result.optifine = Some(version);
                    if let Some((game, _)) = version.split_once('_') {
                        result.minecraft = Some(game);
                    }
                }
                _ => {}
            }
        }
        result
    }
}
