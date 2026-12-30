use crate::{auth, downloader::{self, Prepared}, e, instance_manager as im, java, java_manager, models::*, AppState};
use serde_json::{json, Value};
use std::{path::Path, process::Stdio, time::Instant};
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::{io::{AsyncBufReadExt, AsyncRead, BufReader}, process::Command};

fn log(app: &AppHandle, id: &str, level: &str, line: &str) {
    let _ = app.emit("game-log", json!({ "instance_id": id, "level": level, "line": line }));
}

fn split_args(text: &str) -> Vec<String> {
    let (mut out, mut cur, mut quoted) = (Vec::new(), String::new(), false);
    for c in text.chars() {
        match c {
            '"' => quoted = !quoted,
            c if c.is_whitespace() && !quoted => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn expand(args: &[Value], vars: &[(&str, String)]) -> Vec<String> {
    let replace = |s: &str| vars.iter().fold(s.to_string(), |acc, (k, v)| acc.replace(&format!("${{{k}}}"), v));
    let mut out = Vec::new();
    for arg in args {
        if let Some(s) = arg.as_str() {
            out.push(replace(s));
        } else if downloader::rules_allow(arg) {
            match &arg["value"] {
                Value::String(s) => out.push(replace(s)),
                Value::Array(list) => out.extend(list.iter().filter_map(Value::as_str).map(replace)),
                _ => {}
            }
        }
    }
    out
}

fn stage(app: &AppHandle, id: &str, stage: &str) {
    let _ = app.emit("launch-stage", json!({ "instance_id": id, "stage": stage }));
}

async fn pick_java(app: &AppHandle, state: &AppState, cfg: &InstanceConfig, settings: &GlobalSettings) -> Result<String, String> {
    let (component, major) = downloader::java_requirement(state, &cfg.mc_version).await?;
    let chosen = if cfg.overrides.java { cfg.java_path.clone() } else { settings.default_java_path.clone() };
    if let Some(path) = chosen.filter(|p| !p.is_empty()) {
        let info = java::probe(path.clone().into()).await.ok_or_else(|| crate::tr("rs39", serde_json::json!({ "path": path.to_string() })))?;
        if info.major < major {
            return Err(crate::tr("rs40", serde_json::json!({ "a": (cfg.mc_version).to_string(), "major": major.to_string(), "b": (info.major).to_string() })));
        }
        return Ok(path);
    }
    match java_manager::ensure_java(app, state, &component).await {
        Ok(path) => Ok(path.to_string_lossy().into_owned()),
        Err(error) => java::detect(&state.root).await.into_iter().find(|j| j.major == major).map(|j| j.path).ok_or(error),
    }
}

async fn build_command(app: &AppHandle, state: &AppState, cfg: &InstanceConfig) -> Result<Command, String> {
    let store = auth::load_store(&state.root)?;
    let active = store.active_account_id.clone();
    let mut account = store.accounts.into_iter().find(|a| Some(&a.id) == active.as_ref())
        .ok_or(crate::tr("rs41", serde_json::json!({  })))?;
    if account.account_type == "elyby" {
        account = auth::ensure_valid(state, account).await?;
    }
    let settings = crate::load_settings(&state.root)?;
    stage(app, &cfg.id, "java");
    let java = pick_java(app, state, cfg, &settings).await?;
    stage(app, &cfg.id, "libraries");
    let p: Prepared = downloader::prepare(app, state, cfg).await?;
    stage(app, &cfg.id, "start");
    let game_dir = state.root.join("instances").join(&cfg.id).join(".minecraft");
    std::fs::create_dir_all(&game_dir).map_err(e)?;

    let sep = if cfg!(windows) { ";" } else { ":" };
    let text = |path: &Path| path.to_string_lossy().into_owned();
    let classpath = p.classpath.iter().map(|x| text(x)).collect::<Vec<_>>().join(sep);
    let vars = [
        ("natives_directory", text(&p.natives_dir)),
        ("library_directory", text(&state.root.join("meta/libraries"))),
        ("classpath_separator", sep.into()),
        ("classpath", classpath.clone()),
        ("launcher_name", "FrameLauncher".into()),
        ("launcher_version", env!("CARGO_PKG_VERSION").into()),
        ("version_name", cfg.mc_version.clone()),
        ("version_type", p.version["type"].as_str().unwrap_or("release").into()),
        ("game_directory", text(&game_dir)),
        ("assets_root", text(&p.assets_dir)),
        ("game_assets", text(&p.game_assets)),
        ("assets_index_name", p.asset_index.clone()),
        ("auth_player_name", account.username.clone()),
        ("auth_uuid", account.uuid.clone()),
        ("auth_access_token", account.access_token.clone()),
        ("auth_session", account.access_token.clone()),
        ("user_type", "mojang".into()),
        ("user_properties", "{}".into()),
        ("clientid", "0".into()),
        ("auth_xuid", "0".into()),
    ];

    let (min, max) = if cfg.overrides.memory {
        (cfg.min_ram_mb, cfg.max_ram_mb)
    } else {
        (settings.default_min_ram_mb, settings.default_max_ram_mb)
    };
    if max < 256 || min > max {
        return Err(crate::tr("rs42", serde_json::json!({  })).into());
    }
    let mut args = vec![format!("-Xms{min}M"), format!("-Xmx{max}M")];
    args.extend(split_args(if cfg.overrides.jvm_args { &cfg.jvm_args } else { &settings.default_jvm_args }));
    args.push("-Dlog4j2.formatMsgNoLookups=true".into());
    args.extend(p.log_argument.clone());

    if account.account_type == "elyby" {
        let bundled = state.root.join("meta/runtimes/authlib-injector.jar");
        let agent = settings.authlib_injector_path.clone().filter(|s| !s.is_empty())
            .or_else(|| bundled.is_file().then(|| text(&bundled)));
        match agent {
            Some(path) if Path::new(&path).is_file() => args.push(format!("-javaagent:{path}=ely.by")),
            Some(path) => return Err(crate::tr("rs43", serde_json::json!({ "path": path.to_string() }))),
            None => log(app, &cfg.id, "WARN", "authlib-injector не вказано: скіни та сервери Ely.by не працюватимуть"),
        }
    }

    if p.jvm_args.iter().any(|a| a == "-cp") {
        args.extend(expand(&p.jvm_args, &vars));
    } else {
        args.push(format!("-Djava.library.path={}", text(&p.natives_dir)));
        args.extend(expand(&p.jvm_args, &vars));
        args.extend(["-cp".into(), classpath]);
    }
    args.push(p.main_class.clone());

    match p.version["minecraftArguments"].as_str() {
        Some(legacy) => {
            let list: Vec<Value> = legacy.split_whitespace().map(Value::from).collect();
            args.extend(expand(&list, &vars));
            args.extend(expand(&p.game_args, &vars));
        }
        None => args.extend(expand(&p.game_args, &vars)),
    }

    if let Some(server) = cfg.auto_connect_server.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        if p.version["arguments"].to_string().contains("quickPlayMultiplayer") {
            args.extend(["--quickPlayMultiplayer".into(), server.into()]);
        } else {
            let (host, port) = server.rsplit_once(':').unwrap_or((server, "25565"));
            args.extend(["--server".into(), host.into(), "--port".into(), port.into()]);
        }
    }

    let mut cmd = Command::new(java);
    cmd.args(args).current_dir(game_dir).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000);
    Ok(cmd)
}

async fn pump(app: AppHandle, id: String, stream: impl AsyncRead + Unpin, fallback: &'static str) {
    let mut reader = BufReader::new(stream);
    let mut bytes = Vec::new();
    let (mut xml_level, mut in_cdata) = (String::from("INFO"), false);
    loop {
        bytes.clear();
        match reader.read_until(b'\n', &mut bytes).await {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        let raw = String::from_utf8_lossy(&bytes);
        let line = raw.trim_end();
        let trimmed = line.trim_start();
        if trimmed.starts_with("<log4j:Event") {
            if let Some(level) = trimmed.split("level=\"").nth(1).and_then(|s| s.split('"').next()) {
                xml_level = level.to_string();
            }
            continue;
        }
        let cdata = line.find("<![CDATA[");
        if in_cdata || cdata.is_some() {
            let body = cdata.map_or(line, |i| &line[i + 9..]);
            let end = body.find("]]>");
            let level = if xml_level == "FATAL" { "ERROR" } else { &xml_level };
            log(&app, &id, level, &body[..end.unwrap_or(body.len())]);
            in_cdata = end.is_none();
            continue;
        }
        if trimmed.starts_with("<log4j:") || trimmed.starts_with("</log4j:") {
            continue;
        }
        let level = if line.contains("/ERROR]") || line.contains("/FATAL]") || line.contains("Exception") {
            "ERROR"
        } else if line.contains("/WARN]") {
            "WARN"
        } else {
            fallback
        };
        log(&app, &id, level, line);
    }
}

async fn start(app: &AppHandle, state: &AppState, instance_id: &str) -> Result<(), String> {
    let cfg = im::load(&state.root, instance_id)?;
    let mut child = build_command(app, state, &cfg).await?.spawn().map_err(|x| crate::tr("rs44", serde_json::json!({ "x": x.to_string() })))?;
    let stdout = child.stdout.take().ok_or(crate::tr("rs45", serde_json::json!({  })))?;
    let stderr = child.stderr.take().ok_or(crate::tr("rs46", serde_json::json!({  })))?;
    let mut cfg = im::load(&state.root, instance_id)?;
    cfg.last_played = Some(chrono::Utc::now().to_rfc3339());
    im::save(&state.root, &cfg)?;
    downloader::progress(app, instance_id, "Гру запущено", 1, 1, String::new());
    stage(app, instance_id, "running");

    let hide = crate::load_settings(&state.root)?.close_launcher_on_game_start;
    if hide {
        if let Some(w) = app.get_webview_window("main") {
            let _ = w.hide();
        }
    }
    let (app, id) = (app.clone(), instance_id.to_string());
    tauri::async_runtime::spawn(async move {
        let started = Instant::now();
        let (status, _, _) = tokio::join!(
            child.wait(),
            pump(app.clone(), id.clone(), stdout, "INFO"),
            pump(app.clone(), id.clone(), stderr, "WARN"),
        );
        let state = app.state::<AppState>();
        if let Ok(mut cfg) = im::load(&state.root, &id) {
            cfg.playtime_sec += started.elapsed().as_secs();
            if let Err(x) = im::save(&state.root, &cfg) {
                log(&app, &id, "ERROR", &x);
            }
        }
        if let Ok(mut running) = state.running.lock() {
            running.remove(&id);
        }
        let code = status.ok().and_then(|s| s.code());
        let level = if code == Some(0) { "INFO" } else { "ERROR" };
        log(&app, &id, level, &format!("Гра завершилася (код {})", code.map_or("невідомий".into(), |c| c.to_string())));
        if let Some(w) = app.get_webview_window("main") {
            let _ = w.show();
        }
        let _ = app.emit("game-exit", json!({ "instance_id": id, "code": code }));
    });
    Ok(())
}

#[tauri::command]
pub async fn launch_instance(app: AppHandle, state: State<'_, AppState>, instance_id: String) -> Result<(), String> {
    if !state.running.lock().map_err(e)?.insert(instance_id.clone()) {
        return Err(crate::tr("rs47", serde_json::json!({  })).into());
    }
    let result = start(&app, &state, &instance_id).await;
    if let Err(x) = &result {
        state.running.lock().map_err(e)?.remove(&instance_id);
        log(&app, &instance_id, "ERROR", x);
    }
    result
}