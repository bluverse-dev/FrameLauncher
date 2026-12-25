use crate::{e, models::*, read_json, write_json, AppState};
use md5::{Digest, Md5};
use serde_json::{json, Value};
use std::path::Path;
use tauri::State;
use uuid::Uuid;

const API: &str = "https://authserver.ely.by/auth";

pub fn load_store(root: &Path) -> Result<AccountsStore, String> {
    read_json(&root.join("accounts.json"))
}

fn save_store(root: &Path, store: &AccountsStore) -> Result<(), String> {
    write_json(&root.join("accounts.json"), store)
}

async fn upsert(state: &AppState, account: Account) -> Result<AccountsStore, String> {
    let _guard = state.accounts_lock.lock().await;
    let mut store = load_store(&state.root)?;
    store.accounts.retain(|a| a.id != account.id);
    store.active_account_id = Some(account.id.clone());
    store.accounts.push(account);
    save_store(&state.root, &store)?;
    Ok(store.public())
}

#[tauri::command]
pub async fn add_offline_account(state: State<'_, AppState>, username: String) -> Result<AccountsStore, String> {
    let name = username.trim().to_string();
    if !(3..=16).contains(&name.len()) || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Err("Нікнейм: 3–16 символів, лише латиниця, цифри та _".into());
    }
    let hash: [u8; 16] = Md5::digest(format!("OfflinePlayer:{name}").as_bytes()).into();
    let uuid = uuid::Builder::from_md5_bytes(hash).into_uuid().simple().to_string();
    upsert(&state, Account {
        id: format!("offline-{uuid}"),
        account_type: "offline".into(),
        username: name,
        uuid,
        access_token: "0".into(),
        client_token: None,
        skin_url: None,
    })
    .await
}

async fn post(state: &AppState, endpoint: &str, body: Value) -> Result<Value, String> {
    let res = state.http.post(format!("{API}/{endpoint}")).json(&body).send().await
        .map_err(|x| format!("Немає зв’язку з Ely.by: {x}"))?;
    let status = res.status();
    let data: Value = res.json().await.unwrap_or(Value::Null);
    if status.is_success() {
        return Ok(data);
    }
    let kind = data["error"].as_str().unwrap_or("");
    let msg = data["errorMessage"].as_str().unwrap_or("");
    Err(if msg.contains("two factor") {
        "Акаунт захищено 2FA: введіть актуальний код із застосунку-автентифікатора".into()
    } else if msg.contains("Invalid credentials") {
        "Неправильний логін або пароль (чи код 2FA)".into()
    } else if msg.contains("Invalid token") || msg.contains("Token expired") {
        "Сесія Ely.by застаріла. Видаліть акаунт і увійдіть знову".into()
    } else if status.as_u16() == 429 {
        "Забагато спроб. Зачекайте кілька хвилин".into()
    } else {
        format!("Помилка Ely.by ({status}): {kind} {msg}")
    })
}

fn account_from(data: &Value, client_token: String) -> Result<Account, String> {
    let profile = &data["selectedProfile"];
    let (Some(uuid), Some(name), Some(token)) = (profile["id"].as_str(), profile["name"].as_str(), data["accessToken"].as_str()) else {
        return Err("Ely.by повернув неповну відповідь".into());
    };
    Ok(Account {
        id: format!("elyby-{uuid}"),
        account_type: "elyby".into(),
        username: name.into(),
        uuid: uuid.replace('-', ""),
        access_token: token.into(),
        client_token: Some(client_token),
        skin_url: Some(format!("https://skinsystem.ely.by/skins/{name}.png")),
    })
}

#[tauri::command]
pub async fn login_elyby(state: State<'_, AppState>, login: String, mut password: String, totp_token: Option<String>) -> Result<AccountsStore, String> {
    if let Some(code) = totp_token.filter(|c| !c.trim().is_empty()) {
        password = format!("{password}:{}", code.trim());
    }
    let client_token = Uuid::new_v4().to_string();
    let data = post(&state, "authenticate", json!({
        "username": login.trim(), "password": password, "clientToken": client_token, "requestUser": true
    }))
    .await?;
    upsert(&state, account_from(&data, client_token)?).await
}

pub async fn refresh(state: &AppState, account_id: &str) -> Result<Account, String> {
    let _guard = state.accounts_lock.lock().await;
    let mut store = load_store(&state.root)?;
    let account = store.accounts.iter_mut().find(|a| a.id == account_id && a.account_type == "elyby")
        .ok_or("Акаунт Ely.by не знайдено")?;
    let client_token = account.client_token.clone().ok_or("В акаунта немає clientToken")?;
    let data = post(state, "refresh", json!({
        "accessToken": account.access_token, "clientToken": client_token, "requestUser": true
    }))
    .await?;
    *account = account_from(&data, client_token)?;
    let updated = account.clone();
    save_store(&state.root, &store)?;
    Ok(updated)
}

pub async fn ensure_valid(state: &AppState, account: Account) -> Result<Account, String> {
    let check = state.http.post(format!("{API}/validate")).json(&json!({ "accessToken": account.access_token })).send().await;
    match check {
        Ok(r) if r.status().is_client_error() => refresh(state, &account.id).await,
        _ => Ok(account),
    }
}

#[tauri::command]
pub async fn refresh_elyby_account(state: State<'_, AppState>, account_id: String) -> Result<AccountsStore, String> {
    refresh(&state, &account_id).await?;
    Ok(load_store(&state.root)?.public())
}

#[tauri::command]
pub async fn remove_account(state: State<'_, AppState>, account_id: String) -> Result<AccountsStore, String> {
    let _guard = state.accounts_lock.lock().await;
    let mut store = load_store(&state.root)?;
    if let Some(a) = store.accounts.iter().find(|a| a.id == account_id && a.account_type == "elyby") {
        let body = json!({ "accessToken": a.access_token, "clientToken": a.client_token });
        let _ = post(&state, "invalidate", body).await;
    }
    store.accounts.retain(|a| a.id != account_id);
    if store.active_account_id.as_deref() == Some(account_id.as_str()) {
        store.active_account_id = store.accounts.first().map(|a| a.id.clone());
    }
    save_store(&state.root, &store).map_err(e)?;
    Ok(store.public())
}

#[tauri::command]
pub async fn set_active_account(state: State<'_, AppState>, account_id: String) -> Result<AccountsStore, String> {
    let _guard = state.accounts_lock.lock().await;
    let mut store = load_store(&state.root)?;
    if !store.accounts.iter().any(|a| a.id == account_id) {
        return Err("Акаунт не знайдено".into());
    }
    store.active_account_id = Some(account_id);
    save_store(&state.root, &store)?;
    Ok(store.public())
}
