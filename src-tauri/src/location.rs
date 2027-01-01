use crate::{e, read_json, tr, write_json, AppState, GlobalSettings};
use serde_json::json;
use std::{fs, io, path::{Path, PathBuf}};
use tauri::{AppHandle, State};

const POINTER: &str = "location.json";
const ITEMS: [&str; 6] = ["runtime", "meta", "icons", "instances", "accounts.json", "settings.json"];

pub fn resolve(default_root: &Path) -> (PathBuf, Option<String>) {
    match read_json::<Option<PathBuf>>(&default_root.join(POINTER)) {
        Ok(None) => (default_root.into(), None),
        Ok(Some(path)) if path.is_dir() => (path, None),
        Ok(Some(path)) => (default_root.into(), Some(tr("dataDirUnavailable", json!({ "path": path.display().to_string() })))),
        Err(x) => (default_root.into(), Some(x)),
    }
}

fn has_data(dir: &Path) -> bool {
    dir.join("settings.json").is_file() && dir.join("instances").is_dir()
}

fn is_empty(dir: &Path) -> bool {
    fs::read_dir(dir).is_ok_and(|mut d| d.next().is_none())
}

fn copy(from: &Path, to: &Path) -> io::Result<()> {
    if from.is_file() {
        fs::copy(from, to)?;
    } else if from.is_dir() {
        fs::create_dir_all(to)?;
        for entry in fs::read_dir(from)? {
            let entry = entry?;
            copy(&entry.path(), &to.join(entry.file_name()))?;
        }
    }
    Ok(())
}

fn switch(old: &Path, default_root: &Path, chosen: Option<PathBuf>, use_existing: bool) -> Result<(), String> {
    let reset = chosen.is_none();
    let mut target = chosen.unwrap_or_else(|| default_root.into());
    if !target.is_absolute() {
        return Err(tr("absolutePath", json!({})));
    }
    fs::create_dir_all(&target).map_err(e)?;
    if !reset && !has_data(&target) && !is_empty(&target) {
        target = target.join("FrameLauncher");
        fs::create_dir_all(&target).map_err(e)?;
    }
    let a = fs::canonicalize(old).map_err(e)?;
    let b = fs::canonicalize(&target).map_err(e)?;
    if a == b {
        return Err(tr("alreadyCurrent", json!({})));
    }

    if has_data(&target) {
        if !use_existing {
            return Err("EXISTS".into());
        }
    } else {
        if a.starts_with(&b) && !reset || b.starts_with(&a) {
            return Err(tr("nestedDir", json!({})));
        }
        if let Some(item) = ITEMS.iter().find(|i| target.join(i).exists()) {
            return Err(tr("itemExists", json!({ "item": item })));
        }
        for item in ITEMS {
            if let Err(x) = copy(&old.join(item), &target.join(item)) {
                for done in ITEMS {
                    let path = target.join(done);
                    let _ = fs::remove_dir_all(&path).or_else(|_| fs::remove_file(&path));
                }
                return Err(tr("copyFailed", json!({ "item": item, "error": x.to_string() })));
            }
        }
        let file = target.join("settings.json");
        let mut settings: GlobalSettings = read_json(&file)?;
        for value in [&mut settings.default_java_path, &mut settings.authlib_injector_path] {
            if let Some(rest) = value.as_deref().and_then(|p| Path::new(p).strip_prefix(old).ok()) {
                *value = Some(target.join(rest).to_string_lossy().into_owned());
            }
        }
        write_json(&file, &settings)?;
    }

    fs::create_dir_all(default_root).map_err(e)?;
    let pointer = default_root.join(POINTER);
    if target == default_root {
        if pointer.exists() {
            fs::remove_file(pointer).map_err(e)?;
        }
        Ok(())
    } else {
        write_json(&pointer, &target)
    }
}

#[tauri::command]
pub async fn set_data_dir(app: AppHandle, state: State<'_, AppState>, path: Option<String>, use_existing: bool) -> Result<(), String> {
    if !state.running.lock().map_err(e)?.is_empty() {
        return Err(tr("closeGame", json!({})));
    }
    let _guard = state.accounts_lock.lock().await;
    let (old, default_root) = (state.root.clone(), state.default_root.clone());
    tokio::task::spawn_blocking(move || switch(&old, &default_root, path.map(PathBuf::from), use_existing))
        .await
        .map_err(e)??;
    if tauri::is_dev() {
        app.exit(0);
    } else {
        app.restart();
    }
    Ok(())
}
