use crate::{downloader::{self, Job}, e, instance_manager::{safe_name, safe_rel}, java_manager, models::LoaderType, AppState};
use serde::Serialize;
use serde_json::Value;
use std::{fs, io, path::{Path, PathBuf}, process::Stdio, time::Duration};
use tauri::{AppHandle, State};

const FABRIC: &str = "https://meta.fabricmc.net/v2/versions/loader";
const QUILT: &str = "https://meta.quiltmc.org/v3/versions/loader";
const NEO_API: &str = "https://maven.neoforged.net/api/maven/versions/releases/net/neoforged";
const NEO_MAVEN: &str = "https://maven.neoforged.net/releases/net/neoforged";
const FORGE_MAVEN: &str = "https://maven.minecraftforge.net/net/minecraftforge/forge";
const FORGE_PROMOS: &str = "https://files.minecraftforge.net/net/minecraftforge/forge/promotions_slim.json";
static INSTALL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[derive(Serialize)]
pub struct LoaderVersion {
    version: String,
    stable: bool,
}

pub struct Profile {
    pub main_class: String,
    pub libraries: Vec<(String, PathBuf)>,
    pub jvm_args: Vec<Value>,
    pub game_args: Vec<Value>,
    pub minecraft_args: Option<String>,
}

async fn get_text(http: &reqwest::Client, url: &str) -> Result<String, String> {
    http.get(url).send().await.map_err(e)?.error_for_status().map_err(e)?.text().await.map_err(e)
}

fn neo_artifact(mc: &str) -> (&'static str, String) {
    if mc == "1.20.1" {
        return ("forge", "1.20.1-".into());
    }
    let parts: Vec<&str> = mc.split('.').collect();
    let prefix = match parts.as_slice() {
        ["1", minor] => format!("{minor}.0."),
        ["1", minor, patch] => format!("{minor}.{patch}."),
        [year, drop] => format!("{year}.{drop}.0."),
        _ => format!("{mc}."),
    };
    ("neoforge", prefix)
}

#[tauri::command]
pub async fn get_loader_versions(state: State<'_, AppState>, loader: LoaderType, mc_version: String) -> Result<Vec<LoaderVersion>, String> {
    safe_name(&mc_version)?;
    let http = &state.http;
    let mc = mc_version.as_str();
    Ok(match loader {
        LoaderType::Vanilla => Vec::new(),
        LoaderType::Fabric | LoaderType::Quilt => {
            let base = if loader == LoaderType::Fabric { FABRIC } else { QUILT };
            let list = downloader::get_json(http, &format!("{base}/{mc}")).await?;
            let mut found: Vec<LoaderVersion> = list.as_array().ok_or(crate::tr("rs48", serde_json::json!({  })))?.iter()
                .filter_map(|v| {
                    let version = v["loader"]["version"].as_str()?.to_string();
                    let stable = v["loader"]["stable"].as_bool().unwrap_or(!version.contains('-'));
                    Some(LoaderVersion { version, stable })
                })
                .collect();
            found.sort_by(|a, b| version_key(&b.version).cmp(&version_key(&a.version)));
            found
        }
        LoaderType::NeoForge => {
            let (artifact, prefix) = neo_artifact(mc);
            let data = downloader::get_json(http, &format!("{NEO_API}/{artifact}")).await?;
            data["versions"].as_array().ok_or(crate::tr("rs49", serde_json::json!({  })))?.iter().rev()
                .filter_map(Value::as_str)
                .filter(|v| v.starts_with(&prefix))
                .map(|v| LoaderVersion {
                    version: if mc == "1.20.1" { v[prefix.len()..].into() } else { v.into() },
                    stable: !v.contains("-beta") && !v.contains("-alpha"),
                })
                .collect()
        }
        LoaderType::Forge => {
            let xml = get_text(http, &format!("{FORGE_MAVEN}/maven-metadata.xml")).await?;
            let promos = downloader::get_json(http, FORGE_PROMOS).await.unwrap_or_default();
            let recommended = promos["promos"][format!("{mc}-recommended")].as_str().map(str::to_string);
            let prefix = format!("{mc}-");
            let mut list: Vec<LoaderVersion> = xml.split("<version>").skip(1)
                .filter_map(|s| s.split("</version>").next()?.strip_prefix(&prefix))
                .map(|v| LoaderVersion { version: v.into(), stable: recommended.as_deref() == Some(v) })
                .collect();
            let number = |v: &str| v.split(|c: char| !c.is_ascii_digit()).map(|p| p.parse().unwrap_or(0)).collect::<Vec<u64>>();
            list.sort_by_key(|v| std::cmp::Reverse(number(&v.version)));
            list
        }
    })
}

