//! Tool agent `list_frequent_queries`: query yang paling sering dijalankan
//! user, dikelompokkan per kluster tabel (analisis yang sama dengan jendela
//! Harness History). Read-only; hanya membaca `query_stats` dan
//! `query_history`. Koneksi yang diblokir untuk klien ini tidak ikut.

use std::collections::{HashMap, HashSet};

use serde::Serialize;

use super::core::{AgentError, HeadlessSession};
use crate::history_harness::{self, AnalyzeOptions, ConnInfo, HistoryHarnessError, TableGroup};
use crate::models::enums::DatabaseType;

/// Kelompok maksimum per jawaban.
const MAX_GROUPS: usize = 50;
/// Teks satu query di jawaban dipotong di panjang ini.
const MAX_SQL_CHARS: usize = 1_500;

#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct FrequentQueriesResult {
    /// Kelompok per kluster tabel, paling sering dijalankan lebih dulu.
    pub groups: Vec<TableGroup>,
    /// Query unik yang dibaca.
    pub total_queries: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
}

impl From<HistoryHarnessError> for AgentError {
    fn from(e: HistoryHarnessError) -> Self {
        match e {
            HistoryHarnessError::Db(e) => AgentError::Cache(e),
            HistoryHarnessError::Io(e) => AgentError::Io(e),
            HistoryHarnessError::AiReply(m) => AgentError::Refused(m),
        }
    }
}

impl HeadlessSession {
    pub async fn frequent_queries(
        &self,
        client: &str,
        connection_id: Option<i64>,
        days: Option<i64>,
        min_runs: Option<usize>,
        limit: Option<usize>,
    ) -> Result<FrequentQueriesResult, AgentError> {
        let visible: HashMap<i64, ConnInfo> = self
            .list_connections_for(client)
            .await?
            .into_iter()
            .filter_map(|c| {
                DatabaseType::from_db_str(&c.summary.kind).map(|db_type| {
                    (
                        c.summary.id,
                        ConnInfo {
                            name: c.summary.name,
                            db_type,
                        },
                    )
                })
            })
            .collect();
        if let Some(id) = connection_id
            && !visible.contains_key(&id)
        {
            return Err(AgentError::Refused(format!(
                "connection {id} is not available to this client; call list_connections"
            )));
        }
        let days = days
            .unwrap_or(history_harness::DEFAULT_WINDOW_DAYS)
            .clamp(1, 365);
        let raw = history_harness::load_raw_queries(self.cache_pool(), connection_id, days).await?;
        let opts = AnalyzeOptions {
            min_runs: min_runs.unwrap_or(history_harness::DEFAULT_MIN_RUNS).max(1),
            ..Default::default()
        };
        let mut report = history_harness::analyze(&raw, &visible, &HashSet::new(), &opts);
        report
            .groups
            .truncate(limit.unwrap_or(10).clamp(1, MAX_GROUPS));
        for g in &mut report.groups {
            for q in &mut g.queries {
                if let Some((cut, _)) = q.sql.char_indices().nth(MAX_SQL_CHARS) {
                    q.sql = format!("{}…", &q.sql[..cut]);
                }
            }
        }
        Ok(FrequentQueriesResult {
            hint: report.groups.is_empty().then(|| {
                "no query was run often enough in this period; lower min_runs or widen days"
                    .to_string()
            }),
            total_queries: report.total_queries,
            groups: report.groups,
        })
    }
}
