//! Fakta database untuk audit: struktur data dan SQL katalog per engine.
//! Semua SQL di sini hanya membaca katalog; tidak ada data tabel yang dibaca.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use super::model::Skipped;
use crate::models::enums::DatabaseType;

/// Fakta tingkat koneksi, diturunkan dari konfigurasi. Tidak pernah memuat
/// password, kunci, atau sertifikat; hanya boolean.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ConnFacts {
    pub connection_id: i64,
    pub name: String,
    /// "postgresql" | "mysql" | "mssql" | "sqlite" | "redis" | "mongodb" | "other"
    pub engine: String,
    pub environment: Option<String>,
    pub host_is_local: bool,
    pub tls: bool,
    pub tls_verify: bool,
    pub ssh: bool,
    pub ssh_accepts_unknown_hosts: bool,
    pub has_password: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct UserFact {
    pub name: String,
    pub host: Option<String>,
    pub superuser: bool,
    pub can_login: bool,
    pub empty_password: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TableFact {
    pub schema: Option<String>,
    pub name: String,
    pub has_primary_key: bool,
    pub rls_enabled: Option<bool>,
    /// (nama kolom, tipe data)
    pub columns: Vec<(String, String)>,
}

impl TableFact {
    /// `schema.table` atau `table`.
    pub fn qualified(&self) -> String {
        match &self.schema {
            Some(s) => format!("{s}.{}", self.name),
            None => self.name.clone(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DbFacts {
    pub conn: ConnFacts,
    pub server_version: Option<String>,
    pub current_user: Option<UserFact>,
    /// None = daftar user tidak bisa dibaca.
    pub users: Option<Vec<UserFact>>,
    /// "schema.table (PRIVILEGE)"; None = tidak bisa dibaca.
    pub public_grants: Option<Vec<String>>,
    /// Nama huruf kecil -> nilai huruf kecil.
    pub settings: HashMap<String, String>,
    pub tables: Vec<TableFact>,
    pub skipped: Vec<Skipped>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FactKey {
    Version,
    CurrentUser,
    Users,
    Settings,
    PublicGrants,
    Tables,
    Columns,
}

impl FactKey {
    pub fn key(self) -> &'static str {
        match self {
            FactKey::Version => "version",
            FactKey::CurrentUser => "current_user",
            FactKey::Users => "users",
            FactKey::Settings => "settings",
            FactKey::PublicGrants => "public_grants",
            FactKey::Tables => "tables",
            FactKey::Columns => "columns",
        }
    }
}

pub struct FactQuery {
    pub key: FactKey,
    pub sql: &'static str,
}

pub const MAX_FACT_ROWS: usize = 5_000;

const fn q(key: FactKey, sql: &'static str) -> FactQuery {
    FactQuery { key, sql }
}

/// Nama engine pendek untuk fakta dan laporan.
pub fn engine_key(db: &DatabaseType) -> &'static str {
    match db {
        DatabaseType::PostgreSQL => "postgresql",
        DatabaseType::MySQL => "mysql",
        DatabaseType::MsSQL => "mssql",
        DatabaseType::SQLite => "sqlite",
        DatabaseType::Redis => "redis",
        DatabaseType::MongoDB => "mongodb",
        DatabaseType::ApiHttp | DatabaseType::Plugin(_) => "other",
    }
}

/// Query katalog per engine; kosong untuk Redis, MongoDB, ApiHttp, Plugin.
pub fn fact_queries(db: &DatabaseType) -> Vec<FactQuery> {
    match db {
        DatabaseType::PostgreSQL => vec![
            q(FactKey::Version, "SELECT current_setting('server_version')"),
            q(
                FactKey::CurrentUser,
                "SELECT rolname, rolsuper, rolcanlogin FROM pg_roles WHERE rolname = current_user",
            ),
            q(
                FactKey::Users,
                "SELECT rolname, rolsuper, rolcanlogin FROM pg_roles WHERE rolname NOT LIKE 'pg\\_%'",
            ),
            q(
                FactKey::Settings,
                "SELECT name, setting FROM pg_settings WHERE name IN ('ssl','password_encryption','log_connections')",
            ),
            q(
                FactKey::PublicGrants,
                "SELECT table_schema, table_name, privilege_type FROM information_schema.table_privileges \
                 WHERE grantee = 'PUBLIC' AND table_schema NOT IN ('pg_catalog','information_schema')",
            ),
            q(
                FactKey::Tables,
                "SELECT n.nspname, c.relname, c.relrowsecurity, EXISTS (SELECT 1 FROM pg_index i \
                 WHERE i.indrelid = c.oid AND i.indisprimary) FROM pg_class c JOIN pg_namespace n \
                 ON n.oid = c.relnamespace WHERE c.relkind = 'r' AND n.nspname NOT IN ('pg_catalog','information_schema')",
            ),
            q(
                FactKey::Columns,
                "SELECT table_schema, table_name, column_name, data_type FROM information_schema.columns \
                 WHERE table_schema NOT IN ('pg_catalog','information_schema')",
            ),
        ],
        DatabaseType::MySQL => vec![
            q(FactKey::Version, "SELECT VERSION()"),
            q(FactKey::CurrentUser, "SHOW GRANTS"),
            q(
                FactKey::Users,
                "SELECT user, host, authentication_string = '', account_locked, plugin FROM mysql.user",
            ),
            q(
                FactKey::Settings,
                "SHOW VARIABLES WHERE Variable_name IN ('require_secure_transport','local_infile','default_authentication_plugin')",
            ),
            q(
                FactKey::Tables,
                "SELECT t.table_schema, t.table_name, NULL, EXISTS (SELECT 1 FROM information_schema.table_constraints c \
                 WHERE c.table_schema = t.table_schema AND c.table_name = t.table_name AND c.constraint_type = 'PRIMARY KEY') \
                 FROM information_schema.tables t WHERE t.table_schema = DATABASE() AND t.table_type = 'BASE TABLE'",
            ),
            q(
                FactKey::Columns,
                "SELECT table_schema, table_name, column_name, data_type FROM information_schema.columns \
                 WHERE table_schema = DATABASE()",
            ),
        ],
        DatabaseType::MsSQL => vec![
            q(
                FactKey::Version,
                "SELECT CAST(SERVERPROPERTY('ProductVersion') AS varchar(50))",
            ),
            q(
                FactKey::CurrentUser,
                "SELECT SUSER_SNAME(), IS_SRVROLEMEMBER('sysadmin'), 1",
            ),
            q(
                FactKey::Users,
                "SELECT name, 0, CASE WHEN is_disabled = 1 THEN 0 ELSE 1 END FROM sys.sql_logins",
            ),
            q(
                FactKey::Settings,
                "SELECT name, CAST(value_in_use AS int) FROM sys.configurations WHERE name = 'xp_cmdshell'",
            ),
            q(
                FactKey::Tables,
                "SELECT s.name, t.name, NULL, OBJECTPROPERTY(t.object_id, 'TableHasPrimaryKey') \
                 FROM sys.tables t JOIN sys.schemas s ON s.schema_id = t.schema_id",
            ),
            q(
                FactKey::Columns,
                "SELECT TABLE_SCHEMA, TABLE_NAME, COLUMN_NAME, DATA_TYPE FROM INFORMATION_SCHEMA.COLUMNS",
            ),
        ],
        DatabaseType::SQLite => vec![q(
            FactKey::Columns,
            "SELECT NULL, m.name, p.name, p.type, p.pk FROM sqlite_master m, pragma_table_info(m.name) p \
             WHERE m.type = 'table' AND m.name NOT LIKE 'sqlite_%'",
        )],
        DatabaseType::Redis
        | DatabaseType::MongoDB
        | DatabaseType::ApiHttp
        | DatabaseType::Plugin(_) => Vec::new(),
    }
}

/// Sel boolean yang datang sebagai teks.
fn truthy(cell: &str) -> bool {
    matches!(
        cell.trim().to_ascii_lowercase().as_str(),
        "t" | "true" | "1" | "y" | "yes" | "on"
    )
}

/// Sel kosong atau penanda NULL menjadi `None`.
fn opt(cell: Option<&String>) -> Option<String> {
    cell.map(|c| c.trim())
        .filter(|c| !c.is_empty() && !c.eq_ignore_ascii_case("null"))
        .map(str::to_string)
}

fn cell(row: &[String], i: usize) -> &str {
    row.get(i).map(|s| s.trim()).unwrap_or("")
}

/// Cari tabel, buat bila belum ada.
fn table_mut<'a>(
    tables: &'a mut Vec<TableFact>,
    schema: Option<String>,
    name: &str,
) -> &'a mut TableFact {
    if let Some(i) = tables
        .iter()
        .position(|t| t.schema == schema && t.name == name)
    {
        return &mut tables[i];
    }
    tables.push(TableFact {
        schema,
        name: name.to_string(),
        ..Default::default()
    });
    tables.last_mut().expect("baru saja ditambahkan")
}

/// Nama dan host dari baris `SHOW GRANTS` (`... TO `user`@`host``).
fn mysql_grantee(line: &str) -> (String, Option<String>) {
    let Some(pos) = line.rfind(" TO ") else {
        return (String::new(), None);
    };
    let rest = line[pos + 4..].trim();
    let parts: Vec<&str> = rest.splitn(2, '@').collect();
    let clean = |s: &str| {
        s.split_whitespace()
            .next()
            .unwrap_or("")
            .trim_matches(|c| c == '`' || c == '\'' || c == '"')
            .to_string()
    };
    let name = clean(parts[0]);
    let host = parts.get(1).map(|h| clean(h)).filter(|h| !h.is_empty());
    (name, host)
}

/// Masukkan hasil satu query fakta; Err menjadi satu `Skipped` dengan
/// `check = "facts:<key>"`.
pub fn apply(
    facts: &mut DbFacts,
    db: &DatabaseType,
    key: FactKey,
    result: Result<(Vec<Vec<String>>, bool), String>,
) {
    let (rows, truncated) = match result {
        Ok(r) => r,
        Err(reason) => {
            facts.skipped.push(Skipped {
                check: format!("facts:{}", key.key()),
                target: facts.conn.name.clone(),
                reason,
            });
            return;
        }
    };
    match key {
        FactKey::Version => {
            facts.server_version = rows.first().and_then(|r| opt(r.first()));
        }
        FactKey::CurrentUser => {
            if matches!(db, DatabaseType::MySQL) {
                let mut user = UserFact {
                    can_login: true,
                    ..Default::default()
                };
                for row in &rows {
                    let line = cell(row, 0);
                    let upper = line.to_ascii_uppercase();
                    if user.name.is_empty() {
                        let (n, h) = mysql_grantee(line);
                        user.name = n;
                        user.host = h;
                    }
                    if upper.contains("ALL PRIVILEGES ON *.*") || upper.contains(" SUPER") {
                        user.superuser = true;
                    }
                }
                facts.current_user = (!rows.is_empty()).then_some(user);
            } else {
                facts.current_user = rows.first().map(|r| UserFact {
                    name: cell(r, 0).to_string(),
                    host: None,
                    superuser: truthy(cell(r, 1)),
                    can_login: truthy(cell(r, 2)),
                    empty_password: None,
                });
            }
        }
        FactKey::Users => {
            let users = rows
                .iter()
                .map(|r| match db {
                    DatabaseType::MySQL => UserFact {
                        name: cell(r, 0).to_string(),
                        host: opt(r.get(1)),
                        superuser: false,
                        // Akun socket/LDAP tidak memakai password sama sekali.
                        empty_password: Some(
                            truthy(cell(r, 2)) && !external_auth_plugin(cell(r, 4)),
                        ),
                        can_login: !truthy(cell(r, 3)),
                    },
                    _ => UserFact {
                        name: cell(r, 0).to_string(),
                        host: None,
                        superuser: truthy(cell(r, 1)),
                        can_login: truthy(cell(r, 2)),
                        empty_password: None,
                    },
                })
                .collect();
            facts.users = Some(users);
        }
        FactKey::Settings => {
            for r in &rows {
                let name = cell(r, 0).to_ascii_lowercase();
                if !name.is_empty() {
                    facts.settings.insert(name, cell(r, 1).to_ascii_lowercase());
                }
            }
        }
        FactKey::PublicGrants => {
            facts.public_grants = Some(
                rows.iter()
                    .map(|r| format!("{}.{} ({})", cell(r, 0), cell(r, 1), cell(r, 2)))
                    .collect(),
            );
        }
        FactKey::Tables => {
            for r in &rows {
                let schema = opt(r.first());
                let name = cell(r, 1);
                if name.is_empty() {
                    continue;
                }
                let rls = opt(r.get(2)).map(|v| truthy(&v));
                let pk = truthy(cell(r, 3));
                let t = table_mut(&mut facts.tables, schema, name);
                t.rls_enabled = rls;
                t.has_primary_key = pk;
            }
        }
        FactKey::Columns => {
            let sqlite = matches!(db, DatabaseType::SQLite);
            for r in &rows {
                let schema = opt(r.first());
                let name = cell(r, 1);
                if name.is_empty() {
                    continue;
                }
                let t = table_mut(&mut facts.tables, schema, name);
                t.columns
                    .push((cell(r, 2).to_string(), cell(r, 3).to_string()));
                if sqlite && cell(r, 4).parse::<i64>().is_ok_and(|pk| pk > 0) {
                    t.has_primary_key = true;
                }
            }
            if truncated {
                facts.skipped.push(Skipped {
                    check: "facts:columns".into(),
                    target: facts.conn.name.clone(),
                    reason: "only the first 5,000 columns were inspected".into(),
                });
            }
        }
    }
}

/// Host lokal: localhost, 127.0.0.0/8, ::1, kosong, atau path socket.
/// Plugin MySQL/MariaDB yang mengautentikasi tanpa password tersimpan.
fn external_auth_plugin(plugin: &str) -> bool {
    let p = plugin.trim().to_ascii_lowercase();
    p == "auth_socket"
        || p == "unix_socket"
        || p.starts_with("authentication_ldap")
        || p == "authentication_pam"
        || p == "auth_pam"
}

pub fn is_local_host(host: &str) -> bool {
    let h = host.trim().trim_start_matches('[').trim_end_matches(']');
    if h.is_empty() || h.starts_with('/') || h.eq_ignore_ascii_case("localhost") || h == "::1" {
        return true;
    }
    match h.parse::<std::net::IpAddr>() {
        Ok(ip) => ip.is_loopback(),
        Err(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::enums::DatabaseType;

    fn rows(r: &[&[&str]]) -> Result<(Vec<Vec<String>>, bool), String> {
        Ok((
            r.iter()
                .map(|row| row.iter().map(|c| c.to_string()).collect())
                .collect(),
            false,
        ))
    }

    #[test]
    fn every_fact_query_is_a_read() {
        for db in [
            DatabaseType::PostgreSQL,
            DatabaseType::MySQL,
            DatabaseType::MsSQL,
            DatabaseType::SQLite,
        ] {
            let qs = fact_queries(&db);
            assert!(!qs.is_empty());
            for q in qs {
                assert!(
                    crate::agent::classify::is_read_only(&db, q.sql),
                    "{}",
                    q.sql
                );
            }
        }
        assert!(fact_queries(&DatabaseType::Redis).is_empty());
        assert!(fact_queries(&DatabaseType::MongoDB).is_empty());
    }

    #[test]
    fn postgres_rows_become_facts() {
        let db = DatabaseType::PostgreSQL;
        let mut f = DbFacts::default();
        apply(
            &mut f,
            &db,
            FactKey::Users,
            rows(&[&["postgres", "t", "t"], &["app", "f", "t"]]),
        );
        let users = f.users.as_ref().unwrap();
        assert_eq!(users.len(), 2);
        assert!(users[0].superuser && !users[1].superuser);
        apply(
            &mut f,
            &db,
            FactKey::Settings,
            rows(&[&["ssl", "off"], &["password_encryption", "MD5"]]),
        );
        assert_eq!(f.settings["ssl"], "off");
        assert_eq!(f.settings["password_encryption"], "md5");
        apply(
            &mut f,
            &db,
            FactKey::Tables,
            rows(&[
                &["public", "orders", "f", "t"],
                &["public", "logs", "f", "f"],
            ]),
        );
        apply(
            &mut f,
            &db,
            FactKey::Columns,
            rows(&[
                &["public", "orders", "id", "integer"],
                &["public", "orders", "email", "text"],
            ]),
        );
        let orders = f.tables.iter().find(|t| t.name == "orders").unwrap();
        let logs = f.tables.iter().find(|t| t.name == "logs").unwrap();
        assert!(orders.has_primary_key && !logs.has_primary_key);
        assert_eq!(orders.columns.len(), 2);
        assert_eq!(orders.rls_enabled, Some(false));
        apply(
            &mut f,
            &db,
            FactKey::PublicGrants,
            rows(&[&["public", "orders", "SELECT"]]),
        );
        assert_eq!(
            f.public_grants,
            Some(vec!["public.orders (SELECT)".to_string()])
        );
        apply(
            &mut f,
            &db,
            FactKey::CurrentUser,
            rows(&[&["app", "f", "t"]]),
        );
        assert_eq!(f.current_user.as_ref().map(|u| u.superuser), Some(false));
        apply(&mut f, &db, FactKey::Version, rows(&[&["16.2"]]));
        assert_eq!(f.server_version.as_deref(), Some("16.2"));
    }

    #[test]
    fn mysql_rows_become_facts() {
        let db = DatabaseType::MySQL;
        let mut f = DbFacts::default();
        apply(
            &mut f,
            &db,
            FactKey::CurrentUser,
            rows(&[&["GRANT ALL PRIVILEGES ON *.* TO `root`@`%` WITH GRANT OPTION"]]),
        );
        assert!(f.current_user.as_ref().unwrap().superuser);
        apply(
            &mut f,
            &db,
            FactKey::CurrentUser,
            rows(&[&["GRANT SELECT ON `shop`.* TO `app`@`10.%`"]]),
        );
        let cu = f.current_user.as_ref().unwrap();
        assert!(!cu.superuser);
        assert_eq!(cu.name, "app");
        apply(
            &mut f,
            &db,
            FactKey::Users,
            rows(&[
                &["root", "%", "0", "N"],
                &["old", "localhost", "1", "N"],
                &["gone", "localhost", "1", "Y"],
            ]),
        );
        let users = f.users.as_ref().unwrap();
        assert_eq!(users[0].host.as_deref(), Some("%"));
        assert_eq!(users[0].empty_password, Some(false));
        assert_eq!(users[1].empty_password, Some(true));
        assert!(users[1].can_login);
        assert!(!users[2].can_login);
        apply(
            &mut f,
            &db,
            FactKey::Settings,
            rows(&[
                &["local_infile", "ON"],
                &["require_secure_transport", "OFF"],
            ]),
        );
        assert_eq!(f.settings["local_infile"], "on");
    }

    #[test]
    fn sqlite_rows_become_tables() {
        let mut f = DbFacts::default();
        apply(
            &mut f,
            &DatabaseType::SQLite,
            FactKey::Columns,
            rows(&[
                &["NULL", "t", "id", "INTEGER", "1"],
                &["NULL", "t", "n", "TEXT", "0"],
                &["NULL", "u", "x", "TEXT", "0"],
            ]),
        );
        let t = f.tables.iter().find(|t| t.name == "t").unwrap();
        let u = f.tables.iter().find(|t| t.name == "u").unwrap();
        assert!(t.has_primary_key && !u.has_primary_key);
        assert_eq!(t.schema, None);
        assert_eq!(t.columns.len(), 2);
    }

    #[test]
    fn denied_fact_query_becomes_skipped() {
        let mut f = DbFacts::default();
        apply(
            &mut f,
            &DatabaseType::MySQL,
            FactKey::Users,
            Err("SELECT command denied to user 'app'@'%' for table 'user'".into()),
        );
        assert!(f.users.is_none());
        assert_eq!(f.skipped.len(), 1);
        assert_eq!(f.skipped[0].check, "facts:users");
    }

    #[test]
    fn truncated_columns_are_reported() {
        let mut f = DbFacts::default();
        apply(
            &mut f,
            &DatabaseType::PostgreSQL,
            FactKey::Columns,
            Ok((
                vec![vec!["public".into(), "a".into(), "id".into(), "int".into()]],
                true,
            )),
        );
        assert_eq!(f.skipped[0].check, "facts:columns");
        assert_eq!(
            f.skipped[0].reason,
            "only the first 5,000 columns were inspected"
        );
    }

    #[test]
    fn local_hosts() {
        for h in [
            "localhost",
            "127.0.0.1",
            "127.8.9.1",
            "::1",
            "",
            "/var/run/mysqld/mysqld.sock",
        ] {
            assert!(is_local_host(h), "{h}");
        }
        for h in ["10.0.0.5", "db.internal", "127.0.0.1.evil.com"] {
            assert!(!is_local_host(h), "{h}");
        }
    }

    #[test]
    fn mysql_socket_accounts_are_not_empty_passwords() {
        let mut f = DbFacts::default();
        apply(
            &mut f,
            &DatabaseType::MySQL,
            FactKey::Users,
            rows(&[
                &["root", "localhost", "1", "N", "auth_socket"],
                &["maria", "localhost", "1", "N", "unix_socket"],
                &["old", "localhost", "1", "N", "mysql_native_password"],
            ]),
        );
        let users = f.users.as_ref().unwrap();
        assert_eq!(users[0].empty_password, Some(false));
        assert_eq!(users[1].empty_password, Some(false));
        assert_eq!(users[2].empty_password, Some(true));
        let sql = fact_queries(&DatabaseType::MySQL)
            .into_iter()
            .find(|q| q.key == FactKey::Users)
            .unwrap()
            .sql;
        assert!(sql.contains("plugin"), "{sql}");
    }
}
