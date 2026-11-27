use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

pub const DEFAULT_GROK_MODEL: &str = "grok-4.7";
pub const DEFAULT_GROK_REASONING_EFFORT: &str = "high";
pub const DEFAULT_GROK_ENV_KEY: &str = "GROK_GATEWAY_API_KEY";
pub const DEFAULT_GROK_BASE_URL: &str = "https://us.arloor.dev:8443/v1";
pub const DEFAULT_OPENAI_MODEL: &str = "gpt-6.2-astra";
pub const DEFAULT_OPENAI_REASONING_EFFORT: &str = "medium";

/// Fallback efforts used only when the provider's model catalog has not been fetched yet.
pub const FALLBACK_REASONING_EFFORTS: &[&str] = &["low", "medium", "high", "xhigh"];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProviderMemory {
    pub model: String,
    pub reasoning_effort: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub grok_model: String,
    pub grok_reasoning_effort: String,
    pub grok_env_key: String,
    pub grok_base_url: String,
    pub provider_memories: HashMap<String, ProviderMemory>,
    pub autostart: bool,
    pub restart_codex_on_switch: bool,
    pub dark_mode: bool,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            grok_model: DEFAULT_GROK_MODEL.to_string(),
            grok_reasoning_effort: DEFAULT_GROK_REASONING_EFFORT.to_string(),
            grok_env_key: DEFAULT_GROK_ENV_KEY.to_string(),
            grok_base_url: DEFAULT_GROK_BASE_URL.to_string(),
            provider_memories: HashMap::new(),
            autostart: false,
            restart_codex_on_switch: true,
            dark_mode: false,
        }
    }
}

pub fn app_data_dir() -> PathBuf {
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".codex-provider-switcher")
}

pub fn settings_path() -> PathBuf {
    app_data_dir().join("settings.json")
}

pub fn load_settings() -> AppSettings {
    let path = settings_path();
    let Ok(content) = fs::read_to_string(&path) else {
        return AppSettings::default();
    };
    serde_json::from_str(&content).unwrap_or_default()
}

pub fn save_settings(settings: &AppSettings) -> Result<()> {
    let dir = app_data_dir();
    fs::create_dir_all(&dir)
        .with_context(|| format!("创建配置目录失败: {}", dir.display()))?;
    let path = settings_path();
    let tmp = dir.join("settings.json.tmp");
    let json = serde_json::to_string_pretty(settings).context("序列化应用设置失败")?;
    fs::write(&tmp, json).with_context(|| format!("写入临时设置文件失败: {}", tmp.display()))?;
    fs::rename(&tmp, &path)
        .or_else(|_| {
            fs::copy(&tmp, &path)?;
            fs::remove_file(&tmp)
        })
        .with_context(|| format!("保存应用设置失败: {}", path.display()))?;
    Ok(())
}
