//! Perubahan environment project dari matriks: tambah/salin kunci dan
//! tandai sebagai secret. Nilai secret hanya ditulis ke penyimpanan secret
//! ([`SecretStore`], di aplikasi `crate::secrets`), tidak pernah ke JSON
//! project; bila penyimpanan gagal, project tidak diubah. File `.env`
//! repository tidak pernah ditulis.

use crate::project::{EnvVar, Project, ProjectError, secret_name};

#[derive(Debug, thiserror::Error)]
pub enum EnvWriteError {
    #[error("The project has no environment named {0}")]
    NoSuchEnv(String),
    #[error("The key cannot be empty")]
    EmptyKey,
    #[error("This project is shared read-only; ask its owner to change it")]
    ReadOnly,
    #[error("The secret could not be stored in the keychain, so nothing was changed")]
    SecretStoreFailed,
    #[error("{0} has no value to copy")]
    NoValue(String),
    #[error(transparent)]
    Project(#[from] ProjectError),
}

/// Penyimpanan secret; implementasi aplikasi memakai `crate::secrets`.
pub trait SecretStore {
    fn get(&self, name: &str) -> Option<String>;
    /// `false` bila gagal disimpan.
    fn set(&mut self, name: &str, value: &str) -> bool;
}

/// Penyimpanan secret aplikasi (keychain / file terenkripsi).
pub struct AppSecrets;

impl SecretStore for AppSecrets {
    fn get(&self, name: &str) -> Option<String> {
        crate::secrets::get_secret(name)
    }

    fn set(&mut self, name: &str, value: &str) -> bool {
        crate::secrets::set_secret(name, value)
    }
}

/// Nilai yang ditulis.
pub enum NewValue {
    Plain(String),
    Secret(String),
}

impl std::fmt::Debug for NewValue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NewValue::Plain(_) => f.write_str("Plain(..)"),
            NewValue::Secret(_) => f.write_str("Secret(..)"),
        }
    }
}

fn env_index(project: &Project, env: &str) -> Result<usize, EnvWriteError> {
    project
        .environments
        .iter()
        .position(|e| e.name == env)
        .ok_or_else(|| EnvWriteError::NoSuchEnv(env.to_string()))
}

/// Tambah atau ganti `key` di environment `env` project (di memori).
/// Secret ditulis ke `store` lebih dulu; bila gagal, project tidak berubah.
/// Pemanggil menyimpan project (`project::save`) bila `Ok`.
pub fn add_key(
    project: &mut Project,
    env: &str,
    key: &str,
    value: NewValue,
    store: &mut dyn SecretStore,
) -> Result<(), EnvWriteError> {
    if project.is_read_only() {
        return Err(EnvWriteError::ReadOnly);
    }
    let key = key.trim();
    if key.is_empty() {
        return Err(EnvWriteError::EmptyKey);
    }
    let ei = env_index(project, env)?;
    let want = super::normalize_key(key);
    // Ejaan kunci yang sudah ada dipertahankan (nama secret memakai ejaan itu).
    let final_key = project.environments[ei]
        .variables
        .iter()
        .find(|v| super::normalize_key(&v.key) == want)
        .map_or_else(|| key.to_string(), |v| v.key.trim().to_string());
    let (plain, secret) = match value {
        NewValue::Plain(v) => (v, None),
        NewValue::Secret(v) => (String::new(), Some(v)),
    };
    if let Some(s) = &secret
        && !store.set(&secret_name(&project.id, env, &final_key), s)
    {
        return Err(EnvWriteError::SecretStoreFailed);
    }
    let var = EnvVar {
        key: final_key,
        value: plain,
        secret: secret.is_some(),
        pending_secret: None,
    };
    let vars = &mut project.environments[ei].variables;
    match vars
        .iter_mut()
        .find(|v| super::normalize_key(&v.key) == want)
    {
        Some(slot) => *slot = var,
        None => vars.push(var),
    }
    project.touch();
    Ok(())
}

/// Nilai `key` di environment project `env` (secret dari `store`).
pub fn project_value(
    project: &Project,
    env: &str,
    key: &str,
    store: &dyn SecretStore,
) -> Option<(String, bool)> {
    let e = project.env(env)?;
    let want = super::normalize_key(key);
    let v = e
        .variables
        .iter()
        .find(|v| super::normalize_key(&v.key) == want)?;
    if v.secret {
        store
            .get(&secret_name(&project.id, &e.name, &v.key))
            .map(|s| (s, true))
    } else {
        Some((v.value.clone(), false))
    }
}

/// Salin `key` dari environment project `from` ke `to`, mempertahankan
/// status secret.
pub fn copy_key(
    project: &mut Project,
    from: &str,
    to: &str,
    key: &str,
    store: &mut dyn SecretStore,
) -> Result<(), EnvWriteError> {
    let (value, secret) = project_value(project, from, key, store)
        .ok_or_else(|| EnvWriteError::NoValue(key.to_string()))?;
    let value = if secret {
        NewValue::Secret(value)
    } else {
        NewValue::Plain(value)
    };
    // Ejaan kunci di environment sumber dipakai bila tujuan belum punya kunci itu.
    let want = super::normalize_key(key);
    let source_key = project
        .env(from)
        .and_then(|e| {
            e.variables
                .iter()
                .find(|v| super::normalize_key(&v.key) == want)
        })
        .map_or_else(|| key.to_string(), |v| v.key.trim().to_string());
    add_key(project, to, &source_key, value, store)
}

