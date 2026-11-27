#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod codex_config;
mod grok_catalog;
mod settings;
mod system;
mod ui;
mod version;

use crate::codex_config::{CodexConfigSnapshot, GROK_PROVIDER_ID};
use crate::grok_catalog::GrokCatalog;
use crate::settings::AppSettings;
use crate::system::tray::{TrayAction, TrayManager, TrayViewState};
use crate::system::updater::{self, UpdateCheckResult, UpdateState};
use crate::ui::settings_window::{NoticeBanner, SettingsView, UiCommand};
use gpui_kit::component::{Theme, ThemeMode, TitleBar};
use gpui_kit::*;
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::OnceLock;
use tokio::sync::mpsc::{self, UnboundedSender};

static TOKIO_RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();

fn tokio_rt() -> &'static tokio::runtime::Runtime {
    TOKIO_RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("failed to build tokio runtime")
    })
}

enum AppEvent {
    Tray(TrayAction),
    Ui(UiCommand),
    ExternalConfigChanged,
    GrokCatalogFetched {
        seq: u64,
        switch_after: bool,
        silent: bool,
        result: Result<GrokCatalog, String>,
    },
    CodexRestartFinished(Result<String, String>),
    UpdateChecked {
        silent: bool,
        result: Result<UpdateCheckResult, String>,
    },
    UpdateDownloaded {
        version: String,
        result: Result<PathBuf, String>,
    },
}

struct AppController {
    config_path: PathBuf,
    grok_catalog_path: PathBuf,
    snapshot: CodexConfigSnapshot,
    settings: AppSettings,
    grok_catalog: GrokCatalog,
    catalog_loading: bool,
    catalog_fetch_seq: u64,
    catalog_error: Option<String>,
    tray: TrayManager,
    _config_watcher: Option<system::config_watcher::ConfigWatcher>,
    busy_label: Option<String>,
    last_notice: Option<NoticeBanner>,
    available_update: Option<String>,
    update_state: UpdateState,
    window: Option<(AnyWindowHandle, Entity<SettingsView>)>,
    event_tx: UnboundedSender<AppEvent>,
}

impl AppController {
    fn refresh_tray(&self) {
        let state = TrayViewState {
            snapshot: self.snapshot.clone(),
            autostart: self.settings.autostart,
            available_update: self.available_update.clone(),
            busy_label: self.busy_label.clone(),
        };
        if let Err(err) = self.tray.refresh(&state) {
            tracing::error!("刷新托盘菜单失败: {err:#}");
        }
    }

    fn sync_window(&mut self, force_reset_inputs: bool, cx: &mut App) {
        let Some((handle, entity)) = self.window.clone() else {
            return;
        };
        let env_val = system::env_store::get_user_env(&self.settings.grok_env_key);
        let snapshot = self.snapshot.clone();
        let settings = self.settings.clone();
        let busy = self.busy_label.clone();
        let notice = self.last_notice.clone();

        let updated = handle.update(cx, |_, window, cx| {
            entity.update(cx, |view, cx| {
                view.sync_state(
                    snapshot,
                    settings,
                    env_val,
                    busy,
                    notice,
                    force_reset_inputs,
                    window,
                    cx,
                );
            });
        });
        if updated.is_err() {
            self.window = None;
        }
    }

    fn sync_window_catalog(&mut self, cx: &mut App) {
        let Some((handle, entity)) = self.window.clone() else {
            return;
        };
        let catalog = self.grok_catalog.clone();
        let loading = self.catalog_loading;
        let err = self.catalog_error.clone();
        if handle
            .update(cx, |_, window, cx| {
                entity.update(cx, |view, cx| {
                    view.sync_catalog(catalog, loading, err, window, cx);
                });
            })
            .is_err()
        {
            self.window = None;
        }
    }

    fn sync_window_busy(&mut self, cx: &mut App) {
        let Some((handle, entity)) = self.window.clone() else {
            return;
        };
        let busy = self.busy_label.clone();
        if handle
            .update(cx, |_, _, cx| {
                entity.update(cx, |view, cx| view.set_busy(busy, cx));
            })
            .is_err()
        {
            self.window = None;
        }
    }

    fn sync_window_notice(&mut self, cx: &mut App) {
        let Some((handle, entity)) = self.window.clone() else {
            return;
        };
        let notice = self.last_notice.clone();
        if handle
            .update(cx, |_, _, cx| {
                entity.update(cx, |view, cx| view.set_notice(notice, cx));
            })
            .is_err()
        {
            self.window = None;
        }
    }

