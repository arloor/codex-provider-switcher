use crate::codex_config::{BUILTIN_OPENAI_ID, CodexConfigSnapshot, GROK_PROVIDER_ID};
use crate::version::SHORT_VERSION;
use anyhow::{Context, Result};
use tokio::sync::mpsc::UnboundedSender;
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

const MENU_PREFIX_PROVIDER: &str = "provider:";
const MENU_OPEN_SETTINGS: &str = "open_settings";
const MENU_RESTART_CODEX: &str = "restart_codex";
const MENU_OPEN_CONFIG: &str = "open_config";
const MENU_TOGGLE_AUTOSTART: &str = "toggle_autostart";
const MENU_CHECK_UPDATE: &str = "check_update";
const MENU_QUIT: &str = "quit";

#[derive(Debug, Clone)]
pub enum TrayAction {
    SwitchProvider(String),
    OpenSettings,
    RestartCodex,
    OpenConfig,
    ToggleAutostart,
    CheckUpdate,
    Quit,
}

#[derive(Debug, Clone)]
pub struct TrayViewState {
    pub snapshot: CodexConfigSnapshot,
    pub autostart: bool,
    pub available_update: Option<String>,
    pub busy_label: Option<String>,
}

pub struct TrayManager {
    tray_icon: TrayIcon,
}

impl TrayManager {
    pub fn new(initial: &TrayViewState, tx: UnboundedSender<TrayAction>) -> Result<Self> {
        MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |event: MenuEvent| {
            let id = event.id().as_ref();
            let action = if let Some(provider) = id.strip_prefix(MENU_PREFIX_PROVIDER) {
                Some(TrayAction::SwitchProvider(provider.to_string()))
            } else {
                match id {
                    MENU_OPEN_SETTINGS => Some(TrayAction::OpenSettings),
                    MENU_RESTART_CODEX => Some(TrayAction::RestartCodex),
                    MENU_OPEN_CONFIG => Some(TrayAction::OpenConfig),
                    MENU_TOGGLE_AUTOSTART => Some(TrayAction::ToggleAutostart),
                    MENU_CHECK_UPDATE => Some(TrayAction::CheckUpdate),
                    MENU_QUIT => Some(TrayAction::Quit),
                    _ => None,
                }
            };
            if let Some(action) = action {
                let _ = tx.send(action);
            }
        })));

        let menu = build_menu(initial)?;
        let icon = build_provider_icon(&initial.snapshot.active_provider)?;
        let tooltip = build_tooltip(initial);

        let tray_icon = TrayIconBuilder::new()
            .with_id("codex-provider-switcher")
            .with_menu(Box::new(menu))
            .with_icon(icon)
            .with_tooltip(&tooltip)
            .build()
            .context("创建系统托盘图标失败")?;

        Ok(Self { tray_icon })
    }

    pub fn refresh(&self, state: &TrayViewState) -> Result<()> {
        let menu = build_menu(state)?;
        let icon = build_provider_icon(&state.snapshot.active_provider)?;
        let tooltip = build_tooltip(state);

        self.tray_icon.set_menu(Some(Box::new(menu)));
        let _ = self.tray_icon.set_icon(Some(icon));
        let _ = self.tray_icon.set_tooltip(Some(&tooltip));
        Ok(())
    }
}

fn build_tooltip(state: &TrayViewState) -> String {
    let model = state
        .snapshot
        .active_model
        .as_deref()
        .unwrap_or("未设置");
    let effort = state
        .snapshot
        .active_reasoning_effort
        .as_deref()
        .unwrap_or("-");
    let mut tip = format!(
        "Codex Provider Switcher\n当前: {}\n模型: {} ({})",
        state.snapshot.active_display_name(),
        model,
        effort
    );
    if let Some(busy) = &state.busy_label {
        tip.push_str(&format!("\n状态: {busy}"));
    } else if let Some(ver) = &state.available_update {
        tip.push_str(&format!("\n发现新版本: v{ver}"));
    }
    tip
}

