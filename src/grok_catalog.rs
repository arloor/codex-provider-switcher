use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReasoningLevelOption {
    pub effort: String,
    pub description: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GrokModelSpec {
    pub slug: String,
    pub display_name: String,
    pub description: Option<String>,
    pub default_reasoning_level: Option<String>,
    pub supported_reasoning_levels: Vec<ReasoningLevelOption>,
    pub context_window: Option<u64>,
}

impl GrokModelSpec {
    #[cfg(test)]
    pub fn supported_efforts(&self) -> Vec<&str> {
        self.supported_reasoning_levels
            .iter()
            .map(|lvl| lvl.effort.as_str())
            .collect()
    }

    pub fn supports_effort(&self, effort: &str) -> bool {
        self.supported_reasoning_levels
            .iter()
            .any(|lvl| lvl.effort == effort)
    }

    pub fn preferred_effort(&self) -> Option<&str> {
        self.default_reasoning_level
            .as_deref()
            .filter(|e| !e.is_empty())
            .or_else(|| {
                self.supported_reasoning_levels
                    .first()
                    .map(|lvl| lvl.effort.as_str())
            })
    }
}

#[derive(Debug, Clone, Default)]
pub struct GrokCatalog {
    pub models: Vec<GrokModelSpec>,
    /// Preserves the exact Codex-compatible `{"models": [...]}` payload when returned by the provider.
    pub codex_catalog_json: Option<String>,
}

impl GrokCatalog {
    pub fn find_model(&self, slug: &str) -> Option<&GrokModelSpec> {
        self.models.iter().find(|m| m.slug == slug)
    }

    pub fn default_model(&self) -> Option<&GrokModelSpec> {
        self.models.first()
    }
}

pub fn grok_catalog_file_path(config_path: &Path) -> PathBuf {
    let codex_home = config_path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    codex_home.join("model-catalogs").join("grok.json")
}

pub fn load_cached_catalog(catalog_path: &Path) -> Option<GrokCatalog> {
    let raw = fs::read_to_string(catalog_path).ok()?;
    parse_catalog_payload(&raw).ok()
}

pub fn save_codex_catalog(catalog_path: &Path, catalog: &GrokCatalog) -> Result<bool> {
    let Some(json_str) = catalog.codex_catalog_json.as_deref() else {
        return Ok(false);
    };
    if let Some(parent) = catalog_path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("创建模型目录缓存目录失败: {}", parent.display()))?;
    }
    let tmp = catalog_path.with_extension("json.switcher.tmp");
    fs::write(&tmp, json_str)
        .with_context(|| format!("写入临时模型目录失败: {}", tmp.display()))?;
    fs::rename(&tmp, catalog_path)
        .or_else(|_| {
            fs::copy(&tmp, catalog_path)?;
            fs::remove_file(&tmp)
        })
        .with_context(|| format!("保存 Grok 模型目录失败: {}", catalog_path.display()))?;
    Ok(true)
}

