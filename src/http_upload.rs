//! Cache ukuran file upload untuk body Binary/multipart. `metadata` dibaca di
//! thread latar; render hanya membaca cache.

use std::sync::{Arc, Mutex};

/// Ukuran file upload per path. `std::fs::metadata` dijalankan sekali per
/// path di thread latar; render hanya membaca cache. Path yang dipilih ulang
/// dilupakan dulu supaya ukurannya dibaca lagi.
#[derive(Clone, Default)]
pub struct UploadSizes {
    inner: Arc<Mutex<std::collections::HashMap<std::path::PathBuf, UploadSize>>>,
}

/// Ukuran satu file upload.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UploadSize {
    /// Masih dibaca di thread latar.
    Pending,
    Bytes(u64),
    /// File tidak ada atau tidak terbaca.
    Missing,
}

impl std::fmt::Debug for UploadSizes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("UploadSizes")
    }
}

impl UploadSizes {
    /// Ukuran dari cache; path baru dibaca di thread latar lalu `repaint`
    /// dipanggil saat hasilnya ada.
    pub fn get(&self, path: &std::path::Path, repaint: impl Fn() + Send + 'static) -> UploadSize {
        let Ok(mut map) = self.inner.lock() else {
            return UploadSize::Missing;
        };
        if let Some(size) = map.get(path) {
            return *size;
        }
        map.insert(path.to_path_buf(), UploadSize::Pending);
        drop(map);
        let inner = self.inner.clone();
        let owned = path.to_path_buf();
        let spawned = std::thread::Builder::new()
            .name("http-upload-stat".into())
            .spawn(move || {
                let size = match std::fs::metadata(&owned) {
                    Ok(m) if m.is_file() => UploadSize::Bytes(m.len()),
                    _ => UploadSize::Missing,
                };
                if let Ok(mut map) = inner.lock() {
                    map.insert(owned, size);
                }
                repaint();
            });
        if let Err(e) = spawned {
            log::warn!("[HTTP] could not read the upload file size: {e}");
            if let Ok(mut map) = self.inner.lock() {
                map.insert(path.to_path_buf(), UploadSize::Missing);
            }
            return UploadSize::Missing;
        }
        UploadSize::Pending
    }

    /// Lupakan ukuran path (dipanggil saat file dipilih ulang).
    pub fn forget(&self, path: &std::path::Path) {
        if let Ok(mut map) = self.inner.lock() {
            map.remove(path);
        }
    }
}
