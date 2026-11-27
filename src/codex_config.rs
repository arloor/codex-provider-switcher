use crate::settings::{
    AppSettings, DEFAULT_GROK_MODEL, DEFAULT_OPENAI_MODEL, DEFAULT_OPENAI_REASONING_EFFORT,
    ProviderMemory,
};
use anyhow::{Context, Result};
use std::fs;
use std::path::{Path, PathBuf};
use toml_edit::{DocumentMut, Item, Table, value};

pub const BUILTIN_OPENAI_ID: &str = "openai";
pub const GROK_PROVIDER_ID: &str = "grok";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderInfo {
    pub id: String,
    pub display_name: String,
    pub is_builtin_default: bool,
    pub base_url: Option<String>,
    pub env_key: Option<String>,
    pub wire_api: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodexConfigSnapshot {
    #[allow(dead_code)]
    pub path: PathBuf,
    pub active_provider: String,
    pub active_model: Option<String>,
    pub active_reasoning_effort: Option<String>,
    pub active_model_catalog_json: Option<String>,
    pub commented_grok_model: Option<String>,
    pub providers: Vec<ProviderInfo>,
}

impl CodexConfigSnapshot {
    pub fn active_provider_info(&self) -> Option<&ProviderInfo> {
        self.providers
            .iter()
            .find(|p| p.id == self.active_provider)
    }

    pub fn grok_provider(&self) -> Option<&ProviderInfo> {
        self.providers
            .iter()
            .find(|p| p.id == GROK_PROVIDER_ID)
    }

    pub fn active_display_name(&self) -> String {
        self.active_provider_info()
            .map(|p| p.display_name.clone())
            .unwrap_or_else(|| self.active_provider.clone())
    }
}

pub fn default_config_path() -> PathBuf {
    if let Ok(codex_home) = std::env::var("CODEX_HOME") {
        let trimmed = codex_home.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed).join("config.toml");
        }
    }
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".codex")
        .join("config.toml")
}

/// Remove Codex's `models_cache.json` when switching providers.
/// Codex currently does not key `models_cache.json` by `model_provider` (TTL 5 min),
/// so leaving the cache behind causes Codex to display the previous provider's model list after restart.
pub fn invalidate_models_cache(config_path: &Path) {
    let Some(codex_home) = config_path.parent() else {
        return;
    };
    let cache_path = codex_home.join("models_cache.json");
    if cache_path.exists() {
        if let Err(err) = fs::remove_file(&cache_path) {
            tracing::warn!("清理 models_cache.json 失败 ({}): {err}", cache_path.display());
        } else {
            tracing::info!("已清理 Codex 模型缓存: {}", cache_path.display());
        }
    }
}

pub fn load_snapshot(path: &Path) -> Result<CodexConfigSnapshot> {
    let raw = if path.exists() {
        fs::read_to_string(path)
            .with_context(|| format!("读取 Codex 配置失败: {}", path.display()))?
    } else {
        String::new()
    };
    parse_snapshot(path, &raw)
}

