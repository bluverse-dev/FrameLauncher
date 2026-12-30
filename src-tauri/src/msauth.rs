use crate::{auth, e, models::*, tr, AppState};
use reqwest::{RequestBuilder, StatusCode};
use serde::Serialize;
use serde_json::{json, Value};
use std::{sync::atomic::{AtomicU64, Ordering}, time::{Duration, Instant}};
use tauri::{AppHandle, State};
use tauri_plugin_opener::OpenerExt;

const MS_CLIENT_ID: &str = match option_env!("MS_CLIENT_ID") {
    Some(id) => id,
    None => "",
};
const SCOPE: &str = "XboxLive.signin offline_access";
const VERIFICATION_URI: &str = "https://www.microsoft.com/link";
const DEVICE_CODE_URL: &str = "https://login.microsoftonline.com/consumers/oauth2/v2.0/devicecode";
const TOKEN_URL: &str = "https://login.microsoftonline.com/consumers/oauth2/v2.0/token";
const XBL_URL: &str = "https://user.auth.xboxlive.com/user/authenticate";
const XSTS_URL: &str = "https://xsts.auth.xboxlive.com/xsts/authorize";
const MC_LOGIN_URL: &str = "https://api.minecraftservices.com/authentication/login_with_xbox";
const MC_ENTITLEMENTS_URL: &str = "https://api.minecraftservices.com/entitlements/mcstore";
const MC_PROFILE_URL: &str = "https://api.minecraftservices.com/minecraft/profile";
const REFRESH_MARGIN_SEC: i64 = 300;

static SESSION: AtomicU64 = AtomicU64::new(0);

#[derive(Serialize)]
pub struct DeviceCode {
    user_code: String,
    verification_uri: &'static str,
    device_code: String,
    interval: u64,
    expires_in: u64,
    session: u64,
}

struct MsTokens {
    access: String,
    refresh: String,
}

fn fail(key: &str) -> String {
    tr(key, json!({}))
}

fn service_error(service: &str, status: StatusCode, data: &Value) -> String {
    let detail = ["error_description", "errorMessage", "Message", "error"].iter()
        .find_map(|k| data[*k].as_str().filter(|s| !s.is_empty()))
        .unwrap_or("")
        .lines().next().unwrap_or("").to_string();
    tr("msService", json!({ "service": service, "status": status.as_u16(), "detail": detail }))
}

fn field(data: &Value, pointer: &str, service: &str) -> Result<String, String> {
    data.pointer(pointer).and_then(Value::as_str).map(String::from)
        .ok_or_else(|| tr("msBadResponse", json!({ "service": service })))
}

async fn send(request: RequestBuilder, service: &str) -> Result<(StatusCode, Value), String> {
    let response = request.header("Accept", "application/json").send().await
        .map_err(|x| tr("msNetwork", json!({ "service": service, "error": x.to_string() })))?;
    let status = response.status();
    Ok((status, response.json().await.unwrap_or(Value::Null)))
}

async fn expect_ok(request: RequestBuilder, service: &str) -> Result<Value, String> {
    let (status, data) = send(request, service).await?;
    if status.is_success() { Ok(data) } else { Err(service_error(service, status, &data)) }
}

fn tokens_from(data: &Value, previous_refresh: Option<&str>) -> Result<MsTokens, String> {
    let refresh = data["refresh_token"].as_str().or(previous_refresh)
        .ok_or_else(|| tr("msBadResponse", json!({ "service": "Microsoft" })))?;
    Ok(MsTokens { access: field(data, "/access_token", "Microsoft")?, refresh: refresh.into() })
}

fn xsts_error(code: u64) -> String {
    match code {
        2148916227 => fail("msXboxBanned"),
        2148916233 => fail("msXboxNoProfile"),
        2148916235 => fail("msXboxCountry"),
        2148916236 | 2148916237 => fail("msXboxAdultCheck"),
        2148916238 => fail("msXboxChild"),
        other => tr("msXboxUnknown", json!({ "code": other })),
    }
}

fn owns_minecraft(entitlements: &Value) -> bool {
    entitlements["items"].as_array().is_some_and(|items| {
        items.iter().any(|i| matches!(i["name"].as_str(), Some("game_minecraft" | "product_minecraft")))
    })
}

