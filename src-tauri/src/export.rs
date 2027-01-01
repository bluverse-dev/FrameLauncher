use crate::{e, instance_manager as im, models::LoaderType, net, AppState};
use serde_json::{json, Map, Value};
use sha1::{Digest, Sha1};
use std::{fs, io::{self, Write}, path::{Path, PathBuf}};
use tauri::State;

fn collect(path: &Path, out: &mut Vec<PathBuf>) -> io::Result<()> {
    let Ok(meta) = fs::symlink_metadata(path) else { return Ok(()) };
    if meta.is_dir() {
        for entry in fs::read_dir(path)? {
            collect(&entry?.path(), out)?;
        }
    } else if meta.is_file() && path.extension().is_none_or(|x| x != "disabled") {
        out.push(path.to_path_buf());
    }
    Ok(())
}

#[tauri::command]
pub async fn export_instance_mrpack(state: State<'_, AppState>, instance_id: String, dest_path: String) -> Result<(), String> {
    let cfg = im::load(&state.root, &instance_id)?;
    let game = state.root.join("instances").join(&instance_id).join(".minecraft");
    let mut paths = Vec::new();
    for name in ["mods", "config", "defaultconfigs", "kubejs", "resourcepacks", "shaderpacks", "options.txt"] {
        collect(&game.join(name), &mut paths).map_err(e)?;
    }
    let mut entries = Vec::new();
    for path in paths {
        let name = path.strip_prefix(&game).map_err(e)?.to_string_lossy().replace('\\', "/");
        let hash = if name.starts_with("mods/") && name.ends_with(".jar") {
            Some(format!("{:x}", Sha1::digest(fs::read(&path).map_err(e)?)))
        } else {
            None
        };
        entries.push((path, name, hash));
    }
    let hashes: Vec<&String> = entries.iter().filter_map(|x| x.2.as_ref()).collect();
    let found: Value = if hashes.is_empty() {
        Value::Null
    } else {
        state.http.post("https://api.modrinth.com/v2/version_files")
            .json(&json!({ "hashes": hashes, "algorithm": "sha1" }))
            .send().await.map_err(net)?.error_for_status().map_err(net)?.json().await.map_err(net)?
    };

    let mut zip = zip::ZipWriter::new(fs::File::create(&dest_path).map_err(e)?);
    let options = zip::write::SimpleFileOptions::default().large_file(true);
    let mut files = Vec::new();
    for (path, name, hash) in &entries {
        let remote = hash.as_ref().and_then(|h| {
            found[h]["files"].as_array()?.iter().find(|f| f["hashes"]["sha1"].as_str() == Some(h.as_str()))
        });
        if let Some(f) = remote {
            files.push(json!({ "path": name, "hashes": f["hashes"], "downloads": [f["url"]], "fileSize": f["size"] }));
        } else {
            zip.start_file(format!("overrides/{name}"), options).map_err(e)?;
            io::copy(&mut fs::File::open(path).map_err(e)?, &mut zip).map_err(e)?;
        }
    }
    let mut deps = Map::new();
    deps.insert("minecraft".into(), json!(cfg.mc_version));
    let loader = match cfg.loader {
        LoaderType::Fabric => Some("fabric-loader"),
        LoaderType::Quilt => Some("quilt-loader"),
        LoaderType::Forge => Some("forge"),
        LoaderType::NeoForge => Some("neoforge"),
        LoaderType::Vanilla => None,
    };
    if let (Some(key), Some(version)) = (loader, &cfg.loader_version) {
        let prefix = format!("{}-", cfg.mc_version);
        deps.insert(key.into(), json!(version.strip_prefix(&prefix).unwrap_or(version)));
    }
    let index = json!({ "formatVersion": 1, "game": "minecraft", "versionId": "1.0.0", "name": cfg.name, "files": files, "dependencies": deps });
    zip.start_file("modrinth.index.json", options).map_err(e)?;
    zip.write_all(&serde_json::to_vec_pretty(&index).map_err(e)?).map_err(e)?;
    zip.finish().map_err(e)?;
    Ok(())
}
