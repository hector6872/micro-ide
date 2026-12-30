//! Release version checking, caching, and self-update support.

use std::{
    cmp::Ordering,
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};

use crate::domain::{
    json::{parse_json_string, split_json_key_value, split_json_top_level, unquote_json},
    settings::escape_json_string,
};

pub const GITHUB_REPO: &str = "hector6872/micro-ide";
pub const PROJECT_URL: &str = "https://github.com/hector6872/micro-ide";
pub const LATEST_RELEASE_URL: &str = "https://github.com/hector6872/micro-ide/releases/latest";
pub const UPDATE_CACHE_TTL_SECS: u64 = 24 * 60 * 60;
pub const NO_UPDATE_CHECK_ENV: &str = "MICRO_IDE_NO_UPDATE_CHECK";

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct SemVer {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pub pre: Option<String>,
}

impl Ord for SemVer {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.major, self.minor, self.patch)
            .cmp(&(other.major, other.minor, other.patch))
            .then_with(|| match (&self.pre, &other.pre) {
                (None, None) => Ordering::Equal,
                (None, Some(_)) => Ordering::Greater,
                (Some(_), None) => Ordering::Less,
                (Some(a), Some(b)) => a.cmp(b),
            })
    }
}

impl PartialOrd for SemVer {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

pub fn parse_semver(raw: &str) -> Option<SemVer> {
    let trimmed = raw.trim().strip_prefix('v').unwrap_or(raw.trim());
    let without_build = trimmed.split('+').next().unwrap_or(trimmed);
    let (core, pre) = match without_build.split_once('-') {
        Some((c, p)) if !p.is_empty() => (c, Some(p.to_string())),
        Some(_) => return None,
        None => (without_build, None),
    };
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next()?.parse::<u64>().ok()?;
    let patch = parts.next()?.parse::<u64>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some(SemVer {
        major,
        minor,
        patch,
        pre,
    })
}

pub fn is_newer_version(current: &str, latest: &str) -> bool {
    match (parse_semver(current), parse_semver(latest)) {
        (Some(cur), Some(lat)) => lat > cur,
        _ => false,
    }
}

pub fn release_page_url(version: &str) -> String {
    let clean = version.trim().strip_prefix('v').unwrap_or(version.trim());
    format!("https://github.com/{GITHUB_REPO}/releases/tag/v{clean}")
}

pub fn release_download_url(version: &str, asset: &str) -> String {
    let clean = version.trim().strip_prefix('v').unwrap_or(version.trim());
    format!("https://github.com/{GITHUB_REPO}/releases/download/v{clean}/{asset}")
}

pub fn release_checksums_url(version: &str) -> String {
    let clean = version.trim().strip_prefix('v').unwrap_or(version.trim());
    format!("https://github.com/{GITHUB_REPO}/releases/download/v{clean}/checksums.txt")
}

pub fn release_asset_name_for(os: &str, arch: &str) -> Option<&'static str> {
    match (os, arch) {
        ("macos", "aarch64") => Some("micro-ide-macos-arm64.tar.gz"),
        ("macos", "x86_64") => Some("micro-ide-macos-x86_64.tar.gz"),
        ("linux", "x86_64") => Some("micro-ide-linux-x86_64.tar.gz"),
        ("windows", "x86_64") => Some("micro-ide-windows-x86_64.zip"),
        _ => None,
    }
}

pub fn current_release_asset_name() -> Option<&'static str> {
    release_asset_name_for(std::env::consts::OS, std::env::consts::ARCH)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum InstallKind {
    Standalone,
    CargoBuild,
    Homebrew,
}

pub fn detect_install_kind(exe_path: &Path) -> InstallKind {
    let normalized = exe_path.to_string_lossy().replace('\\', "/");
    if normalized.contains("/target/debug/") || normalized.contains("/target/release/") {
        return InstallKind::CargoBuild;
    }
    if normalized.contains("/Cellar/micro-ide/")
        || normalized.contains("/homebrew/Cellar/micro-ide/")
    {
        return InstallKind::Homebrew;
    }
    InstallKind::Standalone
}

