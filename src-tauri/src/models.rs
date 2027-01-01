use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Copy, Default, PartialEq, Debug)]
pub enum LoaderType {
    #[default]
    Vanilla,
    Fabric,
    Quilt,
    NeoForge,
    Forge,
}

#[derive(Serialize, Deserialize, Clone, Default)]
pub struct OverrideFlags {
    pub java: bool,
    pub memory: bool,
    pub jvm_args: bool,
}

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
pub struct InstanceConfig {
    pub id: String,
    pub name: String,
    pub group: Option<String>,
    pub icon: String,
    pub mc_version: String,
    pub loader: LoaderType,
    pub loader_version: Option<String>,
    pub notes: String,
    pub playtime_sec: u64,
    pub last_played: Option<String>,
    pub auto_connect_server: Option<String>,
    pub overrides: OverrideFlags,
    pub java_path: Option<String>,
    pub min_ram_mb: u32,
    pub max_ram_mb: u32,
    pub jvm_args: String,
}

#[derive(Serialize, Deserialize, Clone, Default)]
pub struct Account {
    pub id: String,
    pub account_type: String,
    pub username: String,
    pub uuid: String,
    pub access_token: String,
    pub client_token: Option<String>,
    pub skin_url: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
pub struct AccountsStore {
    pub active_account_id: Option<String>,
    pub accounts: Vec<Account>,
}

impl AccountsStore {
    pub fn public(mut self) -> Self {
        for a in &mut self.accounts {
            a.access_token.clear();
            a.client_token = None;
        }
        self
    }
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct GlobalSettings {
    pub default_java_path: Option<String>,
    pub default_min_ram_mb: u32,
    pub default_max_ram_mb: u32,
    pub default_jvm_args: String,
    pub authlib_injector_path: Option<String>,
    pub max_concurrent_downloads: usize,
    pub close_launcher_on_game_start: bool,
    pub open_console_on_launch: bool,
    pub sort_by: String,
    pub theme_accent: String,
    pub language: Option<String>,
    pub language_selected: bool,
    pub theme: String,
    pub theme_selected: bool,
    pub glass_effects: String,
    pub snow_enabled: bool,
}

impl Default for GlobalSettings {
    fn default() -> Self {
        Self {
            default_java_path: None,
            default_min_ram_mb: 512,
            default_max_ram_mb: 4096,
            default_jvm_args: "-XX:+UseG1GC".into(),
            authlib_injector_path: None,
            max_concurrent_downloads: 16,
            close_launcher_on_game_start: false,
            open_console_on_launch: false,
            sort_by: "name".into(),
            theme_accent: "#60cdff".into(),
            language: None,
            language_selected: false,
            theme: "obsidian".into(),
            theme_selected: false,
            glass_effects: "full".into(),
            snow_enabled: false,
        }
    }
}