fn build_menu(state: &TrayViewState) -> Result<Menu> {
    let menu = Menu::new();

    let model = state
        .snapshot
        .active_model
        .as_deref()
        .unwrap_or("未设置");
    let effort = state
        .snapshot
        .active_reasoning_effort
        .as_deref()
        .unwrap_or("-");

    let header_text = if let Some(busy) = &state.busy_label {
        format!("正在执行: {busy}")
    } else {
        format!(
            "当前: {}  ({} / {})",
            state.snapshot.active_display_name(),
            model,
            effort
        )
    };
    let header = MenuItem::with_id("status_header", header_text, false, None);
    menu.append(&header)?;
    menu.append(&PredefinedMenuItem::separator())?;

    for provider in &state.snapshot.providers {
        let checked = provider.id == state.snapshot.active_provider;
        let label = if provider.is_builtin_default {
            provider.display_name.clone()
        } else {
            format!("{} ({})", provider.display_name, provider.id)
        };
        let item = CheckMenuItem::with_id(
            format!("{MENU_PREFIX_PROVIDER}{}", provider.id),
            label,
            state.busy_label.is_none() && !checked,
            checked,
            None,
        );
        menu.append(&item)?;
    }

    menu.append(&PredefinedMenuItem::separator())?;

    let open_settings = MenuItem::with_id(MENU_OPEN_SETTINGS, "配置 Grok 与偏好...", true, None);
    let restart_codex = MenuItem::with_id(
        MENU_RESTART_CODEX,
        "立即重启 Codex",
        state.busy_label.is_none(),
        None,
    );
    let open_config = MenuItem::with_id(MENU_OPEN_CONFIG, "打开 config.toml", true, None);
    let autostart = CheckMenuItem::with_id(
        MENU_TOGGLE_AUTOSTART,
        "开机自启",
        true,
        state.autostart,
        None,
    );

    menu.append(&open_settings)?;
    menu.append(&restart_codex)?;
    menu.append(&open_config)?;
    menu.append(&autostart)?;
    menu.append(&PredefinedMenuItem::separator())?;

    let update_label = match &state.available_update {
        Some(ver) => format!("发现新版本 v{ver}（点击更新）"),
        None => format!("检查更新 (v{SHORT_VERSION})"),
    };
    let check_update = MenuItem::with_id(MENU_CHECK_UPDATE, update_label, true, None);
    let quit = MenuItem::with_id(MENU_QUIT, "退出", true, None);
    menu.append(&check_update)?;
    menu.append(&quit)?;

    Ok(menu)
}

/// Resolve tray badge color by active provider:
/// - OpenAI default: Emerald Green (#10B981)
/// - Grok: Vivid Violet (#8B5CF6)
/// - Other custom provider: Cool Blue (#3B82F6)
pub fn provider_badge_rgb(provider_id: &str) -> (u8, u8, u8) {
    match provider_id {
        BUILTIN_OPENAI_ID => (0x10, 0xB9, 0x81),
        GROK_PROVIDER_ID => (0x8B, 0x5C, 0xF6),
        _ => (0x3B, 0x82, 0xF6),
    }
}

fn build_provider_icon(provider_id: &str) -> Result<Icon> {
    const SIZE: u32 = 32;
    let (r, g, b) = provider_badge_rgb(provider_id);
    let mut rgba = vec![0u8; (SIZE * SIZE * 4) as usize];

    let cx = 15.5f32;
    let cy = 15.5f32;
    let is_grok = provider_id == GROK_PROVIDER_ID;

    for y in 0..SIZE {
        for x in 0..SIZE {
            let dx = x as f32 - cx;
            let dy = y as f32 - cy;
            let dist = (dx * dx + dy * dy).sqrt();
            let idx = ((y * SIZE + x) * 4) as usize;

            if dist <= 14.5 {
                let alpha = if dist > 13.3 {
                    ((14.5 - dist) / 1.2).clamp(0.0, 1.0)
                } else {
                    1.0
                };

                let in_glyph = if is_grok {
                    is_g_glyph(x as f32, y as f32)
                } else {
                    is_swap_glyph(x as f32, y as f32)
                };

                let (pr, pg, pb) = if in_glyph {
                    (255u8, 255u8, 255u8)
                } else {
                    (r, g, b)
                };
                rgba[idx] = pr;
                rgba[idx + 1] = pg;
                rgba[idx + 2] = pb;
                rgba[idx + 3] = (alpha * 255.0) as u8;
            }
        }
    }

    Icon::from_rgba(rgba, SIZE, SIZE).context("生成托盘图标像素失败")
}

fn seg_dist(px: f32, py: f32, x1: f32, y1: f32, x2: f32, y2: f32) -> f32 {
    let dx = x2 - x1;
    let dy = y2 - y1;
    let l2 = dx * dx + dy * dy;
    let u = (((px - x1) * dx + (py - y1) * dy) / l2).clamp(0.0, 1.0);
    let nx = x1 + u * dx;
    let ny = y1 + u * dy;
    ((px - nx).powi(2) + (py - ny).powi(2)).sqrt()
}

fn is_swap_glyph(x: f32, y: f32) -> bool {
    let d = seg_dist(x, y, 9.0, 12.0, 22.0, 12.0)
        .min(seg_dist(x, y, 22.0, 12.0, 18.0, 8.5))
        .min(seg_dist(x, y, 23.0, 20.0, 10.0, 20.0))
        .min(seg_dist(x, y, 10.0, 20.0, 14.0, 23.5));
    d <= 1.55
}

fn is_g_glyph(x: f32, y: f32) -> bool {
    let dx = x - 15.5;
    let dy = y - 15.5;
    let r = (dx * dx + dy * dy).sqrt();
    let ring = (5.0..=8.2).contains(&r) && !(dx > 1.5 && dy < -1.0 && dy > -5.5);
    let crossbar = (15.0..=22.5).contains(&x) && (14.5..=17.2).contains(&y);
    let right_stem = (20.2..=22.8).contains(&x) && (15.0..=21.2).contains(&y);
    ring || crossbar || right_stem
}