pub fn parse_snapshot(path: &Path, raw: &str) -> Result<CodexConfigSnapshot> {
    let doc: DocumentMut = raw
        .parse()
        .with_context(|| format!("解析 Codex config.toml 失败: {}", path.display()))?;

    let active_provider = doc
        .get("model_provider")
        .and_then(|item| item.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(BUILTIN_OPENAI_ID)
        .to_string();

    let active_model = doc
        .get("model")
        .and_then(|item| item.as_str())
        .map(ToOwned::to_owned);

    let active_reasoning_effort = doc
        .get("model_reasoning_effort")
        .and_then(|item| item.as_str())
        .map(ToOwned::to_owned);

    let active_model_catalog_json = doc
        .get("model_catalog_json")
        .and_then(|item| item.as_str())
        .map(ToOwned::to_owned);

    let commented_grok_model = extract_commented_grok_model(raw);

    let mut providers = vec![ProviderInfo {
        id: BUILTIN_OPENAI_ID.to_string(),
        display_name: "OpenAI 官方 (默认)".to_string(),
        is_builtin_default: true,
        base_url: None,
        env_key: None,
        wire_api: Some("responses".to_string()),
    }];

    let mut extra_providers = Vec::new();
    if let Some(table) = doc.get("model_providers").and_then(|i| i.as_table()) {
        for (id, item) in table.iter() {
            let Some(pt) = item.as_table() else {
                continue;
            };
            let display_name = pt
                .get("name")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(id)
                .to_string();
            let info = ProviderInfo {
                id: id.to_string(),
                display_name,
                is_builtin_default: false,
                base_url: pt
                    .get("base_url")
                    .and_then(|v| v.as_str())
                    .map(ToOwned::to_owned),
                env_key: pt
                    .get("env_key")
                    .and_then(|v| v.as_str())
                    .map(ToOwned::to_owned),
                wire_api: pt
                    .get("wire_api")
                    .and_then(|v| v.as_str())
                    .map(ToOwned::to_owned),
            };
            if id == GROK_PROVIDER_ID {
                providers.push(info);
            } else {
                extra_providers.push(info);
            }
        }
    }
    providers.extend(extra_providers);

    Ok(CodexConfigSnapshot {
        path: path.to_path_buf(),
        active_provider,
        active_model,
        active_reasoning_effort,
        active_model_catalog_json,
        commented_grok_model,
        providers,
    })
}

/// Synchronize `AppSettings` from `config.toml` (bidirectional sync with Codex UI).
/// Whenever Codex changes `model` or `model_reasoning_effort` while Grok (or another provider)
/// is active, this reflects those changes back into `AppSettings` so both sides stay in sync.
/// Returns `true` if any persisted setting value changed.
pub fn sync_settings_from_snapshot(
    snapshot: &CodexConfigSnapshot,
    settings: &mut AppSettings,
) -> bool {
    let mut changed = false;

    if let Some(grok) = snapshot.grok_provider() {
        if let Some(env_key) = &grok.env_key {
            if !env_key.trim().is_empty() && settings.grok_env_key != *env_key {
                settings.grok_env_key = env_key.clone();
                changed = true;
            }
        }
        if let Some(base_url) = &grok.base_url {
            if !base_url.trim().is_empty() && settings.grok_base_url != *base_url {
                settings.grok_base_url = base_url.clone();
                changed = true;
            }
        }
    }

    if snapshot.active_provider == GROK_PROVIDER_ID {
        if let Some(model) = snapshot
            .active_model
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if settings.grok_model != model {
                settings.grok_model = model.to_string();
                changed = true;
            }
        }
        if let Some(effort) = snapshot
            .active_reasoning_effort
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if settings.grok_reasoning_effort != effort {
                settings.grok_reasoning_effort = effort.to_string();
                changed = true;
            }
        }
    } else if let Some(model) = snapshot
        .active_model
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let next_mem = ProviderMemory {
            model: model.to_string(),
            reasoning_effort: snapshot
                .active_reasoning_effort
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(DEFAULT_OPENAI_REASONING_EFFORT)
                .to_string(),
        };
        if settings.provider_memories.get(&snapshot.active_provider) != Some(&next_mem) {
            settings
                .provider_memories
                .insert(snapshot.active_provider.clone(), next_mem);
            changed = true;
        }
    }

    if settings.grok_model.trim().is_empty() {
        settings.grok_model = snapshot
            .commented_grok_model
            .clone()
            .unwrap_or_else(|| DEFAULT_GROK_MODEL.to_string());
        changed = true;
    }

    changed
}

