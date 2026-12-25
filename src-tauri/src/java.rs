use crate::AppState;
use futures::{stream, StreamExt};
use serde::Serialize;
use std::{collections::HashSet, env, fs, path::{Path, PathBuf}, time::Duration};
use tauri::State;
use tokio::process::Command;

#[derive(Serialize, Clone)]
pub struct JavaInstall {
    pub path: String,
    pub version: String,
    pub major: u32,
    pub arch: String,
}

const EXE: &str = if cfg!(windows) { "java.exe" } else { "java" };

pub async fn probe(path: PathBuf) -> Option<JavaInstall> {
    let mut cmd = Command::new(&path);
    cmd.args(["-XshowSettings:properties", "-version"]).kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000);
    let out = tokio::time::timeout(Duration::from_secs(10), cmd.output()).await.ok()?.ok()?;
    let text = String::from_utf8_lossy(&out.stderr).into_owned() + &String::from_utf8_lossy(&out.stdout);
    let prop = |key: &str| text.lines().find_map(|l| l.trim().strip_prefix(key)?.trim().strip_prefix('=').map(|v| v.trim().to_string()));
    let version = prop("java.version")?;
    let mut parts = version.split(|c: char| !c.is_ascii_digit()).filter_map(|p| p.parse::<u32>().ok());
    let mut major = parts.next()?;
    if major == 1 {
        major = parts.next()?;
    }
    Some(JavaInstall { path: path.to_string_lossy().into_owned(), major, arch: prop("os.arch").unwrap_or_default(), version })
}

pub async fn detect(root: &Path) -> Vec<JavaInstall> {
    let mut candidates = Vec::new();
    if let Some(home) = env::var_os("JAVA_HOME") {
        candidates.push(PathBuf::from(home).join("bin").join(EXE));
    }
    if let Some(path) = env::var_os("PATH") {
        candidates.extend(env::split_paths(&path).map(|p| p.join(EXE)));
    }
    let dirs = [
        root.join("meta/runtimes"),
        root.join("runtime"),
        "C:\\Program Files\\Java".into(),
        "C:\\Program Files\\Eclipse Adoptium".into(),
        "C:\\Program Files\\Zulu".into(),
        "/usr/lib/jvm".into(),
    ];
    for dir in dirs {
        for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
            candidates.push(entry.path().join("bin").join(EXE));
        }
    }
    let mut seen = HashSet::new();
    candidates.retain(|p| p.is_file() && seen.insert(fs::canonicalize(p).unwrap_or_else(|_| p.clone())));
    let probes = candidates.into_iter().map(probe);
    let mut found: Vec<JavaInstall> = stream::iter(probes).buffer_unordered(6).filter_map(|x| async { x }).collect().await;
    found.sort_by(|a, b| b.major.cmp(&a.major).then_with(|| a.path.cmp(&b.path)));
    found
}

#[tauri::command]
pub async fn detect_java_installations(state: State<'_, AppState>) -> Result<Vec<JavaInstall>, String> {
    Ok(detect(&state.root).await)
}