pub async fn fetch_grok_catalog(base_url: &str, api_key: Option<&str>) -> Result<GrokCatalog> {
    let base = base_url.trim().trim_end_matches('/');
    ensure!(!base.is_empty(), "Grok Base URL 不能为空");

    let url = format!("{base}/models");
    let client = reqwest::Client::builder()
        .user_agent(concat!("codex-provider-switcher/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(10))
        .read_timeout(Duration::from_secs(20))
        .build()
        .context("创建 HTTP 客户端失败")?;

    let mut req = client.get(&url).header("Accept", "application/json");
    if let Some(key) = api_key.map(str::trim).filter(|k| !k.is_empty()) {
        req = req.bearer_auth(key);
    }

    let resp = req
        .send()
        .await
        .with_context(|| format!("请求 Grok 模型目录失败: {url}"))?;
    let status = resp.status();
    let body = resp
        .text()
        .await
        .context("读取 Grok 模型目录响应失败")?;
    ensure!(
        status.is_success(),
        "Grok /models 返回状态 {status}: {}",
        body.chars().take(200).collect::<String>()
    );

    parse_catalog_payload(&body)
}

pub fn parse_catalog_payload(raw: &str) -> Result<GrokCatalog> {
    let root: Value = serde_json::from_str(raw).context("解析 Grok /models JSON 失败")?;

    // Path 1: Codex rich catalog format `{"models": [...]}` (also returned alongside `data` by Grok gateway)
    if let Some(models_arr) = root.get("models").and_then(Value::as_array) {
        if !models_arr.is_empty() {
            let mut entries: Vec<(i64, usize, GrokModelSpec)> = Vec::new();
            for (idx, item) in models_arr.iter().enumerate() {
                let visibility = item
                    .get("visibility")
                    .and_then(Value::as_str)
                    .unwrap_or("list");
                if visibility == "hide" {
                    continue;
                }
                let Some(slug) = item
                    .get("slug")
                    .or_else(|| item.get("id"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                else {
                    continue;
                };
                let display_name = item
                    .get("display_name")
                    .or_else(|| item.get("name"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(slug)
                    .to_string();
                let description = item
                    .get("description")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned);
                let default_reasoning_level = item
                    .get("default_reasoning_level")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned);
                let mut supported_reasoning_levels = Vec::new();
                if let Some(levels) = item
                    .get("supported_reasoning_levels")
                    .and_then(Value::as_array)
                {
                    for lvl in levels {
                        if let Some(effort) = lvl
                            .get("effort")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                        {
                            let desc = lvl
                                .get("description")
                                .and_then(Value::as_str)
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .map(ToOwned::to_owned);
                            supported_reasoning_levels.push(ReasoningLevelOption {
                                effort: effort.to_string(),
                                description: desc,
                            });
                        }
                    }
                }
                let priority = item
                    .get("priority")
                    .and_then(Value::as_i64)
                    .unwrap_or(idx as i64);
                let context_window = item.get("context_window").and_then(Value::as_u64);

                entries.push((
                    priority,
                    idx,
                    GrokModelSpec {
                        slug: slug.to_string(),
                        display_name,
                        description,
                        default_reasoning_level,
                        supported_reasoning_levels,
                        context_window,
                    },
                ));
            }
            entries.sort_by_key(|(prio, idx, _)| (*prio, *idx));
            let models: Vec<GrokModelSpec> = entries.into_iter().map(|(_, _, m)| m).collect();

            // Preserve the exact `{"models": [...]}` payload for Codex `model_catalog_json`
            let codex_catalog_json = if models_arr
                .iter()
                .all(|m| m.get("slug").is_some())
            {
                let obj = serde_json::json!({ "models": models_arr });
                serde_json::to_string_pretty(&obj).ok()
            } else {
                None
            };

            if !models.is_empty() {
                return Ok(GrokCatalog {
                    models,
                    codex_catalog_json,
                });
            }
        }
    }

    // Path 2: Standard OpenAI `{"data": [...]}` fallback
    if let Some(data_arr) = root.get("data").and_then(Value::as_array) {
        let mut models = Vec::new();
        for item in data_arr {
            let Some(slug) = item
                .get("id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let display_name = item
                .get("display_name")
                .or_else(|| item.get("name"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(slug)
                .to_string();
            let description = item
                .get("description")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned);
            let context_window = item.get("context_window").and_then(Value::as_u64);
            models.push(GrokModelSpec {
                slug: slug.to_string(),
                display_name,
                description,
                default_reasoning_level: None,
                supported_reasoning_levels: Vec::new(),
                context_window,
            });
        }
        if !models.is_empty() {
            return Ok(GrokCatalog {
                models,
                codex_catalog_json: None,
            });
        }
    }

    anyhow::bail!("Grok /models 响应中未找到可用模型列表")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_codex_and_openai_hybrid_grok_models_response() {
        let sample = r#"{
            "object": "list",
            "data": [
                {"id": "grok-4.7", "display_name": "Grok 4.7"}
            ],
            "models": [
                {
                    "slug": "grok-4.6",
                    "display_name": "Grok 4.6",
                    "priority": 2,
                    "visibility": "list",
                    "default_reasoning_level": "high",
                    "supported_reasoning_levels": [
                        {"effort": "xhigh", "description": "Extra high"},
                        {"effort": "high", "description": "High"},
                        {"effort": "medium", "description": "Medium"},
                        {"effort": "low", "description": "Low"}
                    ]
                },
                {
                    "slug": "grok-4.7",
                    "display_name": "Grok 4.7",
                    "description": "Latest frontier model",
                    "priority": 0,
                    "visibility": "list",
                    "default_reasoning_level": "high",
                    "supported_reasoning_levels": [
                        {"effort": "high", "description": "High"},
                        {"effort": "medium", "description": "Medium"},
                        {"effort": "low", "description": "Low"}
                    ]
                }
            ]
        }"#;

        let catalog = parse_catalog_payload(sample).unwrap();
        assert_eq!(catalog.models.len(), 2);
        // Sorted by priority: grok-4.7 first, then grok-4.6
        assert_eq!(catalog.models[0].slug, "grok-4.7");
        assert_eq!(catalog.models[0].supported_efforts(), vec!["high", "medium", "low"]);
        assert_eq!(catalog.models[1].slug, "grok-4.6");
        assert_eq!(
            catalog.models[1].supported_efforts(),
            vec!["xhigh", "high", "medium", "low"]
        );
        assert!(catalog.codex_catalog_json.is_some());
    }
}