    fn sync_window_update_state(&mut self, state: UpdateState, cx: &mut App) {
        self.update_state = state.clone();

        let Some((handle, entity)) = self.window.clone() else {
            return;
        };
        if handle
            .update(cx, |_, _, cx| {
                entity.update(cx, |view, cx| view.set_update_state(state, cx));
            })
            .is_err()
        {
            self.window = None;
        }
    }

    fn trigger_catalog_fetch(
        &mut self,
        base_url: String,
        api_key: Option<String>,
        switch_after: bool,
        silent: bool,
        cx: &mut App,
    ) {
        self.catalog_fetch_seq = self.catalog_fetch_seq.wrapping_add(1);
        let seq = self.catalog_fetch_seq;
        self.catalog_loading = true;
        if !silent {
            self.catalog_error = None;
        }
        self.sync_window_catalog(cx);

        let tx = self.event_tx.clone();
        tokio_rt().spawn(async move {
            let res = grok_catalog::fetch_grok_catalog(&base_url, api_key.as_deref())
                .await
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(AppEvent::GrokCatalogFetched {
                seq,
                switch_after,
                silent,
                result: res,
            });
        });
    }

    fn open_or_focus_settings(&mut self, cx: &mut App) {
        if let Ok(snap) = codex_config::load_snapshot(&self.config_path) {
            self.snapshot = snap;
            if codex_config::sync_settings_from_snapshot(&self.snapshot, &mut self.settings) {
                let _ = settings::save_settings(&self.settings);
            }
            self.refresh_tray();
        }

        // Refresh Grok catalog in background whenever settings window is opened
        if !self.catalog_loading && !self.settings.grok_base_url.trim().is_empty() {
            let base_url = self.settings.grok_base_url.clone();
            let api_key = system::env_store::get_user_env(&self.settings.grok_env_key);
            self.trigger_catalog_fetch(base_url, api_key, false, true, cx);
        }

        if let Some((handle, _)) = self.window.clone() {
            let focused = handle.update(cx, |_, window, cx| {
                cx.activate(true);
                window.activate_window();
            });
            if focused.is_ok() {
                self.sync_window(false, cx);
                self.sync_window_catalog(cx);
                return;
            }
            self.window = None;
        }

        let bounds = Bounds::centered(None, size(px(600.), px(720.)), cx);
        let mut titlebar = TitleBar::title_bar_options();
        titlebar.title = Some("Codex Provider Switcher".into());
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(titlebar),
            window_min_size: Some(size(px(520.), px(560.))),
            show: true,
            focus: true,
            ..TitleBar::window_options()
        };

        let snapshot = self.snapshot.clone();
        let settings = self.settings.clone();
        let env_val = system::env_store::get_user_env(&self.settings.grok_env_key);
        let catalog = self.grok_catalog.clone();
        let catalog_loading = self.catalog_loading;
        let catalog_error = self.catalog_error.clone();
        let update_state = self.update_state.clone();
        let notice = self.last_notice.clone();

        let (ui_tx, mut ui_rx) = mpsc::unbounded_channel::<UiCommand>();
        let forward_tx = self.event_tx.clone();
        tokio_rt().spawn(async move {
            while let Some(cmd) = ui_rx.recv().await {
                if forward_tx.send(AppEvent::Ui(cmd)).is_err() {
                    break;
                }
            }
        });

