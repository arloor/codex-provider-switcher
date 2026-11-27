use anyhow::{Context, Result};

/// Read a persistent user-level environment variable, falling back to the current process env.
pub fn get_user_env(key: &str) -> Option<String> {
    let key = key.trim();
    if key.is_empty() {
        return None;
    }
    platform::get_user_env(key).or_else(|| std::env::var(key).ok().filter(|v| !v.is_empty()))
}

/// Persist a user-level environment variable so newly launched Codex instances inherit it immediately.
/// Passing an empty value removes the variable.
pub fn set_user_env(key: &str, value: &str) -> Result<()> {
    let key = key.trim();
    anyhow::ensure!(!key.is_empty(), "环境变量名称不能为空");
    anyhow::ensure!(
        key.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_'),
        "环境变量名称仅支持字母、数字和下划线"
    );

    let trimmed = value.trim();
    platform::set_user_env(key, trimmed)?;
    Ok(())
}

#[cfg(windows)]
mod platform {
    use super::*;
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::{LPARAM, WPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        HWND_BROADCAST, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_SETTINGCHANGE,
    };
    use winreg::RegKey;
    use winreg::enums::{HKEY_CURRENT_USER, KEY_READ, KEY_WRITE};

    pub fn get_user_env(key: &str) -> Option<String> {
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let env_key = hkcu.open_subkey_with_flags("Environment", KEY_READ).ok()?;
        env_key
            .get_value::<String, _>(key)
            .ok()
            .filter(|v| !v.is_empty())
    }

