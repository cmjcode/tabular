//! Profil SSH dan profil kredensial yang bisa dipakai banyak koneksi.
//!
//! Profil disimpan di `connections.db` (`ssh_profiles`,
//! `credential_profiles`); password-nya hanya lewat [`crate::secrets`] dan
//! kolomnya berisi `SECRET_SENTINEL`. Koneksi hanya menyimpan
//! `ssh_profile_id` / `credential_profile_id`; nilai profil disalin ke
//! `ConnectionConfig` saat koneksi dimuat ([`apply_profiles`]), sehingga
//! tunnel, pool dan driver tidak perlu tahu soal profil.
//!
//! Profil tidak pernah diserialisasi ke agent, MCP, peer sync atau session.

use sqlx::{Row, SqlitePool};

use crate::models::enums::SshAuthMethod;
use crate::models::structs::ConnectionConfig;
use crate::secrets;
use crate::ssh_tunnel::is_key_text;

/// Profil SSH (bastion).
#[derive(Clone, PartialEq, Default)]
pub struct SshProfile {
    pub id: Option<i64>,
    pub name: String,
    pub host: String,
    pub port: String,
    pub username: String,
    pub auth_method: SshAuthMethod,
    /// Path private key (dipakai sebagai `ssh -i`).
    pub private_key_path: String,
    /// Hanya di memori; di disk lewat secret store.
    pub password: String,
    pub jump_host: String,
    pub accept_unknown_host_keys: bool,
}

/// Profil kredensial database (username + password).
#[derive(Clone, PartialEq, Default)]
pub struct CredentialProfile {
    pub id: Option<i64>,
    pub name: String,
    pub username: String,
    /// Hanya di memori; di disk lewat secret store.
    pub password: String,
    /// Perintah yang mencetak password ke stdout (1Password, Vault, token IAM
    /// RDS). Bila diisi, menggantikan `password`. Bukan rahasia, jadi
    /// disimpan apa adanya di `credential_profiles`.
    pub password_command: String,
}

fn mask(s: &str) -> &'static str {
    if s.is_empty() { "" } else { "***" }
}

// Debug manual: password tidak boleh muncul di log.
impl std::fmt::Debug for SshProfile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SshProfile")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("host", &self.host)
            .field("port", &self.port)
            .field("username", &self.username)
            .field("auth_method", &self.auth_method)
            .field(
                "private_key_path",
                &if is_key_text(&self.private_key_path) {
                    "***"
                } else {
                    &self.private_key_path
                },
            )
            .field("password", &mask(&self.password))
            .field("jump_host", &self.jump_host)
            .field("accept_unknown_host_keys", &self.accept_unknown_host_keys)
            .finish()
    }
}

impl std::fmt::Debug for CredentialProfile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CredentialProfile")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("username", &self.username)
            .field("password", &mask(&self.password))
            .field("password_command", &self.password_command)
            .finish()
    }
}

/// Profil masih dipakai koneksi lain; isinya nama koneksi tersebut.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("Profile is used by: {}", .0.join(", "))]
pub struct ProfileInUse(pub Vec<String>);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DeleteProfileError {
    #[error(transparent)]
    InUse(#[from] ProfileInUse),
    #[error("Could not delete the profile: {0}")]
    Store(String),
}

pub fn ssh_secret_name(profile_id: i64) -> String {
    format!("ssh_profile:{profile_id}:password")
}

/// Isi kunci privat yang diimpor di iPhone/iPad. Path berkas tetap di kolomnya.
pub fn ssh_key_secret_name(profile_id: i64) -> String {
    format!("ssh_profile:{profile_id}:private_key")
}

pub fn credential_secret_name(profile_id: i64) -> String {
    format!("credential_profile:{profile_id}:password")
}

/// Pembaca rahasia: `(nama, nilai kolom) -> nilai asli`.
type Resolve<'a> = &'a (dyn Fn(&str, &str) -> String + Sync);
/// Penyimpan rahasia: `(nama, nilai) -> nilai untuk kolom`.
type Store<'a> = &'a (dyn Fn(&str, &str) -> String + Sync);

/// Buat tabel profil dan kolom id profil di `connections` bila belum ada.
/// Aman dipanggil berulang.
pub async fn ensure_schema(pool: &SqlitePool) {
    for sql in [
        "CREATE TABLE IF NOT EXISTS ssh_profiles (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            name TEXT NOT NULL,
            host TEXT NOT NULL,
            port TEXT NOT NULL DEFAULT '22',
            username TEXT NOT NULL DEFAULT '',
            auth_method TEXT NOT NULL DEFAULT 'key',
            private_key_path TEXT NOT NULL DEFAULT '',
            password TEXT NOT NULL DEFAULT '',
            jump_host TEXT NOT NULL DEFAULT '',
            accept_unknown_host_keys INTEGER NOT NULL DEFAULT 0
        )",
        "CREATE TABLE IF NOT EXISTS credential_profiles (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            name TEXT NOT NULL,
            username TEXT NOT NULL DEFAULT '',
            password TEXT NOT NULL DEFAULT ''
        )",
    ] {
        if let Err(e) = sqlx::query(sql).execute(pool).await {
            log::warn!("[PROFILES] schema: {e}");
        }
    }
    // Kolom sudah ada → ALTER gagal; itu normal.
    for sql in [
        "ALTER TABLE connections ADD COLUMN ssh_profile_id INTEGER DEFAULT NULL",
        "ALTER TABLE connections ADD COLUMN credential_profile_id INTEGER DEFAULT NULL",
        "ALTER TABLE credential_profiles ADD COLUMN password_command TEXT NOT NULL DEFAULT ''",
        "ALTER TABLE connections ADD COLUMN tunnel_command TEXT NOT NULL DEFAULT ''",
    ] {
        let _ = sqlx::query(sql).execute(pool).await;
    }
}