/// Switch Codex provider in `config.toml`, preserving all comments and unrelated tables.
/// When switching to `grok` with a valid `grok_catalog_path`, also configures `model_catalog_json`
/// so Codex uses `StaticModelsManager` with the authoritative Grok model catalog.
/// Always invalidates `models_cache.json` to prevent stale cross-provider model lists.
pub fn switch_provider(
    path: &Path,
    target_provider: &str,
    settings: &mut AppSettings,
    grok_catalog_path: Option<&Path>,
) -> Result<CodexConfigSnapshot> {
    let raw = if path.exists() {
        fs::read_to_string(path)
            .with_context(|| format!("读取 Codex 配置失败: {}", path.display()))?
    } else {
        String::new()
    };
    let updated = apply_provider_switch(&raw, target_provider, settings, grok_catalog_path)?;
    write_atomic(path, &updated)?;
    invalidate_models_cache(path);
    parse_snapshot(path, &updated)
}

pub fn apply_provider_switch(
    raw: &str,
    target_provider: &str,
    settings: &mut AppSettings,
    grok_catalog_path: Option<&Path>,
) -> Result<String> {
    let mut doc: DocumentMut = raw.parse().context("解析 Codex config.toml 失败")?;

    let current_provider = doc
        .get("model_provider")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(BUILTIN_OPENAI_ID)
        .to_string();

    let current_model = doc
        .get("model")
        .and_then(|v| v.as_str())
        .map(ToOwned::to_owned);
    let current_effort = doc
        .get("model_reasoning_effort")
        .and_then(|v| v.as_str())
        .map(ToOwned::to_owned);

    let target = target_provider.trim();

    // Preserve the active provider's latest model & effort from config.toml before switching away
    // (including when the user changed the Grok model directly inside Codex!)
    if current_provider == GROK_PROVIDER_ID {
        if target != GROK_PROVIDER_ID {
            if let Some(model) = current_model.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                settings.grok_model = model.to_string();
            }
            if let Some(effort) = current_effort.as_deref().map(str::trim).filter(|s| !s.is_empty())
            {
                settings.grok_reasoning_effort = effort.to_string();
            }
        }
    } else if let Some(model) = current_model.clone() {
        settings.provider_memories.insert(
            current_provider.clone(),
            ProviderMemory {
                model,
                reasoning_effort: current_effort
                    .clone()
                    .unwrap_or_else(|| DEFAULT_OPENAI_REASONING_EFFORT.to_string()),
            },
        );
    }
    if target == BUILTIN_OPENAI_ID || target.is_empty() {
        doc.remove("model_provider");
        doc.remove("model_catalog_json");
        let current_is_grok = current_provider == GROK_PROVIDER_ID
            || current_model
                .as_deref()
                .is_some_and(|m| m.to_ascii_lowercase().starts_with("grok"));
        let memory = settings.provider_memories.get(BUILTIN_OPENAI_ID);
        let next_model = memory
            .map(|m| m.model.clone())
            .or_else(|| (!current_is_grok).then_some(current_model).flatten())
            .unwrap_or_else(|| DEFAULT_OPENAI_MODEL.to_string());
        let next_effort = memory
            .map(|m| m.reasoning_effort.clone())
            .or_else(|| (!current_is_grok).then_some(current_effort).flatten())
            .unwrap_or_else(|| DEFAULT_OPENAI_REASONING_EFFORT.to_string());
        set_top_level_string(&mut doc, "model", &next_model);
        set_top_level_string(&mut doc, "model_reasoning_effort", &next_effort);
    } else if target == GROK_PROVIDER_ID {
        ensure_grok_provider_table(&mut doc, settings);
        let grok_model = if settings.grok_model.trim().is_empty() {
            DEFAULT_GROK_MODEL
        } else {
            settings.grok_model.trim()
        };
        let grok_effort = if settings.grok_reasoning_effort.trim().is_empty() {
            "high"
        } else {
            settings.grok_reasoning_effort.trim()
        };
        set_top_level_string(&mut doc, "model", grok_model);
        set_top_level_string(&mut doc, "model_provider", GROK_PROVIDER_ID);
        set_top_level_string(&mut doc, "model_reasoning_effort", grok_effort);
        if let Some(cat_path) = grok_catalog_path.filter(|p| p.is_file()) {
            set_top_level_string(&mut doc, "model_catalog_json", &cat_path.to_string_lossy());
        } else {
            doc.remove("model_catalog_json");
        }
    } else {
        doc.remove("model_catalog_json");
        set_top_level_string(&mut doc, "model_provider", target);
        if let Some(memory) = settings.provider_memories.get(target) {
            set_top_level_string(&mut doc, "model", &memory.model);
            set_top_level_string(&mut doc, "model_reasoning_effort", &memory.reasoning_effort);
        } else if current_model
            .as_deref()
            .is_some_and(|m| m.to_ascii_lowercase().starts_with("grok"))
        {
            let fallback_model = settings
                .provider_memories
                .get(BUILTIN_OPENAI_ID)
                .map(|m| m.model.clone())
                .unwrap_or_else(|| DEFAULT_OPENAI_MODEL.to_string());
            let fallback_effort = settings
                .provider_memories
                .get(BUILTIN_OPENAI_ID)
                .map(|m| m.reasoning_effort.clone())
                .unwrap_or_else(|| DEFAULT_OPENAI_REASONING_EFFORT.to_string());
            set_top_level_string(&mut doc, "model", &fallback_model);
            set_top_level_string(&mut doc, "model_reasoning_effort", &fallback_effort);
        }
    }

    Ok(doc.to_string())
}

