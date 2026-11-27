# Codex Provider Switcher

基于 **Rust + GPUI (`gpui-kit`)** 构建的轻量级跨平台系统托盘工具，支持 **Windows** 与 **macOS**，用于一键切换 Codex（`~/.codex/config.toml`）的 `model_provider`，配置 Grok Provider 环境变量与默认模型/推理强度，并自动重启 Codex 桌面客户端使其立即生效。

## 核心特性

- **纯托盘常驻（无任务栏/Dock 图标）**
  - 启动后静默驻留系统托盘（macOS 使用 `LSUIElement = true` 与 `ActivationPolicy::Accessory`）。
  - 托盘图标根据当前生效 Provider 自动着色（OpenAI 默认绿色 / Grok 紫色 / 其他蓝色）。
  - 点击托盘图标弹出原生菜单，直接一键切换 Provider、重启 Codex、开关开机自启或检查更新。
  - 点击「配置 Grok 与偏好...」按需弹出紧凑的 GPUI 配置窗口，关闭窗口后自动回到纯托盘状态而不退出程序。
- **安全无损编辑 `~/.codex/config.toml`**
  - 使用 `toml_edit` 无损读写并原子替换，完整保留注释、项目信任列表、MCP Servers、Hooks 等配置。
  - 切换 Provider 时自动记忆各非 Grok Provider 之前的 `model` 与 `model_reasoning_effort`，切回 OpenAI 官方通道时自动恢复。
- **自动识别 Grok 模型目录与双向联动**
  - 自动携带 `[model_providers.grok].env_key` 对应的 API Key 请求 `{base_url}/models`，实时发现模型列表及各模型独立支持的 `supported_reasoning_levels`，并保存 Codex 兼容目录到 `~/.codex/model-catalogs/grok.json`。
  - 切换到 Grok 时自动挂载 `model_catalog_json` 并清理 `~/.codex/models_cache.json`（规避 Codex 缓存跨 Provider 复用）；切回 OpenAI 等其他 Provider 时自动卸载并清理缓存。
  - 通过系统原生文件监听（Windows `ReadDirectoryChangesW` / macOS `FSEvents`）实时感知你在 Codex 内对模型和思考强度的切换，自动双向同步到托盘状态、GPUI 窗口与本地配置记忆。
- **Grok Provider 专属配置**
  - 支持配置 `[model_providers.grok].env_key` 对应的系统用户环境变量（如 `GROK_GATEWAY_API_KEY`）：
    - **Windows**：写入 `HKCU\Environment` 并广播 `WM_SETTINGCHANGE`，重启 Codex 即生效。
    - **macOS**：执行 `launchctl setenv` 立即对 GUI 应用生效，同时写入 `~/Library/LaunchAgents/com.arloor.codex-provider-switcher.env.plist` 与 `~/.zprofile` 持久化。
  - 支持自定义 `base_url`、默认 `model` 与当前模型对应的 `model_reasoning_effort`。
- **一键重启 Codex 生效**
  - **Windows**：自动识别并优雅关闭 `OpenAI.Codex_*` MSIX 桌面进程，并通过 `explorer.exe shell:AppsFolder\<PackageFamilyName>!App` 重新拉起。
  - **macOS**：优雅退出 `Codex.app` 后通过 `open -a Codex` 重新启动。
- **开机自启**
  - **Windows**：`HKCU\Software\Microsoft\Windows\CurrentVersion\Run`。
  - **macOS**：`~/Library/LaunchAgents/com.arloor.codex-provider-switcher.plist`。
- **语义化版本与检查更新**
  - 遵循单一真相源（`Cargo.toml`）与不可变 Git Tag 发布规范。
  - 支持 `-V`（短版本）与 `--version`（长版本，含 commit / 构建时间 / 目标平台）。
  - 内置 GitHub Releases 检查更新（继承系统代理）、SHA-256 校验与一键启动安装程序。

## 本地开发与构建

```bash
# 运行单元测试
cargo test

# 查看版本信息
cargo run -- -V
cargo run -- --version

# 启动托盘程序
cargo run --release
```

### Windows 打包

```powershell
.\scripts\build-windows.ps1
```

### macOS 打包

```bash
./scripts/build-macos.sh aarch64-apple-darwin arm64 0.1.0
```

## 发版流程

1. 在 `main` 分支按 SemVer 更新 `Cargo.toml` 的 `version` 并同步更新 `Cargo.lock`（`cargo check`）。
2. 提交并推送至 `main`：GitHub Actions `.github/workflows/ci-release.yml` 在 Windows 与 macOS 全部测试与构建通过后，会自动创建 annotated tag `v<version>` 并发布不可变 GitHub Release（含 Windows 安装包/便携版、macOS arm64 & x64 `.dmg`/`.zip` 及 `SHA256SUMS.txt`）。
3. 也支持手动推送与 `Cargo.toml` 一致的 `v<version>` Tag 触发发布。