pub fn recommended_update_command(exe_path: Option<&Path>) -> String {
    if let Some(path) = exe_path {
        if detect_install_kind(path) == InstallKind::Homebrew {
            return "brew upgrade micro-ide".to_string();
        }
        #[cfg(unix)]
        if !is_parent_dir_writable(path) {
            return "sudo micro-ide update".to_string();
        }
    }
    "micro-ide update".to_string()
}

#[cfg(unix)]
fn is_parent_dir_writable(exe_path: &Path) -> bool {
    let Some(parent) = exe_path.parent() else {
        return false;
    };
    let probe = parent.join(format!(".micro-ide-write-probe-{}", std::process::id()));
    match fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
    {
        Ok(_) => {
            let _ = fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

pub fn is_update_check_disabled_by_env() -> bool {
    std::env::var(NO_UPDATE_CHECK_ENV)
        .map(|v| {
            let t = v.trim();
            !t.is_empty() && t != "0" && !t.eq_ignore_ascii_case("false")
        })
        .unwrap_or(false)
}

pub fn update_cache_path(global_settings_path: &Path) -> PathBuf {
    global_settings_path
        .parent()
        .map(|p| p.join("update-check.json"))
        .unwrap_or_else(|| PathBuf::from("update-check.json"))
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct UpdateCache {
    pub checked_at: u64,
    pub latest_version: String,
    pub dismissed_version: Option<String>,
}

pub fn parse_update_cache_json(raw: &str) -> Option<UpdateCache> {
    let trimmed = raw.trim();
    let inner = trimmed.strip_prefix('{')?.strip_suffix('}')?.trim();
    if inner.is_empty() {
        return None;
    }
    let mut checked_at: Option<u64> = None;
    let mut latest_version: Option<String> = None;
    let mut dismissed_version: Option<String> = None;
    for entry in split_json_top_level(inner, ',').ok()? {
        let entry = entry.trim();
        if entry.is_empty() {
            continue;
        }
        let (k, v) = split_json_key_value(entry).ok()?;
        let key = unquote_json(k.trim()).ok()?;
        let val = v.trim();
        match key {
            "checked_at" => {
                checked_at = val.parse::<u64>().ok();
            }
            "latest_version" => {
                latest_version = parse_json_string(val).ok().filter(|s| !s.is_empty());
            }
            "dismissed_version" => {
                dismissed_version = if val == "null" {
                    None
                } else {
                    parse_json_string(val).ok().filter(|s| !s.is_empty())
                };
            }
            _ => {}
        }
    }
    Some(UpdateCache {
        checked_at: checked_at?,
        latest_version: latest_version?,
        dismissed_version,
    })
}

pub fn format_update_cache_json(cache: &UpdateCache) -> String {
    let dismissed = match &cache.dismissed_version {
        Some(v) => escape_json_string(v),
        None => "null".to_string(),
    };
    format!(
        "{{\n  \"checked_at\": {},\n  \"latest_version\": {},\n  \"dismissed_version\": {}\n}}\n",
        cache.checked_at,
        escape_json_string(&cache.latest_version),
        dismissed
    )
}

pub fn load_update_cache(path: &Path) -> Option<UpdateCache> {
    let raw = fs::read_to_string(path).ok()?;
    parse_update_cache_json(&raw)
}

pub fn save_update_cache(path: &Path, cache: &UpdateCache) -> Result<(), String> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|e| format!("Failed to create cache dir: {e}"))?;
    }
    fs::write(path, format_update_cache_json(cache))
        .map_err(|e| format!("Failed to write update cache: {e}"))
}

pub fn dismiss_update_version(path: &Path, version: &str) -> Result<(), String> {
    let now = unix_now_secs();
    let clean = version.trim().strip_prefix('v').unwrap_or(version.trim());
    let mut cache = load_update_cache(path).unwrap_or(UpdateCache {
        checked_at: now,
        latest_version: clean.to_string(),
        dismissed_version: None,
    });
    cache.dismissed_version = Some(clean.to_string());
    save_update_cache(path, &cache)
}

pub fn unix_now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn parse_latest_version_from_headers(headers: &str) -> Option<String> {
    for line in headers.lines() {
        let trimmed = line.trim();
        let Some((name, value)) = trimmed.split_once(':') else {
            continue;
        };
        if !name.trim().eq_ignore_ascii_case("location") {
            continue;
        }
        let loc = value.trim().trim_end_matches('/');
        let Some((_, tag)) = loc.rsplit_once("/tag/") else {
            continue;
        };
        let clean = tag.trim().strip_prefix('v').unwrap_or(tag.trim());
        if parse_semver(clean).is_some() {
            return Some(clean.to_string());
        }
    }
    None
}

fn curl_program() -> &'static str {
    #[cfg(windows)]
    {
        "curl.exe"
    }
    #[cfg(not(windows))]
    {
        "curl"
    }
}

