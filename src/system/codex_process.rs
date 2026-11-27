use anyhow::Result;

/// Restart the Codex desktop application (including its bundled `codex app-server`)
/// so the updated `config.toml`, `model_catalog_json`, and environment variables take effect.
pub fn restart_codex() -> Result<String> {
    platform::restart_codex()
}

/// Open a file or directory with the OS default handler.
pub fn open_path_in_os(path: &std::path::Path) -> Result<()> {
    platform::open_path_in_os(path)
}

#[cfg(windows)]
mod platform {
    use anyhow::{Context, Result, ensure};
    use std::os::windows::process::CommandExt;
    use std::path::Path;
    use std::process::Command;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    fn run_pwsh(script: &str) -> Result<String> {
        let output = Command::new("powershell")
            .creation_flags(CREATE_NO_WINDOW)
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-ExecutionPolicy",
                "Bypass",
                "-Command",
                script,
            ])
            .output()
            .context("调用 PowerShell 失败")?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            anyhow::bail!("PowerShell 执行失败: {stderr}");
        }
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
    }

    pub fn restart_codex() -> Result<String> {
        // 1. Discover Codex MSIX package & cleanly terminate Codex Desktop + its bundled app-server
        //    and helper processes, polling until all of them have fully exited before relaunching.
        let stop_and_discover = r#"
$pkg = Get-AppxPackage -Name 'OpenAI.Codex' -ErrorAction SilentlyContinue | Select-Object -First 1
$pfn = if ($pkg) { $pkg.PackageFamilyName } else { '' }
$installLoc = if ($pkg) { $pkg.InstallLocation } else { '' }

function Get-CodexDesktopProcs {
    Get-CimInstance Win32_Process -ErrorAction SilentlyContinue | Where-Object {
        $exe = $_.ExecutablePath
        $exe -and ($_.Name -inotlike '*codex-provider-switcher*') -and (
            ($exe -like '*OpenAI.Codex_*') -or
            ($exe -like '*OpenAI.CodexPrimaryRuntime*') -or
            ($installLoc -and ($exe -like ($installLoc.TrimEnd('\') + '\*'))) -or
            ($exe -like '*\Programs\Codex\Codex.exe') -or
            ($exe -like '*\OpenAI\Codex\Codex.exe')
        )
    }
}

$initial = @(Get-CodexDesktopProcs)
$stoppedCount = $initial.Count

foreach ($proc in $initial) {
    try {
        $p = Get-Process -Id $proc.ProcessId -ErrorAction SilentlyContinue
        if ($p -and $p.MainWindowHandle -ne 0) {
            [void]$p.CloseMainWindow()
        }
    } catch {}
}

if ($stoppedCount -gt 0) {
    Start-Sleep -Milliseconds 1000
    for ($attempt = 0; $attempt -lt 8; $attempt++) {
        $remaining = @(Get-CodexDesktopProcs)
        if ($remaining.Count -eq 0) { break }
        foreach ($proc in $remaining) {
            try {
                Stop-Process -Id $proc.ProcessId -Force -ErrorAction SilentlyContinue
            } catch {}
        }
        Start-Sleep -Milliseconds 350
    }
}

$remainingCount = @(Get-CodexDesktopProcs).Count
Write-Output "PFN=$pfn"
Write-Output "LOC=$installLoc"
Write-Output "STOPPED=$stoppedCount"
Write-Output "REMAINING=$remainingCount"
"#;
        let out = run_pwsh(stop_and_discover)?;
        let mut pfn = String::new();
        let mut install_loc = String::new();
        let mut stopped = 0usize;
        let mut remaining = 0usize;
        for line in out.lines() {
            if let Some(v) = line.strip_prefix("PFN=") {
                pfn = v.trim().to_string();
            } else if let Some(v) = line.strip_prefix("LOC=") {
                install_loc = v.trim().to_string();
            } else if let Some(v) = line.strip_prefix("STOPPED=") {
                stopped = v.trim().parse().unwrap_or(0);
            } else if let Some(v) = line.strip_prefix("REMAINING=") {
                remaining = v.trim().parse().unwrap_or(0);
            }
        }

        ensure!(
            remaining == 0,
            "仍有 {remaining} 个 Codex 桌面进程未能退出，已取消自动重启，请手动关闭 Codex 后重试"
        );

        // 2. Relaunch Codex Desktop via Shell AppsFolder (MSIX) so Explorer spawns it with fresh user env
        if !pfn.is_empty() {
            let app_target = format!("shell:AppsFolder\\{pfn}!App");
            let _child = Command::new("explorer.exe")
                .arg(&app_target)
                .spawn()
                .with_context(|| format!("启动 Codex 失败 ({app_target})"))?;
            return Ok(format!(
                "已重启 Codex 及 app-server（结束 {stopped} 个进程并重新启动 {pfn}）"
            ));
        }

        let mut candidates = Vec::new();
        if !install_loc.is_empty() {
            let loc = Path::new(&install_loc);
            candidates.push(loc.join("app").join("ChatGPT.exe"));
            candidates.push(loc.join("app").join("Codex.exe"));
            candidates.push(loc.join("Codex.exe"));
        }
        if let Some(local) = dirs::data_local_dir() {
            candidates.push(local.join("Programs").join("Codex").join("Codex.exe"));
            candidates.push(local.join("OpenAI").join("Codex").join("Codex.exe"));
        }
        for exe in candidates {
            if exe.is_file() {
                Command::new(&exe)
                    .spawn()
                    .with_context(|| format!("启动 Codex 失败: {}", exe.display()))?;
                return Ok(format!("已重启 Codex（{}）", exe.display()));
            }
        }

        ensure!(false, "未找到已安装的 Codex 桌面客户端，请手动重启 Codex");
        unreachable!()
    }

    pub fn open_path_in_os(path: &Path) -> Result<()> {
        use std::ffi::OsStr;
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::UI::Shell::ShellExecuteW;
        use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

        let wide: Vec<u16> = OsStr::new(path)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let ret = unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                std::ptr::null(),
                wide.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                SW_SHOWNORMAL,
            )
        };
        ensure!(ret as isize > 32, "打开路径失败: {}", path.display());
        Ok(())
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use anyhow::{Context, Result, ensure};
    use std::path::Path;
    use std::process::Command;
    use std::thread;
    use std::time::Duration;

    pub fn restart_codex() -> Result<String> {
        let _ = Command::new("osascript")
            .args(["-e", "tell application \"Codex\" to quit"])
            .status();

        for _ in 0..15 {
            let alive = Command::new("pgrep")
                .args(["-x", "Codex"])
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
            if !alive {
                break;
            }
            thread::sleep(Duration::from_millis(200));
        }

        // Force kill any lingering Codex desktop & bundled app-server processes
        let _ = Command::new("pkill").args(["-x", "Codex"]).status();
        let _ = Command::new("pkill")
            .args(["-f", "Codex.app/.*codex.*app-server"])
            .status();
        thread::sleep(Duration::from_millis(500));

        let open_by_name = Command::new("open").args(["-a", "Codex"]).status();
        if matches!(open_by_name, Ok(s) if s.success()) {
            return Ok("已重启 Codex.app 及 app-server".to_string());
        }

        let open_by_bundle = Command::new("open")
            .args(["-b", "com.openai.codex"])
            .status()
            .context("调用 open 启动 Codex 失败")?;
        ensure!(
            open_by_bundle.success(),
            "未找到 Codex.app（com.openai.codex），请确认已安装 Codex"
        );
        Ok("已重启 Codex.app 及 app-server".to_string())
    }

    pub fn open_path_in_os(path: &Path) -> Result<()> {
        let status = Command::new("open")
            .arg(path)
            .status()
            .with_context(|| format!("打开路径失败: {}", path.display()))?;
        ensure!(status.success(), "open 命令返回失败");
        Ok(())
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
mod platform {
    use anyhow::Result;
    use std::path::Path;

    pub fn restart_codex() -> Result<String> {
        anyhow::bail!("重启 Codex 仅支持 Windows 与 macOS")
    }

    pub fn open_path_in_os(_path: &Path) -> Result<()> {
        anyhow::bail!("当前平台暂不支持打开路径")
    }
}