    pub fn set_user_env(key: &str, value: &str) -> Result<()> {
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let env_key = hkcu
            .open_subkey_with_flags("Environment", KEY_WRITE)
            .context("打开 HKCU\\Environment 注册表失败")?;

        if value.is_empty() {
            let _ = env_key.delete_value(key);
        } else {
            env_key
                .set_value(key, &value)
                .with_context(|| format!("写入用户环境变量 {key} 失败"))?;
        }

        // Notify Explorer and running shells so newly launched apps (including Codex) pick up the change.
        let env_wide: Vec<u16> = OsStr::new("Environment")
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let mut result: usize = 0;
        unsafe {
            SendMessageTimeoutW(
                HWND_BROADCAST,
                WM_SETTINGCHANGE,
                0 as WPARAM,
                env_wide.as_ptr() as LPARAM,
                SMTO_ABORTIFHUNG,
                1500,
                &mut result,
            );
        }
        Ok(())
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use super::*;
    use std::fs;
    use std::path::PathBuf;
    use std::process::Command;

    const ENV_AGENT_LABEL: &str = "com.arloor.codex-provider-switcher.env";

    fn launch_agent_path() -> PathBuf {
        dirs::home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("Library")
            .join("LaunchAgents")
            .join(format!("{ENV_AGENT_LABEL}.plist"))
    }

    fn zprofile_path() -> PathBuf {
        dirs::home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join(".zprofile")
    }

    pub fn get_user_env(key: &str) -> Option<String> {
        if let Ok(output) = Command::new("launchctl").args(["getenv", key]).output() {
            if output.status.success() {
                let val = String::from_utf8_lossy(&output.stdout).trim().to_string();
                if !val.is_empty() {
                    return Some(val);
                }
            }
        }
        // Fallback: check managed block in ~/.zprofile
        let content = fs::read_to_string(zprofile_path()).ok()?;
        let prefix = format!("export {key}=");
        for line in content.lines() {
            if let Some(rest) = line.trim().strip_prefix(&prefix) {
                let unquoted = rest.trim().trim_matches('\'').trim_matches('"');
                if !unquoted.is_empty() {
                    return Some(unquoted.to_string());
                }
            }
        }
        None
    }

    pub fn set_user_env(key: &str, value: &str) -> Result<()> {
        // 1. Immediate effect for macOS GUI apps (including Codex.app)
        if value.is_empty() {
            let _ = Command::new("launchctl").args(["unsetenv", key]).status();
        } else {
            let status = Command::new("launchctl")
                .args(["setenv", key, value])
                .status()
                .context("执行 launchctl setenv 失败")?;
            anyhow::ensure!(status.success(), "launchctl setenv 返回非零退出码");
        }

        // 2. Persist across macOS login via LaunchAgent plist
        let plist_path = launch_agent_path();
        if value.is_empty() {
            let _ = fs::remove_file(&plist_path);
        } else {
            if let Some(parent) = plist_path.parent() {
                fs::create_dir_all(parent)?;
            }
            let plist = format!(
                r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>{ENV_AGENT_LABEL}</string>
  <key>ProgramArguments</key>
  <array>
    <string>/bin/launchctl</string>
    <string>setenv</string>
    <string>{}</string>
    <string>{}</string>
  </array>
  <key>RunAtLoad</key>
  <true/>
</dict>
</plist>
"#,
                xml_escape(key),
                xml_escape(value)
            );
            fs::write(&plist_path, plist)
                .with_context(|| format!("写入 LaunchAgent 环境变量配置失败: {}", plist_path.display()))?;
        }

        // 3. Also maintain a managed block in ~/.zprofile for terminal Codex CLI sessions
        update_zprofile_block(key, value)?;
        Ok(())
    }

    fn update_zprofile_block(key: &str, value: &str) -> Result<()> {
        let path = zprofile_path();
        let existing = match fs::read_to_string(&path) {
            Ok(content) => content,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(err) => {
                return Err(err)
                    .with_context(|| format!("读取 {} 失败", path.display()));
            }
        };
        let out = super::rewrite_zprofile_content(&existing, key, value)?;
        crate::settings::write_string_atomic(&path, &out)
            .with_context(|| format!("写入 {} 失败", path.display()))?;
        Ok(())
    }

    fn xml_escape(input: &str) -> String {
        input
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
            .replace('\'', "&apos;")
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
mod platform {
    use super::*;

    pub fn get_user_env(key: &str) -> Option<String> {
        std::env::var(key).ok().filter(|v| !v.is_empty())
    }

    pub fn set_user_env(_key: &str, _value: &str) -> Result<()> {
        Ok(())
    }
}

#[cfg(any(target_os = "macos", test))]
const ZPROFILE_BLOCK_START: &str = "# >>> codex-provider-switcher >>>";
#[cfg(any(target_os = "macos", test))]
const ZPROFILE_BLOCK_END: &str = "# <<< codex-provider-switcher <<<";

#[cfg(any(target_os = "macos", test))]
fn rewrite_zprofile_content(existing: &str, key: &str, value: &str) -> Result<String> {
    let raw_lines: Vec<&str> = existing.lines().collect();
    let start_indices: Vec<usize> = raw_lines
        .iter()
        .enumerate()
        .filter_map(|(i, l)| (l.trim() == ZPROFILE_BLOCK_START).then_some(i))
        .collect();
    let end_indices: Vec<usize> = raw_lines
        .iter()
        .enumerate()
        .filter_map(|(i, l)| (l.trim() == ZPROFILE_BLOCK_END).then_some(i))
        .collect();

    let mut lines: Vec<String> = match (start_indices.as_slice(), end_indices.as_slice()) {
        ([], []) => raw_lines.iter().map(|s| (*s).to_string()).collect(),
        ([start], [end]) if start < end => raw_lines
            .iter()
            .enumerate()
            .filter(|(i, _)| !(*start..=*end).contains(i))
            .map(|(_, s)| (*s).to_string())
            .collect(),
        _ => {
            anyhow::bail!(
                "~/.zprofile 中的 codex-provider-switcher 托管标记块不成对或顺序异常，为避免破坏原有配置已中止写入"
            );
        }
    };

    while !start_indices.is_empty() && lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }

    if !value.is_empty() {
        let escaped = value.replace('\'', "'\\''");
        if !lines.is_empty() && !lines.last().unwrap().is_empty() {
            lines.push(String::new());
        }
        lines.push(ZPROFILE_BLOCK_START.to_string());
        lines.push(format!("export {key}='{escaped}'"));
        lines.push(ZPROFILE_BLOCK_END.to_string());
    }
    let mut out = lines.join("\n");
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rewrite_zprofile_rejects_unclosed_block_without_truncating() {
        let broken = "export PATH=\"/opt/homebrew/bin:$PATH\"\n# >>> codex-provider-switcher >>>\nexport GROK_GATEWAY_API_KEY='old'\nexport IMPORTANT_USER_VAR=1\n";
        let err = rewrite_zprofile_content(broken, "GROK_GATEWAY_API_KEY", "new").unwrap_err();
        assert!(err.to_string().contains("不成对"));
    }

    #[test]
    fn rewrite_zprofile_replaces_paired_block_and_preserves_surrounding_lines() {
        let existing = "export A=1\n\n# >>> codex-provider-switcher >>>\nexport GROK_GATEWAY_API_KEY='old'\n# <<< codex-provider-switcher <<<\nexport B=2\n";
        let updated = rewrite_zprofile_content(existing, "GROK_GATEWAY_API_KEY", "new'key").unwrap();
        assert!(updated.contains("export A=1"));
        assert!(updated.contains("export B=2"));
        assert!(updated.contains("export GROK_GATEWAY_API_KEY='new'\\''key'"));
        assert!(!updated.contains("'old'"));
    }
}