/// Persist Grok provider metadata (env_key, base_url) to `[model_providers.grok]`,
/// and if Grok is currently active, immediately update top-level `model`, `model_reasoning_effort`,
/// and `model_catalog_json` in `config.toml`.
pub fn update_grok_config(
    path: &Path,
    settings: &AppSettings,
    grok_catalog_path: Option<&Path>,
    apply_if_active: bool,
) -> Result<(CodexConfigSnapshot, bool)> {
    let raw = if path.exists() {
        fs::read_to_string(path)
            .with_context(|| format!("读取 Codex 配置失败: {}", path.display()))?
    } else {
        String::new()
    };
    let mut doc: DocumentMut = raw.parse().context("解析 Codex config.toml 失败")?;
    ensure_grok_provider_table(&mut doc, settings);

    let is_grok_active = doc
        .get("model_provider")
        .and_then(|v| v.as_str())
        .map(|s| s.trim() == GROK_PROVIDER_ID)
        .unwrap_or(false);

    if apply_if_active && is_grok_active {
        if !settings.grok_model.trim().is_empty() {
            set_top_level_string(&mut doc, "model", settings.grok_model.trim());
        }
        if !settings.grok_reasoning_effort.trim().is_empty() {
            set_top_level_string(
                &mut doc,
                "model_reasoning_effort",
                settings.grok_reasoning_effort.trim(),
            );
        }
        if let Some(cat_path) = grok_catalog_path.filter(|p| p.is_file()) {
            set_top_level_string(&mut doc, "model_catalog_json", &cat_path.to_string_lossy());
        }
        invalidate_models_cache(path);
    }

    let rendered = doc.to_string();
    write_atomic(path, &rendered)?;
    Ok((parse_snapshot(path, &rendered)?, is_grok_active))
}

