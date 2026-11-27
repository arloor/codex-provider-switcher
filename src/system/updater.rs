use crate::settings::app_data_dir;
use crate::version::{BASE_VERSION, GITHUB_REPO};
use anyhow::{Context, Result, ensure};
use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::io::AsyncWriteExt;

#[derive(Debug, Clone)]
pub enum UpdateCheckResult {
    UpToDate {
        latest_version: String,
    },
    Available {
        version: String,
        release_url: String,
        asset_name: Option<String>,
        asset_url: Option<String>,
        asset_size: u64,
        asset_sha256: Option<String>,
    },
}

#[derive(Debug, Clone)]
pub enum UpdateState {
    Idle,
    Checking,
    UpToDate(String),
    Available {
        version: String,
        release_url: String,
        asset_name: Option<String>,
        asset_url: Option<String>,
        asset_size: u64,
        asset_sha256: Option<String>,
    },
    Downloading(String),
    Ready {
        version: String,
        #[allow(dead_code)]
        installer_path: PathBuf,
    },
    Failed(String),
}

#[derive(Deserialize)]
struct GitHubRelease {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    assets: Vec<GitHubAsset>,
}

#[derive(Deserialize)]
struct GitHubAsset {
    name: String,
    size: u64,
    browser_download_url: String,
    digest: Option<String>,
}

fn build_client() -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .user_agent(concat!("codex-provider-switcher/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(15))
        .read_timeout(Duration::from_secs(60))
        .https_only(true)
        .build()
        .context("初始化 HTTP 客户端失败")
}

pub fn expected_platform_asset_candidates(version: &str) -> Vec<String> {
    if cfg!(target_os = "windows") {
        vec![
            format!("CodexProviderSwitcher-Setup-{version}-x64.exe"),
            format!("codex-provider-switcher-{version}-windows-x64.zip"),
        ]
    } else if cfg!(target_os = "macos") {
        let arch = if cfg!(target_arch = "aarch64") {
            "arm64"
        } else {
            "x64"
        };
        vec![
            format!("CodexProviderSwitcher-{version}-macos-{arch}.dmg"),
            format!("CodexProviderSwitcher-{version}-macos-{arch}.zip"),
        ]
    } else {
        vec![]
    }
}

pub async fn check_for_updates() -> Result<UpdateCheckResult> {
    check_for_updates_against(BASE_VERSION).await
}

pub async fn check_for_updates_against(current_version: &str) -> Result<UpdateCheckResult> {
    let client = build_client()?;
    let url = format!("https://api.github.com/repos/{GITHUB_REPO}/releases/latest");
    let resp = client
        .get(&url)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .context("无法连接 GitHub Releases API（已继承系统代理设置）")?;

    if resp.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(UpdateCheckResult::UpToDate {
            latest_version: current_version.to_string(),
        });
    }

    let release: GitHubRelease = resp
        .error_for_status()
        .context("GitHub Releases API 返回错误状态")?
        .json()
        .await
        .context("解析发布信息失败")?;

    let latest_str = release
        .tag_name
        .strip_prefix('v')
        .unwrap_or(&release.tag_name);
    let latest = Version::parse(latest_str).context("远端发布版本号不是有效的 SemVer")?;
    let current = Version::parse(current_version).context("当前版本号不是有效的 SemVer")?;

    if !latest.cmp_precedence(&current).is_gt() {
        return Ok(UpdateCheckResult::UpToDate {
            latest_version: latest.to_string(),
        });
    }

    let candidates = expected_platform_asset_candidates(&latest.to_string());
    let matched = candidates
        .iter()
        .find_map(|name| release.assets.iter().find(|a| a.name == *name));

    let mut sha256 = matched
        .and_then(|a| a.digest.as_deref())
        .and_then(|d| d.strip_prefix("sha256:"))
        .map(ToOwned::to_owned);

    // Fallback to SHA256SUMS.txt if GitHub asset digest is absent
    if sha256.is_none() {
        if let (Some(asset), Some(sums_asset)) = (
            matched,
            release.assets.iter().find(|a| a.name == "SHA256SUMS.txt"),
        ) {
            if let Ok(sums_resp) = client.get(&sums_asset.browser_download_url).send().await {
                if let Ok(sums_text) = sums_resp.text().await {
                    sha256 = parse_sha256sums(&sums_text, &asset.name);
                }
            }
        }
    }

    Ok(UpdateCheckResult::Available {
        version: latest.to_string(),
        release_url: release.html_url,
        asset_name: matched.map(|a| a.name.clone()),
        asset_url: matched.map(|a| a.browser_download_url.clone()),
        asset_size: matched.map(|a| a.size).unwrap_or(0),
        asset_sha256: sha256,
    })
}