fn active_skin(profile: &Value) -> Option<String> {
    profile["skins"].as_array()?.iter()
        .find(|s| s["state"] == "ACTIVE")
        .and_then(|s| s["url"].as_str())
        .map(|url| url.replacen("http://", "https://", 1))
}

async fn minecraft_account(state: &AppState, tokens: MsTokens) -> Result<Account, String> {
    let http = &state.http;
    let xbl = expect_ok(http.post(XBL_URL).json(&json!({
        "Properties": {
            "AuthMethod": "RPS",
            "SiteName": "user.auth.xboxlive.com",
            "RpsTicket": format!("d={}", tokens.access)
        },
        "RelyingParty": "http://auth.xboxlive.com",
        "TokenType": "JWT"
    })), "Xbox Live").await?;
    let xbl_token = field(&xbl, "/Token", "Xbox Live")?;

    let (status, xsts) = send(http.post(XSTS_URL).json(&json!({
        "Properties": { "SandboxId": "RETAIL", "UserTokens": [xbl_token] },
        "RelyingParty": "rp://api.minecraftservices.com/",
        "TokenType": "JWT"
    })), "XSTS").await?;
    if !status.is_success() {
        return Err(match xsts["XErr"].as_u64() {
            Some(code) => xsts_error(code),
            None => service_error("XSTS", status, &xsts),
        });
    }
    let xsts_token = field(&xsts, "/Token", "XSTS")?;
    let user_hash = field(&xsts, "/DisplayClaims/xui/0/uhs", "XSTS")?;

    let (status, login) = send(http.post(MC_LOGIN_URL).json(&json!({
        "identityToken": format!("XBL3.0 x={user_hash};{xsts_token}")
    })), "Minecraft").await?;
    if status == StatusCode::FORBIDDEN {
        return Err(fail("msAppNotApproved"));
    }
    if !status.is_success() {
        return Err(service_error("Minecraft", status, &login));
    }
    let access_token = field(&login, "/access_token", "Minecraft")?;
    let expires_at = chrono::Utc::now().timestamp() + login["expires_in"].as_i64().unwrap_or(86400);

    let entitlements = expect_ok(http.get(MC_ENTITLEMENTS_URL).bearer_auth(&access_token), "Minecraft").await?;
    if !owns_minecraft(&entitlements) {
        return Err(fail("msNoLicense"));
    }

    let (status, profile) = send(http.get(MC_PROFILE_URL).bearer_auth(&access_token), "Minecraft").await?;
    if status == StatusCode::NOT_FOUND {
        return Err(fail("msNoProfile"));
    }
    if !status.is_success() {
        return Err(service_error("Minecraft", status, &profile));
    }
    let uuid = field(&profile, "/id", "Minecraft")?.replace('-', "");

    Ok(Account {
        id: format!("msa-{uuid}"),
        account_type: "microsoft".into(),
        username: field(&profile, "/name", "Minecraft")?,
        uuid,
        access_token,
        client_token: None,
        skin_url: active_skin(&profile),
        refresh_token: Some(tokens.refresh),
        expires_at,
    })
}

#[tauri::command]
pub async fn start_microsoft_login(state: State<'_, AppState>) -> Result<DeviceCode, String> {
    if MS_CLIENT_ID.is_empty() {
        return Err(fail("msNoClientId"));
    }
    let session = SESSION.fetch_add(1, Ordering::SeqCst) + 1;
    let data = expect_ok(
        state.http.post(DEVICE_CODE_URL).form(&[("client_id", MS_CLIENT_ID), ("scope", SCOPE)]),
        "Microsoft",
    ).await?;
    Ok(DeviceCode {
        user_code: field(&data, "/user_code", "Microsoft")?,
        verification_uri: VERIFICATION_URI,
        device_code: field(&data, "/device_code", "Microsoft")?,
        interval: data["interval"].as_u64().unwrap_or(5),
        expires_in: data["expires_in"].as_u64().unwrap_or(900),
        session,
    })
}