fn ensure_grok_provider_table(doc: &mut DocumentMut, settings: &AppSettings) {
    if !doc.contains_key("model_providers") {
        let mut mp = Table::new();
        mp.set_implicit(true);
        doc["model_providers"] = Item::Table(mp);
    }
    if let Some(mp_table) = doc["model_providers"].as_table_mut() {
        if !mp_table.contains_key(GROK_PROVIDER_ID) {
            let mut grok = Table::new();
            grok["name"] = value("SuperGrok Heavy");
            grok["wire_api"] = value("responses");
            mp_table[GROK_PROVIDER_ID] = Item::Table(grok);
        }
        if let Some(grok) = mp_table[GROK_PROVIDER_ID].as_table_mut() {
            if !grok.contains_key("name") {
                grok["name"] = value("SuperGrok Heavy");
            }
            if !settings.grok_base_url.trim().is_empty() {
                grok["base_url"] = value(settings.grok_base_url.trim());
            }
            if !settings.grok_env_key.trim().is_empty() {
                grok["env_key"] = value(settings.grok_env_key.trim());
            }
            if !grok.contains_key("wire_api") {
                grok["wire_api"] = value("responses");
            }
        }
    }
}

fn set_top_level_string(doc: &mut DocumentMut, key: &str, val: &str) {
    if let Some(existing) = doc.get_mut(key).and_then(|item| item.as_value_mut()) {
        let decor = existing.decor().clone();
        let mut next = toml_edit::Value::from(val);
        *next.decor_mut() = decor;
        *existing = next;
    } else {
        doc[key] = value(val);
    }
}

fn extract_commented_grok_model(raw: &str) -> Option<String> {
    for line in raw.lines().take(20) {
        let trimmed = line.trim();
        let Some(rest) = trimmed.strip_prefix('#') else {
            continue;
        };
        let rest = rest.trim();
        if let Some(after) = rest.strip_prefix("model") {
            let after = after.trim_start();
            if let Some(val_part) = after.strip_prefix('=') {
                let candidate = val_part.trim().trim_matches('"').trim_matches('\'');
                if candidate.to_ascii_lowercase().contains("grok") {
                    return Some(candidate.to_string());
                }
            }
        }
    }
    None
}

