use crate::net;
use crate::{e, loaders, models::*, AppState};
use futures::{stream, StreamExt};
use serde::Serialize;
use serde_json::Value;
use sha1::{Digest, Sha1};
use std::{collections::HashSet, fs, path::{Path, PathBuf}};
use tauri::{AppHandle, Emitter, State};
use tokio::io::AsyncWriteExt;

const MANIFEST: &str = "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json";
const RESOURCES: &str = "https://resources.download.minecraft.net";
pub const OS: &str = if cfg!(windows) { "windows" } else if cfg!(target_os = "macos") { "osx" } else { "linux" };

pub struct Job {
    pub url: String,
    pub path: PathBuf,
    pub sha1: Option<String>,
}

#[derive(Serialize, Clone)]
struct Progress<'a> {
    instance_id: &'a str,
    stage: &'a str,
    current: usize,
    total: usize,
    file_name: String,
}

pub fn progress(app: &AppHandle, instance_id: &str, stage: &str, current: usize, total: usize, file_name: String) {
    let _ = app.emit("download-progress", Progress { instance_id, stage, current, total, file_name });
}

pub async fn file_sha1(path: PathBuf) -> Option<String> {
    tokio::task::spawn_blocking(move || {
        let mut file = fs::File::open(path).ok()?;
        let mut hasher = Sha1::new();
        std::io::copy(&mut file, &mut hasher).ok()?;
        Some(hex::encode(hasher.finalize()))
    })
    .await
    .ok()
    .flatten()
}

async fn fetch_once(http: &reqwest::Client, job: &Job, tmp: &Path) -> Result<(), String> {
    let mut res = http.get(&job.url).send().await.map_err(net)?.error_for_status().map_err(net)?;
    let mut file = tokio::fs::File::create(tmp).await.map_err(e)?;
    let mut hasher = Sha1::new();
    while let Some(chunk) = res.chunk().await.map_err(net)? {
        hasher.update(&chunk);
        file.write_all(&chunk).await.map_err(e)?;
    }
    file.flush().await.map_err(e)?;
    drop(file);
    if job.sha1.as_ref().is_some_and(|s| !s.eq_ignore_ascii_case(&hex::encode(hasher.finalize()))) {
        return Err(crate::tr("rs5", serde_json::json!({  })).into());
    }
    tokio::fs::rename(tmp, &job.path).await.map_err(e)
}

pub async fn download(http: &reqwest::Client, job: &Job) -> Result<(), String> {
    if job.path.is_file() {
        match &job.sha1 {
            None => return Ok(()),
            Some(s) if file_sha1(job.path.clone()).await.is_some_and(|h| h.eq_ignore_ascii_case(s)) => return Ok(()),
            _ => {}
        }
    }
    let parent = job.path.parent().ok_or(crate::tr("rs6", serde_json::json!({  })))?;
    tokio::fs::create_dir_all(parent).await.map_err(e)?;
    let tmp = PathBuf::from(format!("{}.{}.part", job.path.display(), uuid::Uuid::new_v4().simple()));
    let mut last = String::new();
    for attempt in 1..=3u64 {
        match fetch_once(http, job, &tmp).await {
            Ok(()) => return Ok(()),
            Err(x) => last = x,
        }
        tokio::time::sleep(std::time::Duration::from_secs(attempt)).await;
    }
    let _ = tokio::fs::remove_file(&tmp).await;
    Err(crate::tr("rs7", serde_json::json!({ "a": (job.url).to_string(), "last": last.to_string() })))
}

pub async fn download_all(app: &AppHandle, http: &reqwest::Client, id: &str, stage: &str, mut jobs: Vec<Job>, parallel: usize) -> Result<(), String> {
    let mut seen = HashSet::new();
    jobs.retain(|j| seen.insert(j.path.clone()));
    let total = jobs.len();
    progress(app, id, stage, 0, total, String::new());
    let tasks = jobs.into_iter().map(|job| {
        let http = http.clone();
        async move {
            download(&http, &job).await?;
            Ok::<String, String>(job.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default())
        }
    });
    let mut results = stream::iter(tasks).buffer_unordered(parallel.max(1));
    let mut done = 0;
    while let Some(result) = results.next().await {
        done += 1;
        progress(app, id, stage, done, total, result?);
    }
    Ok(())
}

pub async fn get_json(http: &reqwest::Client, url: &str) -> Result<Value, String> {
    http.get(url).send().await.map_err(net)?.error_for_status().map_err(net)?.json().await.map_err(net)
}

fn read_value(path: &Path) -> Result<Value, String> {
    serde_json::from_slice(&fs::read(path).map_err(e)?).map_err(|x| format!("{}: {x}", path.display()))
}

#[derive(Serialize)]
pub struct McVersion {
    id: String,
    kind: String,
    release_time: String,
}

