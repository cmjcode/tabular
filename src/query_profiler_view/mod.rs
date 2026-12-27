//! Tampilan Query Profiler (graf rencana, perbandingan) di atas model headless
//! `crate::query_profiler`.

mod compare_view;
pub mod graph;

pub use graph::{
    CompareAction, CompareContext, render_query_profiler, render_query_profiler_with_history,
};