pub async fn list_ssh_profiles(pool: &SqlitePool) -> Result<Vec<SshProfile>, String> {
    list_ssh_profiles_with(pool, &secrets::resolve_readonly).await
}

pub async fn list_ssh_profiles_with(
    pool: &SqlitePool,
    resolve: Resolve<'_>,
) -> Result<Vec<SshProfile>, String> {
    ensure_schema(pool).await;
    let rows = sqlx::query(
        "SELECT id, name, host, port, username, auth_method, private_key_path, password, \
         jump_host, accept_unknown_host_keys FROM ssh_profiles ORDER BY name COLLATE NOCASE",
    )
    .fetch_all(pool)
    .await
    .map_err(|e| e.to_string())?;
    Ok(rows
        .iter()
        .map(|r| {
            let id: i64 = r.get("id");
            let stored: String = r.get("password");
            let key: String = r.get("private_key_path");
            SshProfile {
                id: Some(id),
                name: r.get("name"),
                host: r.get("host"),
                port: r.get("port"),
                username: r.get("username"),
                auth_method: SshAuthMethod::from_db_value(&r.get::<String, _>("auth_method")),
                private_key_path: resolve(&ssh_key_secret_name(id), &key),
                password: resolve(&ssh_secret_name(id), &stored),
                jump_host: r.get("jump_host"),
                accept_unknown_host_keys: r.get::<i64, _>("accept_unknown_host_keys") != 0,
            }
        })
        .collect())
}

pub async fn save_ssh_profile(pool: &SqlitePool, p: &SshProfile) -> Result<i64, String> {
    save_ssh_profile_with(pool, p, &secrets::store_or_keep).await
}

