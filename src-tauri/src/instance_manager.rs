use crate::{e, models::*, read_json, write_json, AppState};
use serde::Serialize;
use std::{fs, io, path::{Component, Path, PathBuf}, time::UNIX_EPOCH};
use tauri::{AppHandle, State};
use tauri_plugin_opener::OpenerExt;

const SUBDIRS: [&str; 6] = ["mods", "config", "saves", "resourcepacks", "shaderpacks", "screenshots"];
const MAX_FOLDER_BYTES: usize = 120;
const MAX_FOLDER_COPIES: u32 = 10_000;

pub fn sanitize_folder_name(name: &str) -> String {
    let replaced: String = name.chars()
        .map(|c| if c.is_control() || "<>:\"/\\|?*;!".contains(c) { '_' } else { c })
        .collect();
    let mut limited = String::new();
    for c in replaced.trim_start().chars() {
        if limited.len() + c.len_utf8() > MAX_FOLDER_BYTES {
            break;
        }
        limited.push(c);
    }
    let clean = limited.trim_end_matches(|c: char| c == '.' || c.is_whitespace());
    if clean.is_empty() {
        return "Instance".into();
    }
    let (stem, rest) = clean.split_at(clean.find('.').unwrap_or(clean.len()));
    let upper = stem.trim_end().to_uppercase();
    let reserved = matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ["COM", "LPT"].iter().any(|prefix| {
            upper.strip_prefix(prefix)
                .is_some_and(|n| matches!(n, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"))
        });
    if reserved {
        format!("{stem}_instance{rest}")
    } else {
        clean.into()
    }
}

fn folder_candidate(base: &str, number: u32) -> String {
    if number == 1 { base.into() } else { format!("{base} ({number})") }
}

fn reserve_folder(root: &Path, name: &str) -> Result<String, String> {
    let parent = root.join("instances");
    fs::create_dir_all(&parent).map_err(e)?;
    let base = sanitize_folder_name(name);
    for number in 1..MAX_FOLDER_COPIES {
        let candidate = folder_candidate(&base, number);
        match fs::create_dir(parent.join(&candidate)) {
            Ok(()) => return Ok(candidate),
            Err(x) if x.kind() == io::ErrorKind::AlreadyExists => {}
            Err(x) => return Err(e(x)),
        }
    }
    Err(crate::tr("rs19", serde_json::json!({  })).into())
}

#[tauri::command]
pub fn preview_folder_name(state: State<'_, AppState>, name: String) -> Result<String, String> {
    let parent = state.root.join("instances");
    let base = sanitize_folder_name(&name);
    (1..MAX_FOLDER_COPIES)
        .map(|number| folder_candidate(&base, number))
        .find(|candidate| fs::symlink_metadata(parent.join(candidate)).is_err())
        .ok_or_else(|| crate::tr("rs20", serde_json::json!({  })).into())
}

fn rename_target(root: &Path, current: &str, name: &str) -> Result<String, String> {
    let parent = root.join("instances");
    let existing: Vec<String> = fs::read_dir(&parent).map_err(e)?.flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    let base = sanitize_folder_name(name);
    for number in 1..MAX_FOLDER_COPIES {
        let candidate = folder_candidate(&base, number);
        let same_folder = candidate == current
            || (candidate.to_lowercase() == current.to_lowercase() && !existing.contains(&candidate));
        if same_folder || fs::symlink_metadata(parent.join(&candidate)).is_err() {
            return Ok(candidate);
        }
    }
    Err(crate::tr("rs21", serde_json::json!({  })).into())
}

pub fn safe_name(name: &str) -> Result<(), String> {
    if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\\', ':', '\0']) {
        return Err(crate::tr("rs22", serde_json::json!({ "name": name.to_string() })));
    }
    Ok(())
}

pub fn safe_rel(path: &str) -> Result<(), String> {
    let ok = !path.is_empty()
        && !path.starts_with('/')
        && !path.contains(['\\', ':', '\0'])
        && Path::new(path).components().all(|c| matches!(c, Component::Normal(_)));
    if ok { Ok(()) } else { Err(crate::tr("rs23", serde_json::json!({ "path": path.to_string() }))) }
}

fn dir(root: &Path, id: &str) -> Result<PathBuf, String> {
    safe_name(id)?;
    Ok(root.join("instances").join(id))
}

fn game(root: &Path, id: &str) -> Result<PathBuf, String> {
    Ok(dir(root, id)?.join(".minecraft"))
}

pub fn load(root: &Path, id: &str) -> Result<InstanceConfig, String> {
    let path = dir(root, id)?.join("instance.json");
    if !path.is_file() {
        return Err(crate::tr("rs24", serde_json::json!({  })).into());
    }
    let mut cfg: InstanceConfig = read_json(&path)?;
    cfg.id = id.into();
    Ok(cfg)
}

pub fn save(root: &Path, cfg: &InstanceConfig) -> Result<(), String> {
    write_json(&dir(root, &cfg.id)?.join("instance.json"), cfg)
}

pub fn all(root: &Path) -> Result<Vec<InstanceConfig>, String> {
    let mut list: Vec<InstanceConfig> = fs::read_dir(root.join("instances")).map_err(e)?.flatten()
        .filter_map(|entry| load(root, &entry.file_name().to_string_lossy()).ok())
        .collect();
    list.sort_by_key(|i| i.name.to_lowercase());
    Ok(list)
}

pub fn create(root: &Path, name: &str, group: Option<String>, mc_version: &str, loader: LoaderType, loader_version: Option<String>) -> Result<InstanceConfig, String> {
    if name.trim().is_empty() {
        return Err(crate::tr("rs25", serde_json::json!({  })).into());
    }
    safe_name(mc_version)?;
    if loader != LoaderType::Vanilla && loader_version.is_none() {
        return Err(crate::tr("rs26", serde_json::json!({  })).into());
    }
    let mut cfg = InstanceConfig {
        name: name.trim().into(),
        group: group.filter(|g| !g.trim().is_empty()),
        icon: "default".into(),
        mc_version: mc_version.into(),
        loader,
        loader_version,
        min_ram_mb: 512,
        max_ram_mb: 4096,
        ..Default::default()
    };
    cfg.id = reserve_folder(root, &cfg.name)?;
    let prepared = SUBDIRS.iter()
        .try_for_each(|sub| fs::create_dir_all(game(root, &cfg.id)?.join(sub)).map_err(e))
        .and_then(|()| save(root, &cfg));
    if let Err(x) = prepared {
        let _ = fs::remove_dir_all(dir(root, &cfg.id)?);
        return Err(x);
    }
    Ok(cfg)
}

#[tauri::command]
pub fn list_instances(state: State<'_, AppState>) -> Result<Vec<InstanceConfig>, String> {
    all(&state.root)
}

#[tauri::command]
pub fn create_instance(state: State<'_, AppState>, custom_name: String, group: Option<String>, mc_version: String, loader: LoaderType, loader_version: Option<String>, max_ram_mb: Option<u32>) -> Result<InstanceConfig, String> {
    let mut cfg = create(&state.root, &custom_name, group, &mc_version, loader, loader_version)?;
    if let Some(max) = max_ram_mb {
        cfg.max_ram_mb = max.clamp(1024, 65536);
        cfg.overrides.memory = true;
        save(&state.root, &cfg)?;
    }
    Ok(cfg)
}

#[tauri::command]
pub fn update_instance(state: State<'_, AppState>, mut instance: InstanceConfig) -> Result<InstanceConfig, String> {
    let old = load(&state.root, &instance.id)?;
    if instance.name.trim().is_empty() {
        return Err(crate::tr("rs27", serde_json::json!({  })).into());
    }
    safe_name(&instance.mc_version)?;
    instance.name = old.name;
    instance.icon = old.icon;
    instance.playtime_sec = old.playtime_sec;
    instance.last_played = old.last_played;
    save(&state.root, &instance)?;
    Ok(instance)
}

fn ensure_stopped(state: &AppState, id: &str) -> Result<(), String> {
    if state.running.lock().map_err(e)?.contains(id) {
        return Err(crate::tr("rs28", serde_json::json!({  })).into());
    }
    Ok(())
}

#[tauri::command]
pub fn rename_instance(state: State<'_, AppState>, instance_id: String, new_name: String) -> Result<InstanceConfig, String> {
    ensure_stopped(&state, &instance_id)?;
    let name = new_name.trim();
    if name.is_empty() {
        return Err(crate::tr("rs29", serde_json::json!({  })).into());
    }
    let mut cfg = load(&state.root, &instance_id)?;
    let folder = rename_target(&state.root, &instance_id, name)?;
    let from = dir(&state.root, &instance_id)?;
    let to = dir(&state.root, &folder)?;
    let moved = folder != instance_id;
    if moved {
        fs::rename(&from, &to).map_err(|x| crate::tr("rs30", serde_json::json!({ "x": x.to_string() })))?;
    }
    cfg.id = folder;
    cfg.name = name.into();
    if let Err(x) = save(&state.root, &cfg) {
        if moved {
            let _ = fs::rename(&to, &from);
        }
        return Err(x);
    }
    Ok(cfg)
}

fn copy_tree(from: &Path, to: &Path) -> io::Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        let kind = entry.file_type()?;
        let name = entry.file_name();
        if kind.is_dir() && matches!(name.to_str(), Some("cache" | ".cache" | "tmp" | "temp" | ".fabric")) {
            continue;
        }
        if kind.is_dir() {
            copy_tree(&entry.path(), &target)?;
        } else if kind.is_file() {
            fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

/// Копія лише налаштувань: порожні теки гри та власна іконка, якщо вона є.
fn copy_profile(from: &Path, to: &Path, icon: &str) -> io::Result<()> {
    for sub in SUBDIRS {
        fs::create_dir_all(to.join(".minecraft").join(sub))?;
    }
    if let Some(name) = icon.strip_prefix("instance:") {
        if from.join(name).is_file() {
            fs::copy(from.join(name), to.join(name))?;
        }
    }
    Ok(())
}

#[tauri::command]
pub async fn clone_instance(state: State<'_, AppState>, instance_id: String, new_name: Option<String>, copy_files: Option<bool>) -> Result<InstanceConfig, String> {
    ensure_stopped(&state, &instance_id)?;
    let mut cfg = load(&state.root, &instance_id)?;
    let from = dir(&state.root, &instance_id)?;
    cfg.name = new_name.unwrap_or_else(|| format!("{} (копія)", cfg.name));
    cfg.playtime_sec = 0;
    cfg.last_played = None;
    cfg.id = reserve_folder(&state.root, &cfg.name)?;
    let to = dir(&state.root, &cfg.id)?;
    let copy_files = copy_files.unwrap_or(true);
    if copy_files {
        // Шляхи всередині теки оригіналу (Java, -javaagent тощо) мають вести в копію.
        let (old, new) = (from.to_string_lossy(), to.to_string_lossy());
        let (old, new) = (format!("{old}{}", std::path::MAIN_SEPARATOR), format!("{new}{}", std::path::MAIN_SEPARATOR));
        cfg.java_path = cfg.java_path.map(|p| p.replace(&old, &new));
        cfg.jvm_args = cfg.jvm_args.replace(&old, &new);
    }
    let target = to.clone();
    let icon = cfg.icon.clone();
    let copied = tokio::task::spawn_blocking(move || if copy_files { copy_tree(&from, &target) } else { copy_profile(&from, &target, &icon) }).await
        .map_err(e)
        .and_then(|result| result.map_err(e))
        .and_then(|()| save(&state.root, &cfg));
    if let Err(x) = copied {
        let _ = fs::remove_dir_all(to);
        return Err(x);
    }
    Ok(cfg)
}

#[tauri::command]
pub async fn delete_instance(state: State<'_, AppState>, instance_id: String) -> Result<(), String> {
    ensure_stopped(&state, &instance_id)?;
    tokio::fs::remove_dir_all(dir(&state.root, &instance_id)?).await.map_err(e)
}

#[tauri::command]
pub fn set_instance_icon(state: State<'_, AppState>, instance_id: String, path: String) -> Result<InstanceConfig, String> {
    let mut cfg = load(&state.root, &instance_id)?;
    if path.starts_with("builtin:") {
        cfg.icon = path;
    } else {
        let ext = Path::new(&path).extension().map(|x| x.to_string_lossy().to_lowercase()).unwrap_or_default();
        if !["png", "jpg", "jpeg", "webp"].contains(&ext.as_str()) {
            return Err(crate::tr("rs31", serde_json::json!({})));
        }
        let name = format!("icon-{}.{ext}", chrono::Utc::now().timestamp_millis());
        fs::copy(path, dir(&state.root, &instance_id)?.join(&name)).map_err(e)?;
        cfg.icon = format!("instance:{name}");
    }
    save(&state.root, &cfg)?;
    Ok(cfg)
}

fn zip_dir(source: &Path, dest: &Path) -> Result<(), String> {
    fn add(zip: &mut zip::ZipWriter<fs::File>, base: &Path, current: &Path, dest: &Path) -> Result<(), String> {
        let options = zip::write::SimpleFileOptions::default().large_file(true);
        for entry in fs::read_dir(current).map_err(e)? {
            let entry = entry.map_err(e)?;
            let path = entry.path();
            let kind = entry.file_type().map_err(e)?;
            let name = path.strip_prefix(base).map_err(e)?.to_string_lossy().replace('\\', "/");
            if entry.file_name() == ".natives" || path == dest {
                continue;
            }
            if kind.is_dir() {
                zip.add_directory(format!("{name}/"), options).map_err(e)?;
                add(zip, base, &path, dest)?;
            } else if kind.is_file() {
                zip.start_file(name, options).map_err(e)?;
                io::copy(&mut fs::File::open(&path).map_err(e)?, zip).map_err(e)?;
            }
        }
        Ok(())
    }
    let mut zip = zip::ZipWriter::new(fs::File::create(dest).map_err(e)?);
    add(&mut zip, source, source, dest)?;
    zip.finish().map_err(e)?;
    Ok(())
}

#[tauri::command]
pub async fn export_instance_zip(state: State<'_, AppState>, instance_id: String, dest_path: String) -> Result<(), String> {
    let source = dir(&state.root, &instance_id)?;
    tokio::task::spawn_blocking(move || zip_dir(&source, Path::new(&dest_path))).await.map_err(e)?
}

#[derive(Serialize)]
pub struct FileEntry {
    name: String,
    path: String,
    size: u64,
    modified: u64,
    enabled: bool,
}

fn list(folder: &Path, filter: impl Fn(&str, bool) -> bool) -> Result<Vec<FileEntry>, String> {
    if !folder.exists() {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for entry in fs::read_dir(folder).map_err(e)?.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Ok(meta) = entry.metadata() else { continue };
        if !filter(&name, meta.is_dir()) {
            continue;
        }
        let modified = meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
        out.push(FileEntry {
            enabled: !name.ends_with(".disabled"),
            path: entry.path().to_string_lossy().into_owned(),
            size: if meta.is_dir() { 0 } else { meta.len() },
            name,
            modified,
        });
    }
    out.sort_by_key(|f| f.name.to_lowercase());
    Ok(out)
}

#[tauri::command]
pub fn list_mods(state: State<'_, AppState>, instance_id: String) -> Result<Vec<FileEntry>, String> {
    list(&game(&state.root, &instance_id)?.join("mods"), |n, d| !d && (n.ends_with(".jar") || n.ends_with(".jar.disabled")))
}

fn mod_path(root: &Path, id: &str, file: &str) -> Result<PathBuf, String> {
    safe_name(file)?;
    Ok(game(root, id)?.join("mods").join(file))
}

#[tauri::command]
pub fn toggle_mod(state: State<'_, AppState>, instance_id: String, file_name: String, enabled: bool) -> Result<(), String> {
    let target = match (enabled, file_name.strip_suffix(".disabled")) {
        (true, Some(base)) => base.to_string(),
        (false, None) => format!("{file_name}.disabled"),
        _ => return Ok(()),
    };
    let to = mod_path(&state.root, &instance_id, &target)?;
    if to.exists() {
        return Err(crate::tr("rs32", serde_json::json!({ "target": target.to_string() })));
    }
    fs::rename(mod_path(&state.root, &instance_id, &file_name)?, to).map_err(e)
}

#[tauri::command]
pub fn add_mod_files(state: State<'_, AppState>, instance_id: String, paths: Vec<String>) -> Result<(), String> {
    let mods = game(&state.root, &instance_id)?.join("mods");
    fs::create_dir_all(&mods).map_err(e)?;
    for path in paths {
        let source = Path::new(&path);
        let name = source.file_name().ok_or(crate::tr("rs33", serde_json::json!({  })))?;
        if !name.to_string_lossy().to_lowercase().ends_with(".jar") {
            return Err(crate::tr("rs34", serde_json::json!({  })).into());
        }
        let target = mods.join(name);
        if source != target {
            fs::copy(source, target).map_err(e)?;
        }
    }
    Ok(())
}

#[tauri::command]
pub fn delete_mod(state: State<'_, AppState>, instance_id: String, file_name: String) -> Result<(), String> {
    fs::remove_file(mod_path(&state.root, &instance_id, &file_name)?).map_err(e)
}

#[tauri::command]
pub fn list_resourcepacks(state: State<'_, AppState>, instance_id: String) -> Result<Vec<FileEntry>, String> {
    list(&game(&state.root, &instance_id)?.join("resourcepacks"), |n, d| d || n.ends_with(".zip"))
}

#[tauri::command]
pub fn list_shaderpacks(state: State<'_, AppState>, instance_id: String) -> Result<Vec<FileEntry>, String> {
    list(&game(&state.root, &instance_id)?.join("shaderpacks"), |n, d| d || n.ends_with(".zip"))
}

pub fn content_dir(root: &Path, id: &str, kind: &str) -> Result<PathBuf, String> {
    let sub = match kind {
        "resourcepack" => "resourcepacks",
        "shader" => "shaderpacks",
        _ => return Err(crate::tr("rs35", serde_json::json!({  })).into()),
    };
    Ok(game(root, id)?.join(sub))
}

#[tauri::command]
pub fn add_content_files(state: State<'_, AppState>, instance_id: String, kind: String, paths: Vec<String>) -> Result<(), String> {
    let folder = content_dir(&state.root, &instance_id, &kind)?;
    fs::create_dir_all(&folder).map_err(e)?;
    for path in paths {
        let source = Path::new(&path);
        let name = source.file_name().ok_or(crate::tr("rs36", serde_json::json!({  })))?;
        if !name.to_string_lossy().to_lowercase().ends_with(".zip") {
            return Err(crate::tr("rs37", serde_json::json!({  })).into());
        }
        let target = folder.join(name);
        if source != target {
            fs::copy(source, target).map_err(e)?;
        }
    }
    Ok(())
}

#[tauri::command]
pub fn delete_content(state: State<'_, AppState>, instance_id: String, kind: String, file_name: String) -> Result<(), String> {
    safe_name(&file_name)?;
    let target = content_dir(&state.root, &instance_id, &kind)?.join(file_name);
    if fs::symlink_metadata(&target).map_err(e)?.is_dir() {
        fs::remove_dir_all(target).map_err(e)
    } else {
        fs::remove_file(target).map_err(e)
    }
}

#[tauri::command]
pub fn list_worlds(state: State<'_, AppState>, instance_id: String) -> Result<Vec<FileEntry>, String> {
    list(&game(&state.root, &instance_id)?.join("saves"), |_, d| d)
}

#[tauri::command]
pub async fn backup_world_zip(state: State<'_, AppState>, instance_id: String, world: String, dest_path: Option<String>) -> Result<String, String> {
    ensure_stopped(&state, &instance_id)?;
    safe_name(&world)?;
    let source = game(&state.root, &instance_id)?.join("saves").join(&world);
    let dest = match dest_path {
        Some(p) => PathBuf::from(p),
        None => {
            let backups = dir(&state.root, &instance_id)?.join("backups");
            fs::create_dir_all(&backups).map_err(e)?;
            backups.join(format!("{world}-{}.zip", chrono::Local::now().format("%Y%m%d-%H%M%S")))
        }
    };
    let result = dest.to_string_lossy().into_owned();
    tokio::task::spawn_blocking(move || zip_dir(&source, &dest)).await.map_err(e)??;
    Ok(result)
}

#[tauri::command]
pub async fn delete_world(state: State<'_, AppState>, instance_id: String, world: String) -> Result<(), String> {
    ensure_stopped(&state, &instance_id)?;
    safe_name(&world)?;
    tokio::fs::remove_dir_all(game(&state.root, &instance_id)?.join("saves").join(world)).await.map_err(e)
}

#[tauri::command]
pub fn list_screenshots(state: State<'_, AppState>, instance_id: String) -> Result<Vec<FileEntry>, String> {
    let mut shots = list(&game(&state.root, &instance_id)?.join("screenshots"), |n, d| !d && n.to_lowercase().ends_with(".png"))?;
    shots.sort_by(|a, b| b.modified.cmp(&a.modified));
    Ok(shots)
}

#[tauri::command]
pub fn list_crash_reports(state: State<'_, AppState>, instance_id: String) -> Result<Vec<FileEntry>, String> {
    let mut reports = list(&game(&state.root, &instance_id)?.join("crash-reports"), |n, d| !d && n.ends_with(".txt"))?;
    reports.sort_by(|a, b| b.modified.cmp(&a.modified));
    Ok(reports)
}

#[tauri::command]
pub fn read_text_file(state: State<'_, AppState>, path: String) -> Result<String, String> {
    let file = fs::canonicalize(path).map_err(e)?;
    let base = fs::canonicalize(state.root.join("instances")).map_err(e)?;
    if !file.starts_with(base) {
        return Err(crate::tr("rs38", serde_json::json!({  })).into());
    }
    let bytes = fs::read(file).map_err(e)?;
    Ok(String::from_utf8_lossy(&bytes[bytes.len().saturating_sub(2 * 1024 * 1024)..]).into_owned())
}

#[tauri::command]
pub fn open_folder(app: AppHandle, state: State<'_, AppState>, instance_id: Option<String>, sub: Option<String>) -> Result<(), String> {
    let mut path = match &instance_id {
        Some(id) => game(&state.root, id)?,
        None => state.root.clone(),
    };
    if let Some(sub) = sub.filter(|s| !s.is_empty()) {
        safe_rel(&sub)?;
        path = path.join(sub);
        if !path.exists() {
            fs::create_dir_all(&path).map_err(e)?;
        }
    }
    app.opener().open_path(path.to_string_lossy(), None::<&str>).map_err(e)
}