/// Pindahkan nilai biasa `key` di `env` ke penyimpanan secret.
pub fn mark_secret(
    project: &mut Project,
    env: &str,
    key: &str,
    store: &mut dyn SecretStore,
) -> Result<(), EnvWriteError> {
    let (value, secret) = project_value(project, env, key, store)
        .ok_or_else(|| EnvWriteError::NoValue(key.to_string()))?;
    if secret {
        return Ok(());
    }
    add_key(project, env, key, NewValue::Secret(value), store)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::ProjectEnv;
    use std::collections::HashMap;

    /// Penyimpanan di memori; `fail` mensimulasikan keychain tidak tersedia.
    #[derive(Default)]
    struct MemStore {
        map: HashMap<String, String>,
        fail: bool,
    }

    impl SecretStore for MemStore {
        fn get(&self, name: &str) -> Option<String> {
            self.map.get(name).cloned()
        }
        fn set(&mut self, name: &str, value: &str) -> bool {
            if self.fail {
                return false;
            }
            self.map.insert(name.into(), value.into());
            true
        }
    }

    fn project() -> Project {
        let mut p = Project::new("Shop");
        p.id = "p1".into();
        p.environments = vec![
            ProjectEnv::new("Development", None),
            ProjectEnv::new("Production", None),
        ];
        p
    }

    #[test]
    fn secret_goes_to_the_store_never_to_json() {
        let mut p = project();
        let mut store = MemStore::default();
        add_key(
            &mut p,
            "Production",
            "API_TOKEN",
            NewValue::Secret("tok-123".into()),
            &mut store,
        )
        .expect("add");
        assert_eq!(
            store
                .map
                .get("project:p1:Production:API_TOKEN")
                .map(String::as_str),
            Some("tok-123")
        );
        let json = serde_json::to_string(&p.sanitized()).expect("json");
        assert!(!json.contains("tok-123"), "{json}");
        let v = &p.env("Production").expect("env").variables[0];
        assert!(v.secret && v.value.is_empty());
    }

    #[test]
    fn copy_secret_between_environments() {
        let mut p = project();
        let mut store = MemStore::default();
        add_key(
            &mut p,
            "Development",
            "DB_PASSWORD",
            NewValue::Secret("pw".into()),
            &mut store,
        )
        .expect("add");
        copy_key(
            &mut p,
            "Development",
            "Production",
            "db_password",
            &mut store,
        )
        .expect("copy");
        assert_eq!(
            store
                .map
                .get("project:p1:Production:DB_PASSWORD")
                .map(String::as_str),
            Some("pw")
        );
        assert!(p.env("Production").expect("env").variables[0].secret);
    }

    #[test]
    fn failing_store_leaves_the_project_unchanged() {
        let mut p = project();
        let before = p.clone();
        let mut store = MemStore {
            fail: true,
            ..Default::default()
        };
        let err = add_key(
            &mut p,
            "Production",
            "TOKEN",
            NewValue::Secret("x".into()),
            &mut store,
        )
        .expect_err("store fails");
        assert!(matches!(err, EnvWriteError::SecretStoreFailed));
        assert_eq!(p, before);
    }

    #[test]
    fn plain_add_replace_and_mark_secret() {
        let mut p = project();
        let mut store = MemStore::default();
        add_key(
            &mut p,
            "Development",
            "DB_HOST",
            NewValue::Plain("a".into()),
            &mut store,
        )
        .expect("add");
        add_key(
            &mut p,
            "Development",
            "db_host",
            NewValue::Plain("b".into()),
            &mut store,
        )
        .expect("replace");
        let vars = &p.env("Development").expect("env").variables;
        assert_eq!(vars.len(), 1);
        assert_eq!(
            (vars[0].key.as_str(), vars[0].value.as_str()),
            ("DB_HOST", "b")
        );
        mark_secret(&mut p, "Development", "DB_HOST", &mut store).expect("mark");
        let v = &p.env("Development").expect("env").variables[0];
        assert!(v.secret && v.value.is_empty());
        assert_eq!(
            store
                .map
                .get("project:p1:Development:DB_HOST")
                .map(String::as_str),
            Some("b")
        );
        assert!(matches!(
            add_key(&mut p, "Nope", "X", NewValue::Plain("1".into()), &mut store),
            Err(EnvWriteError::NoSuchEnv(_))
        ));
        assert!(matches!(
            add_key(
                &mut p,
                "Development",
                "  ",
                NewValue::Plain("1".into()),
                &mut store
            ),
            Err(EnvWriteError::EmptyKey)
        ));
    }
}