fn version_key(v: &str) -> (Vec<u64>, bool, Vec<u64>) {
    let number = |s: &str| s.split(|c: char| !c.is_ascii_digit()).filter_map(|p| p.parse().ok()).collect::<Vec<u64>>();
    let (core, pre) = v.split_once('-').unwrap_or((v, ""));
    (number(core), pre.is_empty(), number(pre))
}

fn maven_path(name: &str) -> Result<String, String> {
    let (name, ext) = name.split_once('@').unwrap_or((name, "jar"));
    let p: Vec<&str> = name.split(':').collect();
    if p.len() < 3 {
        return Err(crate::tr("rs50", serde_json::json!({ "name": name.to_string() })));
    }
    let classifier = p.get(3).map(|c| format!("-{c}")).unwrap_or_default();
    let path = format!("{}/{}/{}/{}-{}{classifier}.{ext}", p[0].replace('.', "/"), p[1], p[2], p[1], p[2]);
    safe_rel(&path)?;
    Ok(path)
}

pub async fn install(app: &AppHandle, state: &AppState, instance_id: &str, mc: &str, loader: LoaderType, version: &str, java_component: &str) -> Result<Profile, String> {
    safe_name(mc)?;
    safe_name(version)?;
    let (kind, maven) = match loader {
        LoaderType::Fabric => ("fabric-loader", "https://maven.fabricmc.net/"),
        LoaderType::Quilt => ("quilt-loader", "https://maven.quiltmc.org/repository/release/"),
        LoaderType::Forge => ("forge", "https://libraries.minecraft.net/"),
        LoaderType::NeoForge => ("neoforge", "https://libraries.minecraft.net/"),
        LoaderType::Vanilla => return Err(crate::tr("rs51", serde_json::json!({  })).into()),
    };
    let profile_id = format!("{kind}-{version}-{mc}");
    let path = state.root.join("meta/versions").join(&profile_id).join(format!("{profile_id}.json"));
    match loader {
        LoaderType::Fabric | LoaderType::Quilt => {
            let base = if loader == LoaderType::Fabric { FABRIC } else { QUILT };
            downloader::download(&state.http, &Job { url: format!("{base}/{mc}/{version}/profile/json"), path: path.clone(), sha1: None }).await?;
        }
        _ => {
            let _guard = INSTALL.lock().await;
            if !path.is_file() {
                run_installer(app, state, instance_id, mc, loader, version, java_component, &path).await?;
            }
        }
    }
    let profile: Value = serde_json::from_slice(&fs::read(&path).map_err(e)?).map_err(e)?;

    let mut jobs = Vec::new();
    let mut libraries = Vec::new();
    for lib in profile["libraries"].as_array().ok_or(crate::tr("rs52", serde_json::json!({  })))? {
        if !downloader::rules_allow(lib) {
            continue;
        }
        let name = lib["name"].as_str().ok_or(crate::tr("rs53", serde_json::json!({  })))?;
        let artifact = &lib["downloads"]["artifact"];
        let relative = match artifact["path"].as_str() {
            Some(p) => {
                safe_rel(p)?;
                p.to_string()
            }
            None => maven_path(name)?,
        };
        let url = match artifact["url"].as_str() {
            Some(url) => url.to_string(),
            None => format!("{}/{relative}", lib["url"].as_str().unwrap_or(maven).trim_end_matches('/')),
        };
        let target = state.root.join("meta/libraries").join(&relative);
        if !url.is_empty() {
            let sha1 = artifact["sha1"].as_str().or_else(|| lib["sha1"].as_str()).map(Into::into);
            jobs.push(Job { url, path: target.clone(), sha1 });
        } else if !target.is_file() {
            let _ = fs::remove_file(&path);
            return Err(crate::tr("rs54", serde_json::json!({ "name": name.to_string() })));
        }
        libraries.push((name.to_string(), target));
    }
    let parallel = crate::load_settings(&state.root)?.max_concurrent_downloads;
    downloader::download_all(app, &state.http, instance_id, kind, jobs, parallel).await?;

    let args = |k: &str| profile["arguments"][k].as_array().cloned().unwrap_or_default();
    Ok(Profile {
        main_class: profile["mainClass"].as_str().ok_or(crate::tr("rs55", serde_json::json!({  })))?.into(),
        libraries,
        jvm_args: args("jvm"),
        game_args: args("game"),
        minecraft_args: profile["minecraftArguments"].as_str().map(Into::into),
    })
}

