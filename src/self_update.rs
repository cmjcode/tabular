use log::{debug, error, warn};
use semver::Version;
use serde::{Deserialize, Serialize};
use std::error::Error;
use std::fmt;

const GITHUB_REPO: &str = "tabular-id/tabular";
const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Deserialize)]
struct GitHubRelease {
    tag_name: String,
    body: String,
    assets: Vec<GitHubAsset>,
    html_url: String,
    published_at: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GitHubAsset {
    name: String,
    browser_download_url: String,
}

/// Jenis paket yang diunduh untuk update di Windows.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum WindowsUpdateKind {
    /// MSI installer — di-install via `msiexec /i /qn`
    Msi,
    /// ZIP archive — replace binary in-place
    Zip,
    /// EXE standalone (jika di-release langsung)
    Exe,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateInfo {
    pub current_version: String,
    pub latest_version: String,
    pub update_available: bool,
    pub release_notes: String,
    pub download_url: Option<String>,
    pub asset_name: Option<String>,
    pub release_url: String,
    pub published_at: Option<String>,
    /// Windows only: tipe installer yang akan dipakai
    pub windows_update_kind: Option<WindowsUpdateKind>,
}

#[derive(Debug)]
pub enum UpdateError {
    NetworkError(String),
    ParseError(String),
}

impl fmt::Display for UpdateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            UpdateError::NetworkError(msg) => {
                if msg.contains("403 Forbidden") {
                    write!(
                        f,
                        "GitHub API rate limit exceeded (403 Forbidden). You can check releases directly at https://github.com/tabular-id/tabular/releases"
                    )
                } else {
                    write!(f, "Network error: {}", msg)
                }
            }
            UpdateError::ParseError(msg) => write!(f, "Parse error: {}", msg),
        }
    }
}

impl Error for UpdateError {}

pub async fn check_for_updates() -> Result<UpdateInfo, UpdateError> {
    debug!("Checking for updates from GitHub releases...");

    let url = format!(
        "https://api.github.com/repos/{}/releases/latest",
        GITHUB_REPO
    );
    crate::privacy::check(crate::privacy::NetCategory::UpdateCheck, &url)
        .map_err(UpdateError::NetworkError)?;

    let client = reqwest::Client::builder()
        .user_agent(format!("Tabular/{}", CURRENT_VERSION))
        .build()
        .map_err(|e| UpdateError::NetworkError(e.to_string()))?;

    let mut request_builder = client
        .get(&url)
        .header("Accept", "application/vnd.github+json");

    if let Ok(token) = std::env::var("GITHUB_TOKEN") {
        let token_trimmed = token.trim();
        if !token_trimmed.is_empty() {
            request_builder =
                request_builder.header("Authorization", format!("Bearer {}", token_trimmed));
        }
    }

    let response = request_builder
        .send()
        .await
        .map_err(|e| UpdateError::NetworkError(e.to_string()))?;

    if response.status() == reqwest::StatusCode::FORBIDDEN
        || response.status() == reqwest::StatusCode::TOO_MANY_REQUESTS
    {
        warn!(
            "GitHub API rate limit or access restriction ({}); falling back to web redirect check...",
            response.status()
        );
        return check_for_updates_web_fallback().await;
    }

    if !response.status().is_success() {
        return Err(UpdateError::NetworkError(format!(
            "GitHub API returned status: {}",
            response.status()
        )));
    }

    let release: GitHubRelease = response
        .json()
        .await
        .map_err(|e| UpdateError::ParseError(e.to_string()))?;

    debug!("Latest release: {}", release.tag_name);

    // Parse versions
    let current_version = Version::parse(CURRENT_VERSION)
        .map_err(|e| UpdateError::ParseError(format!("Invalid current version: {}", e)))?;

    // Remove 'v' prefix if present
    let latest_version_str = release
        .tag_name
        .strip_prefix('v')
        .unwrap_or(&release.tag_name);
    let latest_version = Version::parse(latest_version_str)
        .map_err(|e| UpdateError::ParseError(format!("Invalid latest version: {}", e)))?;

    let update_available = latest_version > current_version;

    // Find appropriate asset for current platform
    let (download_url, asset_name, windows_update_kind) = if update_available {
        find_asset_for_platform(&release.assets)
    } else {
        (None, None, None)
    };

    Ok(UpdateInfo {
        current_version: CURRENT_VERSION.to_string(),
        latest_version: latest_version.to_string(),
        update_available,
        release_notes: release.body,
        download_url,
        asset_name,
        release_url: release.html_url,
        published_at: release.published_at,
        windows_update_kind,
    })
}

