//! Matriks variabel environment per project: kunci × environment dari
//! environment project (`Project::environments`) dan file `.env*` di
//! repository project. Menunjukkan kunci yang hilang, nilai yang berbeda,
//! dan secret di file biasa tanpa pernah menyimpan nilai secret.
//!
//! Nilai dibandingkan lewat sidik SHA-256 bergaram per sesi ([`Salt`]);
//! nilai secret hanya dibaca saat dibutuhkan (sidik, reveal satu sel,
//! salin) dan tidak disimpan di struktur matriks. Headless: tidak bergantung
//! pada `egui`/`window_egui`.

pub mod collect;
pub mod committed;
pub mod matrix;
pub mod write;

use sha2::{Digest, Sha256};

/// Garam acak per sesi untuk sidik nilai.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Salt([u8; 16]);

impl std::fmt::Debug for Salt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Salt(..)")
    }
}

impl Salt {
    pub fn random() -> Self {
        Salt(*uuid::Uuid::new_v4().as_bytes())
    }

    /// Garam tetap (tes).
    pub fn fixed(bytes: [u8; 16]) -> Self {
        Salt(bytes)
    }

    /// Sidik nilai: 16 byte pertama SHA-256(garam || nilai).
    pub fn fingerprint(&self, value: &str) -> Fingerprint {
        let mut h = Sha256::new();
        h.update(self.0);
        h.update(value.as_bytes());
        let digest = h.finalize();
        let mut out = [0u8; 16];
        out.copy_from_slice(&digest[..16]);
        Fingerprint(out)
    }
}

/// Sidik nilai (tidak bisa dibalik tanpa garam sesi).
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Fingerprint([u8; 16]);

impl std::fmt::Debug for Fingerprint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Fingerprint({:02x}{:02x}..)", self.0[0], self.0[1])
    }
}

/// Kunci untuk mencocokkan baris: tanpa `export `, huruf besar (kunci yang
/// hanya berbeda huruf besar/kecil dianggap sama, seperti di Windows).
pub fn normalize_key(key: &str) -> String {
    let k = key.trim();
    let k = k.strip_prefix("export ").unwrap_or(k).trim();
    k.to_ascii_uppercase()
}

/// Folder sementara untuk tes; dihapus saat di-drop.
#[cfg(test)]
pub struct TestDir(std::path::PathBuf);

#[cfg(test)]
impl TestDir {
    // Sengaja tanpa `Default`: `new` membuat folder di disk.
    #[allow(clippy::new_without_default)]
    pub fn new() -> Self {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static N: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "tabular-env-matrix-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create test dir");
        Self(dir)
    }

    pub fn path(&self) -> &std::path::Path {
        &self.0
    }

    /// Tulis file relatif (folder dibuat).
    pub fn write(&self, rel: &str, text: &str) {
        let p = self.0.join(rel);
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent).expect("mkdir");
        }
        std::fs::write(p, text).expect("write");
    }
}

#[cfg(test)]
impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fingerprints_depend_on_salt_and_value() {
        let a = Salt::fixed([1; 16]);
        let b = Salt::fixed([2; 16]);
        assert_eq!(a.fingerprint("x"), a.fingerprint("x"));
        assert_ne!(a.fingerprint("x"), a.fingerprint("y"));
        assert_ne!(a.fingerprint("x"), b.fingerprint("x"));
        assert!(!format!("{:?}", a.fingerprint("secret")).contains("secret"));
    }

    #[test]
    fn keys_normalize_case_and_export() {
        assert_eq!(normalize_key("export db_host"), "DB_HOST");
        assert_eq!(normalize_key(" Db_Host "), "DB_HOST");
    }
}