        let dark_mode = self.settings.dark_mode;
        match gpui_kit::open_window(options, cx, move |window, cx| {
            Theme::change(
                if dark_mode {
                    ThemeMode::Dark
                } else {
                    ThemeMode::Light
                },
                Some(window),
                cx,
            );
            cx.new(|cx| {
                SettingsView::new(
                    snapshot,
                    settings,
                    env_val,
                    catalog,
                    catalog_loading,
                    catalog_error,
                    update_state,
                    notice,
                    ui_tx,
                    window,
                    cx,
                )
            })
        }) {
            Ok((handle, entity)) => {
                self.window = Some((handle, entity));
                cx.activate(true);
                let _ = handle.update(cx, |_, window, _| {
                    window.activate_window();
                });
            }
            Err(err) => {
                tracing::error!("打开配置窗口失败: {err:#}");
            }
        }
    }

    fn trigger_codex_restart(&mut self, reason: String, cx: &mut App) {
        self.busy_label = Some(reason);
        self.refresh_tray();
        self.sync_window_busy(cx);

        let tx = self.event_tx.clone();
        tokio_rt().spawn(async move {
            let res = tokio::task::spawn_blocking(system::codex_process::restart_codex)
                .await
                .map_err(|e| format!("后台任务异常: {e}"))
                .and_then(|r| r.map_err(|e| format!("{e:#}")));
            let _ = tx.send(AppEvent::CodexRestartFinished(res));
        });
    }

    fn trigger_update_check(&mut self, silent: bool, cx: &mut App) {
        if !silent {
            self.sync_window_update_state(UpdateState::Checking, cx);
        }
        let tx = self.event_tx.clone();
        tokio_rt().spawn(async move {
            let res = updater::check_for_updates()
                .await
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(AppEvent::UpdateChecked {
                silent,
                result: res,
            });
        });
    }

    fn reconcile_settings_with_catalog(&mut self) {
        if self.grok_catalog.models.is_empty() {
            return;
        }
        if self.grok_catalog.find_model(&self.settings.grok_model).is_none() {
            if let Some(first) = self.grok_catalog.default_model() {
                if self.settings.grok_model.trim().is_empty() {
                    self.settings.grok_model = first.slug.clone();
                }
            }
        }
        if let Some(spec) = self.grok_catalog.find_model(&self.settings.grok_model) {
            if !spec.supported_reasoning_levels.is_empty()
                && !spec.supports_effort(&self.settings.grok_reasoning_effort)
            {
                if let Some(pref) = spec.preferred_effort() {
                    self.settings.grok_reasoning_effort = pref.to_string();
                }
            }
        }
    }

    fn finish_switch_provider(
        &mut self,
        target_provider: &str,
        catalog_synced: bool,
        cx: &mut App,
    ) {
        let catalog_arg = if target_provider == GROK_PROVIDER_ID && self.grok_catalog_path.is_file()
        {
            Some(self.grok_catalog_path.as_path())
        } else {
            None
        };

        match codex_config::switch_provider(
            &self.config_path,
            target_provider,
            &mut self.settings,
            catalog_arg,
        ) {
            Ok(snap) => {
                self.snapshot = snap;
                let _ = settings::save_settings(&self.settings);
                let active_name = self.snapshot.active_display_name();
                let notice_msg = if target_provider == GROK_PROVIDER_ID {
                    if catalog_synced && catalog_arg.is_some() {
                        format!("已切换至 {active_name}（已同步 Grok 模型目录并清理缓存）")
                    } else if !catalog_synced && catalog_arg.is_some() {
                        format!(
                            "已切换至 {active_name}（同步最新模型目录失败，已使用本地缓存并清理模型缓存）"
                        )
                    } else if !catalog_synced && !self.settings.grok_base_url.trim().is_empty() {
                        format!("已切换至 {active_name}（同步模型目录失败，已清理缓存）")
                    } else {
                        format!("已切换至 {active_name}（已清理模型缓存）")
                    }
                } else {
                    format!("已切换至 {active_name}（已清理模型缓存）")
                };
                self.last_notice = Some(NoticeBanner {
                    is_error: false,
                    message: notice_msg,
                });

                if self.settings.restart_codex_on_switch {
                    self.refresh_tray();
                    self.sync_window(false, cx);
                    self.trigger_codex_restart(
                        format!("切换到 {active_name} 并重启 Codex"),
                        cx,
                    );
                } else {
                    self.busy_label = None;
                    self.refresh_tray();
                    self.sync_window(false, cx);
                }
            }
            Err(err) => {
                tracing::error!("切换 Provider 失败: {err:#}");
                self.busy_label = None;
                self.last_notice = Some(NoticeBanner {
                    is_error: true,
                    message: format!("切换 Provider 失败: {err:#}"),
                });
                self.refresh_tray();
                self.sync_window_busy(cx);
                self.sync_window_notice(cx);
            }
        }
    }

    fn switch_provider(&mut self, target_provider: &str, cx: &mut App) {
        if target_provider == GROK_PROVIDER_ID {
            let api_key = system::env_store::get_user_env(&self.settings.grok_env_key);
            if api_key.is_none() {
                self.last_notice = Some(NoticeBanner {
                    is_error: true,
                    message: format!(
                        "尚未设置环境变量 {}，请先在下方配置 Grok API Key 后保存",
                        self.settings.grok_env_key
                    ),
                });
                self.open_or_focus_settings(cx);
                self.sync_window_notice(cx);
                return;
            }

            // Always sync the latest Grok catalog before switching so Codex gets fresh `model_catalog_json`
            if !self.settings.grok_base_url.trim().is_empty() {
                self.busy_label = Some("正在同步 Grok 模型目录".to_string());
                self.refresh_tray();
                self.sync_window_busy(cx);
                let base_url = self.settings.grok_base_url.clone();
                self.trigger_catalog_fetch(base_url, api_key, true, false, cx);
                return;
            }
        }

        self.finish_switch_provider(target_provider, false, cx);
    }

    fn handle_external_config_change(&mut self, cx: &mut App) {
        let Ok(fresh) = codex_config::load_snapshot(&self.config_path) else {
            return;
        };
        if fresh == self.snapshot {
            return;
        }
        let prev_base_url = self.settings.grok_base_url.clone();
        self.snapshot = fresh;
        let settings_changed =
            codex_config::sync_settings_from_snapshot(&self.snapshot, &mut self.settings);
        if settings_changed {
            let _ = settings::save_settings(&self.settings);
        }

        let model = self
            .snapshot
            .active_model
            .as_deref()
            .unwrap_or("未设置");
        let effort = self
            .snapshot
            .active_reasoning_effort
            .as_deref()
            .unwrap_or("-");
        tracing::info!(
            "Detected external config.toml change: provider={}, model={}, effort={}",
            self.snapshot.active_provider,
            model,
            effort
        );

        self.last_notice = Some(NoticeBanner {
            is_error: false,
            message: format!(
                "已从 Codex 同步配置变更：{} ({model} / {effort})",
                self.snapshot.active_display_name()
            ),
        });
        self.refresh_tray();
        self.sync_window(false, cx);

        if self.settings.grok_base_url != prev_base_url
            && !self.settings.grok_base_url.trim().is_empty()
        {
            let url = self.settings.grok_base_url.clone();
            let key = system::env_store::get_user_env(&self.settings.grok_env_key);
            self.trigger_catalog_fetch(url, key, false, true, cx);
        }
    }

    fn handle_event(&mut self, event: AppEvent, cx: &mut App) {
        match event {
            AppEvent::ExternalConfigChanged => self.handle_external_config_change(cx),
            AppEvent::Tray(action) => match action {
                TrayAction::SwitchProvider(pid) => self.switch_provider(&pid, cx),
                TrayAction::OpenSettings => self.open_or_focus_settings(cx),
                TrayAction::RestartCodex => {
                    self.trigger_codex_restart("正在重启 Codex".to_string(), cx);
                }
                TrayAction::OpenConfig => {
                    if let Err(err) = system::codex_process::open_path_in_os(&self.config_path) {
                        tracing::error!("打开 config.toml 失败: {err:#}");
                    }
                }
                TrayAction::ToggleAutostart => {
                    let next = !self.settings.autostart;
                    self.apply_autostart(next, cx);
                }
                TrayAction::CheckUpdate => {
                    self.open_or_focus_settings(cx);
                    self.trigger_update_check(false, cx);
                }
                TrayAction::Quit => {
                    cx.quit();
                }
            },
            AppEvent::Ui(cmd) => match cmd {
                UiCommand::SwitchProvider(pid) => self.switch_provider(&pid, cx),
                UiCommand::RefreshGrokCatalog { base_url, api_key } => {
                    let key = (!api_key.trim().is_empty()).then_some(api_key);
                    self.trigger_catalog_fetch(base_url, key, false, false, cx);
                }
                UiCommand::SaveGrokConfig {
                    env_key,
                    env_value,
                    base_url,
                    grok_model,
                    grok_reasoning_effort,
                    switch_to_grok,
                } => {
                    if env_key.is_empty() {
                        self.last_notice = Some(NoticeBanner {
                            is_error: true,
                            message: "Grok 环境变量名称不能为空".to_string(),
                        });
                        self.sync_window_notice(cx);
                        return;
                    }
                    if grok_model.is_empty() {
                        self.last_notice = Some(NoticeBanner {
                            is_error: true,
                            message: "默认 Grok 模型不能为空".to_string(),
                        });
                        self.sync_window_notice(cx);
                        return;
                    }

                    if let Err(err) = system::env_store::set_user_env(&env_key, &env_value) {
                        self.last_notice = Some(NoticeBanner {
                            is_error: true,
                            message: format!("保存系统环境变量失败: {err:#}"),
                        });
                        self.sync_window_notice(cx);
                        return;
                    }

                    self.settings.grok_env_key = env_key;
                    if !base_url.is_empty() {
                        self.settings.grok_base_url = base_url;
                    }
                    self.settings.grok_model = grok_model;
                    self.settings.grok_reasoning_effort = grok_reasoning_effort;

                    if let Err(err) = settings::save_settings(&self.settings) {
                        self.last_notice = Some(NoticeBanner {
                            is_error: true,
                            message: format!("保存应用配置失败: {err:#}"),
                        });
                        self.sync_window_notice(cx);
                        return;
                    }

                    let cat_opt = self
                        .grok_catalog_path
                        .is_file()
                        .then_some(self.grok_catalog_path.as_path());
                    match codex_config::update_grok_config(
                        &self.config_path,
                        &self.settings,
                        cat_opt,
                        true,
                    ) {
                        Ok((snap, was_grok_active)) => {
                            self.snapshot = snap;
                            self.refresh_tray();
                            if switch_to_grok {
                                self.switch_provider(GROK_PROVIDER_ID, cx);
                            } else {
                                self.last_notice = Some(NoticeBanner {
                                    is_error: false,
                                    message: if was_grok_active {
                                        "已保存 Grok 配置与环境变量，并同步更新 config.toml"
                                            .to_string()
                                    } else {
                                        "已保存 Grok 配置与系统环境变量".to_string()
                                    },
                                });
                                self.sync_window(true, cx);
                                // Refresh catalog with potentially updated URL / API Key
                                if !self.settings.grok_base_url.trim().is_empty() {
                                    let url = self.settings.grok_base_url.clone();
                                    let key =
                                        system::env_store::get_user_env(&self.settings.grok_env_key);
                                    self.trigger_catalog_fetch(url, key, false, true, cx);
                                }

                                if was_grok_active && self.settings.restart_codex_on_switch {
                                    self.trigger_codex_restart(
                                        "应用新 Grok 配置并重启 Codex".to_string(),
                                        cx,
                                    );
                                }
                            }
                        }
                        Err(err) => {
                            self.last_notice = Some(NoticeBanner {
                                is_error: true,
                                message: format!("更新 config.toml 失败: {err:#}"),
                            });
                            self.sync_window_notice(cx);
                        }
                    }
                }
                UiCommand::SetAutostart(enable) => self.apply_autostart(enable, cx),
                UiCommand::SetRestartOnSwitch(enable) => {
                    self.settings.restart_codex_on_switch = enable;
                    let _ = settings::save_settings(&self.settings);
                    self.sync_window(false, cx);
                }
                UiCommand::SetDarkMode(dark) => {
                    self.settings.dark_mode = dark;
                    let _ = settings::save_settings(&self.settings);
                    let mode = if dark {
                        ThemeMode::Dark
                    } else {
                        ThemeMode::Light
                    };
                    if let Some((handle, _)) = self.window.clone() {
                        let _ = handle.update(cx, |_, window, cx| {
                            Theme::change(mode, Some(window), cx);
                        });
                    }
                    self.sync_window(false, cx);
                }
                UiCommand::RestartCodex => {
                    self.trigger_codex_restart("正在重启 Codex".to_string(), cx);
                }
                UiCommand::ReloadConfig => match codex_config::load_snapshot(&self.config_path) {
                    Ok(snap) => {
                        self.snapshot = snap;
                        codex_config::sync_settings_from_snapshot(
                            &self.snapshot,
                            &mut self.settings,
                        );
                        self.last_notice = Some(NoticeBanner {
                            is_error: false,
                            message: "已重新读取 ~/.codex/config.toml".to_string(),
                        });
                        self.refresh_tray();
                        self.sync_window(true, cx);
                        if !self.settings.grok_base_url.trim().is_empty() {
                            let url = self.settings.grok_base_url.clone();
                            let key = system::env_store::get_user_env(&self.settings.grok_env_key);
                            self.trigger_catalog_fetch(url, key, false, true, cx);
                        }
                    }
                    Err(err) => {
                        self.last_notice = Some(NoticeBanner {
                            is_error: true,
                            message: format!("重新读取配置失败: {err:#}"),
                        });
                        self.sync_window_notice(cx);
                    }
                },
                UiCommand::OpenConfigFile => {
                    if let Err(err) = system::codex_process::open_path_in_os(&self.config_path) {
                        self.last_notice = Some(NoticeBanner {
                            is_error: true,
                            message: format!("打开 config.toml 失败: {err:#}"),
                        });
                        self.sync_window_notice(cx);
                    }
                }
                UiCommand::CheckUpdate => self.trigger_update_check(false, cx),
                UiCommand::DownloadAndInstallUpdate => {
                    let (version, asset_name, asset_url, asset_size, asset_sha256) =
                        match &self.update_state {
                            UpdateState::Available {
                                version,
                                asset_name: Some(name),
                                asset_url: Some(url),
                                asset_size,
                                asset_sha256: Some(sha256),
                                ..
                            } => (
                                version.clone(),
                                name.clone(),
                                url.clone(),
                                *asset_size,
                                sha256.clone(),
                            ),
                            UpdateState::Available {
                                asset_sha256: None, ..
                            } => {
                                self.sync_window_update_state(
                                    UpdateState::Failed(
                                        "发布缺少 SHA-256 校验值，请打开 Release 页面手动下载"
                                            .to_string(),
                                    ),
                                    cx,
                                );
                                return;
                            }
                            _ => return,
                        };
                    self.sync_window_update_state(UpdateState::Downloading(version.clone()), cx);
                    let tx = self.event_tx.clone();
                    tokio_rt().spawn(async move {
                        let res = updater::download_and_verify(
                            &asset_name,
                            &asset_url,
                            asset_size,
                            &asset_sha256,
                        )
                        .await
                        .map_err(|e| format!("{e:#}"));
                        let _ = tx.send(AppEvent::UpdateDownloaded {
                            version,
                            result: res,
                        });
                    });
                }
                UiCommand::OpenReleasePage(url) => {
                    if let Err(err) = updater::open_url_in_browser(&url) {
                        self.last_notice = Some(NoticeBanner {
                            is_error: true,
                            message: format!("打开 Release 页面失败: {err:#}"),
                        });
                        self.sync_window_notice(cx);
                    }
                }
            },
            AppEvent::GrokCatalogFetched {
                seq,
                switch_after,
                silent,
                result,
            } => {
                if seq != self.catalog_fetch_seq {
                    tracing::debug!(
                        "忽略过期 Grok 模型目录响应 (seq={}, latest={})",
                        seq,
                        self.catalog_fetch_seq
                    );
                    return;
                }
                self.catalog_loading = false;
                match result {
                    Ok(catalog) => {
                        if let Err(err) =
                            grok_catalog::save_codex_catalog(&self.grok_catalog_path, &catalog)
                        {
                            tracing::warn!("写入 Grok 模型目录缓存失败: {err:#}");
                        }
                        let count = catalog.models.len();
                        self.grok_catalog = catalog;
                        self.catalog_error = None;
                        self.reconcile_settings_with_catalog();
                        let _ = settings::save_settings(&self.settings);

                        if !silent && !switch_after {
                            self.last_notice = Some(NoticeBanner {
                                is_error: false,
                                message: format!("已自动识别 Grok 模型目录（共 {count} 个模型）"),
                            });
                            self.sync_window_notice(cx);
                        }
                        self.sync_window_catalog(cx);

                        if switch_after {
                            self.finish_switch_provider(GROK_PROVIDER_ID, true, cx);
                        }
                    }
                    Err(err) => {
                        tracing::warn!("拉取 Grok 模型目录失败: {err}");
                        self.catalog_error = Some(err.clone());
                        self.sync_window_catalog(cx);
                        if switch_after {
                            // Still proceed with cached catalog file if available, or without model_catalog_json
                            self.finish_switch_provider(GROK_PROVIDER_ID, false, cx);
                        } else if !silent {
                            self.last_notice = Some(NoticeBanner {
                                is_error: true,
                                message: format!("刷新 Grok 模型目录失败: {err}"),
                            });
                            self.sync_window_notice(cx);
                        }
                    }
                }
            }
            AppEvent::CodexRestartFinished(res) => {
                self.busy_label = None;
                self.last_notice = Some(match res {
                    Ok(msg) => NoticeBanner {
                        is_error: false,
                        message: msg,
                    },
                    Err(err) => NoticeBanner {
                        is_error: true,
                        message: format!("重启 Codex 失败: {err}"),
                    },
                });
                self.refresh_tray();
                self.sync_window_busy(cx);
                self.sync_window_notice(cx);
            }
            AppEvent::UpdateChecked { silent, result } => match result {
                Ok(UpdateCheckResult::UpToDate { latest_version }) => {
                    self.available_update = None;
                    self.refresh_tray();
                    if !silent {
                        self.sync_window_update_state(UpdateState::UpToDate(latest_version), cx);
                    }
                }
                Ok(UpdateCheckResult::Available {
                    version,
                    release_url,
                    asset_name,
                    asset_url,
                    asset_size,
                    asset_sha256,
                }) => {
                    self.available_update = Some(version.clone());
                    self.refresh_tray();
                    self.sync_window_update_state(
                        UpdateState::Available {
                            version,
                            release_url,
                            asset_name,
                            asset_url,
                            asset_size,
                            asset_sha256,
                        },
                        cx,
                    );
                }
                Err(err) => {
                    tracing::warn!("检查更新失败: {err}");
                    if !silent {
                        self.sync_window_update_state(UpdateState::Failed(err), cx);
                    }
                }
            },
            AppEvent::UpdateDownloaded { version, result } => match result {
                Ok(installer_path) => match updater::launch_installer(&installer_path) {
                    Ok(()) => {
                        self.sync_window_update_state(
                            UpdateState::Ready {
                                version,
                                installer_path,
                            },
                            cx,
                        );
                    }
                    Err(err) => {
                        self.sync_window_update_state(
                            UpdateState::Failed(format!("启动安装包失败: {err:#}")),
                            cx,
                        );
                    }
                },
                Err(err) => {
                    self.sync_window_update_state(UpdateState::Failed(err), cx);
                }
            },
        }
    }

    fn apply_autostart(&mut self, enable: bool, cx: &mut App) {
        match system::autostart::set_autostart(enable) {
            Ok(()) => {
                self.settings.autostart = enable;
                let _ = settings::save_settings(&self.settings);
                self.last_notice = Some(NoticeBanner {
                    is_error: false,
                    message: if enable {
                        "已开启开机自启".to_string()
                    } else {
                        "已关闭开机自启".to_string()
                    },
                });
            }
            Err(err) => {
                self.last_notice = Some(NoticeBanner {
                    is_error: true,
                    message: format!("设置开机自启失败: {err:#}"),
                });
            }
        }
        self.refresh_tray();
        self.sync_window(false, cx);
    }
}

