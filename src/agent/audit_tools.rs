//! Pengumpul fakta Security Audit di atas [`HeadlessSession`]: hanya query
//! katalog yang read-only, tanpa mencatat ke query history.

use std::time::Duration;

use super::core::{AgentError, AgentLimits, AgentQueryResult, HeadlessSession};
use crate::models::enums::DatabaseType;
use crate::models::structs::ConnectionConfig;
use crate::security_audit::Skipped;
use crate::security_audit::db_facts::{
    self, ConnFacts, DbFacts, MAX_FACT_ROWS, engine_key, is_local_host,
};

/// Batas waktu satu query fakta.
const FACT_TIMEOUT: Duration = Duration::from_secs(15);

/// Fakta tingkat koneksi dari konfigurasi; tidak menyalin password atau kunci.
pub(crate) fn conn_facts(cfg: &ConnectionConfig, env: Option<&str>) -> ConnFacts {
    let host_is_local = match cfg.connection_type {
        // Koneksi SQLite adalah file di mesin ini.
        DatabaseType::SQLite => true,
        _ => is_local_host(&cfg.host),
    };
    ConnFacts {
        connection_id: cfg.id.unwrap_or_default(),
        name: cfg.name.clone(),
        engine: engine_key(&cfg.connection_type).to_string(),
        environment: env.map(str::to_string),
        host_is_local,
        tls: cfg.ssl_enabled,
        tls_verify: cfg.ssl_enabled && cfg.ssl_verify_server,
        ssh: cfg.ssh_enabled,
        ssh_accepts_unknown_hosts: cfg.ssh_enabled && cfg.ssh_accept_unknown_host_keys,
        has_password: !cfg.password.is_empty(),
    }
}

impl HeadlessSession {
    /// Seperti `run_query` tetapi tidak menulis ke query_history dan memakai
    /// batas baris sendiri (tidak dibatasi `AgentLimits::max_rows`).
    pub(crate) async fn run_query_unrecorded(
        &self,
        id: i64,
        sql: &str,
        database: Option<&str>,
        max_rows: usize,
    ) -> Result<AgentQueryResult, AgentError> {
        let conn = self.load_connection(id).await?;
        Self::refuse_unless_read(&conn, sql)?;
        let limits = AgentLimits {
            max_rows: max_rows.max(1),
            max_cell_chars: 500,
            max_result_bytes: 16 * 1024 * 1024,
            ..self.limits.clone()
        };
        self.execute_read_with_limits(id, sql, database, limits)
            .await
    }

    /// Environment efektif satu koneksi (`production`, ...), bila diketahui.
    async fn connection_environment(&self, cfg: &ConnectionConfig) -> Option<String> {
        let explicit = match cfg.id {
            Some(id) => crate::connection_env::load_all(self.cache_pool())
                .await
                .ok()
                .and_then(|m| m.get(&id).copied()),
            None => None,
        };
        crate::connection_env::effective(explicit, &cfg.name).map(|e| e.key().to_string())
    }

    /// Fakta satu koneksi. Tidak pernah gagal: kegagalan menjadi `skipped`.
    pub async fn audit_db_facts(&self, id: i64) -> DbFacts {
        let cfg = match self.load_connection(id).await {
            Ok(c) => c,
            Err(e) => {
                return DbFacts {
                    conn: ConnFacts {
                        connection_id: id,
                        ..Default::default()
                    },
                    skipped: vec![Skipped {
                        check: "facts:connect".into(),
                        target: format!("connection {id}"),
                        reason: e.to_string(),
                    }],
                    ..Default::default()
                };
            }
        };
        let env = self.connection_environment(&cfg).await;
        let mut facts = DbFacts {
            conn: conn_facts(&cfg, env.as_deref()),
            ..Default::default()
        };
        let queries = db_facts::fact_queries(&cfg.connection_type);
        if queries.is_empty() {
            return facts;
        }
        if let Err(e) = self.pool_for(id).await {
            facts.skipped.push(Skipped {
                check: "facts:connect".into(),
                target: cfg.name.clone(),
                reason: e.to_string(),
            });
            return facts;
        }
        let mut failures = 0;
        for q in &queries {
            let res = tokio::time::timeout(
                FACT_TIMEOUT,
                self.run_query_unrecorded(id, q.sql, None, MAX_FACT_ROWS),
            )
            .await;
            let res = match res {
                Err(_) => Err("timed out after 15 s".to_string()),
                Ok(Err(e)) => Err(e.to_string()),
                Ok(Ok(r)) => Ok((r.rows, r.truncated)),
            };
            if res.is_err() {
                failures += 1;
            }
            db_facts::apply(&mut facts, &cfg.connection_type, q.key, res);
        }
        // Pool dibuka malas: bila semua query gagal, server tidak terjangkau.
        if failures == queries.len() {
            let reason = facts
                .skipped
                .first()
                .map(|s| s.reason.clone())
                .unwrap_or_default();
            facts.skipped = vec![Skipped {
                check: "facts:connect".into(),
                target: cfg.name.clone(),
                reason,
            }];
        }
        facts
    }