pub fn fetch_latest_version() -> Result<String, String> {
    let output = Command::new(curl_program())
        .args([
            "-fsSI",
            "--max-time",
            "5",
            "-H",
            "User-Agent: micro-ide",
            LATEST_RELEASE_URL,
        ])
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("Failed to run {}: {e}", curl_program()))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(if stderr.is_empty() {
            format!("HTTP request failed (exit {})", output.status)
        } else {
            stderr
        });
    }

    let headers = String::from_utf8_lossy(&output.stdout);
    parse_latest_version_from_headers(&headers)
        .ok_or_else(|| "Could not determine latest release version from GitHub redirect".into())
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum UpdateCheckOutcome {
    UpdateAvailable {
        current: String,
        latest: String,
        dismissed: bool,
    },
    UpToDate {
        current: String,
        latest: String,
    },
    Failed(String),
}

pub fn check_for_updates(
    cache_path: &Path,
    current_version: &str,
    force: bool,
) -> UpdateCheckOutcome {
    let now = unix_now_secs();
    let cached = load_update_cache(cache_path);
    let dismissed_version = cached.as_ref().and_then(|c| c.dismissed_version.clone());

    if !force
        && let Some(ref c) = cached
        && now.saturating_sub(c.checked_at) < UPDATE_CACHE_TTL_SECS
    {
        if is_newer_version(current_version, &c.latest_version) {
            let dismissed = dismissed_version
                .as_deref()
                .is_some_and(|d| d == c.latest_version);
            return UpdateCheckOutcome::UpdateAvailable {
                current: current_version.to_string(),
                latest: c.latest_version.clone(),
                dismissed,
            };
        }
        return UpdateCheckOutcome::UpToDate {
            current: current_version.to_string(),
            latest: c.latest_version.clone(),
        };
    }

    match fetch_latest_version() {
        Ok(latest) => {
            let updated_cache = UpdateCache {
                checked_at: now,
                latest_version: latest.clone(),
                dismissed_version: dismissed_version.clone(),
            };
            let _ = save_update_cache(cache_path, &updated_cache);
            if is_newer_version(current_version, &latest) {
                let dismissed = dismissed_version.as_deref().is_some_and(|d| d == latest);
                UpdateCheckOutcome::UpdateAvailable {
                    current: current_version.to_string(),
                    latest,
                    dismissed,
                }
            } else {
                UpdateCheckOutcome::UpToDate {
                    current: current_version.to_string(),
                    latest,
                }
            }
        }
        Err(err) => UpdateCheckOutcome::Failed(err),
    }
}