fn handle_cli_flags() -> bool {
    let mut args = std::env::args().skip(1);
    let Some(first) = args.next() else {
        return false;
    };
    match first.as_str() {
        "-V" => {
            println!("{}", version::SHORT_VERSION);
            true
        }
        "--version" => {
            println!("codex-provider-switcher {}", version::LONG_VERSION);
            true
        }
        "-h" | "--help" => {
            println!("codex-provider-switcher {}", version::SHORT_VERSION);
            println!("Usage: codex-provider-switcher [OPTIONS]");
            println!();
            println!("Options:");
            println!("  -V          Print short version");
            println!("  --version   Print detailed version and build metadata");
            println!("  -h, --help  Print help");
            true
        }
        _ => false,
    }
}

fn configure_cjk_font(cx: &mut App) {
    let installed = cx.text_system().all_font_names();
    let candidates: &[&str] = if cfg!(target_os = "macos") {
        &["PingFang SC", "Hiragino Sans GB", "Heiti SC"]
    } else {
        &[
            "Microsoft YaHei UI",
            "微软雅黑 UI",
            "Microsoft YaHei",
            "微软雅黑",
        ]
    };
    if let Some(family) = candidates
        .iter()
        .copied()
        .find(|family| installed.iter().any(|name| name == family))
    {
        Theme::update(cx, |theme| {
            for config in [&mut theme.light_theme, &mut theme.dark_theme] {
                std::rc::Rc::make_mut(config).font_family = Some(family.into());
            }
        });
    }
}

