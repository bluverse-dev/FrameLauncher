use crate::{downloader::{self, Job}, e, instance_manager::safe_rel, tr, AppState};
use futures::{stream, StreamExt};
use serde_json::{json, Value};
use std::{fs, path::{Component, Path, PathBuf}};
use tauri::{AppHandle, Emitter, State};

const INDEX: &str = "https://piston-meta.mojang.com/v1/products/java-runtime/2ec0cc96c44e5a76b9c8b7c39df7210883d12871/all.json";
const PARALLEL: usize = 12;
static INSTALL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn platforms() -> &'static [&'static str] {
    use std::env::consts::{ARCH, OS};
    match (OS, ARCH) {
        ("windows", "x86_64") => &["windows-x64"],
        ("windows", "aarch64") => &["windows-arm64", "windows-x64"],
        ("windows", "x86") => &["windows-x86"],
        ("linux", "x86_64") => &["linux"],
        ("linux", "x86") => &["linux-i386"],
        ("macos", "x86_64") => &["mac-os"],
        ("macos", "aarch64") => &["mac-os-arm64", "mac-os"],
        _ => &[],
    }
}

fn executable(dir: &Path) -> PathBuf {
    if cfg!(windows) {
        dir.join("bin").join("javaw.exe")
    } else if cfg!(target_os = "macos") {
        dir.join("jre.bundle/Contents/Home/bin/java")
    } else {
        dir.join("bin").join("java")
    }
}

fn emit(app: &AppHandle, component: &str, stage: &str, percent: usize) {
    let _ = app.emit("java-download-progress", json!({ "component": component, "stage": stage, "percent": percent }));
}

fn link_is_safe(path: &str, target: &str) -> bool {
    let mut depth = Path::new(path).components().count() as i32 - 1;
    Path::new(target).components().all(|c| {
        match c {
            Component::Normal(_) => depth += 1,
            Component::ParentDir => depth -= 1,
            Component::CurDir => {}
            _ => return false,
        }
        depth >= 0
    })
}

pub async fn ensure_java(app: &AppHandle, state: &AppState, component: &str) -> Result<PathBuf, String> {
    crate::instance_manager::safe_name(component)?;
    let dir = state.root.join("runtime").join(component);
    let exe = executable(&dir);
    let marker = dir.join(".complete");
    if marker.is_file() && exe.is_file() {
        return Ok(exe);
    }
    let _guard = INSTALL.lock().await;
    if marker.is_file() && exe.is_file() {
        return Ok(exe);
    }
    if platforms().is_empty() {
        return Err(tr("javaUnsupported", json!({ "os": std::env::consts::OS, "arch": std::env::consts::ARCH })));
    }
    let fail = |error: String| tr("javaDownload", json!({ "component": component, "error": error }));
    emit(app, component, "check", 0);

    let index = downloader::get_json(&state.http, INDEX).await.map_err(fail)?;
    let url = platforms().iter()
        .find_map(|p| index[*p][component][0]["manifest"]["url"].as_str())
        .ok_or_else(|| tr("javaNotAvailable", json!({ "component": component })))?;
    let manifest = downloader::get_json(&state.http, url).await.map_err(fail)?;
    let files = manifest["files"].as_object().ok_or_else(|| fail("manifest.files".into()))?;

    fs::create_dir_all(&dir).map_err(e)?;
    let (mut jobs, mut links, mut executables) = (Vec::new(), Vec::new(), Vec::new());
    for (name, info) in files {
        safe_rel(name)?;
        let path = dir.join(name);
        match info["type"].as_str() {
            Some("directory") => fs::create_dir_all(&path).map_err(e)?,
            Some("link") => {
                let target = info["target"].as_str().ok_or_else(|| fail(name.clone()))?;
                if !link_is_safe(name, target) {
                    return Err(fail(format!("unsafe link {name}")));
                }
                links.push((path, target.to_string()));
            }
            Some("file") => {
                let raw = &info["downloads"]["raw"];
                if info["executable"] == Value::Bool(true) {
                    executables.push(path.clone());
                }
                jobs.push(Job {
                    url: raw["url"].as_str().ok_or_else(|| fail(name.clone()))?.into(),
                    path,
                    sha1: raw["sha1"].as_str().map(Into::into),
                });
            }
            _ => {}
        }
    }

    let total = jobs.len().max(1);
    let mut results = stream::iter(jobs)
        .map(|job| {
            let http = state.http.clone();
            async move { downloader::download(&http, &job).await.map(|_| ()) }
        })
        .buffer_unordered(PARALLEL);
    let (mut done, mut last) = (0, 0);
    while let Some(result) = results.next().await {
        result.map_err(fail)?;
        done += 1;
        let percent = done * 100 / total;
        if percent != last {
            last = percent;
            emit(app, component, "download", percent);
        }
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::{symlink, PermissionsExt};
        for (path, target) in &links {
            let _ = fs::remove_file(path);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).map_err(e)?;
            }
            symlink(target, path).map_err(e)?;
        }
        for path in &executables {
            fs::set_permissions(path, fs::Permissions::from_mode(0o755)).map_err(e)?;
        }
    }
    #[cfg(not(unix))]
    let _ = (links, executables);

    if !exe.is_file() {
        return Err(fail(format!("{} not found", exe.display())));
    }
    fs::write(marker, component).map_err(e)?;
    emit(app, component, "done", 100);
    Ok(exe)
}

#[tauri::command]
pub async fn ensure_java_runtime(app: AppHandle, state: State<'_, AppState>, component: String) -> Result<PathBuf, String> {
    ensure_java(&app, &state, &component).await
}
