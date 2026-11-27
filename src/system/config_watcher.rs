use anyhow::{Context, Result};
use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};
use std::ffi::OsStr;
use std::path::Path;
use std::time::Duration;
use tokio::sync::mpsc::{self, UnboundedSender};

pub struct ConfigWatcher {
    _watcher: RecommendedWatcher,
}

/// Watch `~/.codex` (non-recursively) for changes or atomic renames of `config.toml`.
/// Uses trailing-edge debouncing so a notification is emitted only after 200ms of quiet
/// following the last event in a burst.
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

    let (raw_tx, mut raw_rx) = mpsc::unbounded_channel::<()>();

    rt_handle.spawn(async move {
        while raw_rx.recv().await.is_some() {
            loop {
                tokio::select! {
                    next = raw_rx.recv() => {
                        if next.is_none() {
                            return;
                        }
                    }
                    _ = tokio::time::sleep(Duration::from_millis(200)) => {
                        break;
                    }
                }
            }
            if notify_tx.send(()).is_err() {
                break;
            }
        }
    });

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
        let _ = raw_tx.send(());
    })
    .context("初始化 config.toml 文件监听器失败")?;

    if watch_dir.exists() {
        watcher
            .watch(&watch_dir, RecursiveMode::NonRecursive)
            .with_context(|| format!("监听目录失败: {}", watch_dir.display()))?;
    }

    Ok(ConfigWatcher { _watcher: watcher })
}
