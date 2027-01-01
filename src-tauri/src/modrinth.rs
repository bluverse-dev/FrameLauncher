use crate::net;
use crate::{downloader::{self, Job}, e, instance_manager as im, models::*, tr, AppState};
use serde_json::{json, Value};
use std::{collections::HashSet, fs, path::{Path, PathBuf}};
use tauri::{AppHandle, State};

const API: &str = "https://api.modrinth.com/v2";
const HOSTS: [&str; 4] = ["cdn.modrinth.com", "github.com", "raw.githubusercontent.com", "gitlab.com"];

#[tauri::command]
pub async fn search_modrinth(state: State<'_, AppState>, query: String, mc_version: Option<String>, loader: Option<String>, project_type: String, limit: Option<u32>) -> Result<Vec<Value>, String> {
    let mut facets = vec![vec![format!("project_type:{project_type}")]];
    if let Some(v) = mc_version.filter(|v| !v.is_empty()) {
        facets.push(vec![format!("versions:{v}")]);
    }
    if let Some(l) = loader.map(|l| l.to_lowercase()).filter(|l| l != "vanilla" && !l.is_empty()) {
        facets.push(loaders_for(&l).iter().map(|l| format!("categories:{l}")).collect());
    }
    let index = if query.trim().is_empty() { "downloads" } else { "relevance" };
    let params = [
        ("index", index.to_string()),
        ("query", query),
        ("facets", serde_json::to_string(&facets).map_err(e)?),
        ("limit", limit.unwrap_or(20).clamp(1, 100).to_string()),
    ];
    let data: Value = state.http.get(format!("{API}/search")).query(&params).send().await.map_err(net)?
        .error_for_status().map_err(net)?.json().await.map_err(net)?;
    Ok(data["hits"].as_array().cloned().unwrap_or_default())
}

fn loaders_for(loader: &str) -> Vec<&str> {
    if loader == "quilt" { vec!["quilt", "fabric"] } else { vec![loader] }
}

async fn get(state: &AppState, path: &str, params: &[(&str, String)]) -> Result<Value, String> {
    state.http.get(format!("{API}/{path}")).query(params).send().await.map_err(net)?
        .error_for_status().map_err(net)?.json().await.map_err(net)
}

async fn versions(state: &AppState, project: &str, mc: Option<&str>, loader: Option<&str>) -> Result<Vec<Value>, String> {
    im::safe_name(project)?;
    let mut params = vec![("include_changelog", "false".to_string())];
    if let Some(v) = mc {
        params.push(("game_versions", json!([v]).to_string()));
    }
    if let Some(l) = loader {
        params.push(("loaders", json!(loaders_for(l)).to_string()));
    }
    Ok(get(state, &format!("project/{project}/version"), &params).await?.as_array().cloned().unwrap_or_default())
}

#[tauri::command]
pub async fn get_modrinth_versions(state: State<'_, AppState>, project_id: String, mc_version: Option<String>, loader: Option<String>) -> Result<Vec<Value>, String> {
    let loader = loader.map(|l| l.to_lowercase());
    versions(&state, &project_id, mc_version.as_deref(), loader.as_deref()).await
}

fn primary_file(version: &Value) -> Option<&Value> {
    let files = version["files"].as_array()?;
    files.iter().find(|f| f["primary"] == true).or_else(|| files.first())
}

fn file_job(version: &Value, dir: &Path, extension: &str) -> Result<Job, String> {
    let file = primary_file(version).ok_or(crate::tr("rs60", serde_json::json!({  })))?;
    let name = file["filename"].as_str().ok_or(crate::tr("rs61", serde_json::json!({  })))?;
    im::safe_name(name)?;
    if !name.ends_with(extension) {
        return Err(crate::tr("rs62", serde_json::json!({ "extension": extension.to_string(), "name": name.to_string() })));
    }
    Ok(Job {
        url: file["url"].as_str().ok_or(crate::tr("rs63", serde_json::json!({  })))?.into(),
        path: dir.join(name),
        sha1: file["hashes"]["sha1"].as_str().map(Into::into),
    })
}

async fn installed_projects(state: &AppState, mods: &Path) -> Result<Vec<(String, PathBuf)>, String> {
    let mut hashes = Vec::new();
    for entry in fs::read_dir(mods).map_err(e)?.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.ends_with(".jar") || name.ends_with(".jar.disabled") {
            if let Some(hash) = downloader::file_sha1(entry.path()).await {
                hashes.push((hash, entry.path()));
            }
        }
    }
    if hashes.is_empty() {
        return Ok(Vec::new());
    }
    let body = json!({ "hashes": hashes.iter().map(|h| &h.0).collect::<Vec<_>>(), "algorithm": "sha1" });
    let found: Value = state.http.post(format!("{API}/version_files")).json(&body).send().await.map_err(net)?
        .error_for_status().map_err(net)?.json().await.map_err(net)?;
    Ok(hashes.into_iter().filter_map(|(hash, path)| Some((found[&hash]["project_id"].as_str()?.to_string(), path))).collect())
}