    /// Koneksi milik project (dan environment bila diberi), sebagai (id, nama).
    /// Environment dengan daftar koneksi kosong berarti semua koneksi project.
    pub async fn audit_project_connections(
        &self,
        project: &crate::project::Project,
        env: Option<&str>,
    ) -> Result<Vec<(i64, String)>, AgentError> {
        let conns = self.list_connections().await?;
        let wanted: Option<&Vec<String>> = env
            .and_then(|name| project.env(name))
            .map(|e| &e.connections)
            .filter(|c| !c.is_empty());
        Ok(conns
            .into_iter()
            .filter(|c| match wanted {
                Some(names) => names.iter().any(|n| n == &c.name),
                None => project.owns_connection_entry(&c.name, c.folder.as_deref()),
            })
            .map(|c| (c.id, c.name))
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::enums::DatabaseType;
    use crate::models::structs::ConnectionConfig;

    const CONN_SCHEMA: &str = "CREATE TABLE connections (id INTEGER PRIMARY KEY, name TEXT, host TEXT, port TEXT, \
         username TEXT, password TEXT, database_name TEXT, connection_type TEXT, folder TEXT, \
         ssh_enabled INTEGER, ssh_host TEXT, ssh_port TEXT, ssh_username TEXT, ssh_auth_method TEXT, \
         ssh_private_key TEXT, ssh_password TEXT, ssh_accept_unknown_host_keys INTEGER, ssh_jump_host TEXT, \
         ssl_enabled INTEGER, ssl_ca_cert TEXT, ssl_client_cert TEXT, ssl_client_key TEXT, \
         ssl_key_passphrase TEXT, ssl_verify_server INTEGER); \
         CREATE TABLE query_history (id INTEGER PRIMARY KEY AUTOINCREMENT, query_text TEXT NOT NULL, \
         connection_id INTEGER NOT NULL, connection_name TEXT NOT NULL, executed_at DATETIME DEFAULT CURRENT_TIMESTAMP);";

    struct Fx {
        session: HeadlessSession,
        cache: sqlx::SqlitePool,
        db_file: std::path::PathBuf,
    }

    impl Drop for Fx {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.db_file);
        }
    }

