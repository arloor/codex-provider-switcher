use crate::codex_config::{CodexConfigSnapshot, GROK_PROVIDER_ID};
use crate::grok_catalog::{GrokCatalog, GrokModelSpec, ReasoningLevelOption};
use crate::settings::{AppSettings, FALLBACK_REASONING_EFFORTS};
use crate::system::updater::UpdateState;
use crate::version::{LONG_VERSION, SHORT_VERSION};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, StyledExt as _, TitleBar,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use tokio::sync::mpsc::UnboundedSender;

#[derive(Debug, Clone)]
pub enum UiCommand {
    SwitchProvider(String),
    SaveGrokConfig {
        env_key: String,
        env_value: String,
        base_url: String,
        grok_model: String,
        grok_reasoning_effort: String,
        switch_to_grok: bool,
    },
    RefreshGrokCatalog {
        base_url: String,
        api_key: String,
    },
    SetAutostart(bool),
    SetRestartOnSwitch(bool),
    SetDarkMode(bool),
    RestartCodex,
    ReloadConfig,
    OpenConfigFile,
    CheckUpdate,
    DownloadAndInstallUpdate,
    OpenReleasePage(String),
}

#[derive(Debug, Clone)]
pub struct NoticeBanner {
    pub is_error: bool,
    pub message: String,
}

pub struct SettingsView {
    pub snapshot: CodexConfigSnapshot,
    pub settings: AppSettings,
    pub env_is_set: bool,
    last_synced_env_value: String,
    pub grok_catalog: GrokCatalog,
    pub catalog_loading: bool,
    pub catalog_error: Option<String>,
    pub selected_effort: String,
    pub busy_label: Option<String>,
    pub notice: Option<NoticeBanner>,
    pub update_state: UpdateState,

    pub env_key_input: Entity<InputState>,
    pub env_value_input: Entity<InputState>,
    pub base_url_input: Entity<InputState>,
    pub grok_model_input: Entity<InputState>,

    cmd_tx: UnboundedSender<UiCommand>,
}

impl SettingsView {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        snapshot: CodexConfigSnapshot,
        settings: AppSettings,
        current_env_value: Option<String>,
        grok_catalog: GrokCatalog,
        catalog_loading: bool,
        catalog_error: Option<String>,
        update_state: UpdateState,
        notice: Option<NoticeBanner>,
        cmd_tx: UnboundedSender<UiCommand>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let env_is_set = current_env_value
            .as_deref()
            .is_some_and(|v| !v.trim().is_empty());

        let env_key_val = settings.grok_env_key.clone();
        let env_val_str = current_env_value.unwrap_or_default();
        let base_url_val = settings.grok_base_url.clone();
        let grok_model_val = settings.grok_model.clone();
        let selected_effort = settings.grok_reasoning_effort.clone();