pub fn parse_checksum_for_asset(checksums_text: &str, asset_name: &str) -> Option<String> {
    for line in checksums_text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let hash = parts.next()?;
        let file = parts.next()?;
        let clean_file = file.trim_start_matches('*').trim_start_matches("./");
        if clean_file == asset_name
            && hash.len() == 64
            && hash.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

fn compute_file_sha256(path: &Path) -> Result<String, String> {
    #[cfg(target_os = "macos")]
    let output = Command::new("shasum")
        .arg("-a")
        .arg("256")
        .arg(path)
        .output()
        .map_err(|e| format!("Failed to run shasum: {e}"))?;

    #[cfg(all(unix, not(target_os = "macos")))]
    let output = Command::new("sha256sum")
        .arg(path)
        .output()
        .map_err(|e| format!("Failed to run sha256sum: {e}"))?;

    #[cfg(windows)]
    let output = Command::new("certutil")
        .arg("-hashfile")
        .arg(path)
        .arg("SHA256")
        .output()
        .map_err(|e| format!("Failed to run certutil: {e}"))?;

    if !output.status.success() {
        return Err("Failed to compute SHA-256 checksum".to_string());
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    for token in stdout.split_whitespace() {
        let clean = token.trim();
        if clean.len() == 64 && clean.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Ok(clean.to_ascii_lowercase());
        }
    }
    Err("Could not parse SHA-256 output".to_string())
}

fn download_file(url: &str, dest: &Path) -> Result<(), String> {
    let output = Command::new(curl_program())
        .args([
            "-fsSL",
            "--max-time",
            "60",
            "-H",
            "User-Agent: micro-ide",
            "-o",
        ])
        .arg(dest)
        .arg(url)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("Failed to run {}: {e}", curl_program()))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(if stderr.is_empty() {
            format!("Download failed ({url})")
        } else {
            stderr
        });
    }
    Ok(())
}

fn fetch_text_optional(url: &str) -> Option<String> {
    let output = Command::new(curl_program())
        .args([
            "-fsSL",
            "--max-time",
            "10",
            "-H",
            "User-Agent: micro-ide",
            url,
        ])
        .stdin(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&output.stdout).into_owned())
}

pub fn run_cli_check_update(global_settings_path: &Path) -> Result<(), String> {
    let current = env!("CARGO_PKG_VERSION");
    let cache_path = update_cache_path(global_settings_path);
    match check_for_updates(&cache_path, current, true) {
        UpdateCheckOutcome::UpdateAvailable {
            current, latest, ..
        } => {
            let exe = std::env::current_exe()
                .ok()
                .and_then(|p| fs::canonicalize(&p).ok().or(Some(p)));
            let cmd = recommended_update_command(exe.as_deref());
            println!("Update available: v{current} -> v{latest}");
            println!("Release: {}", release_page_url(&latest));
            println!("Run `{cmd}` to update.");
            Ok(())
        }
        UpdateCheckOutcome::UpToDate { current, latest } => {
            println!("micro-ide v{current} is up to date (latest: v{latest}).");
            Ok(())
        }
        UpdateCheckOutcome::Failed(err) => Err(format!("Update check failed: {err}")),
    }
}