fn updates_dir() -> PathBuf {
    app_data_dir().join("updates")
}

/// Remove previously downloaded update installers left over from earlier sessions.
/// Safe to call at startup; files still locked by an active installer are skipped silently.
pub fn cleanup_stale_installers() {
    let dir = updates_dir();
    let Ok(entries) = fs::read_dir(&dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_file() {
            let _ = fs::remove_file(path);
        }
    }
}

fn is_valid_sha256_hex(hex: &str) -> bool {
    hex.len() == 64 && hex.chars().all(|c| c.is_ascii_hexdigit())
}

pub async fn download_and_verify(
    asset_name: &str,
    asset_url: &str,
    expected_size: u64,
    expected_sha256: &str,
) -> Result<PathBuf> {
    let expected_hex = expected_sha256.trim();
    ensure!(
        is_valid_sha256_hex(expected_hex),
        "发布缺少有效的 SHA-256 校验值，已中止自动安装，请前往 Release 页面手动核验下载"
    );

    let safe_name = Path::new(asset_name)
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| !n.is_empty())
        .context("更新包文件名无效")?;

    let dir = updates_dir();
    fs::create_dir_all(&dir)
        .with_context(|| format!("创建更新包目录失败: {}", dir.display()))?;

    let client = build_client()?;
    let mut response = client
        .get(asset_url)
        .send()
        .await
        .context("下载更新包失败")?
        .error_for_status()
        .context("下载更新包返回错误状态")?;

    let temp = tempfile::Builder::new()
        .prefix("download-")
        .suffix(".part")
        .tempfile_in(&dir)
        .context("创建临时文件失败")?;
    let (std_file, temp_path) = temp.into_parts();
    let mut file = tokio::fs::File::from_std(std_file);
    let mut hasher = Sha256::new();
    let mut received = 0u64;

    while let Some(chunk) = response.chunk().await.context("读取更新包数据失败")? {
        received += chunk.len() as u64;
        if expected_size > 0 {
            ensure!(received <= expected_size, "下载文件大小超出发布记录");
        }
        hasher.update(&chunk);
        file.write_all(&chunk).await?;
    }
    file.flush().await?;
    drop(file);

    if expected_size > 0 {
        ensure!(received == expected_size, "下载文件大小不匹配");
    }
    let actual = format!("{:x}", hasher.finalize());
    ensure!(
        actual.eq_ignore_ascii_case(expected_hex),
        "安装包 SHA-256 校验失败，请重试"
    );

    let final_path = dir.join(safe_name);
    temp_path
        .persist(&final_path)
        .map_err(|e| e.error)
        .with_context(|| format!("保存更新安装包失败: {}", final_path.display()))?;

    Ok(final_path)
}

pub fn launch_installer(path: &Path) -> Result<()> {
    crate::system::codex_process::open_path_in_os(path)
}

pub fn open_url_in_browser(url: &str) -> Result<()> {
    #[cfg(windows)]
    {
        use std::ffi::OsStr;
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::UI::Shell::ShellExecuteW;
        use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

        let wide: Vec<u16> = OsStr::new(url)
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
        ensure!(ret as isize > 32, "打开浏览器失败");
        Ok(())
    }
    #[cfg(target_os = "macos")]
    {
        let status = std::process::Command::new("open")
            .arg(url)
            .status()
            .context("打开浏览器失败")?;
        ensure!(status.success(), "open URL 返回失败");
        Ok(())
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = url;
        anyhow::bail!("当前平台暂不支持打开浏览器")
    }
}

fn parse_sha256sums(content: &str, file_name: &str) -> Option<String> {
    for line in content.lines() {
        let trimmed = line.trim();
        let mut parts = trimmed.split_whitespace();
        let Some(hash) = parts.next() else {
            continue;
        };
        let Some(name) = parts.next() else {
            continue;
        };
        let clean_name = name.trim_start_matches('*');
        if clean_name == file_name && is_valid_sha256_hex(hash) {
            return Some(hash.to_string());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_sha256sums_matches_filename() {
        let hash = "a".repeat(64);
        let text = format!("{hash}  CodexProviderSwitcher-Setup-0.2.0-x64.exe\n");
        assert_eq!(
            parse_sha256sums(&text, "CodexProviderSwitcher-Setup-0.2.0-x64.exe").as_deref(),
            Some(hash.as_str())
        );
        assert_eq!(parse_sha256sums(&text, "other.exe"), None);

        let invalid_hash = "z".repeat(64);
        let bad_text = format!("{invalid_hash}  CodexProviderSwitcher-Setup-0.2.0-x64.exe\n");
        assert_eq!(
            parse_sha256sums(&bad_text, "CodexProviderSwitcher-Setup-0.2.0-x64.exe"),
            None
        );
    }
}
