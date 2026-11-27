use anyhow::{Context, Result};
use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};
use std::ffi::OsStr;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio::sync::mpsc::UnboundedSender;

pub struct ConfigWatcher {
    _watcher: RecommendedWatcher,
}

/// Watch `~/.codex` (non-recursively) for changes or atomic renames of `config.toml`.
/// Debounces bursts into a single notification so callers can reload and sync cleanly.
pub fn start_config_watcher(
    config_path: &Path,
    rt_handle: tokio::runtime::Handle,
    notify_tx: UnboundedSender<()>,
) -> Result<ConfigWatcher> {
    let watch_dir = config_path
        .parent()
        .context("无法定位 config.toml 所在目录")?
        .to_path_buf();
    let target_name = config_path
        .file_name()
        .map(OsStr::to_os_string)
        .context("无法解析 config.toml 文件名")?;

    let pending = Arc::new(AtomicBool::new(false));
    let pending_cb = Arc::clone(&pending);

    let mut watcher = notify::recommended_watcher(move |res: notify::Result<Event>| {
        let Ok(event) = res else {
            return;
        };
        let touches_config = event.paths.iter().any(|p| {
            let Some(name) = p.file_name() else {
                return false;
            };
            #[cfg(windows)]
            {
                name.to_string_lossy()
                    .eq_ignore_ascii_case(&target_name.to_string_lossy())
            }
            #[cfg(not(windows))]
            {
                name == target_name.as_os_str()
            }
        });
        if !touches_config {
            return;
        }
        // Coalesce bursty writes/renames into one callback after 200ms
        if pending_cb
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
        {
            let flag = Arc::clone(&pending_cb);
            let tx = notify_tx.clone();
            rt_handle.spawn(async move {
                tokio::time::sleep(Duration::from_millis(200)).await;
                flag.store(false, Ordering::SeqCst);
                let _ = tx.send(());
            });
        }
    })
    .context("初始化 config.toml 文件监听器失败")?;

    if watch_dir.exists() {
        watcher
            .watch(&watch_dir, RecursiveMode::NonRecursive)
            .with_context(|| format!("监听目录失败: {}", watch_dir.display()))?;
    }

    Ok(ConfigWatcher { _watcher: watcher })
}
