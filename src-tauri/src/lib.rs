mod auth;
mod downloader;
mod instance_manager;
mod java;
mod java_manager;
mod launcher;
mod loaders;
mod location;
mod models;
mod modrinth;

use models::*;
use serde::{de::DeserializeOwned, Serialize};
use serde_json::{json, Value};
use std::{collections::HashSet, fmt::Display, fs, path::{Path, PathBuf}, sync::Mutex, time::Duration};
use tauri::{Manager, State};

pub(crate) struct AppState {
    pub root: PathBuf,
    pub default_root: PathBuf,
    pub data_warning: Option<String>,
    pub portable: bool,
    pub http: reqwest::Client,
    pub running: Mutex<HashSet<String>>,
    pub accounts_lock: tokio::sync::Mutex<()>,
}

pub(crate) fn tr(key: &str, params: Value) -> String {
    format!("i18n:errors.{key}|{params}")
}

pub(crate) fn e(err: impl Display) -> String {
    err.to_string()
}

pub(crate) fn read_json<T: DeserializeOwned + Default>(path: &Path) -> Result<T, String> {
    match fs::read(path) {
        Ok(b) => serde_json::from_slice(&b).map_err(|x| tr("corruptFile", json!({ "path": path.display().to_string(), "error": x.to_string() }))),
        Err(x) if x.kind() == std::io::ErrorKind::NotFound => Ok(T::default()),
        Err(x) => Err(e(x)),
    }
}

pub(crate) fn write_json<T: Serialize>(path: &Path, value: &T) -> Result<(), String> {
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, serde_json::to_vec_pretty(value).map_err(e)?).map_err(e)?;
    fs::rename(&tmp, path).map_err(e)
}

pub(crate) fn load_settings(root: &Path) -> Result<GlobalSettings, String> {
    read_json(&root.join("settings.json"))
}

#[tauri::command]
fn get_initial_state(state: State<'_, AppState>) -> Result<Value, String> {
    Ok(json!({
        "root": state.root,
        "data_warning": state.data_warning,
        "portable": state.portable,
        "settings": load_settings(&state.root)?,
        "accounts": auth::load_store(&state.root)?.public(),
        "instances": instance_manager::all(&state.root)?,
        "running": *state.running.lock().map_err(e)?,
    }))
}

#[tauri::command]
fn save_global_settings(state: State<'_, AppState>, mut settings: GlobalSettings) -> Result<(), String> {
    settings.max_concurrent_downloads = settings.max_concurrent_downloads.clamp(1, 64);
    if settings.default_min_ram_mb > settings.default_max_ram_mb {
        return Err(tr("ramRange", json!({})));
    }
    write_json(&state.root.join("settings.json"), &settings)
}

const REPO: Option<&str> = option_env!("FRAMELAUNCHER_REPO");

#[tauri::command]
async fn check_update(state: State<'_, AppState>) -> Result<Option<String>, String> {
    let repo = REPO.ok_or_else(|| tr("noUpdateSource", json!({})))?;
    let release = downloader::get_json(&state.http, &format!("https://api.github.com/repos/{repo}/releases/latest")).await?;
    let tag = release["tag_name"].as_str().ok_or_else(|| tr("noUpdateSource", json!({})))?;
    let parse = |v: &str| v.trim_start_matches('v').split('.').map(|p| p.parse().unwrap_or(0)).collect::<Vec<u32>>();
    Ok((parse(tag) > parse(env!("CARGO_PKG_VERSION"))).then(|| tag.to_string()))
}