#[allow(clippy::too_many_arguments)]
async fn run_installer(app: &AppHandle, state: &AppState, instance_id: &str, mc: &str, loader: LoaderType, version: &str, java_component: &str, profile_path: &Path) -> Result<(), String> {
    let url = if loader == LoaderType::Forge {
        let full = format!("{mc}-{version}");
        format!("{FORGE_MAVEN}/{full}/forge-{full}-installer.jar")
    } else {
        let (artifact, _) = neo_artifact(mc);
        let full = if mc == "1.20.1" { format!("{mc}-{version}") } else { version.to_string() };
        format!("{NEO_MAVEN}/{artifact}/{full}/{artifact}-{full}-installer.jar")
    };
    let java = java_manager::ensure_java(app, state, java_component).await?;
    let staging = state.root.join("instances").join(instance_id).join(".loader-install");
    let _ = fs::remove_dir_all(&staging);
    fs::create_dir_all(&staging).map_err(e)?;

    let result = async {
        downloader::progress(app, instance_id, "Інсталятор лоадера", 0, 2, String::new());
        let installer = staging.join("installer.jar");
        let sha1 = get_text(&state.http, &format!("{url}.sha1")).await?.trim().to_string();
        downloader::download(&state.http, &Job { url, path: installer.clone(), sha1: Some(sha1) }).await?;
        fs::write(staging.join("launcher_profiles.json"), r#"{"profiles":{}}"#).map_err(e)?;

        downloader::progress(app, instance_id, "Встановлення лоадера (кілька хвилин)", 1, 2, String::new());
        let mut cmd = tokio::process::Command::new(java);
        cmd.arg("-jar").arg(&installer).arg("--installClient").arg(&staging)
            .current_dir(&staging).stdin(Stdio::null()).kill_on_drop(true);
        #[cfg(windows)]
        cmd.creation_flags(0x0800_0000);
        let out = tokio::time::timeout(Duration::from_secs(900), cmd.output()).await
            .map_err(|_| crate::tr("rs56", serde_json::json!({  })).to_string())?
            .map_err(e)?;
        if !out.status.success() {
            let text = String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
            let mut tail: Vec<&str> = text.lines().rev().take(8).collect();
            tail.reverse();
            return Err(crate::tr("rs57", serde_json::json!({ "a": (tail.join("\n")).to_string() })));
        }

        let profile = fs::read_dir(staging.join("versions")).map_err(e)?.flatten()
            .map(|d| d.path().join(format!("{}.json", d.file_name().to_string_lossy())))
            .find(|p| fs::read(p).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()).is_some_and(|v| v["inheritsFrom"].is_string()))
            .ok_or(crate::tr("rs58", serde_json::json!({  })))?;
        copy_new(&staging.join("libraries"), &state.root.join("meta/libraries")).map_err(e)?;
        fs::create_dir_all(profile_path.parent().ok_or(crate::tr("rs59", serde_json::json!({  })))?).map_err(e)?;
        fs::copy(profile, profile_path).map_err(e)?;
        Ok::<(), String>(())
    }
    .await;
    let _ = fs::remove_dir_all(&staging);
    result
}

fn copy_new(from: &Path, to: &Path) -> io::Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_new(&entry.path(), &target)?;
        } else if fs::metadata(&target).map(|m| m.len()).ok() != Some(entry.metadata()?.len()) {
            fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}