    async fn fixture(tag: &str) -> Fx {
        let cache = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .expect("cache");
        sqlx::query(CONN_SCHEMA)
            .execute(&cache)
            .await
            .expect("schema");
        let db_file =
            std::env::temp_dir().join(format!("tabular-audit-{tag}-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&db_file);
        sqlx::query(
            "INSERT INTO connections (id, name, host, port, username, password, database_name, connection_type, folder) \
             VALUES (7, 'local', ?, '', '', 's3cret-pw', '', 'SQLite', NULL)",
        )
        .bind(db_file.to_string_lossy().to_string())
        .execute(&cache)
        .await
        .expect("insert");
        {
            let target = sqlx::sqlite::SqlitePoolOptions::new()
                .max_connections(1)
                .connect(&format!("sqlite://{}?mode=rwc", db_file.to_string_lossy()))
                .await
                .expect("target");
            sqlx::query(
                "CREATE TABLE a (id INTEGER PRIMARY KEY, email TEXT); CREATE TABLE b (x TEXT)",
            )
            .execute(&target)
            .await
            .expect("seed");
        }
        Fx {
            session: HeadlessSession::new(cache.clone()),
            cache,
            db_file,
        }
    }

    async fn history_count(pool: &sqlx::SqlitePool) -> i64 {
        let (n,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM query_history")
            .fetch_one(pool)
            .await
            .expect("count");
        n
    }

    #[tokio::test]
    async fn sqlite_facts_are_collected_without_history() {
        let fx = fixture("facts").await;
        let facts = fx.session.audit_db_facts(7).await;
        assert_eq!(facts.conn.engine, "sqlite");
        assert!(facts.conn.host_is_local);
        let a = facts.tables.iter().find(|t| t.name == "a").expect("a");
        let b = facts.tables.iter().find(|t| t.name == "b").expect("b");
        assert!(a.has_primary_key && !b.has_primary_key);
        assert_eq!(a.columns.len(), 2);
        assert!(facts.skipped.is_empty(), "{:?}", facts.skipped);
        assert_eq!(history_count(&fx.cache).await, 0);
    }

    #[tokio::test]
    async fn run_query_still_records_history() {
        let fx = fixture("hist").await;
        fx.session
            .run_query(7, "SELECT 1", None, None)
            .await
            .expect("query");
        assert_eq!(history_count(&fx.cache).await, 1);
    }

    #[tokio::test]
    async fn unrecorded_query_still_refuses_writes() {
        let fx = fixture("refuse").await;
        let res = fx
            .session
            .run_query_unrecorded(7, "DELETE FROM a", None, 10)
            .await;
        assert!(matches!(res, Err(AgentError::Refused(_))), "{res:?}");
        let ok = fx
            .session
            .run_query_unrecorded(7, "SELECT name FROM sqlite_master", None, 5_000)
            .await
            .expect("read");
        assert_eq!(ok.rows.len(), 2);
    }

    #[tokio::test]
    async fn unrecorded_query_is_not_capped_at_agent_limits() {
        let fx = fixture("cap").await;
        let res = fx
            .session
            .run_query_unrecorded(
                7,
                "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 600) SELECT i FROM n",
                None,
                5_000,
            )
            .await
            .expect("read");
        assert_eq!(res.rows.len(), 600);
        assert!(!res.truncated);
    }

    #[tokio::test]
    async fn unreachable_connection_is_skipped_not_fatal() {
        let fx = fixture("down").await;
        sqlx::query(
            "INSERT INTO connections (id, name, host, port, username, password, database_name, connection_type) \
             VALUES (8, 'pg-down', '127.0.0.1', '1', 'u', 'p', 'x', 'PostgreSQL')",
        )
        .execute(&fx.cache)
        .await
        .expect("insert");
        let facts = fx.session.audit_db_facts(8).await;
        assert!(
            facts.skipped.iter().any(|s| s.check == "facts:connect"),
            "{:?}",
            facts.skipped
        );
        assert_eq!(facts.skipped.len(), 1);
        assert!(facts.tables.is_empty());
        assert_eq!(facts.conn.engine, "postgresql");
        assert!(facts.conn.host_is_local);
    }

    #[tokio::test]
    async fn project_connections_follow_environment() {
        let fx = fixture("env").await;
        for (id, name) in [(10, "shop-dev"), (11, "shop-prod"), (12, "other")] {
            sqlx::query(
                "INSERT INTO connections (id, name, host, port, database_name, connection_type, folder) \
                 VALUES (?, ?, 'h', '', '', 'PostgreSQL', NULL)",
            )
            .bind(id)
            .bind(name)
            .execute(&fx.cache)
            .await
            .expect("insert");
        }
        let mut prod = crate::project::ProjectEnv::new("prod", None);
        prod.connections = vec!["shop-prod".into()];
        let mut dev = crate::project::ProjectEnv::new("dev", None);
        dev.connections = vec!["shop-dev".into()];
        let empty = crate::project::ProjectEnv::new("empty", None);
        let project = crate::project::Project {
            id: "p".into(),
            name: "Shop".into(),
            environments: vec![prod, dev, empty],
            ..Default::default()
        };
        let got = fx
            .session
            .audit_project_connections(&project, Some("prod"))
            .await
            .expect("conns");
        assert_eq!(got, vec![(11, "shop-prod".to_string())]);
        let mut all = fx
            .session
            .audit_project_connections(&project, None)
            .await
            .expect("conns");
        all.sort();
        assert_eq!(
            all,
            vec![(10, "shop-dev".to_string()), (11, "shop-prod".to_string())]
        );
        // Environment tanpa koneksi: semua koneksi milik project.
        let mut e = fx
            .session
            .audit_project_connections(&project, Some("empty"))
            .await
            .expect("conns");
        e.sort();
        assert_eq!(e.len(), 2);
    }

    #[test]
    fn facts_never_hold_the_password() {
        let cfg = ConnectionConfig {
            name: "main".into(),
            host: "db.internal".into(),
            password: "s3cret-pw".into(),
            ssh_password: "ssh-pw-123".into(),
            ssl_enabled: true,
            ssl_verify_server: false,
            connection_type: DatabaseType::PostgreSQL,
            ..Default::default()
        };
        let facts = conn_facts(&cfg, Some("production"));
        let json = serde_json::to_string(&facts).expect("json");
        assert!(!json.contains("s3cret-pw") && !json.contains("ssh-pw-123"));
        assert!(facts.has_password && facts.tls && !facts.tls_verify && !facts.host_is_local);
        assert_eq!(facts.environment.as_deref(), Some("production"));
    }
}
