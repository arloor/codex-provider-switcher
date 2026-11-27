use anyhow::Result;

pub fn is_autostart_enabled() -> bool {
    platform::is_autostart_enabled()
}

pub fn set_autostart(enable: bool) -> Result<()> {
    platform::set_autostart(enable)
}

#[cfg(windows)]
mod platform {
    use anyhow::{Context, Result};
    use winreg::RegKey;
    use winreg::enums::{HKEY_CURRENT_USER, KEY_READ, KEY_WRITE};

    const RUN_KEY_PATH: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    const APP_REG_NAME: &str = "CodexProviderSwitcher";

    pub fn is_autostart_enabled() -> bool {
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let Ok(key) = hkcu.open_subkey_with_flags(RUN_KEY_PATH, KEY_READ) else {
            return false;
        };
        key.get_value::<String, _>(APP_REG_NAME)
            .map(|v| !v.trim().is_empty())
            .unwrap_or(false)
    }

    pub fn set_autostart(enable: bool) -> Result<()> {
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let key = hkcu
            .open_subkey_with_flags(RUN_KEY_PATH, KEY_WRITE)
            .context("打开 Windows 开机自启注册表失败")?;

        if enable {
            let exe = std::env::current_exe().context("获取程序路径失败")?;
            let cmd = format!("\"{}\"", exe.to_string_lossy());
            key.set_value(APP_REG_NAME, &cmd)
                .context("写入 Windows 开机自启注册表失败")?;
        } else {
            let _ = key.delete_value(APP_REG_NAME);
        }
        Ok(())
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use anyhow::{Context, Result};
    use std::fs;
    use std::path::PathBuf;
    use std::process::Command;

    const AGENT_LABEL: &str = "com.arloor.codex-provider-switcher";

    fn plist_path() -> PathBuf {
        dirs::home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("Library")
            .join("LaunchAgents")
            .join(format!("{AGENT_LABEL}.plist"))
    }

    pub fn is_autostart_enabled() -> bool {
        plist_path().exists()
    }

    pub fn set_autostart(enable: bool) -> Result<()> {
        let path = plist_path();
        if enable {
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)?;
            }
            let exe = std::env::current_exe().context("获取程序路径失败")?;
            let exe_str = exe
                .to_string_lossy()
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;");
            let plist = format!(
                r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>{AGENT_LABEL}</string>
  <key>ProgramArguments</key>
  <array>
    <string>{exe_str}</string>
  </array>
  <key>RunAtLoad</key>
  <true/>
  <key>KeepAlive</key>
  <false/>
  <key>ProcessType</key>
  <string>Interactive</string>
</dict>
</plist>
"#
            );
            fs::write(&path, plist)
                .with_context(|| format!("写入 macOS LaunchAgent 失败: {}", path.display()))?;
        } else if path.exists() {
            let _ = Command::new("launchctl")
                .args(["unload", "-w", &path.to_string_lossy()])
                .status();
            let _ = fs::remove_file(&path);
        }
        Ok(())
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
mod platform {
    use anyhow::Result;

    pub fn is_autostart_enabled() -> bool {
        false
    }

    pub fn set_autostart(_enable: bool) -> Result<()> {
        anyhow::bail!("开机自启仅支持 Windows 与 macOS")
    }
}