pub async fn check_for_updates_web_fallback() -> Result<UpdateInfo, UpdateError> {
    debug!("Checking for updates via web redirect fallback...");
    let web_release_url = format!("https://github.com/{}/releases/latest", GITHUB_REPO);

    let client = reqwest::Client::builder()
        .user_agent(format!("Tabular/{}", CURRENT_VERSION))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| UpdateError::NetworkError(e.to_string()))?;

    // Ikuti redirect secara manual sampai URL berbentuk `/releases/tag/<tag>`.
    // Repo yang di-rename/transfer memberi 301 dulu ke `.../releases/latest` milik
    // repo baru; mengambil segmen terakhir di hop pertama menghasilkan "latest".
    let mut current_url = web_release_url.clone();
    let mut redirect_url: Option<String> = None;
    let mut tag_name = String::new();
    for _ in 0..5 {
        let response = match client.head(&current_url).send().await {
            Ok(res) if res.status().is_redirection() => res,
            _ => client
                .get(&current_url)
                .send()
                .await
                .map_err(|e| UpdateError::NetworkError(e.to_string()))?,
        };
        if !response.status().is_redirection() {
            break;
        }
        let Some(next) = response
            .headers()
            .get(reqwest::header::LOCATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|loc| response.url().join(loc).ok())
        else {
            break;
        };
        if let Some(tag) = tag_from_release_url(next.as_str()) {
            tag_name = tag;
            redirect_url = Some(next.to_string());
            break;
        }
        current_url = next.to_string();
    }

    if tag_name.is_empty() {
        return Err(UpdateError::NetworkError(
            "GitHub API rate limit exceeded (403 Forbidden). Could not determine latest version from web fallback.".to_string(),
        ));
    }

    debug!("Latest release tag from web fallback: {}", tag_name);

    let current_version = Version::parse(CURRENT_VERSION)
        .map_err(|e| UpdateError::ParseError(format!("Invalid current version: {}", e)))?;

    let latest_version_str = tag_name.strip_prefix('v').unwrap_or(&tag_name);
    let latest_version = Version::parse(latest_version_str).map_err(|e| {
        UpdateError::ParseError(format!("Invalid latest version tag '{}': {}", tag_name, e))
    })?;

    let update_available = latest_version > current_version;
    let release_url = if let Some(loc) = redirect_url {
        loc
    } else {
        format!(
            "https://github.com/{}/releases/tag/{}",
            GITHUB_REPO, tag_name
        )
    };

    let release_notes = if update_available {
        "Note: GitHub API rate limit reached (403 Forbidden). Detailed release notes unavailable in app.\n\nPlease click 'View Release' to open GitHub and download the latest version.".to_string()
    } else {
        "You are on the latest version.".to_string()
    };

    Ok(UpdateInfo {
        current_version: CURRENT_VERSION.to_string(),
        latest_version: latest_version.to_string(),
        update_available,
        release_notes,
        download_url: None,
        asset_name: None,
        release_url,
        published_at: None,
        windows_update_kind: None,
    })
}

/// Ambil tag dari URL `https://github.com/<owner>/<repo>/releases/tag/<tag>`.
/// URL lain (mis. `.../releases/latest`) menghasilkan `None`.
fn tag_from_release_url(url: &str) -> Option<String> {
    let path = url.split(['?', '#']).next().unwrap_or(url);
    let (_, tag) = path.split_once("/releases/tag/")?;
    let tag = tag.trim_end_matches('/');
    (!tag.is_empty() && !tag.contains('/')).then(|| tag.to_string())
}

