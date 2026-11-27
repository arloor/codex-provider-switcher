use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

const APP_ICON_GROUP_ID: u16 = 1;

fn git(args: &[&str]) -> Option<String> {
    let output = Command::new("git").args(args).output().ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

fn non_empty_env(name: &str) -> Option<String> {
    env::var(name)
        .ok()
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty())
}

fn parse_bool_env(name: &str) -> Option<bool> {
    non_empty_env(name).and_then(|v| match v.to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" => Some(true),
        "0" | "false" | "no" => Some(false),
        _ => None,
    })
}

fn watch_git_refs() {
    let mut refs = vec![
        "HEAD".to_owned(),
        "refs/tags".to_owned(),
        "packed-refs".to_owned(),
    ];
    if let Some(head_ref) = git(&["symbolic-ref", "-q", "HEAD"]) {
        refs.push(head_ref);
    }
    for name in refs {
        if let Some(path) = git(&["rev-parse", "--git-path", &name]) {
            let path = PathBuf::from(path);
            if path.exists() {
                println!("cargo:rerun-if-changed={}", path.display());
            }
        }
    }
}

fn compute_build_time() -> String {
    if let Some(ts) = non_empty_env("APP_BUILD_TIME") {
        return ts;
    }
    // Use git commit timestamp if SOURCE_DATE_EPOCH is absent, else fallback to current UTC seconds
    if let Some(epoch) = non_empty_env("SOURCE_DATE_EPOCH") {
        return format!("epoch:{epoch}");
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format_unix_utc(now)
}

fn format_unix_utc(secs: u64) -> String {
    // Howard Hinnant civil-from-days conversion (no extra build-dependency needed)
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let hour = rem / 3600;
    let min = (rem % 3600) / 60;
    let sec = rem % 60;

    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(m <= 2);

    format!("{year:04}-{m:02}-{d:02}T{hour:02}:{min:02}:{sec:02}Z")
}

fn configure_version() {
    println!("cargo:rerun-if-env-changed=APP_RELEASE_TAG");
    println!("cargo:rerun-if-env-changed=APP_GIT_SHA");
    println!("cargo:rerun-if-env-changed=APP_GIT_DIRTY");
    println!("cargo:rerun-if-env-changed=APP_BUILD_TIME");
    println!("cargo:rerun-if-env-changed=SOURCE_DATE_EPOCH");

    watch_git_refs();

    let pkg_version = env::var("CARGO_PKG_VERSION").expect("CARGO_PKG_VERSION");
    let parsed_base = semver::Version::parse(&pkg_version).expect("valid Cargo.toml SemVer");
    let base_version = parsed_base.to_string();
    let expected_tag = format!("v{base_version}");

    let git_sha = non_empty_env("APP_GIT_SHA")
        .or_else(|| git(&["rev-parse", "--short=8", "HEAD"]))
        .unwrap_or_else(|| "unknown".to_owned());

    let git_dirty = parse_bool_env("APP_GIT_DIRTY").unwrap_or_else(|| {
        git(&["status", "--porcelain"])
            .map(|s| !s.is_empty())
            .unwrap_or(false)
    });

    let exact_tag_match = if let Some(release_tag) = non_empty_env("APP_RELEASE_TAG") {
        release_tag == expected_tag
    } else {
        git(&["tag", "--points-at", "HEAD"])
            .map(|tags| tags.lines().any(|line| line.trim() == expected_tag))
            .unwrap_or(false)
    };

    let commits_since_tag = git(&["rev-list", "--count", &format!("{expected_tag}..HEAD")])
        .or_else(|| {
            // Distance from nearest merged v* tag, or total commit count
            let nearest = git(&["describe", "--tags", "--abbrev=0", "--match", "v*"]);
            if let Some(tag) = nearest {
                git(&["rev-list", "--count", &format!("{tag}..HEAD")])
            } else {
                git(&["rev-list", "--count", "HEAD"])
            }
        })
        .unwrap_or_else(|| "0".to_owned());

    // Per semantic versioning spec:
    // - Exact clean match on v<version>: pure SemVer (e.g. `0.1.0`)
    // - Otherwise: build metadata with `+` (never `-dev`, which would break SemVer ordering)
    let short_version = if exact_tag_match && !git_dirty {
        base_version.clone()
    } else {
        let mut meta = format!("dev.{commits_since_tag}.g{git_sha}");
        if git_dirty {
            meta.push_str(".dirty");
        }
        format!("{base_version}+{meta}")
    };

    let target = env::var("TARGET").unwrap_or_else(|_| "unknown".to_owned());
    let profile = env::var("PROFILE").unwrap_or_else(|_| "unknown".to_owned());
    let build_time = compute_build_time();
    let features = format!("target={target},profile={profile}");
    let long_version = format!(
        "{short_version} (commit={git_sha}, built={build_time}, {features})"
    );

    println!("cargo:rustc-env=APP_BASE_VERSION={base_version}");
    println!("cargo:rustc-env=APP_VERSION={short_version}");
    println!("cargo:rustc-env=APP_LONG_VERSION={long_version}");
    println!("cargo:rustc-env=APP_GIT_SHA={git_sha}");
    println!("cargo:rustc-env=APP_BUILD_TIME={build_time}");
    println!("cargo:rustc-env=APP_BUILD_FEATURES={features}");
}

fn main() {
    configure_version();
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/icon.ico");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let ico_path = manifest_dir.join("assets").join("icon.ico");
    if !ico_path.exists() {
        return;
    }

    let ico_bytes = fs::read(&ico_path)
        .unwrap_or_else(|e| panic!("failed to read {}: {e}", ico_path.display()));
    let res_bytes = build_win32_icon_res(&ico_bytes)
        .unwrap_or_else(|e| panic!("invalid ICO file {}: {e}", ico_path.display()));

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let res_path = out_dir.join("app_icon.res");
    fs::write(&res_path, res_bytes)
        .unwrap_or_else(|e| panic!("failed to write {}: {e}", res_path.display()));

    println!(
        "cargo:rustc-link-arg-bin=codex-provider-switcher={}",
        res_path.display()
    );
}

fn build_win32_icon_res(ico: &[u8]) -> Result<Vec<u8>, String> {
    if ico.len() < 6 {
        return Err("file smaller than ICONDIR header".into());
    }
    let reserved = u16::from_le_bytes([ico[0], ico[1]]);
    let icon_type = u16::from_le_bytes([ico[2], ico[3]]);
    let count = u16::from_le_bytes([ico[4], ico[5]]);
    if reserved != 0 || icon_type != 1 || count == 0 {
        return Err(format!(
            "unexpected ICONDIR header: reserved={reserved}, type={icon_type}, count={count}"
        ));
    }

    let dir_end = 6usize + (count as usize) * 16;
    if ico.len() < dir_end {
        return Err("truncated ICONDIRENTRY table".into());
    }

    let mut out = Vec::with_capacity(ico.len() + 512);
    write_resource_entry(&mut out, 0, 0, &[], 0);

    let mut group_data = Vec::with_capacity(6 + (count as usize) * 14);
    group_data.extend_from_slice(&0u16.to_le_bytes());
    group_data.extend_from_slice(&1u16.to_le_bytes());
    group_data.extend_from_slice(&count.to_le_bytes());

    for idx in 0..count {
        let entry_off = 6 + (idx as usize) * 16;
        let entry = &ico[entry_off..entry_off + 16];
        let bytes_in_res = u32::from_le_bytes([entry[8], entry[9], entry[10], entry[11]]) as usize;
        let image_offset =
            u32::from_le_bytes([entry[12], entry[13], entry[14], entry[15]]) as usize;
        let image_end = image_offset
            .checked_add(bytes_in_res)
            .ok_or("icon entry offset overflow")?;
        if image_end > ico.len() {
            return Err(format!(
                "icon entry {idx} exceeds file size ({image_end} > {})",
                ico.len()
            ));
        }

        let icon_id = idx + 1;
        write_resource_entry(&mut out, 3, icon_id, &ico[image_offset..image_end], 0x0409);
        group_data.extend_from_slice(&entry[0..12]);
        group_data.extend_from_slice(&icon_id.to_le_bytes());
    }

    write_resource_entry(&mut out, 14, APP_ICON_GROUP_ID, &group_data, 0x0409);
    Ok(out)
}

fn write_resource_entry(out: &mut Vec<u8>, res_type: u16, res_id: u16, data: &[u8], lang_id: u16) {
    let data_size = data.len() as u32;
    let header_size: u32 = 32;

    out.extend_from_slice(&data_size.to_le_bytes());
    out.extend_from_slice(&header_size.to_le_bytes());
    out.extend_from_slice(&0xFFFFu16.to_le_bytes());
    out.extend_from_slice(&res_type.to_le_bytes());
    out.extend_from_slice(&0xFFFFu16.to_le_bytes());
    out.extend_from_slice(&res_id.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    let mem_flags: u16 = if res_type == 0 && res_id == 0 {
        0
    } else {
        0x0030
    };
    out.extend_from_slice(&mem_flags.to_le_bytes());
    out.extend_from_slice(&lang_id.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());

    out.extend_from_slice(data);
    while out.len() % 4 != 0 {
        out.push(0);
    }
}