#[tauri::command]
pub async fn install_modrinth_version(state: State<'_, AppState>, instance_id: String, project_id: String, version_id: Option<String>) -> Result<Vec<String>, String> {
    let cfg = im::load(&state.root, &instance_id)?;
    let loader = format!("{:?}", cfg.loader).to_lowercase();
    if cfg.loader == LoaderType::Vanilla {
        return Err(crate::tr("rs64", serde_json::json!({  })).into());
    }
    let mc = cfg.mc_version.as_str();
    let mods = state.root.join("instances").join(&cfg.id).join(".minecraft/mods");
    fs::create_dir_all(&mods).map_err(e)?;
    let installed = installed_projects(&state, &mods).await?;
    let incompatible = |name: &str| tr("incompatible", json!({ "name": name, "mc": mc, "loader": loader }));
    let fits = |v: &Value| {
        let has = |key: &str, x: &str| v[key].as_array().is_some_and(|a| a.iter().any(|i| i == x));
        has("game_versions", mc) && loaders_for(&loader).iter().any(|l| has("loaders", l))
    };

    let mut queue = vec![(Some(project_id), version_id, true)];
    let (mut seen, mut jobs, mut replaced) = (HashSet::new(), Vec::new(), Vec::new());
    while let Some((project, wanted, main)) = queue.pop() {
        let exact = match &wanted {
            Some(id) => {
                im::safe_name(id)?;
                Some(get(&state, &format!("version/{id}"), &[]).await?)
            }
            None => None,
        };
        let project = match project.or_else(|| exact.as_ref().and_then(|v| v["project_id"].as_str().map(Into::into))) {
            Some(p) => p,
            None => continue,
        };
        if !seen.insert(project.clone()) || (!main && installed.iter().any(|i| i.0 == project)) {
            continue;
        }
        let version = match exact.filter(|v| fits(v)) {
            Some(v) => v,
            None if main && wanted.is_some() => return Err(incompatible(&project)),
            None => {
                let list = versions(&state, &project, Some(mc), Some(&loader)).await?;
                list.iter().find(|v| v["version_type"] == "release")
                    .or_else(|| list.first().filter(|_| !main))
                    .cloned()
                    .ok_or_else(|| incompatible(&project))?
            }
        };
        let job = file_job(&version, &mods, ".jar")?;
        replaced.extend(installed.iter().filter(|i| i.0 == project && i.1 != job.path).map(|i| i.1.clone()));
        let present = installed.iter().any(|i| i.0 == project && i.1 == job.path);
        if !present {
            jobs.push(job);
        }
        for dep in version["dependencies"].as_array().into_iter().flatten() {
            if dep["dependency_type"] == "required" {
                queue.push((dep["project_id"].as_str().map(Into::into), dep["version_id"].as_str().map(Into::into), false));
            }
        }
    }
    let mut names = Vec::new();
    for job in &jobs {
        downloader::download(&state.http, job).await?;
        names.push(job.path.file_name().unwrap_or_default().to_string_lossy().into_owned());
    }
    for old in replaced {
        fs::remove_file(old).map_err(e)?;
    }
    Ok(names)
}

fn read_index(path: &Path) -> Result<Value, String> {
    let mut zip = zip::ZipArchive::new(fs::File::open(path).map_err(e)?).map_err(e)?;
    let entry = zip.by_name("modrinth.index.json").map_err(|_| crate::tr("rs65", serde_json::json!({  })))?;
    serde_json::from_reader(entry).map_err(e)
}

fn extract_overrides(pack: &Path, game_dir: &Path) -> Result<(), String> {
    let mut zip = zip::ZipArchive::new(fs::File::open(pack).map_err(e)?).map_err(e)?;
    for prefix in ["overrides/", "client-overrides/"] {
        for i in 0..zip.len() {
            let mut entry = zip.by_index(i).map_err(e)?;
            let Some(relative) = entry.name().strip_prefix(prefix).map(str::to_string) else { continue };
            if relative.is_empty() || entry.is_dir() {
                continue;
            }
            im::safe_rel(&relative)?;
            let target = game_dir.join(relative);
            fs::create_dir_all(target.parent().ok_or(crate::tr("rs66", serde_json::json!({  })))?).map_err(e)?;
            std::io::copy(&mut entry, &mut fs::File::create(target).map_err(e)?).map_err(e)?;
        }
    }
    Ok(())
}