/// Returns `(download_url, asset_name, windows_update_kind)`
fn find_asset_for_platform(
    assets: &[GitHubAsset],
) -> (Option<String>, Option<String>, Option<WindowsUpdateKind>) {
    let platform = get_platform_info();

    debug!("🔍 Searching for asset matching platform: {}", platform);
    debug!("📦 Available assets:");
    for asset in assets {
        debug!("  - {}", asset.name);
    }

    // ── Windows: MSI untuk instalasi Program Files, ZIP untuk portable ───────
    #[cfg(target_os = "windows")]
    {
        let prefer_msi = std::env::current_exe()
            .map(|p| is_windows_system_install(&p.to_string_lossy()))
            .unwrap_or(true);
        match pick_windows_asset(assets, &platform, prefer_msi) {
            Some((asset, kind)) => {
                debug!("✅ Found Windows asset: {} ({:?})", asset.name, kind);
                (
                    Some(asset.browser_download_url.clone()),
                    Some(asset.name.clone()),
                    Some(kind),
                )
            }
            None => {
                warn!("❌ No matching Windows asset found");
                (None, None, None)
            }
        }
    }

    // ── macOS / Linux: path lama ───────────────────────────────────────────
    #[cfg(not(target_os = "windows"))]
    {
        for asset in assets {
            let asset_name_lower = asset.name.to_lowercase();

            if platform.matches(&asset_name_lower) {
                debug!("✅ Found matching asset: {}", asset.name);
                return (
                    Some(asset.browser_download_url.clone()),
                    Some(asset.name.clone()),
                    None,
                );
            }
        }

        // Fallback: for macOS, try to find any .dmg file
        if platform.os == "macos" {
            for asset in assets {
                if asset.name.to_lowercase().ends_with(".dmg") {
                    warn!("🔄 Using fallback .dmg asset: {}", asset.name);
                    return (
                        Some(asset.browser_download_url.clone()),
                        Some(asset.name.clone()),
                        None,
                    );
                }
            }
        }

        warn!("❌ No matching asset found for platform: {}", platform);
        (None, None, None)
    }
}

/// Apakah exe terpasang di folder sistem (Program Files dsb.), yaitu instalasi
/// MSI? Instalasi portable (folder user) harus di-update dari ZIP, bukan MSI.
pub fn is_windows_system_install(exe_path: &str) -> bool {
    let p = exe_path.to_lowercase().replace('/', "\\");
    [":\\program files", ":\\windows\\", ":\\programdata\\"]
        .iter()
        .any(|marker| p.contains(marker))
}

/// Pilih asset Windows. Urutan jenis: MSI > ZIP > EXE untuk instalasi MSI,
/// ZIP > EXE > MSI untuk portable. Per jenis, asset dengan arch yang cocok
/// didahulukan; fallback hanya asset tanpa penanda arch (bukan arch lain).
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn pick_windows_asset<'a>(
    assets: &'a [GitHubAsset],
    platform: &PlatformInfo,
    prefer_msi: bool,
) -> Option<(&'a GitHubAsset, WindowsUpdateKind)> {
    let order: [(&str, WindowsUpdateKind); 3] = if prefer_msi {
        [
            (".msi", WindowsUpdateKind::Msi),
            (".zip", WindowsUpdateKind::Zip),
            (".exe", WindowsUpdateKind::Exe),
        ]
    } else {
        [
            (".zip", WindowsUpdateKind::Zip),
            (".exe", WindowsUpdateKind::Exe),
            (".msi", WindowsUpdateKind::Msi),
        ]
    };
    let arch_neutral = |n: &str| {
        !["x86_64", "amd64", "aarch64", "arm64"]
            .iter()
            .any(|a| n.contains(a))
    };
    for (ext, kind) in order {
        let candidates = || {
            assets.iter().filter(move |a| {
                let n = a.name.to_lowercase();
                n.ends_with(ext) && n.contains("windows")
            })
        };
        let found = candidates()
            .find(|a| platform.arch_matches(&a.name.to_lowercase()))
            .or_else(|| candidates().find(|a| arch_neutral(&a.name.to_lowercase())));
        if let Some(asset) = found {
            return Some((asset, kind));
        }
    }
    None
}