fn main() {
    if handle_cli_flags() {
        return;
    }

    let Some(_instance_guard) = system::single_instance::acquire_single_instance() else {
        return;
    };

    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    tracing::info!("Starting codex-provider-switcher {}", version::LONG_VERSION);
    updater::cleanup_stale_installers();

    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .with_quit_mode(QuitMode::Explicit)
        .run(move |cx| {
            gpui_kit::init(cx);
            configure_cjk_font(cx);

            #[cfg(target_os = "macos")]
            cx.set_activation_policy(ActivationPolicy::Accessory);

            let config_path = codex_config::default_config_path();
            let grok_catalog_path = grok_catalog::grok_catalog_file_path(&config_path);
            let snapshot = codex_config::load_snapshot(&config_path).unwrap_or_else(|err| {
                tracing::warn!("初始化读取 config.toml 失败: {err:#}");
                codex_config::parse_snapshot(&config_path, "").expect("empty config snapshot")
            });

            let mut app_settings = settings::load_settings();
            app_settings.autostart = system::autostart::is_autostart_enabled();
            codex_config::sync_settings_from_snapshot(&snapshot, &mut app_settings);
            let _ = settings::save_settings(&app_settings);

            let cached_catalog =
                grok_catalog::load_cached_catalog(&grok_catalog_path).unwrap_or_default();

            let (event_tx, mut event_rx) = mpsc::unbounded_channel::<AppEvent>();
            let (tray_tx, mut tray_rx) = mpsc::unbounded_channel::<TrayAction>();

            let forward_tray_tx = event_tx.clone();
            tokio_rt().spawn(async move {
                while let Some(action) = tray_rx.recv().await {
                    if forward_tray_tx.send(AppEvent::Tray(action)).is_err() {
                        break;
                    }
                }
            });

            let initial_tray_state = TrayViewState {
                snapshot: snapshot.clone(),
                autostart: app_settings.autostart,
                available_update: None,
                busy_label: None,
            };
            let tray = TrayManager::new(&initial_tray_state, tray_tx)
                .expect("failed to initialize system tray icon");

            let startup_base_url = app_settings.grok_base_url.clone();
            let startup_api_key = system::env_store::get_user_env(&app_settings.grok_env_key);

            // Start real-time file watcher on ~/.codex/config.toml for bidirectional sync with Codex
            let (watch_tx, mut watch_rx) = mpsc::unbounded_channel::<()>();
            let forward_watch_tx = event_tx.clone();
            tokio_rt().spawn(async move {
                while watch_rx.recv().await.is_some() {
                    if forward_watch_tx.send(AppEvent::ExternalConfigChanged).is_err() {
                        break;
                    }
                }
            });
            let config_watcher = match system::config_watcher::start_config_watcher(
                &config_path,
                tokio_rt().handle().clone(),
                watch_tx,
            ) {
                Ok(w) => Some(w),
                Err(err) => {
                    tracing::warn!("启动 config.toml 监听器失败: {err:#}");
                    None
                }
            };

            let controller = Rc::new(RefCell::new(AppController {
                config_path,
                grok_catalog_path,
                snapshot,
                settings: app_settings,
                grok_catalog: cached_catalog,
                catalog_loading: false,
                catalog_fetch_seq: 0,
                catalog_error: None,
                tray,
                _config_watcher: config_watcher,
                busy_label: None,
                last_notice: None,
                available_update: None,
                update_state: UpdateState::Idle,
                window: None,
                event_tx: event_tx.clone(),
            }));

            // Proactively discover Grok model catalog only when base_url is explicitly configured
            if !startup_base_url.trim().is_empty() {
                controller.borrow_mut().trigger_catalog_fetch(
                    startup_base_url,
                    startup_api_key,
                    false,
                    true,
                    cx,
                );
            }

            // Silent background update check shortly after launch
            let startup_tx = event_tx.clone();
            tokio_rt().spawn(async move {
                tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                let res = updater::check_for_updates()
                    .await
                    .map_err(|e| format!("{e:#}"));
                let _ = startup_tx.send(AppEvent::UpdateChecked {
                    silent: true,
                    result: res,
                });
            });

            let controller_loop = Rc::clone(&controller);
            cx.spawn(async move |cx| {
                while let Some(event) = event_rx.recv().await {
                    let _ = cx.update(|cx| {
                        controller_loop.borrow_mut().handle_event(event, cx);
                    });
                }
            })
            .detach();
        });
}
