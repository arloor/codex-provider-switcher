use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

pub const DEFAULT_GROK_MODEL: &str = "grok-4.7";
pub const DEFAULT_GROK_REASONING_EFFORT: &str = "high";
pub const DEFAULT_GROK_ENV_KEY: &str = "GROK_GATEWAY_API_KEY";
pub const DEFAULT_GROK_BASE_URL: &str = "";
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

pub fn write_string_atomic(path: &Path, content: &str) -> Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)
        .with_context(|| format!("创建目录失败: {}", parent.display()))?;
    let mut tmp = tempfile::Builder::new()
        .prefix(".switcher-")
        .suffix(".tmp")
        .tempfile_in(parent)
        .with_context(|| format!("创建临时文件失败: {}", parent.display()))?;
    tmp.write_all(content.as_bytes())
        .with_context(|| format!("写入临时文件失败: {}", path.display()))?;
    tmp.as_file()
        .sync_all()
        .with_context(|| format!("刷新临时文件到磁盘失败: {}", path.display()))?;
    tmp.persist(path)
        .map_err(|e| e.error)
        .with_context(|| format!("原子替换文件失败: {}", path.display()))?;
    Ok(())
}

pub fn save_settings(settings: &AppSettings) -> Result<()> {
    let path = settings_path();
    let json = serde_json::to_string_pretty(settings).context("序列化应用设置失败")?;
    write_string_atomic(&path, &json)
        .with_context(|| format!("保存应用设置失败: {}", path.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_string_atomic_replaces_existing_file() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("config.toml");
        write_string_atomic(&target, "first = 1\n").unwrap();
        assert_eq!(fs::read_to_string(&target).unwrap(), "first = 1\n");

        write_string_atomic(&target, "second = 2\n").unwrap();
        assert_eq!(fs::read_to_string(&target).unwrap(), "second = 2\n");
    }
}