#[derive(Debug)]
struct PlatformInfo {
    os: &'static str,
    arch: &'static str,
}

impl PlatformInfo {
    /// Apakah nama asset cocok dengan arch saat ini?
    fn arch_matches(&self, asset_name: &str) -> bool {
        match self.arch {
            "x86_64" => asset_name.contains("x86_64") || asset_name.contains("amd64"),
            "aarch64" => asset_name.contains("aarch64") || asset_name.contains("arm64"),
            _ => true,
        }
    }

    /// Cocokkan nama asset dengan platform (macOS/Linux legacy). Di Windows
    /// hanya dipakai tes; pemilihan asset Windows lewat `pick_windows_asset`.
    #[cfg_attr(target_os = "windows", allow(dead_code))]
    fn matches(&self, asset_name: &str) -> bool {
        let os_matches = match self.os {
            "macos" => {
                asset_name.contains("macos")
                    || asset_name.contains("darwin")
                    || asset_name.ends_with(".dmg")
                    || (asset_name.starts_with("tabular") && asset_name.ends_with(".dmg"))
            }
            "linux" => asset_name.contains("linux"),
            "windows" => {
                asset_name.contains("windows")
                    || asset_name.contains(".exe")
                    || asset_name.contains(".msi")
            }
            _ => false,
        };

        // For macOS .dmg files, we don't require architecture-specific naming
        if self.os == "macos" && asset_name.ends_with(".dmg") {
            return true;
        }

        let arch_matches = self.arch_matches(asset_name);

        os_matches && (arch_matches || asset_name.ends_with(".dmg"))
    }
}

impl fmt::Display for PlatformInfo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}-{}", self.os, self.arch)
    }
}

fn get_platform_info() -> PlatformInfo {
    let os = if cfg!(target_os = "macos") {
        "macos"
    } else if cfg!(target_os = "linux") {
        "linux"
    } else if cfg!(target_os = "windows") {
        "windows"
    } else {
        "unknown"
    };

    let arch = if cfg!(target_arch = "x86_64") {
        "x86_64"
    } else if cfg!(target_arch = "aarch64") {
        "aarch64"
    } else {
        "unknown"
    };

    PlatformInfo { os, arch }
}

/// Whether this build may offer to update itself.
///
/// False on iOS: App Store Review Guideline 2.5.2 forbids an app downloading
/// and installing its own executable code, and pointing a reviewer at GitHub
/// Releases to get a build reads as distribution outside the App Store. On iOS
/// the App Store is the only update channel, so every updater surface — the
/// "Check for Updates" menu item, the Update preferences tab, the startup
/// auto-check and the update dialog — is hidden behind this flag.
pub const SELF_UPDATE_SUPPORTED: bool = !cfg!(any(target_os = "ios", target_os = "android"));

pub fn open_url(url: &str) {
    // Platform matrix lives in `crate::url_opener` so iOS cannot be forgotten
    // again; this wrapper keeps the infallible signature its callers expect.
    if let Err(e) = crate::url_opener::open_url(url) {
        error!("Failed to open URL: {}", e);
    }
}