#[tauri::command]
pub async fn fetch_mc_versions(state: State<'_, AppState>) -> Result<Vec<McVersion>, String> {
    let manifest = get_json(&state.http, MANIFEST).await?;
    let text = |v: &Value, k: &str| v[k].as_str().unwrap_or_default().to_string();
    Ok(manifest["versions"].as_array().ok_or(crate::tr("rs8", serde_json::json!({  })))?.iter()
        .map(|v| McVersion { id: text(v, "id"), kind: text(v, "type"), release_time: text(v, "releaseTime") })
        .collect())
}

async fn version_json(state: &AppState, version: &str) -> Result<Value, String> {
    crate::instance_manager::safe_name(version)?;
    let path = state.root.join("meta/versions").join(version).join(format!("{version}.json"));
    if !path.is_file() {
        let manifest = get_json(&state.http, MANIFEST).await?;
        let entry = manifest["versions"].as_array().and_then(|l| l.iter().find(|v| v["id"] == version))
            .ok_or_else(|| crate::tr("rs9", serde_json::json!({ "version": version.to_string() })))?;
        let job = Job {
            url: entry["url"].as_str().ok_or(crate::tr("rs10", serde_json::json!({  })))?.into(),
            path: path.clone(),
            sha1: entry["sha1"].as_str().map(Into::into),
        };
        download(&state.http, &job).await?;
    }
    read_value(&path)
}

pub fn rules_allow(value: &Value) -> bool {
    let Some(rules) = value["rules"].as_array() else { return true };
    let mut allowed = false;
    for rule in rules {
        if !rule["features"].is_null() {
            continue;
        }
        let name_ok = rule["os"]["name"].as_str().map_or(true, |n| n == OS);
        let arch_ok = match rule["os"]["arch"].as_str() {
            None => true,
            Some("x86") => cfg!(target_arch = "x86"),
            Some("arm64") => cfg!(target_arch = "aarch64"),
            Some(a) => a == std::env::consts::ARCH,
        };
        if name_ok && arch_ok {
            allowed = rule["action"] == "allow";
        }
    }
    allowed
}

fn extract_natives(jar: &Path, dest: &Path) -> Result<(), String> {
    let mut zip = zip::ZipArchive::new(fs::File::open(jar).map_err(e)?).map_err(e)?;
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(e)?;
        let Some(name) = entry.enclosed_name() else { continue };
        if entry.is_dir() || name.starts_with("META-INF") {
            continue;
        }
        let out = dest.join(name);
        if let Some(parent) = out.parent() {
            fs::create_dir_all(parent).map_err(e)?;
        }
        std::io::copy(&mut entry, &mut fs::File::create(out).map_err(e)?).map_err(e)?;
    }
    Ok(())
}

pub struct Prepared {
    pub version: Value,
    pub main_class: String,
    pub classpath: Vec<PathBuf>,
    pub natives_dir: PathBuf,
    pub assets_dir: PathBuf,
    pub game_assets: PathBuf,
    pub asset_index: String,
    pub jvm_args: Vec<Value>,
    pub game_args: Vec<Value>,
    pub log_argument: Option<String>,
}

fn library_key(name: &str) -> String {
    name.split(':').enumerate().filter(|(i, _)| *i != 2).map(|(_, s)| s).collect::<Vec<_>>().join(":")
}

pub async fn java_requirement(state: &AppState, mc: &str) -> Result<(String, u32), String> {
    let java = version_json(state, mc).await?["javaVersion"].clone();
    Ok((java["component"].as_str().unwrap_or("jre-legacy").to_string(), java["majorVersion"].as_u64().unwrap_or(8) as u32))
}