pub async fn save_ssh_profile_with(
    pool: &SqlitePool,
    p: &SshProfile,
    store: Store<'_>,
) -> Result<i64, String> {
    ensure_schema(pool).await;
    if p.name.trim().is_empty() || p.host.trim().is_empty() {
        return Err("An SSH profile needs a name and a host".to_string());
    }
    let port = if p.port.trim().is_empty() {
        "22"
    } else {
        p.port.trim()
    };
    // Isi kunci tidak pernah ditulis langsung ke kolom; lihat akhir fungsi ini.
    let key = p.private_key_path.trim();
    let key_path = if is_key_text(key) { "" } else { key };
    let id = match p.id {
        Some(id) => {
            sqlx::query(
                "UPDATE ssh_profiles SET name = ?, host = ?, port = ?, username = ?, \
                 auth_method = ?, private_key_path = ?, jump_host = ?, \
                 accept_unknown_host_keys = ? WHERE id = ?",
            )
            .bind(p.name.trim())
            .bind(p.host.trim())
            .bind(port)
            .bind(p.username.trim())
            .bind(p.auth_method.as_db_value())
            .bind(key_path)
            .bind(p.jump_host.trim())
            .bind(i64::from(p.accept_unknown_host_keys))
            .bind(id)
            .execute(pool)
            .await
            .map_err(|e| e.to_string())?;
            id
        }
        None => sqlx::query(
            "INSERT INTO ssh_profiles (name, host, port, username, auth_method, \
             private_key_path, password, jump_host, accept_unknown_host_keys) \
             VALUES (?, ?, ?, ?, ?, ?, '', ?, ?)",
        )
        .bind(p.name.trim())
        .bind(p.host.trim())
        .bind(port)
        .bind(p.username.trim())
        .bind(p.auth_method.as_db_value())
        .bind(key_path)
        .bind(p.jump_host.trim())
        .bind(i64::from(p.accept_unknown_host_keys))
        .execute(pool)
        .await
        .map_err(|e| e.to_string())?
        .last_insert_rowid(),
    };
    // Rahasia ditulis setelah id diketahui; kolom berisi sentinel.
    let column = store(&ssh_secret_name(id), &p.password);
    let key_column = if key_path.is_empty() {
        store(&ssh_key_secret_name(id), key)
    } else {
        // Path menggantikan kunci yang dulu diimpor.
        store(&ssh_key_secret_name(id), "");
        key_path.to_string()
    };
    sqlx::query("UPDATE ssh_profiles SET password = ?, private_key_path = ? WHERE id = ?")
        .bind(column)
        .bind(key_column)
        .bind(id)
        .execute(pool)
        .await
        .map_err(|e| e.to_string())?;
    Ok(id)
}

/// Nama koneksi yang memakai profil di `column`.
async fn users_of(pool: &SqlitePool, column: &str, id: i64) -> Result<Vec<String>, String> {
    // `column` hanya salah satu dari dua konstanta di bawah, bukan input pengguna.
    let sql = format!("SELECT name FROM connections WHERE {column} = ? ORDER BY name");
    let rows = sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(id)
        .fetch_all(pool)
        .await
        .map_err(|e| e.to_string())?;
    Ok(rows.iter().map(|r| r.get::<String, _>("name")).collect())
}

async fn delete_profile(
    pool: &SqlitePool,
    table: &str,
    column: &str,
    id: i64,
    secret: &str,
) -> Result<(), DeleteProfileError> {
    ensure_schema(pool).await;
    let users = users_of(pool, column, id)
        .await
        .map_err(DeleteProfileError::Store)?;
    if !users.is_empty() {
        return Err(ProfileInUse(users).into());
    }
    // `table` hanya konstanta internal.
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "DELETE FROM {table} WHERE id = ?"
    )))
    .bind(id)
    .execute(pool)
    .await
    .map_err(|e| DeleteProfileError::Store(e.to_string()))?;
    secrets::delete_secret(secret);
    Ok(())
}

pub async fn delete_ssh_profile(pool: &SqlitePool, id: i64) -> Result<(), DeleteProfileError> {
    delete_profile(
        pool,
        "ssh_profiles",
        "ssh_profile_id",
        id,
        &ssh_secret_name(id),
    )
    .await?;
    secrets::delete_secret(&ssh_key_secret_name(id));
    Ok(())
}

pub async fn list_credential_profiles(pool: &SqlitePool) -> Result<Vec<CredentialProfile>, String> {
    list_credential_profiles_with(pool, &secrets::resolve_readonly).await
}

pub async fn list_credential_profiles_with(
    pool: &SqlitePool,
    resolve: Resolve<'_>,
) -> Result<Vec<CredentialProfile>, String> {
    ensure_schema(pool).await;
    let rows = sqlx::query(
        "SELECT id, name, username, password, COALESCE(password_command, '') AS password_command \
         FROM credential_profiles ORDER BY name COLLATE NOCASE",
    )
    .fetch_all(pool)
    .await
    .map_err(|e| e.to_string())?;
    Ok(rows
        .iter()
        .map(|r| {
            let id: i64 = r.get("id");
            let stored: String = r.get("password");
            CredentialProfile {
                id: Some(id),
                name: r.get("name"),
                username: r.get("username"),
                password: resolve(&credential_secret_name(id), &stored),
                password_command: r.get("password_command"),
            }
        })
        .collect())
}

pub async fn save_credential_profile(
    pool: &SqlitePool,
    p: &CredentialProfile,
) -> Result<i64, String> {
    save_credential_profile_with(pool, p, &secrets::store_or_keep).await
}

