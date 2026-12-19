//! Jejak lintas alat: dari tabel ke endpoint, test, dan kode; dari endpoint
//! ke tabel, test, dan sumber route.
//!
//! Headless. Hanya membaca yang sudah ditautkan (diagram, koleksi HTTP, suite
//! project, repository yang ditautkan); tidak menjalankan git dan tidak
//! membaca folder lain. Cuplikan kode melewati `repo_scan::redact`.

use std::collections::HashSet;
use std::path::PathBuf;

use crate::http_collection::{HttpWorkspace, SavedRequest};
use crate::http_tests::HttpTestSuite;
use crate::models::structs::DiagramState;
use crate::repo_setup::store::RepoSetup;

use super::context::{self, TableEndpoint};
use super::core::{AgentError, HeadlessSession};
use super::knowledge;

/// Jumlah maksimum cuplikan kode di jejak satu tabel.
pub const MAX_TRAIL_CODE: usize = 40;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrailTest {
    pub suite_id: String,
    pub suite_name: String,
    /// Jumlah step suite yang cocok.
    pub steps: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrailCode {
    pub root: PathBuf,
    /// Relatif terhadap `root`, pemisah `/`.
    pub path: String,
    pub line: usize,
    pub snippet: String,
    /// Ditemukan dalam konteks SQL/ORM.
    pub strong: bool,
}

#[derive(Debug, Clone, Default)]
pub struct TableTrail {
    pub table: String,
    pub endpoints: Vec<TableEndpoint>,
    /// Suite yang step database-nya membaca tabel ini.
    pub db_tests: Vec<TrailTest>,
    /// Paling banyak [`MAX_TRAIL_CODE`], hit kuat lebih dulu.
    pub code: Vec<TrailCode>,
    /// Penjelasan bila sebagian data tidak ada (tanpa diagram, tanpa repo).
    pub hints: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct TrailRequest {
    pub connection_id: i64,
    pub database: Option<String>,
    pub table: String,
    pub project_id: Option<String>,
    pub with_code: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrailTable {
    pub connection_id: i64,
    pub database: String,
    pub table: String,
}

#[derive(Debug, Clone, Default)]
pub struct EndpointTrail {
    pub tables: Vec<TrailTable>,
    pub tests: Vec<TrailTest>,
    /// Lokasi definisi route (`path/file:line`).
    pub source: Option<String>,
}

/// Suite yang punya step database aktif yang menyebut `table` (nama penuh
/// atau nama pendek tanpa skema).
pub fn db_tests_for(table: &str, suites: &[HttpTestSuite]) -> Vec<TrailTest> {
    let full = table.trim().to_lowercase();
    let short = full.rsplit('.').next().unwrap_or(&full).to_string();
    suites
        .iter()
        .filter_map(|suite| {
            let steps = suite
                .steps
                .iter()
                .filter(|s| s.enabled)
                .filter_map(|s| s.db.as_ref())
                .filter(|db| {
                    let tokens = context::ident_tokens(&db.sql);
                    tokens.contains(&full) || tokens.contains(&short)
                })
                .count();
            (steps > 0).then(|| TrailTest {
                suite_id: suite.id.clone(),
                suite_name: suite.name.clone(),
                steps,
            })
        })
        .collect()
}

/// Jejak satu endpoint. `diagrams` = (id koneksi, database, state). Link
/// dicocokkan lewat id request lebih dulu (request yang diganti nama tetap
/// tertaut), baru lewat `METHOD /path`.
pub fn endpoint_trail(
    req: &SavedRequest,
    diagrams: &[(i64, String, DiagramState)],
    suites: &[HttpTestSuite],
) -> EndpointTrail {
    let ep = crate::repo_links::EndpointTables::from_request(req);
    let method = ep.method.trim().to_uppercase();
    let path = ep.path.trim().to_string();
    let by_id = |l: &crate::models::structs::EndpointLink| {
        !req.id.is_empty() && l.request_id.as_deref() == Some(req.id.as_str())
    };
    let by_route = |l: &crate::models::structs::EndpointLink| {
        l.method.trim().to_uppercase() == method && l.path.trim() == path
    };
    let any_by_id = diagrams
        .iter()
        .any(|(_, _, st)| st.endpoint_links.iter().any(by_id));

    let mut out = EndpointTrail::default();
    for (conn, db, state) in diagrams {
        for link in state
            .endpoint_links
            .iter()
            .filter(|l| if any_by_id { by_id(l) } else { by_route(l) })
        {
            let name = state
                .nodes
                .iter()
                .find(|n| n.id == link.table)
                .map(knowledge::node_name)
                .unwrap_or(&link.table)
                .to_string();
            let t = TrailTable {
                connection_id: *conn,
                database: db.clone(),
                table: name,
            };
            if !out.tables.contains(&t) {
                out.tables.push(t);
            }
            if out.source.is_none() {
                out.source = link.source.clone();
            }
        }
    }
    if out.source.is_none() {
        out.source = req.source.clone();
    }

    let key = crate::http_test_report::endpoint_key(req);
    for suite in suites {
        let steps = suite
            .steps
            .iter()
            .filter(|s| s.enabled && s.kind.is_http())
            .filter(|s| {
                (!req.id.is_empty() && s.request_id.as_deref() == Some(req.id.as_str()))
                    || crate::http_test_report::endpoint_key(&s.request) == key
            })
            .count();
        if steps > 0 {
            out.tests.push(TrailTest {
                suite_id: suite.id.clone(),
                suite_name: suite.name.clone(),
                steps,
            });
        }
    }
    out
}

/// Suite yang diperiksa jejak: milik project, atau semua suite bila tidak
/// ada project aktif (sama dengan jejak endpoint).
pub fn trail_suites(
    project_id: Option<&str>,
    load_project: impl Fn(&str) -> Vec<HttpTestSuite>,
    load_all: impl Fn() -> Vec<HttpTestSuite>,
) -> Vec<HttpTestSuite> {
    match project_id {
        Some(p) => load_project(p),
        None => load_all(),
    }
}

impl HeadlessSession {
    /// Jejak satu tabel: endpoint yang memakainya, test (HTTP dan step
    /// database), dan kode di repository yang ditautkan. `Err` hanya untuk
    /// koneksi atau database yang tidak dikenal.
    pub async fn table_trail(&self, req: &TrailRequest) -> Result<TableTrail, AgentError> {
        let conn = self.load_connection(req.connection_id).await?;
        let db = self
            .resolve_database(&conn, req.database.as_deref())
            .await?;
        let workspaces = tokio::task::spawn_blocking(crate::http_collection::load_workspaces)
            .await
            .unwrap_or_default();
        let project_id = req.project_id.clone();
        let suites = tokio::task::spawn_blocking(move || {
            trail_suites(
                project_id.as_deref(),
                crate::http_tests::load_project_suites,
                crate::http_tests::load_suites,
            )
        })
        .await
        .unwrap_or_default();
        let setups = if req.with_code {
            crate::repo_setup::store::RepoSetupStore::load(
                self.app_dir().join(crate::repo_setup::store::FILE_NAME),
            )
            .setups
        } else {
            Vec::new()
        };
        Ok(self
            .trail_from(req, &db, &workspaces, &suites, &setups)
            .await)
    }

    /// Inti [`Self::table_trail`] dengan sumber data eksplisit (untuk tes).
    pub(super) async fn trail_from(
        &self,
        req: &TrailRequest,
        db: &str,
        workspaces: &[HttpWorkspace],
        suites: &[HttpTestSuite],
        setups: &[RepoSetup],
    ) -> TableTrail {
        let table = req.table.trim().to_string();
        let tables = vec![table.clone()];
        let mut trail = TableTrail {
            table: table.clone(),
            ..Default::default()
        };
        let (loaded, note) = self.load_any_diagram(req.connection_id, db).await;
        let state = loaded.map(|(s, _)| s);
        trail.hints.extend(note);
        if state.is_none() {
            trail.hints.push(
                "no Tabular diagram for this database yet (Show Diagram in the sidebar); \
                 endpoints linked in a diagram appear here"
                    .to_string(),
            );
        }
        let focus_ids: HashSet<String> = match &state {
            Some(state) => crate::diagram_notes::resolve_table(&state.nodes, &table)
                .map(|n| n.id.clone())
                .into_iter()
                .collect(),
            None => HashSet::new(),
        };
        trail.endpoints =
            context::endpoints_for_tables(state.as_ref(), workspaces, suites, &tables, &focus_ids);
        trail.db_tests = db_tests_for(&table, suites);

        if req.with_code {
            let (roots, skipped) = context::collect_roots(
                self.app_dir(),
                state.as_ref(),
                workspaces,
                setups,
                &tables,
                &focus_ids,
                req.connection_id,
                req.project_id.as_deref(),
            );
            trail.hints.extend(skipped);
            if roots.is_empty() {
                trail.hints.push(
                    "no code repository is linked to this table; link one in the diagram \
                     (group menu > Repository) or on the API folder (Set Repository…)"
                        .to_string(),
                );
            }
            let candidates = vec![crate::repo_scan::Candidate {
                id: table.clone(),
                title: table.clone(),
            }];
            for root in roots {
                match context::scan_root(root, candidates.clone()).await {
                    Ok(outcome) => {
                        for hit in outcome.report.hits {
                            for e in hit.evidence {
                                trail.code.push(TrailCode {
                                    root: outcome.root.path.clone(),
                                    path: e.path,
                                    line: e.line,
                                    snippet: crate::repo_scan::redact(e.snippet.trim()),
                                    strong: e.strong,
                                });
                            }
                        }
                    }
                    Err(e) => trail.hints.push(e),
                }
            }
            trail.code.sort_by_key(|c| !c.strong);
            trail.code.truncate(MAX_TRAIL_CODE);
        }
        trail
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http_test_db::{DbQueryStep, StepKind};
    use crate::http_tests::HttpTestStep;
    use crate::models::structs::{DiagramNode, EndpointLink, HttpMethod};

    fn node(id: &str) -> DiagramNode {
        DiagramNode {
            id: id.into(),
            title: id.into(),
            pos: eframe::egui::Pos2::ZERO,
            size: eframe::egui::Vec2::ZERO,
            columns: Vec::new(),
            foreign_keys: Vec::new(),
            group_ids: Vec::new(),
            group_id: None,
            column_meta: Vec::new(),
            detached: false,
            database_name: None,
            connection_id: None,
            connection_name: None,
            hidden_columns: Vec::new(),
            keys_only: false,
            design: None,
        }
    }

    fn link(table: &str, method: &str, path: &str, request_id: Option<&str>) -> EndpointLink {
        EndpointLink {
            table: table.into(),
            method: method.into(),
            path: path.into(),
            summary: String::new(),
            request_id: request_id.map(Into::into),
            repo_key: None,
            source: Some(format!("src/{table}.ts:1")),
        }
    }

    fn state(links: Vec<EndpointLink>) -> DiagramState {
        DiagramState {
            nodes: vec![node("users"), node("orders")],
            endpoint_links: links,
            ..Default::default()
        }
    }

    fn request(id: &str, method: HttpMethod, url: &str) -> SavedRequest {
        SavedRequest {
            id: id.into(),
            method,
            url: url.into(),
            ..Default::default()
        }
    }

    fn http_step(request_id: Option<&str>, req: &SavedRequest) -> HttpTestStep {
        HttpTestStep {
            enabled: true,
            kind: StepKind::Http,
            request_id: request_id.map(Into::into),
            request: req.clone(),
            ..Default::default()
        }
    }

    fn suite(id: &str, steps: Vec<HttpTestStep>) -> HttpTestSuite {
        HttpTestSuite {
            id: id.into(),
            name: format!("Suite {id}"),
            steps,
            ..Default::default()
        }
    }

    #[test]
    fn endpoint_trail_prefers_request_id() {
        let diagrams = vec![(
            1,
            "main".to_string(),
            state(vec![
                link("orders", "GET", "/old", Some("r1")),
                link("users", "GET", "/new", None),
            ]),
        )];
        let req = request("r1", HttpMethod::GET, "/new");
        let trail = endpoint_trail(&req, &diagrams, &[]);
        assert_eq!(
            trail.tables,
            vec![TrailTable {
                connection_id: 1,
                database: "main".into(),
                table: "orders".into(),
            }]
        );
        assert_eq!(trail.source.as_deref(), Some("src/orders.ts:1"));
    }

    #[test]
    fn endpoint_trail_falls_back_to_method_and_path() {
        let diagrams = vec![(
            1,
            "main".to_string(),
            state(vec![link("users", "GET", "/users/{id}", None)]),
        )];
        let req = request("", HttpMethod::GET, "/users/{id}");
        let trail = endpoint_trail(&req, &diagrams, &[]);
        assert_eq!(trail.tables.len(), 1);
        assert_eq!(trail.tables[0].table, "users");
    }

    #[test]
    fn endpoint_trail_lists_tests_by_id_and_key() {
        let req = request("r1", HttpMethod::GET, "{{base_url}}/users");
        let other_copy = request("other", HttpMethod::GET, "{{base_url}}/users");
        let suites = vec![
            suite(
                "a",
                vec![http_step(
                    Some("r1"),
                    &request("r1", HttpMethod::POST, "/x"),
                )],
            ),
            suite("b", vec![http_step(None, &other_copy)]),
            suite(
                "c",
                vec![http_step(None, &request("z", HttpMethod::DELETE, "/zzz"))],
            ),
        ];
        let trail = endpoint_trail(&req, &[], &suites);
        let ids: Vec<(&str, usize)> = trail
            .tests
            .iter()
            .map(|t| (t.suite_id.as_str(), t.steps))
            .collect();
        assert_eq!(ids, vec![("a", 1), ("b", 1)]);
    }

    /// Tanpa project aktif, jejak tabel tetap memeriksa semua suite (bukan
    /// daftar kosong yang membuat setiap endpoint tampak "no test").
    #[test]
    fn trail_suites_fall_back_to_all_suites_without_project() {
        let project = |id: &str| vec![suite(&format!("project-{id}"), Vec::new())];
        let all = || vec![suite("x", Vec::new()), suite("y", Vec::new())];
        let ids = |v: Vec<HttpTestSuite>| v.into_iter().map(|s| s.id).collect::<Vec<_>>();
        assert_eq!(
            ids(trail_suites(Some("p1"), project, all)),
            vec!["project-p1"]
        );
        assert_eq!(ids(trail_suites(None, project, all)), vec!["x", "y"]);
    }

    #[test]
    fn db_steps_count_as_table_tests() {
        let step = HttpTestStep {
            enabled: true,
            kind: StepKind::DbQuery,
            db: Some(DbQueryStep {
                connection_var: "db_main".into(),
                database: None,
                sql: "SELECT 1 FROM public.orders WHERE id = {{id}}".into(),
                wait_until_ms: None,
                poll_ms: 0,
            }),
            ..Default::default()
        };
        let suites = vec![suite("db", vec![step]), suite("none", Vec::new())];
        let tests = db_tests_for("orders", &suites);
        assert_eq!(tests.len(), 1);
        assert_eq!(tests[0].suite_id, "db");
        assert!(db_tests_for("users", &suites).is_empty());
    }

    #[tokio::test]
    async fn table_trail_without_diagram_returns_hint_not_error() {
        let cache = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .expect("cache");
        sqlx::query(
            "CREATE TABLE connections (id INTEGER PRIMARY KEY, name TEXT, host TEXT, port TEXT, \
             username TEXT, password TEXT, database_name TEXT, connection_type TEXT, folder TEXT, \
             ssh_enabled INTEGER, ssh_host TEXT, ssh_port TEXT, ssh_username TEXT, ssh_auth_method TEXT, \
             ssh_private_key TEXT, ssh_password TEXT, ssh_accept_unknown_host_keys INTEGER, ssh_jump_host TEXT, \
             ssl_enabled INTEGER, ssl_ca_cert TEXT, ssl_client_cert TEXT, ssl_client_key TEXT, \
             ssl_key_passphrase TEXT, ssl_verify_server INTEGER); \
             INSERT INTO connections (id, name, host, port, username, password, database_name, connection_type) \
             VALUES (3, 'shop', '/nonexistent/trail-shop.db', '', '', '', 'main', 'SQLite');",
        )
        .execute(&cache)
        .await
        .expect("schema");
        let dir = std::env::temp_dir().join(format!("tabular-trail-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        let session = HeadlessSession::new(cache).with_app_dir(&dir);
        let req = TrailRequest {
            connection_id: 3,
            database: Some("main".into()),
            table: "orders".into(),
            project_id: None,
            with_code: true,
        };
        let trail = session.trail_from(&req, "main", &[], &[], &[]).await;
        assert!(trail.endpoints.is_empty());
        assert!(trail.code.is_empty());
        assert!(!trail.hints.is_empty());
        assert!(matches!(
            session
                .table_trail(&TrailRequest {
                    connection_id: 999,
                    ..req
                })
                .await,
            Err(AgentError::ConnectionNotFound(999))
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