        let env_key_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("GROK_GATEWAY_API_KEY")
                .default_value(env_key_val)
        });
        let env_value_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("输入 Grok Provider API Key（保存到系统用户环境变量）")
                .masked(true)
                .default_value(env_val_str.clone())
        });
        let base_url_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("https://your-grok-gateway.example.com/v1")
                .default_value(base_url_val)
        });
        let grok_model_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("从上方模型目录选择或输入模型 slug")
                .default_value(grok_model_val)
        });

        Self {
            snapshot,
            settings,
            env_is_set,
            last_synced_env_value: env_val_str,
            grok_catalog,
            catalog_loading,
            catalog_error,
            selected_effort,
            busy_label: None,
            notice,
            update_state,
            env_key_input,
            env_value_input,
            base_url_input,
            grok_model_input,
            cmd_tx,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn sync_state(
        &mut self,
        snapshot: CodexConfigSnapshot,
        settings: AppSettings,
        env_value: Option<String>,
        busy_label: Option<String>,
        notice: Option<NoticeBanner>,
        force_reset_inputs: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let prev_settings = self.settings.clone();
        let prev_env_val = self.last_synced_env_value.clone();
        let next_env_val = env_value.unwrap_or_default();

        self.snapshot = snapshot;
        self.settings = settings.clone();
        self.env_is_set = !next_env_val.trim().is_empty();
        self.last_synced_env_value = next_env_val.clone();
        self.busy_label = busy_label;
        if notice.is_some() {
            self.notice = notice;
        }

        if force_reset_inputs || self.selected_effort == prev_settings.grok_reasoning_effort {
            self.selected_effort = settings.grok_reasoning_effort.clone();
        }

        Self::sync_input_if_clean(
            &self.env_key_input,
            &prev_settings.grok_env_key,
            &settings.grok_env_key,
            force_reset_inputs,
            window,
            cx,
        );
        Self::sync_input_if_clean(
            &self.env_value_input,
            &prev_env_val,
            &next_env_val,
            force_reset_inputs,
            window,
            cx,
        );
        Self::sync_input_if_clean(
            &self.base_url_input,
            &prev_settings.grok_base_url,
            &settings.grok_base_url,
            force_reset_inputs,
            window,
            cx,
        );
        Self::sync_input_if_clean(
            &self.grok_model_input,
            &prev_settings.grok_model,
            &settings.grok_model,
            force_reset_inputs,
            window,
            cx,
        );
        cx.notify();
    }

    fn sync_input_if_clean(
        input: &Entity<InputState>,
        prev_synced: &str,
        next_val: &str,
        force_reset: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let current = input.read(cx).value().to_string();
        if (force_reset || current == prev_synced) && current != next_val {
            let owned = next_val.to_string();
            input.update(cx, |state, cx| {
                state.set_value(owned, window, cx);
            });
        }
    }

    pub fn sync_catalog(
        &mut self,
        catalog: GrokCatalog,
        loading: bool,
        error: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.grok_catalog = catalog;
        self.catalog_loading = loading;
        self.catalog_error = error;

        // Reconcile current model & effort with newly fetched catalog
        let current_slug = self.grok_model_input.read(cx).value().trim().to_string();
        if current_slug.is_empty() {
            if let Some(first) = self.grok_catalog.default_model() {
                let slug = first.slug.clone();
                self.grok_model_input.update(cx, |input, cx| {
                    input.set_value(slug, window, cx);
                });
                if let Some(pref) = first.preferred_effort() {
                    self.selected_effort = pref.to_string();
                }
            }
        } else if let Some(spec) = self.grok_catalog.find_model(&current_slug) {
            if !spec.supported_reasoning_levels.is_empty()
                && !spec.supports_effort(&self.selected_effort)
            {
                if let Some(pref) = spec.preferred_effort() {
                    self.selected_effort = pref.to_string();
                }
            }
        }
        cx.notify();
    }

    pub fn set_update_state(&mut self, state: UpdateState, cx: &mut Context<Self>) {
        self.update_state = state;
        cx.notify();
    }

    pub fn set_busy(&mut self, busy: Option<String>, cx: &mut Context<Self>) {
        self.busy_label = busy;
        cx.notify();
    }

    pub fn set_notice(&mut self, notice: Option<NoticeBanner>, cx: &mut Context<Self>) {
        self.notice = notice;
        cx.notify();
    }

    fn emit_save_grok(&mut self, switch_to_grok: bool, cx: &mut Context<Self>) {
        let env_key = self.env_key_input.read(cx).value().trim().to_string();
        let env_value = self.env_value_input.read(cx).value().trim().to_string();
        let base_url = self.base_url_input.read(cx).value().trim().to_string();
        let grok_model = self.grok_model_input.read(cx).value().trim().to_string();
        let grok_reasoning_effort = self.selected_effort.clone();

        let _ = self.cmd_tx.send(UiCommand::SaveGrokConfig {
            env_key,
            env_value,
            base_url,
            grok_model,
            grok_reasoning_effort,
            switch_to_grok,
        });
    }

    fn emit_refresh_catalog(&mut self, cx: &mut Context<Self>) {
        let base_url = self.base_url_input.read(cx).value().trim().to_string();
        let api_key = self.env_value_input.read(cx).value().trim().to_string();
        let _ = self.cmd_tx.send(UiCommand::RefreshGrokCatalog { base_url, api_key });
    }

    fn current_selected_model_spec(&self, cx: &Context<Self>) -> Option<&GrokModelSpec> {
        let slug = self.grok_model_input.read(cx).value();
        self.grok_catalog.find_model(slug.trim())
    }

    fn resolve_effort_options(&self, cx: &Context<Self>) -> (Vec<ReasoningLevelOption>, bool) {
        if let Some(spec) = self.current_selected_model_spec(cx) {
            if !spec.supported_reasoning_levels.is_empty() {
                return (spec.supported_reasoning_levels.clone(), true);
            }
        }
        (
            FALLBACK_REASONING_EFFORTS
                .iter()
                .map(|e| ReasoningLevelOption {
                    effort: (*e).to_string(),
                    description: None,
                })
                .collect(),
            false,
        )
    }

    fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let active_name = self.snapshot.active_display_name();
        let active_model = self
            .snapshot
            .active_model
            .clone()
            .unwrap_or_else(|| "未设置".to_string());
        let active_effort = self
            .snapshot
            .active_reasoning_effort
            .clone()
            .unwrap_or_else(|| "-".to_string());
        let is_grok = self.snapshot.active_provider == GROK_PROVIDER_ID;
        let badge_color = if is_grok {
            rgb(0x8B5CF6)
        } else if self.snapshot.active_provider == "openai" {
            rgb(0x10B981)
        } else {
            rgb(0x3B82F6)
        };

        div()
            .v_flex()
            .gap_2p5()
            .p_4()
            .rounded_xl()
            .bg(theme.secondary)
            .border_1()
            .border_color(theme.border)
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .h_flex()
                            .items_center()
                            .gap_2()
                            .child(div().size(px(10.)).rounded_full().bg(badge_color))
                            .child(
                                div()
                                    .text_base()
                                    .font_semibold()
                                    .text_color(theme.foreground)
                                    .child(active_name),
                            )
                            .child(
                                div()
                                    .px_2()
                                    .py(px(2.))
                                    .rounded_full()
                                    .bg(badge_color.opacity(0.16))
                                    .text_xs()
                                    .font_semibold()
                                    .text_color(badge_color)
                                    .child(self.snapshot.active_provider.clone()),
                            ),
                    )
                    .child(
                        div()
                            .h_flex()
                            .items_center()
                            .gap_1p5()
                            .child(
                                Button::new("btn-reload")
                                    .xsmall()
                                    .icon(IconName::Redo)
                                    .label("刷新")
                                    .on_click(cx.listener(|this, _, _, _| {
                                        let _ = this.cmd_tx.send(UiCommand::ReloadConfig);
                                    })),
                            )
                            .child(
                                Button::new("btn-theme")
                                    .xsmall()
                                    .icon(if self.settings.dark_mode {
                                        IconName::Sun
                                    } else {
                                        IconName::Moon
                                    })
                                    .on_click(cx.listener(|this, _, _, _| {
                                        let next = !this.settings.dark_mode;
                                        let _ = this.cmd_tx.send(UiCommand::SetDarkMode(next));
                                    })),
                            ),
                    ),
            )
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .flex_wrap()
                    .gap_3()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(format!("当前模型: {active_model}"))
                    .child("·")
                    .child(format!("推理强度: {active_effort}"))
                    .when(self.snapshot.active_model_catalog_json.is_some(), |el| {
                        el.child("·").child("自定义模型目录: 已挂载")
                    }),
            )
    }

    fn render_notice(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let theme = cx.theme();
        if let Some(busy) = &self.busy_label {
            return Some(
                div()
                    .px_3()
                    .py_2()
                    .rounded_lg()
                    .bg(theme.info.opacity(0.12))
                    .border_1()
                    .border_color(theme.info.opacity(0.35))
                    .text_xs()
                    .text_color(theme.info)
                    .child(format!("⏳ {busy}...")),
            );
        }
        let notice = self.notice.as_ref()?;
        let color = if notice.is_error {
            theme.danger
        } else {
            theme.success
        };
        Some(
            div()
                .px_3()
                .py_2()
                .rounded_lg()
                .bg(color.opacity(0.12))
                .border_1()
                .border_color(color.opacity(0.35))
                .text_xs()
                .text_color(color)
                .child(notice.message.clone()),
        )
    }

    fn render_providers_card(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let busy = self.busy_label.is_some();

        div()
            .v_flex()
            .gap_3()
            .p_4()
            .rounded_xl()
            .bg(theme.secondary)
            .border_1()
            .border_color(theme.border)
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_sm()
                            .font_semibold()
                            .text_color(theme.foreground)
                            .child("一键切换 Provider"),
                    )
                    .child(
                        div()
                            .h_flex()
                            .items_center()
                            .gap_1p5()
                            .child(
                                Button::new("btn-open-toml")
                                    .xsmall()
                                    .label("打开 config.toml")
                                    .on_click(cx.listener(|this, _, _, _| {
                                        let _ = this.cmd_tx.send(UiCommand::OpenConfigFile);
                                    })),
                            )
                            .child(
                                Button::new("btn-restart-codex")
                                    .xsmall()
                                    .disabled(busy)
                                    .label("重启 Codex")
                                    .on_click(cx.listener(|this, _, _, _| {
                                        let _ = this.cmd_tx.send(UiCommand::RestartCodex);
                                    })),
                            ),
                    ),
            )
            .child(
                div()
                    .v_flex()
                    .gap_2()
                    .children(self.snapshot.providers.iter().map(|p| {
                        let is_active = p.id == self.snapshot.active_provider;
                        let pid = p.id.clone();
                        let subtitle = if p.is_builtin_default {
                            "Codex 内置官方通道（移除 model_provider 与自定义目录，自动刷新官方模型列表）"
                                .to_string()
                        } else {
                            let mut parts = Vec::new();
                            if let Some(url) = &p.base_url {
                                parts.push(url.clone());
                            }
                            if let Some(ek) = &p.env_key {
                                parts.push(format!("env: {ek}"));
                            }
                            if parts.is_empty() {
                                format!("provider id: {}", p.id)
                            } else {
                                parts.join(" · ")
                            }
                        };

                        div()
                            .h_flex()
                            .items_center()
                            .justify_between()
                            .gap_3()
                            .px_3()
                            .py_2p5()
                            .rounded_lg()
                            .bg(if is_active {
                                theme.primary.opacity(0.10)
                            } else {
                                theme.background
                            })
                            .border_1()
                            .border_color(if is_active {
                                theme.primary.opacity(0.45)
                            } else {
                                theme.border
                            })
                            .child(
                                div()
                                    .v_flex()
                                    .gap_0p5()
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .h_flex()
                                            .items_center()
                                            .gap_1p5()
                                            .child(
                                                div()
                                                    .text_sm()
                                                    .font_semibold()
                                                    .text_color(theme.foreground)
                                                    .child(p.display_name.clone()),
                                            )
                                            .when(is_active, |el| {
                                                el.child(
                                                    div()
                                                        .px_1p5()
                                                        .py(px(1.))
                                                        .rounded_md()
                                                        .bg(theme.primary.opacity(0.18))
                                                        .text_xs()
                                                        .text_color(theme.primary)
                                                        .child("当前生效"),
                                                )
                                            }),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(theme.muted_foreground)
                                            .truncate()
                                            .child(subtitle),
                                    ),
                            )
                            .child({
                                let mut btn = Button::new(SharedString::from(format!(
                                    "switch-provider-{}",
                                    p.id
                                )))
                                .xsmall()
                                .disabled(busy)
                                .label(if is_active { "重新应用" } else { "切换" })
                                .on_click(cx.listener(move |this, _, _, _| {
                                    let _ = this
                                        .cmd_tx
                                        .send(UiCommand::SwitchProvider(pid.clone()));
                                }));
                                if !is_active {
                                    btn = btn.primary();
                                }
                                btn
                            })
                    })),
            )
    }

    fn render_grok_card(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let busy = self.busy_label.is_some();
        let current_model = self.grok_model_input.read(cx).value().trim().to_string();
        let current_effort = self.selected_effort.clone();
        let (effort_options, efforts_from_catalog) = self.resolve_effort_options(cx);
        let selected_effort_desc = effort_options
            .iter()
            .find(|e| e.effort == current_effort)
            .and_then(|e| e.description.clone());
        let selected_model_desc = self
            .current_selected_model_spec(cx)
            .and_then(|m| m.description.clone());

        let catalog_status_text = if self.catalog_loading {
            "正在拉取模型目录...".to_string()
        } else if !self.grok_catalog.models.is_empty() {
            format!("已识别 {} 个模型", self.grok_catalog.models.len())
        } else if self.catalog_error.is_some() {
            "目录拉取失败".to_string()
        } else {
            "尚未拉取目录".to_string()
        };
        let catalog_status_color = if self.catalog_loading {
            theme.info
        } else if !self.grok_catalog.models.is_empty() {
            theme.success
        } else {
            theme.warning
        };

        div()
            .v_flex()
            .gap_3()
            .p_4()
            .rounded_xl()
            .bg(theme.secondary)
            .border_1()
            .border_color(theme.border)
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .justify_between()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        div()
                            .h_flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .text_sm()
                                    .font_semibold()
                                    .text_color(theme.foreground)
                                    .child("Grok Provider 配置"),
                            )
                            .child(
                                div()
                                    .px_2()
                                    .py(px(2.))
                                    .rounded_full()
                                    .bg(if self.env_is_set {
                                        theme.success.opacity(0.15)
                                    } else {
                                        theme.warning.opacity(0.15)
                                    })
                                    .text_xs()
                                    .text_color(if self.env_is_set {
                                        theme.success
                                    } else {
                                        theme.warning
                                    })
                                    .child(if self.env_is_set {
                                        "环境变量已设置"
                                    } else {
                                        "环境变量未设置"
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .h_flex()
                            .items_center()
                            .gap_1p5()
                            .child(
                                div()
                                    .px_2()
                                    .py(px(2.))
                                    .rounded_full()
                                    .bg(catalog_status_color.opacity(0.14))
                                    .text_xs()
                                    .text_color(catalog_status_color)
                                    .child(catalog_status_text),
                            )
                            .child(
                                Button::new("btn-refresh-catalog")
                                    .xsmall()
                                    .disabled(self.catalog_loading)
                                    .label("刷新模型目录")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.emit_refresh_catalog(cx);
                                    })),
                            ),
                    ),
            )
            // Env key + Env value + Base URL
            .child(
                div()
                    .v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .font_medium()
                            .text_color(theme.muted_foreground)
                            .child("Grok 环境变量名称（[model_providers.grok].env_key）"),
                    )
                    .child(Input::new(&self.env_key_input).small()),
            )
            .child(
                div()
                    .v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .font_medium()
                            .text_color(theme.muted_foreground)
                            .child("Grok API Key / 环境变量值（写入系统用户环境变量，重启 Codex 生效）"),
                    )
                    .child(Input::new(&self.env_value_input).mask_toggle().small()),
            )
            .child(
                div()
                    .v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .font_medium()
                            .text_color(theme.muted_foreground)
                            .child("Grok Base URL（[model_providers.grok].base_url，自动请求 /models 发现模型）"),
                    )
                    .child(Input::new(&self.base_url_input).small()),
            )
            .when_some(self.catalog_error.clone(), |el, err| {
                el.child(
                    div()
                        .px_2p5()
                        .py_1p5()
                        .rounded_md()
                        .bg(theme.warning.opacity(0.12))
                        .text_xs()
                        .text_color(theme.warning)
                        .child(format!("拉取模型目录失败: {err}")),
                )
            })
            // Dynamic Grok model selector from provider catalog
            .child(
                div()
                    .v_flex()
                    .gap_1p5()
                    .child(
                        div()
                            .text_xs()
                            .font_medium()
                            .text_color(theme.muted_foreground)
                            .child("切换到 Grok 时的默认模型（来自 /models 目录，也可手动输入）"),
                    )
                    .when(!self.grok_catalog.models.is_empty(), |el| {
                        el.child(
                            div()
                                .h_flex()
                                .items_center()
                                .flex_wrap()
                                .gap_1p5()
                                .children(self.grok_catalog.models.iter().map(|m| {
                                    let slug = m.slug.clone();
                                    let pref_effort = m.preferred_effort().map(ToOwned::to_owned);
                                    let supported: Vec<String> = m
                                        .supported_reasoning_levels
                                        .iter()
                                        .map(|l| l.effort.clone())
                                        .collect();
                                    let is_selected = current_model == m.slug;
                                    let label = if m.display_name == m.slug {
                                        m.slug.clone()
                                    } else {
                                        format!("{} ({})", m.display_name, m.slug)
                                    };
                                    let mut b = Button::new(SharedString::from(format!(
                                        "catalog-model-{}",
                                        m.slug
                                    )))
                                    .xsmall()
                                    .label(label)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.grok_model_input.update(cx, |input, cx| {
                                            input.set_value(slug.clone(), window, cx);
                                        });
                                        if !supported.is_empty()
                                            && !supported.iter().any(|e| e == &this.selected_effort)
                                        {
                                            if let Some(pref) = &pref_effort {
                                                this.selected_effort = pref.clone();
                                            }
                                        }
                                        cx.notify();
                                    }));
                                    if is_selected {
                                        b = b.primary();
                                    }
                                    b
                                })),
                        )
                    })
                    .child(Input::new(&self.grok_model_input).small())
                    .when_some(selected_model_desc, |el, desc| {
                        el.child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(desc),
                        )
                    }),
            )
            // Dynamic per-model reasoning effort selector
            .child(
                div()
                    .v_flex()
                    .gap_1p5()
                    .child(
                        div()
                            .text_xs()
                            .font_medium()
                            .text_color(theme.muted_foreground)
                            .child(if efforts_from_catalog {
                                "Grok 默认推理强度（model_reasoning_effort · 当前模型支持项）"
                            } else {
                                "Grok 默认推理强度（model_reasoning_effort · 兜底选项）"
                            }),
                    )
                    .child(
                        div()
                            .h_flex()
                            .items_center()
                            .flex_wrap()
                            .gap_1p5()
                            .children(effort_options.into_iter().map(|opt| {
                                let eff = opt.effort.clone();
                                let selected = current_effort == opt.effort;
                                let mut b = Button::new(SharedString::from(format!(
                                    "effort-{}",
                                    opt.effort
                                )))
                                .xsmall()
                                .label(opt.effort)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.selected_effort = eff.clone();
                                    cx.notify();
                                }));
                                if selected {
                                    b = b.primary();
                                }
                                b
                            })),
                    )
                    .when_some(selected_effort_desc, |el, desc| {
                        el.child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(desc),
                        )
                    }),
            )
            // Save buttons
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .justify_end()
                    .gap_2()
                    .pt_1()
                    .child(
                        Button::new("btn-save-grok")
                            .small()
                            .disabled(busy)
                            .label("保存 Grok 配置")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.emit_save_grok(false, cx);
                            })),
                    )
                    .child(
                        Button::new("btn-save-and-switch-grok")
                            .small()
                            .primary()
                            .disabled(busy)
                            .label("保存并切换到 Grok")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.emit_save_grok(true, cx);
                            })),
                    ),
            )
    }

    fn render_system_and_update_card(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let autostart = self.settings.autostart;
        let restart_on_switch = self.settings.restart_codex_on_switch;

        let update_section = match &self.update_state {
            UpdateState::Idle => div()
                .h_flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(format!("当前版本: v{SHORT_VERSION}")),
                )
                .child(
                    Button::new("btn-check-update")
                        .xsmall()
                        .label("检查更新")
                        .on_click(cx.listener(|this, _, _, _| {
                            let _ = this.cmd_tx.send(UiCommand::CheckUpdate);
                        })),
                ),
            UpdateState::Checking => div()
                .h_flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.info)
                        .child("正在检查 GitHub Releases 更新..."),
                ),
            UpdateState::UpToDate(ver) => div()
                .h_flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.success)
                        .child(format!("已是最新版本 (v{ver})")),
                )
                .child(
                    Button::new("btn-recheck-update")
                        .xsmall()
                        .label("重新检查")
                        .on_click(cx.listener(|this, _, _, _| {
                            let _ = this.cmd_tx.send(UiCommand::CheckUpdate);
                        })),
                ),
            UpdateState::Available {
                version,
                release_url,
                asset_url,
                asset_sha256,
                ..
            } => {
                let rel_url = release_url.clone();
                let can_auto_install = asset_url.is_some() && asset_sha256.is_some();
                let missing_sha = asset_url.is_some() && asset_sha256.is_none();
                div()
                    .h_flex()
                    .items_center()
                    .justify_between()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        div()
                            .text_xs()
                            .font_semibold()
                            .text_color(theme.primary)
                            .child(if missing_sha {
                                format!(
                                    "发现新版本 v{version}（缺少 SHA-256 校验值，请手动下载）"
                                )
                            } else {
                                format!("发现新版本 v{version}（当前 v{SHORT_VERSION}）")
                            }),
                    )
                    .child(
                        div()
                            .h_flex()
                            .items_center()
                            .gap_1p5()
                            .when(can_auto_install, |el| {
                                el.child(
                                    Button::new("btn-download-update")
                                        .xsmall()
                                        .primary()
                                        .label("下载并安装")
                                        .on_click(cx.listener(|this, _, _, _| {
                                            let _ = this
                                                .cmd_tx
                                                .send(UiCommand::DownloadAndInstallUpdate);
                                        })),
                                )
                            })
                            .child(
                                Button::new("btn-open-release")
                                    .xsmall()
                                    .label("打开 Release 页面")
                                    .on_click(cx.listener(move |this, _, _, _| {
                                        let _ = this
                                            .cmd_tx
                                            .send(UiCommand::OpenReleasePage(rel_url.clone()));
                                    })),
                            ),
                    )
            }
            UpdateState::Downloading(ver) => div().h_flex().items_center().child(
                div()
                    .text_xs()
                    .text_color(theme.info)
                    .child(format!("正在下载并校验 v{ver} 安装包...")),
            ),
            UpdateState::Ready { version, .. } => div()
                .h_flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.success)
                        .child(format!("v{version} 安装包校验通过并已启动")),
                ),
            UpdateState::Failed(err) => div()
                .h_flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.danger)
                        .flex_1()
                        .min_w_0()
                        .child(format!("检查更新失败: {err}")),
                )
                .child(
                    Button::new("btn-retry-update")
                        .xsmall()
                        .label("重试")
                        .on_click(cx.listener(|this, _, _, _| {
                            let _ = this.cmd_tx.send(UiCommand::CheckUpdate);
                        })),
                ),
        };

        div()
            .v_flex()
            .gap_3()
            .p_4()
            .rounded_xl()
            .bg(theme.secondary)
            .border_1()
            .border_color(theme.border)
            .child(
                div()
                    .text_sm()
                    .font_semibold()
                    .text_color(theme.foreground)
                    .child("系统偏好与更新"),
            )
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .v_flex()
                            .gap_0p5()
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(theme.foreground)
                                    .child("开机自动启动"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child("登录系统后自动静默驻留托盘（无主窗口/Dock图标）"),
                            ),
                    )
                    .child(
                        Switch::new("switch-autostart")
                            .checked(autostart)
                            .on_click(cx.listener(|this, checked: &bool, _, _| {
                                let _ = this.cmd_tx.send(UiCommand::SetAutostart(*checked));
                            })),
                    ),
            )
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .v_flex()
                            .gap_0p5()
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(theme.foreground)
                                    .child("切换 Provider 后自动重启 Codex"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child("自动清理模型缓存、挂载/卸载 Grok 模型目录并重启 Codex 及 app-server"),
                            ),
                    )
                    .child(
                        Switch::new("switch-auto-restart")
                            .checked(restart_on_switch)
                            .on_click(cx.listener(|this, checked: &bool, _, _| {
                                let _ =
                                    this.cmd_tx.send(UiCommand::SetRestartOnSwitch(*checked));
                            })),
                    ),
            )
            .child(div().h(px(1.)).w_full().bg(theme.border))
            .child(update_section)
            .child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(format!("构建信息: {LONG_VERSION}")),
            )
    }
}

impl Render for SettingsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();

        div()
            .v_flex()
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .child(TitleBar::new().child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .pl_2()
                    .text_xs()
                    .font_semibold()
                    .text_color(theme.foreground)
                    .child("Codex Provider Switcher"),
            ))
            .child(
                div()
                    .id("settings-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .p_4()
                    .child(
                        div()
                            .v_flex()
                            .gap_3()
                            .w_full()
                            .child(self.render_header(cx))
                            .children(self.render_notice(cx))
                            .child(self.render_providers_card(cx))
                            .child(self.render_grok_card(cx))
                            .child(self.render_system_and_update_card(cx)),
                    ),
            )
    }
}