pub async fn save_credential_profile_with(
    pool: &SqlitePool,
    p: &CredentialProfile,
    store: Store<'_>,
) -> Result<i64, String> {
    ensure_schema(pool).await;
    if p.name.trim().is_empty() {
        return Err("A credential profile needs a name".to_string());
    }
    let id = match p.id {
        Some(id) => {
            sqlx::query(
                "UPDATE credential_profiles SET name = ?, username = ?, password_command = ? \
                 WHERE id = ?",
            )
            .bind(p.name.trim())
            .bind(p.username.trim())
            .bind(p.password_command.trim())
            .bind(id)
            .execute(pool)
            .await
            .map_err(|e| e.to_string())?;
            id
        }
        None => sqlx::query(
            "INSERT INTO credential_profiles (name, username, password, password_command) \
             VALUES (?, ?, '', ?)",
        )
        .bind(p.name.trim())
        .bind(p.username.trim())
        .bind(p.password_command.trim())
        .execute(pool)
        .await
        .map_err(|e| e.to_string())?
        .last_insert_rowid(),
    };
    let column = store(&credential_secret_name(id), &p.password);
    sqlx::query("UPDATE credential_profiles SET password = ? WHERE id = ?")
        .bind(column)
        .bind(id)
        .execute(pool)
        .await
        .map_err(|e| e.to_string())?;
    Ok(id)
}

pub async fn delete_credential_profile(
    pool: &SqlitePool,
    id: i64,
) -> Result<(), DeleteProfileError> {
    delete_profile(
        pool,
        "credential_profiles",
        "credential_profile_id",
        id,
        &credential_secret_name(id),
    )
    .await
}

fn norm_port(p: &str) -> &str {
    match p.trim() {
        "" => "22",
        p => p,
    }
}

/// Profil SSH dengan host (tanpa beda huruf besar/kecil), port dan user sama.
pub fn find_matching_ssh_profile<'a>(
    profiles: &'a [SshProfile],
    host: &str,
    port: &str,
    username: &str,
) -> Option<&'a SshProfile> {
    profiles.iter().find(|p| {
        p.host.trim().eq_ignore_ascii_case(host.trim())
            && norm_port(&p.port) == norm_port(port)
            && p.username.trim() == username.trim()
    })
}

// ─── Menerapkan profil ke koneksi ───────────────────────────────────────────

