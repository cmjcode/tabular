//! Single place that knows how to hand a URL to the platform browser.
//!
//! This used to be duplicated in `self_update::open_url` and
//! `sync::auth::open_url`, and *both* copies fell through to a no-op / error on
//! iOS. That silently broke OAuth sign-in on iPad: `start_oauth_flow` would
//! open nothing, the ticket poller would spin for its full 180s window, and the
//! UI sat on "Opening browser…" forever. Keep the platform matrix here so a new
//! target can only be missed once.

use log::debug;

/// Open `url` in the user's default browser.
///
/// Returns `Err` with a human-readable reason when the platform refused or has
/// no way to open a browser — callers decide whether that is fatal.
pub fn open_url(url: &str) -> Result<(), String> {
    debug!("Opening URL: {}", url);
    open_url_impl(url)
}

/// Buka folder di file manager OS (Finder, Windows Explorer, atau file
/// manager bawaan desktop Linux).
pub fn open_folder(path: &std::path::Path) -> Result<(), String> {
    if !path.is_dir() {
        return Err(format!("Folder not found: {}", path.display()));
    }
    debug!("Opening folder: {}", path.display());
    open_folder_impl(path)
}

#[cfg(target_os = "macos")]
fn open_folder_impl(path: &std::path::Path) -> Result<(), String> {
    std::process::Command::new("open")
        .arg(path)
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

#[cfg(target_os = "linux")]
fn open_folder_impl(path: &std::path::Path) -> Result<(), String> {
    std::process::Command::new("xdg-open")
        .arg(path)
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

#[cfg(target_os = "windows")]
fn open_folder_impl(path: &std::path::Path) -> Result<(), String> {
    // Explorer mengembalikan exit code 1 walau berhasil, jadi cukup cek spawn.
    std::process::Command::new("explorer")
        .arg(path)
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// iPadOS tidak bisa membuka folder aplikasi di Files; share sheet menawarkan
/// "Save to Files", AirDrop, dan aplikasi lain.
#[cfg(target_os = "ios")]
fn open_folder_impl(path: &std::path::Path) -> Result<(), String> {
    crate::platform_ios_dialogs::share_file(path)
}

#[cfg(not(any(
    target_os = "macos",
    target_os = "linux",
    target_os = "windows",
    target_os = "ios"
)))]
fn open_folder_impl(_path: &std::path::Path) -> Result<(), String> {
    Err("Opening folders is not supported on this platform".to_string())
}

#[cfg(target_os = "macos")]
fn open_url_impl(url: &str) -> Result<(), String> {
    std::process::Command::new("open")
        .arg(url)
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

#[cfg(target_os = "linux")]
fn open_url_impl(url: &str) -> Result<(), String> {
    std::process::Command::new("xdg-open")
        .arg(url)
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

#[cfg(target_os = "windows")]
fn open_url_impl(url: &str) -> Result<(), String> {
    // The empty "" is the window-title argument `start` expects; without it a
    // quoted URL is treated as the title and nothing opens.
    std::process::Command::new("cmd")
        .args(["/C", "start", "", url])
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// iOS has no subprocess to shell out to — the only supported route is
/// `-[UIApplication openURL:options:completionHandler:]`, which must be called
/// on the main thread. egui's update loop *is* the main thread on iOS, so the
/// sign-in button path satisfies that; anything else is rejected rather than
/// risking a UIKit main-thread assertion.
#[cfg(target_os = "ios")]
fn open_url_impl(url: &str) -> Result<(), String> {
    // objc2 0.2.x keeps MainThreadMarker in objc2-foundation; it only moves to
    // the objc2 root in 0.6, which winit does not pin us to.
    use objc2_foundation::{MainThreadMarker, NSDictionary, NSString, NSURL};
    use objc2_ui_kit::UIApplication;

    // `openURL:` menolak berkas di sandbox tanpa memberi tahu siapa pun.
    if let Some(path) = local_path(url) {
        return crate::platform_ios_dialogs::share_file(&path);
    }

    let mtm = MainThreadMarker::new()
        .ok_or_else(|| "openURL must be called from the main thread".to_string())?;

    let ns_string = NSString::from_str(url);
    let ns_url = unsafe { NSURL::URLWithString(&ns_string) }
        .ok_or_else(|| format!("Not a valid URL: {url}"))?;

    let app = UIApplication::sharedApplication(mtm);
    let options = NSDictionary::new();
    unsafe { app.openURL_options_completionHandler(&ns_url, &options, None) };

    Ok(())
}

#[cfg(not(any(
    target_os = "macos",
    target_os = "linux",
    target_os = "windows",
    target_os = "ios"
)))]
fn open_url_impl(url: &str) -> Result<(), String> {
    // Android: belum ada jembatan ke Intent.ACTION_VIEW; catat saja agar tidak panic.
    #[cfg(target_os = "android")]
    log::warn!("[ANDROID] open_url not supported yet; url: {url}");
    #[cfg(not(target_os = "android"))]
    let _ = url;
    Err("Cannot open browser on this platform".to_string())
}

/// Path bila `url` adalah berkas lokal: `file://...` atau path absolut polos.
#[cfg(any(test, target_os = "ios"))]
fn local_path(url: &str) -> Option<std::path::PathBuf> {
    if let Some(path) = url.strip_prefix("file://") {
        // Pemanggil menyusun URL dari path mentah maupun yang sudah di-encode.
        let raw = std::path::PathBuf::from(path);
        if raw.exists() {
            return Some(raw);
        }
        let decoded = percent_encoding::percent_decode_str(path).decode_utf8_lossy();
        return Some(std::path::PathBuf::from(decoded.into_owned()));
    }
    url.starts_with('/').then(|| std::path::PathBuf::from(url))
}

#[cfg(test)]
mod tests {
    use super::local_path;
    use std::path::PathBuf;

    #[test]
    fn only_files_are_local() {
        assert_eq!(
            local_path("/a/b c.html"),
            Some(PathBuf::from("/a/b c.html"))
        );
        assert_eq!(
            local_path("file:///no/b%20c.html"),
            Some(PathBuf::from("/no/b c.html"))
        );
        assert_eq!(local_path("https://example.com/a"), None);
        assert_eq!(local_path("tabular://x"), None);
    }
}
