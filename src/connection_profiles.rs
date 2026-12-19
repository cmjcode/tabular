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
use crate::secrets;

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
            .field("private_key_path", &self.private_key_path)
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
    ] {
        let _ = sqlx::query(sql).execute(pool).await;
    }
}

pub async fn list_ssh_profiles(pool: &SqlitePool) -> Result<Vec<SshProfile>, String> {
    list_ssh_profiles_with(pool, &secrets::resolve_readonly).await
}

pub(crate) async fn list_ssh_profiles_with(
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
            SshProfile {
                id: Some(id),
                name: r.get("name"),
                host: r.get("host"),
                port: r.get("port"),
                username: r.get("username"),
                auth_method: SshAuthMethod::from_db_value(&r.get::<String, _>("auth_method")),
                private_key_path: r.get("private_key_path"),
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

pub(crate) async fn save_ssh_profile_with(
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
            .bind(p.private_key_path.trim())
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
        .bind(p.private_key_path.trim())
        .bind(p.jump_host.trim())
        .bind(i64::from(p.accept_unknown_host_keys))
        .execute(pool)
        .await
        .map_err(|e| e.to_string())?
        .last_insert_rowid(),
    };
    // Rahasia ditulis setelah id diketahui; kolom berisi sentinel.
    let column = store(&ssh_secret_name(id), &p.password);
    sqlx::query("UPDATE ssh_profiles SET password = ? WHERE id = ?")
        .bind(column)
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
    .await
}

pub async fn list_credential_profiles(pool: &SqlitePool) -> Result<Vec<CredentialProfile>, String> {
    list_credential_profiles_with(pool, &secrets::resolve_readonly).await
}

pub(crate) async fn list_credential_profiles_with(
    pool: &SqlitePool,
    resolve: Resolve<'_>,
) -> Result<Vec<CredentialProfile>, String> {
    ensure_schema(pool).await;
    let rows = sqlx::query(
        "SELECT id, name, username, password FROM credential_profiles ORDER BY name COLLATE NOCASE",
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

pub(crate) async fn save_credential_profile_with(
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
            sqlx::query("UPDATE credential_profiles SET name = ?, username = ? WHERE id = ?")
                .bind(p.name.trim())
                .bind(p.username.trim())
                .bind(id)
                .execute(pool)
                .await
                .map_err(|e| e.to_string())?;
            id
        }
        None => sqlx::query(
            "INSERT INTO credential_profiles (name, username, password) VALUES (?, ?, '')",
        )
        .bind(p.name.trim())
        .bind(p.username.trim())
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

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::Mutex;

    /// Secret store palsu: tes tidak pernah menyentuh vault pengguna.
    #[derive(Default)]
    pub(crate) struct FakeSecrets(pub Mutex<HashMap<String, String>>);

    impl FakeSecrets {
        pub(crate) fn store(&self, name: &str, value: &str) -> String {
            let mut m = self.0.lock().expect("lock");
            if value.is_empty() {
                m.remove(name);
                return String::new();
            }
            m.insert(name.to_string(), value.to_string());
            secrets::SECRET_SENTINEL.to_string()
        }

        pub(crate) fn resolve(&self, name: &str, stored: &str) -> String {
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

    pub(crate) async fn memory_pool() -> SqlitePool {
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

    pub(crate) fn bastion() -> SshProfile {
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
}