/// Simpan perintah tunnel koneksi (kolom `connections.tunnel_command`).
pub async fn save_tunnel_command(
    pool: &SqlitePool,
    connection_id: i64,
    command: &str,
) -> Result<(), String> {
    ensure_schema(pool).await;
    sqlx::query("UPDATE connections SET tunnel_command = ? WHERE id = ?")
        .bind(command.trim())
        .bind(connection_id)
        .execute(pool)
        .await
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// Salin nilai profil ke config. Error bila rahasia profil SSH berbasis
/// password tidak bisa dibaca (tunnel tidak boleh dicoba dengan password
/// kosong).
pub fn apply_profiles(
    cfg: &mut ConnectionConfig,
    ssh: Option<&SshProfile>,
    cred: Option<&CredentialProfile>,
) -> Result<(), String> {
    if let Some(p) = ssh {
        cfg.ssh_enabled = true;
        cfg.ssh_host = p.host.clone();
        cfg.ssh_port = norm_port(&p.port).to_string();
        cfg.ssh_username = p.username.clone();
        cfg.ssh_auth_method = p.auth_method;
        cfg.ssh_private_key = p.private_key_path.clone();
        cfg.ssh_password = p.password.clone();
        cfg.ssh_jump_host = p.jump_host.clone();
        cfg.ssh_accept_unknown_host_keys = p.accept_unknown_host_keys;
    }
    if let Some(c) = cred {
        cfg.username = c.username.clone();
        cfg.password = c.password.clone();
        // Password dari perintah diambil saat pool dibuat (`credential_command`).
        cfg.password_command = c.password_command.trim().to_string();
    }
    if let Some(p) = ssh
        && p.auth_method == SshAuthMethod::Password
        && p.password.is_empty()
    {
        return Err(format!("SSH profile '{}' password unavailable", p.name));
    }
    Ok(())
}

/// Salinan config untuk disimpan: password milik profil yang ditautkan
/// dikosongkan, sehingga rahasia profil hanya ada di bawah nama profil.
pub fn without_profile_secrets(cfg: &ConnectionConfig) -> ConnectionConfig {
    let mut out = cfg.clone();
    if out.ssh_profile_id.is_some() {
        out.ssh_password.clear();
        if is_key_text(&out.ssh_private_key) {
            out.ssh_private_key.clear();
        }
    }
    if out.credential_profile_id.is_some() {
        out.password.clear();
    }
    out
}

/// Error profil terakhir per id koneksi. Dibaca `ssh_tunnel` sebelum tunnel
/// dibuat, supaya koneksi gagal dengan pesan jelas tanpa mencoba SSH.
static LOAD_ERRORS: std::sync::Mutex<Vec<(i64, String)>> = std::sync::Mutex::new(Vec::new());

fn set_load_error(connection_id: i64, err: Option<String>) {
    let mut list = LOAD_ERRORS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    list.retain(|(id, _)| *id != connection_id);
    if let Some(e) = err {
        list.push((connection_id, e));
    }
}

/// Error profil koneksi ini dari pemuatan terakhir, bila ada.
pub fn load_error(connection_id: i64) -> Option<String> {
    LOAD_ERRORS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .iter()
        .find(|(id, _)| *id == connection_id)
        .map(|(_, e)| e.clone())
}

async fn ssh_profile_by_id(pool: &SqlitePool, id: i64) -> Result<Option<SshProfile>, String> {
    Ok(list_ssh_profiles(pool)
        .await?
        .into_iter()
        .find(|p| p.id == Some(id)))
}

async fn credential_profile_by_id(
    pool: &SqlitePool,
    id: i64,
) -> Result<Option<CredentialProfile>, String> {
    Ok(list_credential_profiles(pool)
        .await?
        .into_iter()
        .find(|p| p.id == Some(id)))
}

/// Baca id profil koneksi dari `connections` (kolom boleh belum ada di
/// database lama) lalu terapkan profilnya ke `cfg`. Kegagalan dicatat untuk
/// [`load_error`] dan di-log; `cfg` tetap dikembalikan apa adanya.
pub async fn apply_linked(pool: &SqlitePool, cfg: &mut ConnectionConfig) {
    let Some(conn_id) = cfg.id else {
        return;
    };
    // Perintah tunnel tinggal di kolom koneksi; dimuat di sini karena semua
    // loader koneksi memanggil `apply_linked`.
    if let Ok(Some(r)) =
        sqlx::query("SELECT COALESCE(tunnel_command, '') AS t FROM connections WHERE id = ?")
            .bind(conn_id)
            .fetch_optional(pool)
            .await
    {
        cfg.tunnel_command = r.try_get::<String, _>("t").unwrap_or_default();
    }
    let ids =
        sqlx::query("SELECT ssh_profile_id, credential_profile_id FROM connections WHERE id = ?")
            .bind(conn_id)
            .fetch_optional(pool)
            .await;
    let (ssh_id, cred_id) = match ids {
        Ok(Some(r)) => (
            r.try_get::<Option<i64>, _>("ssh_profile_id").ok().flatten(),
            r.try_get::<Option<i64>, _>("credential_profile_id")
                .ok()
                .flatten(),
        ),
        // Kolom belum ada (database belum dimigrasi) atau baris hilang.
        _ => (None, None),
    };
    cfg.ssh_profile_id = ssh_id;
    cfg.credential_profile_id = cred_id;
    if ssh_id.is_none() && cred_id.is_none() {
        set_load_error(conn_id, None);
        return;
    }
    let res = match load_linked(pool, ssh_id, cred_id).await {
        Ok((ssh, cred)) => apply_profiles(cfg, ssh.as_ref(), cred.as_ref()),
        Err(e) => Err(e),
    };
    if let Err(e) = &res {
        log::warn!("[PROFILES] connection {conn_id}: {e}");
    }
    set_load_error(conn_id, res.err());
}

async fn load_linked(
    pool: &SqlitePool,
    ssh_id: Option<i64>,
    cred_id: Option<i64>,
) -> Result<(Option<SshProfile>, Option<CredentialProfile>), String> {
    let ssh = match ssh_id {
        Some(id) => Some(
            ssh_profile_by_id(pool, id)
                .await?
                .ok_or_else(|| "The linked SSH profile no longer exists".to_string())?,
        ),
        None => None,
    };
    let cred = match cred_id {
        Some(id) => Some(
            credential_profile_by_id(pool, id)
                .await?
                .ok_or_else(|| "The linked credential profile no longer exists".to_string())?,
        ),
        None => None,
    };
    Ok((ssh, cred))
}

/// [`apply_linked`] untuk daftar koneksi (pemuat sidebar).
pub async fn fill_profiles(pool: &SqlitePool, connections: &mut [ConnectionConfig]) {
    for c in connections.iter_mut() {
        apply_linked(pool, c).await;
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::Mutex;

    /// Secret store palsu: tes tidak pernah menyentuh vault pengguna.
    #[derive(Default)]
    pub struct FakeSecrets(pub Mutex<HashMap<String, String>>);

    impl FakeSecrets {
        pub fn store(&self, name: &str, value: &str) -> String {
            let mut m = self.0.lock().expect("lock");
            if value.is_empty() {
                m.remove(name);
                return String::new();
            }
            m.insert(name.to_string(), value.to_string());
            secrets::SECRET_SENTINEL.to_string()
        }

        pub fn resolve(&self, name: &str, stored: &str) -> String {
            if stored == secrets::SECRET_SENTINEL {
                self.0
                    .lock()
                    .expect("lock")
                    .get(name)
                    .cloned()
                    .unwrap_or_default()
            } else {
                stored.to_string()
            }
        }
    }

    pub async fn memory_pool() -> SqlitePool {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .expect("in-memory sqlite");
        sqlx::query(
            "CREATE TABLE connections (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL)",
        )
        .execute(&pool)
        .await
        .expect("connections");
        ensure_schema(&pool).await;
        pool
    }

    pub fn bastion() -> SshProfile {
        SshProfile {
            name: "bastion".into(),
            host: "Bastion.Example".into(),
            port: "2222".into(),
            username: "deploy".into(),
            auth_method: SshAuthMethod::Password,
            password: "s3cret".into(),
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn an_imported_key_lives_in_the_secret_store() {
        let pool = memory_pool().await;
        let store = FakeSecrets::default();
        let save = |n: &str, v: &str| store.store(n, v);
        let load = |n: &str, v: &str| store.resolve(n, v);
        let key = "-----BEGIN OPENSSH PRIVATE KEY-----\nabc\n-----END OPENSSH PRIVATE KEY-----";
        let mut p = bastion();
        p.auth_method = SshAuthMethod::Key;
        p.private_key_path = format!("{key}\n");
        let id = save_ssh_profile_with(&pool, &p, &save).await.expect("save");
        let column = async || -> String {
            sqlx::query_scalar("SELECT private_key_path FROM ssh_profiles WHERE id = ?")
                .bind(id)
                .fetch_one(&pool)
                .await
                .expect("row")
        };
        assert_eq!(column().await, secrets::SECRET_SENTINEL);
        let listed = list_ssh_profiles_with(&pool, &load).await.expect("list");
        assert_eq!(listed[0].private_key_path, key);
        assert!(!format!("{:?}", listed[0]).contains("abc"));

        // Salinan yang disimpan bersama koneksi tidak memuat kunci profil.
        let mut cfg = ConnectionConfig::default();
        apply_profiles(&mut cfg, Some(&listed[0]), None).expect("apply");
        cfg.ssh_profile_id = Some(id);
        assert_eq!(cfg.ssh_private_key, key);
        assert!(without_profile_secrets(&cfg).ssh_private_key.is_empty());

        // Kembali ke path: kolom memuat path dan rahasianya dihapus.
        p.id = Some(id);
        p.private_key_path = "/keys/id".into();
        save_ssh_profile_with(&pool, &p, &save).await.expect("save");
        assert_eq!(column().await, "/keys/id");
        assert_eq!(load(&ssh_key_secret_name(id), secrets::SECRET_SENTINEL), "");
    }

    #[tokio::test]
    async fn save_and_list_ssh_profile_keeps_secret_out_of_row() {
        let pool = memory_pool().await;
        let fake = FakeSecrets::default();
        let id = save_ssh_profile_with(&pool, &bastion(), &|n: &str, v: &str| fake.store(n, v))
            .await
            .expect("save");
        let row: String = sqlx::query_scalar("SELECT password FROM ssh_profiles WHERE id = ?")
            .bind(id)
            .fetch_one(&pool)
            .await
            .expect("row");
        assert_eq!(row, secrets::SECRET_SENTINEL);
        let list = list_ssh_profiles_with(&pool, &|n: &str, s: &str| fake.resolve(n, s))
            .await
            .expect("list");
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].password, "s3cret");
        assert_eq!(list[0].id, Some(id));
        assert!(!format!("{:?}", list[0]).contains("s3cret"));

        let cid = save_credential_profile_with(
            &pool,
            &CredentialProfile {
                name: "app".into(),
                username: "app".into(),
                password: "pw".into(),
                ..Default::default()
            },
            &|n: &str, v: &str| fake.store(n, v),
        )
        .await
        .expect("save cred");
        let row: String =
            sqlx::query_scalar("SELECT password FROM credential_profiles WHERE id = ?")
                .bind(cid)
                .fetch_one(&pool)
                .await
                .expect("row");
        assert_eq!(row, secrets::SECRET_SENTINEL);
    }

    #[tokio::test]
    async fn delete_in_use_profile_is_refused() {
        let pool = memory_pool().await;
        let fake = FakeSecrets::default();
        let mut p = bastion();
        p.password.clear();
        let id = save_ssh_profile_with(&pool, &p, &|n: &str, v: &str| fake.store(n, v))
            .await
            .expect("save");
        for name in ["Shop", "CRM"] {
            sqlx::query("INSERT INTO connections (name, ssh_profile_id) VALUES (?, ?)")
                .bind(name)
                .bind(id)
                .execute(&pool)
                .await
                .expect("conn");
        }
        let e = delete_ssh_profile(&pool, id).await.expect_err("in use");
        assert_eq!(
            e,
            DeleteProfileError::InUse(ProfileInUse(vec!["CRM".into(), "Shop".into()]))
        );
        assert_eq!(e.to_string(), "Profile is used by: CRM, Shop");
        sqlx::query("UPDATE connections SET ssh_profile_id = NULL")
            .execute(&pool)
            .await
            .expect("unlink");
        delete_ssh_profile(&pool, id).await.expect("delete");
    }

    #[test]
    fn find_matching_ssh_profile_is_case_insensitive_on_host() {
        let mut p = bastion();
        p.id = Some(1);
        let list = vec![p];
        assert!(find_matching_ssh_profile(&list, "bastion.example", "2222", "deploy").is_some());
        assert!(find_matching_ssh_profile(&list, "bastion.example", "22", "deploy").is_none());
        assert!(find_matching_ssh_profile(&list, "bastion.example", "2222", "root").is_none());
        let mut d = bastion();
        d.port.clear();
        let list = vec![d];
        assert!(find_matching_ssh_profile(&list, "BASTION.example", "22", "deploy").is_some());
    }

    #[test]
    fn connection_config_serde_defaults_profile_ids() {
        let cfg = crate::models::structs::ConnectionConfig::default();
        let mut v = serde_json::to_value(&cfg).expect("ser");
        let obj = v.as_object_mut().expect("object");
        obj.remove("ssh_profile_id");
        obj.remove("credential_profile_id");
        let back: crate::models::structs::ConnectionConfig = serde_json::from_value(v).expect("de");
        assert_eq!(back.ssh_profile_id, None);
        assert_eq!(back.credential_profile_id, None);
    }

    fn pg() -> ConnectionConfig {
        ConnectionConfig {
            id: Some(5),
            username: "own".into(),
            password: "own-pw".into(),
            ..Default::default()
        }
    }

    #[test]
    fn apply_ssh_profile_overrides_fields() {
        let mut cfg = pg();
        let mut p = bastion();
        p.port.clear();
        p.jump_host = "jump.example".into();
        apply_profiles(&mut cfg, Some(&p), None).expect("apply");
        assert!(cfg.ssh_enabled);
        assert_eq!(cfg.ssh_host, "Bastion.Example");
        assert_eq!(cfg.ssh_port, "22");
        assert_eq!(cfg.ssh_username, "deploy");
        assert_eq!(cfg.ssh_auth_method, SshAuthMethod::Password);
        assert_eq!(cfg.ssh_password, "s3cret");
        assert_eq!(cfg.ssh_jump_host, "jump.example");
        assert_eq!(cfg.username, "own");
    }

    #[test]
    fn apply_credential_profile_sets_user_and_password() {
        let mut cfg = pg();
        let c = CredentialProfile {
            id: Some(1),
            name: "app".into(),
            username: "app".into(),
            password: "pw".into(),
            password_command: String::new(),
        };
        apply_profiles(&mut cfg, None, Some(&c)).expect("apply");
        assert_eq!(
            (cfg.username.as_str(), cfg.password.as_str()),
            ("app", "pw")
        );
        assert!(!cfg.ssh_enabled);
        assert!(cfg.password_command.is_empty());
    }

    #[test]
    fn apply_credential_profile_copies_password_command() {
        let mut cfg = pg();
        let c = CredentialProfile {
            name: "vault".into(),
            username: "app".into(),
            password_command: "  op read op://Private/db/password \n".into(),
            ..Default::default()
        };
        apply_profiles(&mut cfg, None, Some(&c)).expect("apply");
        assert_eq!(cfg.password_command, "op read op://Private/db/password");
    }

    #[tokio::test]
    async fn password_command_and_tunnel_command_roundtrip() {
        let pool = memory_pool().await;
        let fake = FakeSecrets::default();
        let cid = save_credential_profile_with(
            &pool,
            &CredentialProfile {
                name: "iam".into(),
                username: "app".into(),
                password_command: "aws rds generate-db-auth-token --hostname h".into(),
                ..Default::default()
            },
            &|n: &str, v: &str| fake.store(n, v),
        )
        .await
        .expect("save cred");
        let list = list_credential_profiles_with(&pool, &|n: &str, s: &str| fake.resolve(n, s))
            .await
            .expect("list");
        assert_eq!(list[0].id, Some(cid));
        assert_eq!(
            list[0].password_command,
            "aws rds generate-db-auth-token --hostname h"
        );

        sqlx::query(
            "INSERT INTO connections (id, name, credential_profile_id) VALUES (5, 'db', ?)",
        )
        .bind(cid)
        .execute(&pool)
        .await
        .expect("conn");
        save_tunnel_command(&pool, 5, " kubectl port-forward svc/pg {port}:5432 ")
            .await
            .expect("tunnel");
        let mut cfg = pg();
        cfg.id = Some(5);
        apply_linked(&pool, &mut cfg).await;
        assert_eq!(
            cfg.tunnel_command,
            "kubectl port-forward svc/pg {port}:5432"
        );
        assert_eq!(
            cfg.password_command,
            "aws rds generate-db-auth-token --hostname h"
        );
    }

    #[test]
    fn missing_profile_secret_fails_connect_clearly() {
        let mut cfg = pg();
        cfg.id = Some(987_654);
        let mut p = bastion();
        p.password.clear();
        let e = apply_profiles(&mut cfg, Some(&p), None).expect_err("no secret");
        assert_eq!(e, "SSH profile 'bastion' password unavailable");
        // Pemuat mencatat error; tunnel menolak sebelum menjalankan ssh.
        set_load_error(987_654, Some(e.clone()));
        assert_eq!(crate::ssh_tunnel::ensure_tunnel(&cfg), Err(e));
        set_load_error(987_654, None);
        assert_eq!(load_error(987_654), None);
        // Profil berbasis key tidak butuh password.
        let mut k = bastion();
        k.auth_method = SshAuthMethod::Key;
        k.password.clear();
        assert!(apply_profiles(&mut pg(), Some(&k), None).is_ok());
    }

    #[test]
    fn unlinked_connection_is_unchanged() {
        let mut cfg = pg();
        apply_profiles(&mut cfg, None, None).expect("apply");
        let orig = pg();
        assert_eq!(cfg.username, orig.username);
        assert_eq!(cfg.password, orig.password);
        assert_eq!(cfg.ssh_enabled, orig.ssh_enabled);
        assert_eq!(cfg.ssh_host, orig.ssh_host);
    }

    #[test]
    fn linked_secrets_are_not_saved_on_the_connection() {
        let mut cfg = pg();
        cfg.ssh_password = "profile-pw".into();
        let same = without_profile_secrets(&cfg);
        assert_eq!(same.password, "own-pw");
        cfg.ssh_profile_id = Some(1);
        cfg.credential_profile_id = Some(2);
        let out = without_profile_secrets(&cfg);
        assert!(out.ssh_password.is_empty());
        assert!(out.password.is_empty());
    }

    #[tokio::test]
    async fn apply_linked_tolerates_old_schema() {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .expect("in-memory sqlite");
        sqlx::query("CREATE TABLE connections (id INTEGER PRIMARY KEY, name TEXT)")
            .execute(&pool)
            .await
            .expect("table");
        let mut cfg = pg();
        apply_linked(&pool, &mut cfg).await;
        assert_eq!(cfg.ssh_profile_id, None);
        assert_eq!(cfg.username, "own");
    }
}
