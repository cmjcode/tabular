//! Job latar Tab Schema Compare: baca dua skema (bersamaan) dan terapkan
//! skrip. Hasil diterapkan ke tab lewat id tab, bukan tab aktif.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use super::Tabular;
use super::background_tasks::{Snapshot, TaskOwner};
use super::schema_compare_ui::{CompareStatus, SchemaCompareTabState};
use crate::schema_compare::ObjectKind;
use crate::schema_compare::fetch::{FetchScope, fetch_schema};

fn state_mut(t: &mut Tabular, tab_id: usize) -> Option<&mut SchemaCompareTabState> {
    t.query_tabs
        .iter_mut()
        .find(|q| q.id == tab_id)
        .and_then(|q| q.schema_compare_state.as_mut())
}

/// Mulai compare untuk tab `tab_id`: sambungkan kedua endpoint dan baca
/// kedua skema bersamaan.
pub(crate) fn start_compare(t: &mut Tabular, tab_id: usize) {
    let Some(st) = state_mut(t, tab_id) else {
        return;
    };
    let (source, target) = (st.source.clone(), st.target.clone());
    let mut kinds = st.script_opts.kinds.clone();
    // Membuat tabel butuh kolom dan primary key-nya.
    if kinds.contains(&ObjectKind::Table) {
        kinds.insert(ObjectKind::Column);
        kinds.insert(ObjectKind::PrimaryKey);
    }
    let endpoint = |t: &Tabular, side: &super::schema_compare_ui::CompareSide| {
        side.connection_id
            .and_then(|id| t.transfer_endpoint(id, side.database.as_deref().unwrap_or("")))
    };
    let (Some(src), Some(dst)) = (endpoint(t, &source), endpoint(t, &target)) else {
        if let Some(st) = state_mut(t, tab_id) {
            st.status = CompareStatus::Error("Choose a source and a target connection".into());
        }
        return;
    };
    let cancel = Arc::new(AtomicBool::new(false));
    let Some(st) = state_mut(t, tab_id) else {
        return;
    };
    st.cancel = cancel.clone();
    st.run_id += 1;
    let run_id = st.run_id;
    st.status = CompareStatus::Running {
        started: Instant::now(),
    };
    st.confirm = None;
    let scope_src = FetchScope {
        kinds: kinds.clone(),
        table_filter: None,
        schema: source.schema.clone(),
    };
    let scope_dst = FetchScope {
        kinds,
        table_filter: None,
        schema: target.schema.clone(),
    };
    t.spawn_then(
        async move {
            let read = async |ep: crate::data_transfer::catalog::Endpoint,
                              scope: FetchScope,
                              cancel: Arc<AtomicBool>,
                              side: &str| {
                let ep = ep.connect().await.map_err(|e| format!("{side}: {e}"))?;
                fetch_schema(&ep, &scope, &cancel).await.map_err(|e| {
                    if e == "Cancelled" {
                        e
                    } else {
                        format!("{side}: {e}")
                    }
                })
            };
            let (a, b) = tokio::join!(
                read(src, scope_src, cancel.clone(), "Source"),
                read(dst, scope_dst, cancel.clone(), "Target")
            );
            Ok::<_, String>((a?, b?))
        },
        move |t, result| {
            let Some(st) = state_mut(t, tab_id) else {
                return;
            };
            if st.run_id != run_id {
                return; // Compare yang lebih baru sudah dimulai.
            }
            match result {
                Ok(models) => st.set_result(Arc::new(models)),
                Err(e) if e == "Cancelled" => st.status = CompareStatus::Idle,
                Err(e) => {
                    log::warn!("[SCHEMA_COMPARE] compare failed: {e}");
                    st.status = CompareStatus::Error(e);
                }
            }
        },
    );
}

/// Terapkan skrip Up (atau Down bila `down`) ke target. `confirmed` hanya
/// `true` dari tombol konfirmasi; `apply_statements` memeriksa ulang mode
/// Safety, jadi Read-only tetap ditolak.
pub(crate) fn start_apply(t: &mut Tabular, tab_id: usize, down: bool, confirmed: bool) {
    let Some(st) = state_mut(t, tab_id) else {
        return;
    };
    let Some((_, pair)) = &st.result else {
        return;
    };
    let statements = if down {
        pair.down.statements.clone()
    } else {
        pair.up.statements.clone()
    };
    let target = st.target.clone();
    let Some(conn_id) = target.connection_id else {
        return;
    };
    let Some(ep) = t.transfer_endpoint(conn_id, target.database.as_deref().unwrap_or("")) else {
        t.toasts.error("The target connection no longer exists");
        return;
    };
    let mode = t.connection_safety_mode(conn_id);
    if let Some(st) = state_mut(t, tab_id) {
        st.status = CompareStatus::Applying;
    }
    t.spawn_then(
        async move {
            let ep = ep.connect().await?;
            crate::schema_compare::apply::apply_statements(&ep, &statements, mode, confirmed).await
        },
        move |t, result| {
            let message = match &result {
                Ok(r) if r.failed.is_none() => Ok(r.summary()),
                Ok(r) => Err(r.summary()),
                Err(e) => Err(e.clone()),
            };
            match &message {
                Ok(m) => t.toasts.success(m.clone()),
                Err(e) => {
                    log::warn!("[SCHEMA_COMPARE] apply failed: {e}");
                    t.toasts.error(format!("Schema Compare: {e}"));
                }
            }
            if let Some(st) = state_mut(t, tab_id) {
                st.status = match result {
                    Ok(report) => CompareStatus::Applied(report),
                    Err(e) => CompareStatus::Error(e),
                };
            }
        },
    );
}

/// Cerminkan compare yang berjalan ke panel Background Tasks. Dipanggil
/// setiap frame.
pub(crate) fn tick(t: &mut Tabular) {
    let visible: Vec<usize> = t
        .query_tabs
        .iter()
        .map(|q| q.id)
        .filter(|id| super::split_view::is_tab_visible(t, *id))
        .collect();
    let mut show = None;
    let bg = &mut t.background_tasks;
    for tab in t.query_tabs.iter_mut() {
        let tab_id = tab.id;
        let Some(st) = tab.schema_compare_state.as_mut() else {
            continue;
        };
        let (started, result) = match &st.status {
            CompareStatus::Running { started } => (Some(*started), None),
            CompareStatus::Done => (
                None,
                Some(Ok(format!(
                    "{} differences",
                    st.result
                        .as_ref()
                        .map(|(d, _)| d.changes.len())
                        .unwrap_or(0)
                ))),
            ),
            CompareStatus::Error(e) => (None, Some(Err(e.clone()))),
            _ => (None, Some(Ok("Finished".to_string()))),
        };
        let out = bg.mirror(
            &mut st.task,
            Snapshot {
                owner: TaskOwner::Compare,
                title: "Schema Compare",
                subtitle: "Reading both schemas",
                steps: &[],
                started_at: started,
                last_activity_at: None,
                hidden: !visible.contains(&tab_id),
                result,
            },
        );
        if out.cancel {
            st.cancel.store(true, Ordering::Relaxed);
        }
        if out.show {
            show = Some(tab_id);
        }
    }
    if let Some(tab_id) = show
        && let Some(idx) = t.query_tabs.iter().position(|q| q.id == tab_id)
    {
        crate::editor::switch_to_tab(t, idx);
    }
}