pub async fn prepare(app: &AppHandle, state: &AppState, cfg: &InstanceConfig) -> Result<Prepared, String> {
    let id = cfg.id.as_str();
    let meta = state.root.join("meta");
    let libs_dir = meta.join("libraries");
    let parallel = crate::load_settings(&state.root)?.max_concurrent_downloads;
    progress(app, id, "Метадані", 0, 1, cfg.mc_version.clone());
    let mut version = version_json(state, &cfg.mc_version).await?;
    let java_component = version["javaVersion"]["component"].as_str().unwrap_or("jre-legacy").to_string();

    let mut jobs = Vec::new();
    let mut classpath = Vec::new();
    let mut natives = Vec::new();
    let mut keys = HashSet::new();
    let mut main_class = version["mainClass"].as_str().ok_or(crate::tr("rs11", serde_json::json!({  })))?.to_string();
    let array = |v: &Value| v.as_array().cloned().unwrap_or_default();
    let mut jvm_args = array(&version["arguments"]["jvm"]);
    let mut game_args = array(&version["arguments"]["game"]);

    if cfg.loader != LoaderType::Vanilla {
        let loader = cfg.loader_version.as_deref().ok_or(crate::tr("rs12", serde_json::json!({  })))?;
        let profile = loaders::install(app, state, id, &cfg.mc_version, cfg.loader, loader, &java_component).await?;
        main_class = profile.main_class;
        for (name, path) in profile.libraries {
            keys.insert(library_key(&name));
            classpath.push(path);
        }
        jvm_args.extend(profile.jvm_args);
        match profile.minecraft_args {
            Some(args) => version["minecraftArguments"] = Value::String(args),
            None => game_args.extend(profile.game_args),
        }
    }

    for lib in array(&version["libraries"]) {
        if !rules_allow(&lib) {
            continue;
        }
        let name = lib["name"].as_str().unwrap_or_default();
        let job_for = |a: &Value| -> Option<Job> {
            let path = a["path"].as_str()?;
            crate::instance_manager::safe_rel(path).ok()?;
            Some(Job { url: a["url"].as_str()?.into(), path: libs_dir.join(path), sha1: a["sha1"].as_str().map(Into::into) })
        };
        if let Some(job) = job_for(&lib["downloads"]["artifact"]) {
            if !keys.contains(&library_key(name)) {
                classpath.push(job.path.clone());
                jobs.push(job);
            }
        }
        if let Some(classifier) = lib["natives"][OS].as_str() {
            let classifier = classifier.replace("${arch}", if cfg!(target_pointer_width = "64") { "64" } else { "32" });
            if let Some(job) = job_for(&lib["downloads"]["classifiers"][&classifier]) {
                natives.push(job.path.clone());
                jobs.push(job);
            }
        }
    }

    let client = &version["downloads"]["client"];
    let client_jar = meta.join("versions").join(&cfg.mc_version).join(format!("{}.jar", cfg.mc_version));
    jobs.push(Job {
        url: client["url"].as_str().ok_or(crate::tr("rs13", serde_json::json!({  })))?.into(),
        path: client_jar.clone(),
        sha1: client["sha1"].as_str().map(Into::into),
    });
    classpath.push(client_jar);

    let logging = &version["logging"]["client"];
    let mut log_argument = None;
    if let (Some(file_id), Some(url), Some(arg)) = (logging["file"]["id"].as_str(), logging["file"]["url"].as_str(), logging["argument"].as_str()) {
        crate::instance_manager::safe_name(file_id)?;
        let path = meta.join("assets/log_configs").join(file_id);
        log_argument = Some(arg.replace("${path}", &path.to_string_lossy()));
        jobs.push(Job { url: url.into(), path, sha1: logging["file"]["sha1"].as_str().map(Into::into) });
    }
    download_all(app, &state.http, id, "Бібліотеки", jobs, parallel).await?;

    let natives_dir = state.root.join("instances").join(id).join(".natives");
    let dest = natives_dir.clone();
    tokio::task::spawn_blocking(move || {
        let _ = fs::remove_dir_all(&dest);
        fs::create_dir_all(&dest).map_err(e)?;
        natives.iter().try_for_each(|jar| extract_natives(jar, &dest))
    })
    .await
    .map_err(e)??;

    let assets_dir = meta.join("assets");
    let index = &version["assetIndex"];
    let asset_index = index["id"].as_str().ok_or(crate::tr("rs14", serde_json::json!({  })))?.to_string();
    crate::instance_manager::safe_name(&asset_index)?;
    let index_path = assets_dir.join("indexes").join(format!("{asset_index}.json"));
    let index_job = Job {
        url: index["url"].as_str().ok_or(crate::tr("rs15", serde_json::json!({  })))?.into(),
        path: index_path.clone(),
        sha1: index["sha1"].as_str().map(Into::into),
    };
    download(&state.http, &index_job).await?;
    let index = read_value(&index_path)?;
    let mut jobs = Vec::new();
    let mut named = Vec::new();
    for (name, object) in index["objects"].as_object().ok_or(crate::tr("rs16", serde_json::json!({  })))? {
        let hash = object["hash"].as_str().filter(|h| h.len() == 40 && h.bytes().all(|b| b.is_ascii_hexdigit()))
            .ok_or(crate::tr("rs17", serde_json::json!({  })))?;
        let relative = format!("{}/{hash}", &hash[..2]);
        let path = assets_dir.join("objects").join(&relative);
        named.push((name.clone(), path.clone()));
        jobs.push(Job { url: format!("{RESOURCES}/{relative}"), path, sha1: Some(hash.into()) });
    }
    download_all(app, &state.http, id, "Ресурси гри", jobs, parallel).await?;

    let mut game_assets = assets_dir.clone();
    if index["virtual"] == true || index["map_to_resources"] == true {
        game_assets = if index["map_to_resources"] == true {
            state.root.join("instances").join(id).join(".minecraft/resources")
        } else {
            assets_dir.join("virtual").join(&asset_index)
        };
        for (name, source) in named {
            crate::instance_manager::safe_rel(&name)?;
            let target = game_assets.join(name);
            if !target.exists() {
                fs::create_dir_all(target.parent().ok_or(crate::tr("rs18", serde_json::json!({  })))?).map_err(e)?;
                fs::copy(source, target).map_err(e)?;
            }
        }
    }

    Ok(Prepared { version, main_class, classpath, natives_dir, assets_dir, game_assets, asset_index, jvm_args, game_args, log_argument })
}