#[tauri::command]
fn get_locale(code: String) -> Result<Value, String> {
    let text = match code.as_str() {
        "en" => include_str!("../../src/locales/en.json"),
        "uk" => include_str!("../../src/locales/uk.json"),
        "de" => include_str!("../../src/locales/de.json"),
        "pl" => include_str!("../../src/locales/pl.json"),
        "es" => include_str!("../../src/locales/es.json"),
        "fr" => include_str!("../../src/locales/fr.json"),
        "pt-BR" => include_str!("../../src/locales/pt-BR.json"),
        "ru" => include_str!("../../src/locales/ru.json"),
        "kk" => include_str!("../../src/locales/kk.json"),
        "tr" => include_str!("../../src/locales/tr.json"),
        "ja" => include_str!("../../src/locales/ja.json"),
        "ko" => include_str!("../../src/locales/ko.json"),
        "zh-CN" => include_str!("../../src/locales/zh-CN.json"),
        _ => return Err(format!("unknown language: {code}")),
    };
    serde_json::from_str(text).map_err(e)
}

fn init(app: &tauri::App) -> Result<AppState, Box<dyn std::error::Error>> {
    let exe = std::env::current_exe()?;
    let exe_dir = exe.parent().ok_or("executable has no parent directory")?.to_path_buf();
    let portable = exe_dir.join("portable.txt").is_file();
    let default_root = if portable { exe_dir } else { app.path().app_data_dir()? };
    let (root, data_warning) = location::resolve(&default_root);
    for dir in ["runtime", "meta/assets/indexes", "meta/assets/objects", "meta/libraries", "meta/runtimes", "meta/versions", "icons", "instances"] {
        fs::create_dir_all(root.join(dir))?;
    }
    let settings = root.join("settings.json");
    if !settings.exists() {
        write_json(&settings, &GlobalSettings::default())?;
    }
    let accounts = root.join("accounts.json");
    if !accounts.exists() {
        write_json(&accounts, &AccountsStore::default())?;
    }
    let scope = app.asset_protocol_scope();
    scope.allow_directory(root.join("icons"), true)?;
    scope.allow_directory(root.join("instances"), true)?;
    let http = reqwest::Client::builder()
        .user_agent("FrameLauncher/1.0.0")
        .connect_timeout(Duration::from_secs(15))
        .read_timeout(Duration::from_secs(60))
        .build()?;
    Ok(AppState { root, default_root, data_warning, portable, http, running: Default::default(), accounts_lock: Default::default() })
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            let state = init(app)?;
            app.manage(state);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_initial_state,
            get_locale,
            check_update,
            save_global_settings,
            location::set_data_dir,
            java::detect_java_installations,
            java_manager::ensure_java_runtime,
            auth::add_offline_account,
            auth::login_elyby,
            auth::refresh_elyby_account,
            auth::remove_account,
            auth::set_active_account,
            downloader::fetch_mc_versions,
            loaders::get_loader_versions,
            instance_manager::list_instances,
            instance_manager::create_instance,
            instance_manager::update_instance,
            instance_manager::rename_instance,
            instance_manager::clone_instance,
            instance_manager::delete_instance,
            instance_manager::set_instance_icon,
            instance_manager::export_instance_zip,
            modrinth::import_mrpack,
            modrinth::download_mrpack,
            modrinth::discard_mrpack,
            modrinth::install_modrinth_content,
            instance_manager::add_content_files,
            instance_manager::delete_content,
            modrinth::read_mrpack_name,
            instance_manager::preview_folder_name,
            launcher::launch_instance,
            instance_manager::list_mods,
            instance_manager::toggle_mod,
            instance_manager::add_mod_files,
            instance_manager::delete_mod,
            instance_manager::list_resourcepacks,
            instance_manager::list_shaderpacks,
            instance_manager::list_worlds,
            instance_manager::backup_world_zip,
            instance_manager::delete_world,
            instance_manager::list_screenshots,
            instance_manager::list_crash_reports,
            instance_manager::read_text_file,
            modrinth::search_modrinth,
            modrinth::get_modrinth_versions,
            modrinth::install_modrinth_version,
            instance_manager::open_folder,
        ])
        .run(tauri::generate_context!())
        .expect("failed to run FrameLauncher");
}