fn write_atomic(path: &Path, content: &str) -> Result<()> {
    crate::settings::write_string_atomic(path, content)
        .with_context(|| format!("更新配置文件失败: {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_CONFIG: &str = r#"# model = "grok-4.6"
# model_provider = "grok"
model = "gpt-6.2-astra"
model_reasoning_effort = "medium"
approvals_reviewer = "user"
service_tier = "default"
notify = [ "C:\\Program Files\\WindowsApps\\OpenAI.Codex\\codex-computer-use.exe", "turn-ended" ]
[model_providers.grok]
name = "SuperGrok Heavy"
base_url = "https://us.arloor.dev:8443/v1"
env_key = "GROK_GATEWAY_API_KEY"
wire_api = "responses"

[model_providers.sse]
name = "OpenAI SSE"
wire_api = "responses"
requires_openai_auth = true
supports_websockets = false

[features]
goals = true

[projects."C:\\Users\\arloor\\mihomo-desktop"]
trust_level = "trusted"
"#;

    #[test]
    fn parse_and_roundtrip_switch_sets_and_clears_catalog_json() {
        let dir = tempfile::tempdir().unwrap();
        let cat_path = dir.path().join("grok.json");
        fs::write(&cat_path, r#"{"models":[]}"#).unwrap();

        let mut settings = AppSettings::default();
        let snap = parse_snapshot(Path::new("config.toml"), SAMPLE_CONFIG).unwrap();
        assert_eq!(snap.active_provider, BUILTIN_OPENAI_ID);
        assert_eq!(snap.active_model.as_deref(), Some("gpt-6.2-astra"));
        assert_eq!(snap.active_reasoning_effort.as_deref(), Some("medium"));
        assert_eq!(snap.commented_grok_model.as_deref(), Some("grok-4.6"));
        assert_eq!(snap.providers.len(), 3);

        sync_settings_from_snapshot(&snap, &mut settings);
        settings.grok_model = "grok-4.7".to_string();
        settings.grok_reasoning_effort = "high".to_string();

        // Switch OpenAI -> Grok (sets model_catalog_json)
        let after_grok =
            apply_provider_switch(SAMPLE_CONFIG, "grok", &mut settings, Some(&cat_path)).unwrap();
        let snap_grok = parse_snapshot(Path::new("config.toml"), &after_grok).unwrap();
        assert_eq!(snap_grok.active_provider, "grok");
        assert_eq!(snap_grok.active_model.as_deref(), Some("grok-4.7"));
        assert_eq!(snap_grok.active_reasoning_effort.as_deref(), Some("high"));
        assert_eq!(
            snap_grok.active_model_catalog_json.as_deref(),
            Some(cat_path.to_string_lossy().as_ref())
        );
        assert!(after_grok.contains("[projects.\"C:\\\\Users\\\\arloor\\\\mihomo-desktop\"]"));

        // Switch Grok -> OpenAI default (removes model_catalog_json & restores OpenAI model)
        let after_openai =
            apply_provider_switch(&after_grok, "openai", &mut settings, Some(&cat_path)).unwrap();
        let snap_openai = parse_snapshot(Path::new("config.toml"), &after_openai).unwrap();
        assert_eq!(snap_openai.active_provider, "openai");
        assert_eq!(snap_openai.active_model.as_deref(), Some("gpt-6.2-astra"));
        assert_eq!(snap_openai.active_reasoning_effort.as_deref(), Some("medium"));
        assert_eq!(snap_openai.active_model_catalog_json, None);
    }

    #[test]
    fn switch_clears_models_cache_json_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let cfg_path = dir.path().join("config.toml");
        let cache_path = dir.path().join("models_cache.json");
        let cat_path = dir.path().join("grok.json");
        fs::write(&cfg_path, SAMPLE_CONFIG).unwrap();
        fs::write(&cache_path, r#"{"models":[]}"#).unwrap();
        fs::write(&cat_path, r#"{"models":[]}"#).unwrap();

        let mut settings = AppSettings::default();
        let snap = switch_provider(&cfg_path, "grok", &mut settings, Some(&cat_path)).unwrap();
        assert_eq!(snap.active_provider, "grok");
        assert!(!cache_path.exists());
    }

    #[test]
    fn update_grok_config_updates_provider_and_active_fields() {
        let dir = tempfile::tempdir().unwrap();
        let cfg_path = dir.path().join("config.toml");
        let cat_path = dir.path().join("grok.json");
        fs::write(&cfg_path, SAMPLE_CONFIG).unwrap();
        fs::write(&cat_path, r#"{"models":[]}"#).unwrap();

        let mut settings = AppSettings::default();
        settings.grok_model = "grok-4.6".to_string();
        settings.grok_reasoning_effort = "high".to_string();
        settings.grok_env_key = "CUSTOM_GROK_KEY".to_string();
        settings.grok_base_url = "https://grok.example.com/v1".to_string();

        let (snap1, active1) =
            update_grok_config(&cfg_path, &settings, Some(&cat_path), true).unwrap();
        assert!(!active1);
        assert_eq!(snap1.active_model.as_deref(), Some("gpt-6.2-astra"));
        assert_eq!(
            snap1.grok_provider().unwrap().env_key.as_deref(),
            Some("CUSTOM_GROK_KEY")
        );

        let snap2 = switch_provider(&cfg_path, "grok", &mut settings, Some(&cat_path)).unwrap();
        assert_eq!(snap2.active_provider, "grok");

        settings.grok_model = "grok-4.7".to_string();
        settings.grok_reasoning_effort = "medium".to_string();
        let (snap3, active3) =
            update_grok_config(&cfg_path, &settings, Some(&cat_path), true).unwrap();
        assert!(active3);
        assert_eq!(snap3.active_model.as_deref(), Some("grok-4.7"));
        assert_eq!(snap3.active_reasoning_effort.as_deref(), Some("medium"));
    }

    #[test]
    fn bidirectional_sync_preserves_codex_side_grok_model_change() {
        let dir = tempfile::tempdir().unwrap();
        let cfg_path = dir.path().join("config.toml");
        let cat_path = dir.path().join("grok.json");
        fs::write(&cfg_path, SAMPLE_CONFIG).unwrap();
        fs::write(&cat_path, r#"{"models":[]}"#).unwrap();

        let mut settings = AppSettings::default();
        settings.grok_model = "grok-4.6".to_string();
        settings.grok_reasoning_effort = "high".to_string();

        // 1. Switcher switches to Grok (grok-4.6 / high)
        let _ = switch_provider(&cfg_path, "grok", &mut settings, Some(&cat_path)).unwrap();

        // 2. Simulate Codex changing model to grok-4.7-build-fast and effort to medium in config.toml
        let current_raw = fs::read_to_string(&cfg_path).unwrap();
        let mut doc: DocumentMut = current_raw.parse().unwrap();
        doc["model"] = value("grok-4.7-build-fast");
        doc["model_reasoning_effort"] = value("medium");
        fs::write(&cfg_path, doc.to_string()).unwrap();

        // 3. Switcher watches & syncs from config.toml
        let snap_after_codex = load_snapshot(&cfg_path).unwrap();
        assert!(sync_settings_from_snapshot(&snap_after_codex, &mut settings));
        assert_eq!(settings.grok_model, "grok-4.7-build-fast");
        assert_eq!(settings.grok_reasoning_effort, "medium");

        // 4. Switch Grok -> OpenAI -> Grok: restores grok-4.7-build-fast / medium!
        let _ = switch_provider(&cfg_path, "openai", &mut settings, Some(&cat_path)).unwrap();
        let snap_back_grok =
            switch_provider(&cfg_path, "grok", &mut settings, Some(&cat_path)).unwrap();
        assert_eq!(
            snap_back_grok.active_model.as_deref(),
            Some("grok-4.7-build-fast")
        );
        assert_eq!(
            snap_back_grok.active_reasoning_effort.as_deref(),
            Some("medium")
        );
    }

    #[test]
    fn switch_from_grok_to_openai_without_memory_does_not_leak_grok_effort() {
        let grok_only_config = r#"model = "grok-4.6"
model_provider = "grok"
model_reasoning_effort = "xhigh"

[model_providers.grok]
name = "SuperGrok Heavy"
base_url = "https://grok.example.com/v1"
env_key = "GROK_GATEWAY_API_KEY"
wire_api = "responses"
"#;
        let mut settings = AppSettings::default();
        assert!(!settings.provider_memories.contains_key(BUILTIN_OPENAI_ID));

        let after_openai =
            apply_provider_switch(grok_only_config, BUILTIN_OPENAI_ID, &mut settings, None)
                .unwrap();
        let snap = parse_snapshot(Path::new("config.toml"), &after_openai).unwrap();
        assert_eq!(snap.active_provider, BUILTIN_OPENAI_ID);
        assert_eq!(snap.active_model.as_deref(), Some(DEFAULT_OPENAI_MODEL));
        assert_eq!(
            snap.active_reasoning_effort.as_deref(),
            Some(DEFAULT_OPENAI_REASONING_EFFORT)
        );
    }

    #[test]
    fn set_top_level_string_preserves_inline_comments() {
        let raw = r#"# leading comment
model = "gpt-6.2-astra" # keep model comment
model_reasoning_effort = "medium" # keep effort comment
"#;
        let mut settings = AppSettings::default();
        settings.grok_model = "grok-4.7".to_string();
        settings.grok_reasoning_effort = "high".to_string();

        let updated = apply_provider_switch(raw, GROK_PROVIDER_ID, &mut settings, None).unwrap();
        assert!(updated.contains("# leading comment"));
        assert!(updated.contains(r#"model = "grok-4.7" # keep model comment"#));
        assert!(updated.contains(r#"model_reasoning_effort = "high" # keep effort comment"#));
    }
}