pub fn open_release_page(update_info: &UpdateInfo) {
    open_url(&update_info.release_url);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tag_from_release_url_ignores_latest_redirect() {
        assert_eq!(
            tag_from_release_url("https://github.com/cmjcode/tabular/releases/tag/v1.11.3"),
            Some("v1.11.3".to_string())
        );
        assert_eq!(
            tag_from_release_url("https://github.com/cmjcode/tabular/releases/latest"),
            None
        );
        assert_eq!(
            tag_from_release_url("https://github.com/o/r/releases/tag/v2.0.0/?x=1"),
            Some("v2.0.0".to_string())
        );
        assert_eq!(
            tag_from_release_url("https://github.com/o/r/releases"),
            None
        );
    }

    #[test]
    fn test_platform_matching_legacy() {
        let macos_arm = PlatformInfo {
            os: "macos",
            arch: "aarch64",
        };
        assert!(macos_arm.matches("tabular-0.3.0-macos-aarch64.dmg"));
        assert!(macos_arm.matches("tabular-darwin-arm64.tar.gz"));
        assert!(!macos_arm.matches("tabular-linux-x86_64.tar.gz"));

        let linux_x64 = PlatformInfo {
            os: "linux",
            arch: "x86_64",
        };
        assert!(linux_x64.matches("tabular-0.3.0-linux-x86_64.tar.gz"));
        assert!(!linux_x64.matches("tabular-0.3.0-windows-x86_64.zip"));
    }

    #[test]
    fn test_arch_matches() {
        let win_x64 = PlatformInfo {
            os: "windows",
            arch: "x86_64",
        };
        assert!(win_x64.arch_matches("tabular-0.10.5-windows-x86_64.msi"));
        assert!(win_x64.arch_matches("tabular-x86_64-pc-windows-msvc.zip"));
        assert!(!win_x64.arch_matches("tabular-aarch64-pc-windows-msvc.zip"));

        let win_arm = PlatformInfo {
            os: "windows",
            arch: "aarch64",
        };
        assert!(win_arm.arch_matches("tabular-0.10.5-windows-aarch64.msi"));
        assert!(!win_arm.arch_matches("tabular-0.10.5-windows-x86_64.msi"));
    }

    fn asset(name: &str) -> GitHubAsset {
        GitHubAsset {
            name: name.to_string(),
            browser_download_url: format!("https://example.invalid/{}", name),
        }
    }

    #[test]
    fn windows_asset_follows_install_type() {
        let assets = vec![
            asset("Tabular-1.8.0-windows-aarch64.msi"),
            asset("tabular-1.8.0-windows-aarch64.zip"),
            asset("Tabular-1.8.0-windows-x86_64.msi"),
            asset("tabular-1.8.0-windows-x86_64.zip"),
            asset("tabular-x86_64-unknown-linux-gnu.tar.gz"),
        ];
        let x64 = PlatformInfo {
            os: "windows",
            arch: "x86_64",
        };
        let (a, k) = pick_windows_asset(&assets, &x64, true).unwrap();
        assert_eq!(
            (a.name.as_str(), k),
            ("Tabular-1.8.0-windows-x86_64.msi", WindowsUpdateKind::Msi)
        );
        let (a, k) = pick_windows_asset(&assets, &x64, false).unwrap();
        assert_eq!(
            (a.name.as_str(), k),
            ("tabular-1.8.0-windows-x86_64.zip", WindowsUpdateKind::Zip)
        );

        // Arch lain tidak pernah dipilih sebagai fallback.
        let only_arm = vec![asset("tabular-1.8.0-windows-aarch64.zip")];
        assert!(pick_windows_asset(&only_arm, &x64, false).is_none());
    }

    #[test]
    fn detects_windows_system_install() {
        assert!(is_windows_system_install(
            r"C:\Program Files\Tabular\Tabular.exe"
        ));
        assert!(is_windows_system_install(
            r"D:\Program Files (x86)\Tabular\Tabular.exe"
        ));
        assert!(!is_windows_system_install(r"C:\Users\me\Tools\tabular.exe"));
    }

    #[test]
    fn test_version_parsing() {
        let v1 = Version::parse("0.3.0").unwrap();
        let v2 = Version::parse("0.4.0").unwrap();
        assert!(v2 > v1);
    }

    #[test]
    fn test_update_error_formatting() {
        let err_403 =
            UpdateError::NetworkError("GitHub API returned status: 403 Forbidden".to_string());
        assert!(err_403.to_string().contains("403 Forbidden"));
        assert!(
            err_403
                .to_string()
                .contains("https://github.com/tabular-id/tabular/releases")
        );

        let err_generic = UpdateError::NetworkError("Connection refused".to_string());
        assert_eq!(err_generic.to_string(), "Network error: Connection refused");
    }
}