pub fn run_cli_update(global_settings_path: &Path) -> Result<(), String> {
    let current = env!("CARGO_PKG_VERSION");
    let raw_exe =
        std::env::current_exe().map_err(|e| format!("Could not resolve current binary: {e}"))?;
    let exe_path = fs::canonicalize(&raw_exe).unwrap_or(raw_exe);

    match detect_install_kind(&exe_path) {
        InstallKind::CargoBuild => {
            return Err(format!(
                "Refusing to overwrite local Cargo build at {}.\nRebuild with `cargo build --release` instead.",
                exe_path.display()
            ));
        }
        InstallKind::Homebrew => {
            return Err(format!(
                "micro-ide at {} appears to be managed by Homebrew.\nRun `brew upgrade micro-ide` instead.",
                exe_path.display()
            ));
        }
        InstallKind::Standalone => {}
    }

    let asset = current_release_asset_name().ok_or_else(|| {
        format!(
            "No pre-built binary available for {}/{}. Build from source instead.",
            std::env::consts::OS,
            std::env::consts::ARCH
        )
    })?;

    println!("Checking for updates...");
    let latest = fetch_latest_version()?;
    let cache_path = update_cache_path(global_settings_path);
    let _ = save_update_cache(
        &cache_path,
        &UpdateCache {
            checked_at: unix_now_secs(),
            latest_version: latest.clone(),
            dismissed_version: None,
        },
    );

    if !is_newer_version(current, &latest) {
        println!("micro-ide v{current} is already up to date (latest: v{latest}).");
        return Ok(());
    }

    let temp_dir = std::env::temp_dir().join(format!(
        "micro-ide-update-{}-{}",
        std::process::id(),
        unix_now_secs()
    ));
    fs::create_dir_all(&temp_dir).map_err(|e| format!("Failed to create temp dir: {e}"))?;

    struct TempCleanup(PathBuf);
    impl Drop for TempCleanup {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = TempCleanup(temp_dir.clone());

    let archive_path = temp_dir.join(asset);
    let download_url = release_download_url(&latest, asset);
    println!("Downloading v{latest} ({asset})...");
    download_file(&download_url, &archive_path)?;

    if let Some(checksums_text) = fetch_text_optional(&release_checksums_url(&latest))
        && let Some(expected) = parse_checksum_for_asset(&checksums_text, asset)
    {
        let actual = compute_file_sha256(&archive_path)?;
        if actual != expected {
            return Err(format!(
                "SHA-256 mismatch for {asset}:\n  expected: {expected}\n  actual:   {actual}"
            ));
        }
        println!("Verified SHA-256 checksum.");
    }

    let extracted_bin = extract_binary(&archive_path, &temp_dir)?;
    replace_binary(&extracted_bin, &exe_path)?;
    println!("Updated micro-ide: v{current} -> v{latest}");
    println!("Installed at: {}", exe_path.display());
    Ok(())
}

fn extract_binary(archive_path: &Path, temp_dir: &Path) -> Result<PathBuf, String> {
    #[cfg(windows)]
    {
        let status = Command::new("tar")
            .arg("-xf")
            .arg(archive_path)
            .arg("-C")
            .arg(temp_dir)
            .status()
            .map_err(|e| format!("Failed to extract archive: {e}"))?;
        if !status.success() {
            return Err(format!("tar extraction failed (exit {status})"));
        }
        let bin = temp_dir.join("micro-ide.exe");
        if !bin.is_file() {
            return Err("Extracted archive did not contain micro-ide.exe".to_string());
        }
        Ok(bin)
    }

    #[cfg(not(windows))]
    {
        let status = Command::new("tar")
            .arg("-xzf")
            .arg(archive_path)
            .arg("-C")
            .arg(temp_dir)
            .status()
            .map_err(|e| format!("Failed to extract archive: {e}"))?;
        if !status.success() {
            return Err(format!("tar extraction failed (exit {status})"));
        }
        let bin = temp_dir.join("micro-ide");
        if !bin.is_file() {
            return Err("Extracted archive did not contain micro-ide".to_string());
        }
        Ok(bin)
    }
}

fn replace_binary(new_bin: &Path, target_exe: &Path) -> Result<(), String> {
    let parent = target_exe
        .parent()
        .ok_or_else(|| "Target binary has no parent directory".to_string())?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let staged = parent.join(format!(".micro-ide.update.{}", std::process::id()));
        if let Err(err) = fs::copy(new_bin, &staged) {
            if err.kind() == std::io::ErrorKind::PermissionDenied {
                return Err(format!(
                    "Permission denied writing to {}.\nRun `sudo micro-ide update` to update this installation.",
                    parent.display()
                ));
            }
            return Err(format!("Failed to stage updated binary: {err}"));
        }
        let _ = fs::set_permissions(&staged, fs::Permissions::from_mode(0o755));
        if let Err(err) = fs::rename(&staged, target_exe) {
            let _ = fs::remove_file(&staged);
            if err.kind() == std::io::ErrorKind::PermissionDenied {
                return Err(format!(
                    "Permission denied replacing {}.\nRun `sudo micro-ide update` to update this installation.",
                    target_exe.display()
                ));
            }
            return Err(format!("Failed to replace binary: {err}"));
        }
        Ok(())
    }

    #[cfg(windows)]
    {
        let backup = parent.join("micro-ide.exe.old");
        let _ = fs::remove_file(&backup);
        fs::rename(target_exe, &backup)
            .map_err(|e| format!("Failed to move running binary aside: {e}"))?;
        if let Err(err) = fs::copy(new_bin, target_exe) {
            let _ = fs::rename(&backup, target_exe);
            return Err(format!("Failed to install new binary: {err}"));
        }
        Ok(())
    }
}