#[tauri::command]
pub fn open_microsoft_link(app: AppHandle) -> Result<(), String> {
    app.opener().open_url(VERIFICATION_URI, None::<&str>).map_err(e)
}

#[tauri::command]
pub fn cancel_microsoft_login() {
    SESSION.fetch_add(1, Ordering::SeqCst);
}

fn ensure_current(session: u64) -> Result<(), String> {
    if SESSION.load(Ordering::SeqCst) == session { Ok(()) } else { Err(fail("msCancelled")) }
}

async fn wait_for_tokens(state: &AppState, device_code: &str, mut interval: u64, expires_in: u64, session: u64) -> Result<MsTokens, String> {
    let started = Instant::now();
    loop {
        tokio::time::sleep(Duration::from_secs(interval.max(1))).await;
        ensure_current(session)?;
        if started.elapsed().as_secs() >= expires_in {
            return Err(fail("msCodeExpired"));
        }
        let request = state.http.post(TOKEN_URL).form(&[
            ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
            ("client_id", MS_CLIENT_ID),
            ("device_code", device_code),
        ]);
        let Ok((status, data)) = send(request, "Microsoft").await else { continue };
        if status.is_success() {
            return tokens_from(&data, None);
        }
        match data["error"].as_str() {
            Some("authorization_pending") => {}
            Some("slow_down") => interval += 5,
            Some("authorization_declined" | "access_denied") => return Err(fail("msDeclined")),
            Some("expired_token" | "code_expired") => return Err(fail("msCodeExpired")),
            _ if status.is_server_error() => {}
            _ => return Err(service_error("Microsoft", status, &data)),
        }
    }
}

#[tauri::command]
pub async fn poll_microsoft_login(state: State<'_, AppState>, device_code: String, interval: u64, expires_in: u64, session: u64) -> Result<AccountsStore, String> {
    let tokens = wait_for_tokens(&state, &device_code, interval, expires_in, session).await?;
    let account = minecraft_account(&state, tokens).await?;
    ensure_current(session)?;
    auth::upsert(&state, account).await
}

async fn refresh(state: &AppState, account_id: &str, force: bool) -> Result<Account, String> {
    let _guard = state.accounts_lock.lock().await;
    let mut store = auth::load_store(&state.root)?;
    let index = store.accounts.iter().position(|a| a.id == account_id && a.account_type == "microsoft")
        .ok_or_else(|| fail("msSessionExpired"))?;
    let current = store.accounts[index].clone();
    if !force && current.expires_at - REFRESH_MARGIN_SEC > chrono::Utc::now().timestamp() {
        return Ok(current);
    }
    if MS_CLIENT_ID.is_empty() {
        return Err(fail("msNoClientId"));
    }
    let old = current.refresh_token.ok_or_else(|| fail("msSessionExpired"))?;
    let (status, data) = send(state.http.post(TOKEN_URL).form(&[
        ("grant_type", "refresh_token"),
        ("client_id", MS_CLIENT_ID),
        ("refresh_token", old.as_str()),
        ("scope", SCOPE),
    ]), "Microsoft").await?;
    if !status.is_success() {
        return Err(match data["error"].as_str() {
            Some("invalid_grant" | "interaction_required") => fail("msSessionExpired"),
            _ => service_error("Microsoft", status, &data),
        });
    }
    let tokens = tokens_from(&data, Some(&old))?;
    store.accounts[index].refresh_token = Some(tokens.refresh.clone());
    auth::save_store(&state.root, &store)?;

    let updated = minecraft_account(state, tokens).await?;
    store.accounts[index] = updated.clone();
    if store.active_account_id.as_deref() == Some(account_id) {
        store.active_account_id = Some(updated.id.clone());
    }
    auth::save_store(&state.root, &store)?;
    Ok(updated)
}

pub async fn ensure_valid(state: &AppState, account: Account) -> Result<Account, String> {
    refresh(state, &account.id, false).await
}

#[tauri::command]
pub async fn refresh_microsoft_account(state: State<'_, AppState>, account_id: String) -> Result<AccountsStore, String> {
    refresh(&state, &account_id, true).await?;
    Ok(auth::load_store(&state.root)?.public())
}