fn pack_jobs(index: &Value, game_dir: &Path) -> Result<Vec<Job>, String> {
    let mut jobs = Vec::new();
    for file in index["files"].as_array().ok_or(crate::tr("rs67", serde_json::json!({  })))? {
        if file["env"]["client"] == "unsupported" {
            continue;
        }
        let path = file["path"].as_str().ok_or(crate::tr("rs68", serde_json::json!({  })))?;
        im::safe_rel(path)?;
        let url = file["downloads"].as_array().into_iter().flatten().filter_map(Value::as_str)
            .find(|u| reqwest::Url::parse(u).is_ok_and(|u| u.scheme() == "https" && u.host_str().is_some_and(|h| HOSTS.contains(&h))))
            .ok_or_else(|| crate::tr("rs69", serde_json::json!({ "path": path.to_string() })))?;
        let sha1 = file["hashes"]["sha1"].as_str().ok_or_else(|| crate::tr("rs70", serde_json::json!({ "path": path.to_string() })))?;
        jobs.push(Job { url: url.into(), path: game_dir.join(path), sha1: Some(sha1.into()) });
    }
    Ok(jobs)
}

fn pack_name(index: &Value, pack: &Path) -> String {
    index["name"].as_str().map(str::trim).filter(|n| !n.is_empty()).map(String::from)
        .or_else(|| pack.file_stem().map(|n| n.to_string_lossy().into_owned()))
        .unwrap_or_else(|| "Instance".into())
}

#[tauri::command]
pub fn read_mrpack_name(path: String) -> Result<String, String> {
    let pack = Path::new(&path);
    Ok(pack_name(&read_index(pack)?, pack))
}

async fn install_pack(app: &AppHandle, state: &AppState, pack: &Path, name: &str) -> Result<InstanceConfig, String> {
    let index = read_index(pack)?;
    let deps = &index["dependencies"];
    let mc = deps["minecraft"].as_str().ok_or(crate::tr("rs71", serde_json::json!({  })))?;
    let kinds = [("fabric-loader", LoaderType::Fabric), ("quilt-loader", LoaderType::Quilt), ("forge", LoaderType::Forge), ("neoforge", LoaderType::NeoForge)];
    let (loader, loader_version) = kinds.iter()
        .find_map(|(key, kind)| Some((*kind, Some(deps[*key].as_str()?.to_string()))))
        .unwrap_or((LoaderType::Vanilla, None));
    let title = if name.trim().is_empty() { pack_name(&index, pack) } else { name.to_string() };
    let cfg = im::create(&state.root, &title, None, mc, loader, loader_version)?;
    let instance = state.root.join("instances").join(&cfg.id);
    let game_dir = instance.join(".minecraft");

    let result = async {
        let parallel = crate::load_settings(&state.root)?.max_concurrent_downloads;
        downloader::download_all(app, &state.http, &cfg.id, "Модпак", pack_jobs(&index, &game_dir)?, parallel).await?;
        let (pack, game_dir) = (pack.to_path_buf(), game_dir.clone());
        tokio::task::spawn_blocking(move || extract_overrides(&pack, &game_dir)).await.map_err(e)?
    }
    .await;
    if let Err(x) = result {
        let _ = fs::remove_dir_all(instance);
        return Err(x);
    }
    Ok(cfg)
}

#[tauri::command]
pub async fn import_mrpack(app: AppHandle, state: State<'_, AppState>, mrpack_path: String, custom_name: String) -> Result<InstanceConfig, String> {
    install_pack(&app, &state, Path::new(&mrpack_path), &custom_name).await
}

#[tauri::command]
pub async fn download_mrpack(state: State<'_, AppState>, version_id: String) -> Result<String, String> {
    im::safe_name(&version_id)?;
    let version = get(&state, &format!("version/{version_id}"), &[]).await?;
    let temp = state.root.join("meta").join(format!("mrpack-{}", uuid::Uuid::new_v4()));
    let job = file_job(&version, &temp, ".mrpack")?;
    if let Err(x) = downloader::download(&state.http, &job).await {
        let _ = fs::remove_dir_all(&temp);
        return Err(x);
    }
    Ok(job.path.to_string_lossy().into_owned())
}

#[tauri::command]
pub fn discard_mrpack(state: State<'_, AppState>, path: String) -> Result<(), String> {
    let meta = state.root.join("meta");
    let temp = Path::new(&path).parent()
        .filter(|p| p.parent() == Some(meta.as_path()) && p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("mrpack-")))
        .ok_or(crate::tr("rs72", serde_json::json!({  })))?;
    fs::remove_dir_all(temp).map_err(e)
}

#[tauri::command]
pub async fn install_modrinth_content(state: State<'_, AppState>, instance_id: String, project_id: String, version_id: Option<String>, kind: String) -> Result<Vec<String>, String> {
    let cfg = im::load(&state.root, &instance_id)?;
    let folder = im::content_dir(&state.root, &cfg.id, &kind)?;
    let version = match version_id {
        Some(id) => {
            im::safe_name(&id)?;
            get(&state, &format!("version/{id}"), &[]).await?
        }
        None => versions(&state, &project_id, Some(&cfg.mc_version), None).await?.into_iter().next()
            .ok_or_else(|| crate::tr("rs73", serde_json::json!({ "a": (cfg.mc_version).to_string() })))?,
    };
    let job = file_job(&version, &folder, ".zip")?;
    downloader::download(&state.http, &job).await?;
    Ok(vec![job.path.file_name().unwrap_or_default().to_string_lossy().into_owned()])
}
