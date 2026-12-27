use crate::models::enums::{DatabaseType, DbaMonitorTab, ProcessStateFilter};
use crate::models::structs::{DbaMonitorState, ProcessInfo};
use eframe::egui;

pub use crate::dba_queries::*;

/// Render the DBA Process Monitor interactive view inside a tab
pub fn render_dba_monitor(
    ui: &mut egui::Ui,
    state: &mut DbaMonitorState,
    db_type: Option<&DatabaseType>,
    conn_name: &str,
    to_execute: &mut Option<DbaAction>,
) {
    ui.vertical(|ui| {
        // --- 1. Top Bar: Header, Badges, Metrics & Controls ---
        render_header_and_metrics(ui, state, db_type, conn_name, to_execute);
        ui.add_space(6.0);

        // --- 2. Filter & Navigation Bar ---
        render_navigation_and_filters(ui, state, to_execute);
        ui.add_space(4.0);

        // --- 3. Main Body Content (Processlist or Lock Tree) ---
        egui::Frame::group(ui.style())
            .fill(ui.visuals().window_fill())
            .stroke(egui::Stroke::new(
                1.0,
                ui.visuals().widgets.noninteractive.bg_stroke.color,
            ))
            .inner_margin(egui::Margin::same(6))
            .show(ui, |ui| match state.selected_tab {
                DbaMonitorTab::Processlist => {
                    render_processlist_table(ui, state, to_execute);
                }
                DbaMonitorTab::LockTree => {
                    render_lock_tree_view(ui, state, to_execute);
                }
                DbaMonitorTab::Dashboard => {
                    render_dashboard(ui, state, db_type, to_execute);
                }
            });

        // --- 4. Bottom Panel: Executed SQL Query & Diagnostics ---
        if state.selected_tab != DbaMonitorTab::Dashboard {
            ui.add_space(4.0);
            render_executed_query_panel(ui, state, db_type, to_execute);
        }

        // --- 5. Confirmation Modal for Kill / Cancel ---
        render_confirm_modal(ui, state, to_execute);
    });
}

fn render_executed_query_panel(
    ui: &mut egui::Ui,
    state: &mut DbaMonitorState,
    db_type: Option<&DatabaseType>,
    to_execute: &mut Option<DbaAction>,
) {
    let active_db = db_type.cloned().unwrap_or(DatabaseType::PostgreSQL);
    let query = get_processlist_query(&active_db);

    egui::Frame::group(ui.style())
        .fill(ui.visuals().extreme_bg_color)
        .corner_radius(6.0)
        .inner_margin(egui::Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new(format!("{} Executed SQL Query (DBA Live Monitoring)", egui_icons::icons::ICON_TERMINAL.codepoint))
                        .strong()
                        .size(13.0)
                        .color(ui.visuals().strong_text_color()),
                );

                // Status badge
                if state.is_loading {
                    ui.label(
                        egui::RichText::new(format!("{} Fetching live data...", egui_icons::icons::ICON_HOURGLASS_EMPTY.codepoint))
                            .color(crate::window_egui::style::tone_color(ui.ctx(), crate::window_egui::style::Tone::Warning))
                            .size(11.0),
                    );
                } else if let Some((err_msg, true)) = &state.status_message {
                    ui.label(
                        egui::RichText::new(format!("{} Error: {}", egui_icons::icons::ICON_WARNING.codepoint, err_msg))
                            .color(crate::window_egui::style::tone_color(ui.ctx(), crate::window_egui::style::Tone::Danger))
                            .size(11.0),
                    );
                } else {
                    let total = state.processes.len();
                    let badge_text = if total == 0 {
                        format!("{} 0 active processes retrieved (No current running queries or insufficient privileges)", egui_icons::icons::ICON_WARNING.codepoint)
                    } else {
                        format!("{} {} processes retrieved", egui_icons::icons::ICON_CHECK_CIRCLE.codepoint, total)
                    };
                    let badge_col = if total == 0 {
                        crate::window_egui::style::tone_color(ui.ctx(), crate::window_egui::style::Tone::Warning)
                    } else {
                        crate::window_egui::style::tone_color(ui.ctx(), crate::window_egui::style::Tone::Success)
                    };
                    ui.label(
                        egui::RichText::new(badge_text)
                            .color(badge_col)
                            .size(11.0),
                    );
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button(format!("{} Open in SQL Tab / Test Query", egui_icons::icons::ICON_BOLT.codepoint)).clicked() {
                        *to_execute = Some(DbaAction::OpenInSqlTab(query.to_string()));
                    }

                    if ui.small_button(format!("{} Copy SQL Query", egui_icons::icons::ICON_CONTENT_COPY.codepoint)).clicked() {
                        ui.ctx().copy_text(query.to_string());
                    }

                    if ui.small_button(format!("{} Re-run", egui_icons::icons::ICON_REFRESH.codepoint)).clicked() {
                        *to_execute = Some(DbaAction::Refresh);
                    }
                });
            });

            ui.separator();
            let mut query_str = query;
            egui::ScrollArea::vertical()
                .id_salt("dba_query_scroll")
                .max_height(100.0)
                .show(ui, |ui| {
                    ui.add(
                        egui::TextEdit::multiline(&mut query_str)
                            .font(egui::TextStyle::Monospace)
                            .desired_width(f32::INFINITY)
                            .desired_rows(3),
                    );
                });
        });
}

fn render_header_and_metrics(
    ui: &mut egui::Ui,
    state: &mut DbaMonitorState,
    db_type: Option<&DatabaseType>,
    conn_name: &str,
    to_execute: &mut Option<DbaAction>,
) {
    ui.horizontal(|ui| {
        // Title & Database Badge
        ui.heading(
            egui::RichText::new(format!(
                "{} Live DBA Process Monitor",
                egui_icons::icons::ICON_MONITORING.codepoint
            ))
            .strong()
            .size(16.0),
        );

        ui.add_space(8.0);
        let engine_label = match db_type {
            Some(DatabaseType::PostgreSQL) => "PostgreSQL",
            Some(DatabaseType::MySQL) => "MySQL",
            Some(DatabaseType::MsSQL) => "SQL Server",
            Some(DatabaseType::SQLite) => "SQLite",
            _ => "Database",
        };
        ui.label(
            egui::RichText::new(format!(
                "{} {} — {}",
                egui_icons::icons::ICON_STORAGE.codepoint,
                engine_label,
                conn_name
            ))
            .color(egui::Color32::from_rgb(100, 180, 240))
            .size(12.0),
        );

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            // Manual Refresh Button
            if ui
                .button(format!(
                    "{} Refresh Now",
                    egui_icons::icons::ICON_REFRESH.codepoint
                ))
                .clicked()
            {
                *to_execute = Some(DbaAction::Refresh);
            }

            ui.add_space(4.0);

            // Interval Selector
            egui::ComboBox::from_id_salt("dba_refresh_interval")
                .selected_text(format!("{}s", state.refresh_interval_secs))
                .width(55.0)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut state.refresh_interval_secs, 1, "1s");
                    ui.selectable_value(&mut state.refresh_interval_secs, 2, "2s");
                    ui.selectable_value(&mut state.refresh_interval_secs, 3, "3s");
                    ui.selectable_value(&mut state.refresh_interval_secs, 5, "5s");
                    ui.selectable_value(&mut state.refresh_interval_secs, 10, "10s");
                });

            ui.label(
                egui::RichText::new("Interval:")
                    .size(11.0)
                    .color(egui::Color32::GRAY),
            );

            // Auto-refresh Toggle
            let refresh_btn = if state.auto_refresh {
                egui::Button::new(
                    egui::RichText::new(format!(
                        "{} Polling",
                        egui_icons::icons::ICON_FIBER_MANUAL_RECORD.codepoint
                    ))
                    .color(egui::Color32::from_rgb(50, 205, 50)),
                )
            } else {
                egui::Button::new(
                    egui::RichText::new(format!(
                        "{} Paused",
                        egui_icons::icons::ICON_PAUSE.codepoint
                    ))
                    .color(egui::Color32::from_rgb(220, 150, 50)),
                )
            };
            if ui.add(refresh_btn).clicked() {
                state.auto_refresh = !state.auto_refresh;
            }

            if state.is_loading {
                ui.spinner();
            }
        });
    });

    ui.add_space(4.0);

    // --- Metric Cards Bar ---
    let total_count = state.processes.len();
    let active_count = state
        .processes
        .iter()
        .filter(|p| {
            p.state.to_lowercase().contains("active") || p.state.to_lowercase().contains("running")
        })
        .count();
    let blocked_count = state
        .processes
        .iter()
        .filter(|p| {
            p.is_blocking
                || p.blocked_by.is_some()
                || p.state.to_lowercase().contains("lock")
                || p.state.to_lowercase().contains("wait")
        })
        .count();
    let slow_count = state
        .processes
        .iter()
        .filter(|p| p.duration_secs > 5.0)
        .count();

    ui.horizontal(|ui| {
        metric_card(
            ui,
            &format!(
                "{} Total Sessions",
                egui_icons::icons::ICON_PERSON.codepoint
            ),
            &total_count.to_string(),
            egui::Color32::from_rgb(140, 160, 220),
        );
        metric_card(
            ui,
            &format!("{} Active Queries", egui_icons::icons::ICON_BOLT.codepoint),
            &active_count.to_string(),
            egui::Color32::from_rgb(80, 200, 120),
        );
        metric_card(
            ui,
            &format!(
                "{} Blocked / Locks",
                egui_icons::icons::ICON_BLOCK.codepoint
            ),
            &blocked_count.to_string(),
            if blocked_count > 0 {
                egui::Color32::from_rgb(240, 80, 80)
            } else {
                egui::Color32::from_rgb(120, 120, 120)
            },
        );
        metric_card(
            ui,
            &format!(
                "{} Slow (> 5s)",
                egui_icons::icons::ICON_HOURGLASS_EMPTY.codepoint
            ),
            &slow_count.to_string(),
            if slow_count > 0 {
                egui::Color32::from_rgb(240, 160, 50)
            } else {
                egui::Color32::from_rgb(120, 120, 120)
            },
        );

        if let Some((msg, is_err)) = &state.status_message {
            ui.add_space(10.0);
            let col = if *is_err {
                egui::Color32::from_rgb(240, 80, 80)
            } else {
                egui::Color32::from_rgb(80, 200, 120)
            };
            ui.label(egui::RichText::new(msg).color(col).size(11.0));
        }
    });
}

fn metric_card(ui: &mut egui::Ui, title: &str, value: &str, accent_color: egui::Color32) {
    egui::Frame::group(ui.style())
        .fill(ui.visuals().faint_bg_color)
        .inner_margin(egui::Margin::symmetric(10, 4))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new(title)
                        .size(11.0)
                        .color(egui::Color32::GRAY),
                );
                ui.label(
                    egui::RichText::new(value)
                        .size(13.0)
                        .strong()
                        .color(accent_color),
                );
            });
        });
}

fn render_navigation_and_filters(
    ui: &mut egui::Ui,
    state: &mut DbaMonitorState,
    _to_execute: &mut Option<DbaAction>,
) {
    ui.horizontal(|ui| {
        // Tab Pills
        if ui
            .selectable_label(
                state.selected_tab == DbaMonitorTab::Processlist,
                format!(
                    "{} Processlist ({})",
                    egui_icons::icons::ICON_DNS.codepoint,
                    state.processes.len()
                ),
            )
            .clicked()
        {
            state.selected_tab = DbaMonitorTab::Processlist;
        }

        let blocked_count = state
            .processes
            .iter()
            .filter(|p| p.is_blocking || p.blocked_by.is_some())
            .count();
        if ui
            .selectable_label(
                state.selected_tab == DbaMonitorTab::LockTree,
                format!(
                    "{} Deadlock & Lock Tree ({})",
                    egui_icons::icons::ICON_ACCOUNT_TREE.codepoint,
                    blocked_count
                ),
            )
            .clicked()
        {
            state.selected_tab = DbaMonitorTab::LockTree;
        }

        if ui
            .selectable_label(
                state.selected_tab == DbaMonitorTab::Dashboard,
                format!("{} Dashboard", egui_icons::icons::ICON_MONITORING.codepoint),
            )
            .clicked()
            && state.selected_tab != DbaMonitorTab::Dashboard
        {
            state.selected_tab = DbaMonitorTab::Dashboard;
            // Ambil counter segera; sampel pertama menjadi acuan laju.
            state.last_refreshed = None;
        }

        ui.separator();

        // State Filter Pills
        ui.label(
            egui::RichText::new("Filter:")
                .size(11.0)
                .color(egui::Color32::GRAY),
        );
        if ui
            .selectable_label(state.filter_state == ProcessStateFilter::All, "All")
            .clicked()
        {
            state.filter_state = ProcessStateFilter::All;
        }
        if ui
            .selectable_label(
                state.filter_state == ProcessStateFilter::ActiveOnly,
                format!("{} Active", egui_icons::icons::ICON_PLAY_ARROW.codepoint),
            )
            .clicked()
        {
            state.filter_state = ProcessStateFilter::ActiveOnly;
        }
        if ui
            .selectable_label(
                state.filter_state == ProcessStateFilter::BlockedOnly,
                format!("{} Blocked", egui_icons::icons::ICON_BLOCK.codepoint),
            )
            .clicked()
        {
            state.filter_state = ProcessStateFilter::BlockedOnly;
        }
        if ui
            .selectable_label(
                state.filter_state == ProcessStateFilter::IdleOnly,
                format!("{} Idle", egui_icons::icons::ICON_PAUSE.codepoint),
            )
            .clicked()
        {
            state.filter_state = ProcessStateFilter::IdleOnly;
        }

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            crate::window_egui::style::render_search_field(
                ui,
                &mut state.search_text,
                "Search PID, user, db, query…",
                220.0,
            );
        });
    });
}

fn render_processlist_table(
    ui: &mut egui::Ui,
    state: &mut DbaMonitorState,
    _to_execute: &mut Option<DbaAction>,
) {
    let filtered_processes: Vec<&ProcessInfo> = state
        .processes
        .iter()
        .filter(|p| filter_process(p, state))
        .collect();

    if filtered_processes.is_empty() {
        ui.vertical_centered(|ui| {
            ui.add_space(30.0);
            ui.label(
                egui::RichText::new("No matching active processes found.")
                    .color(egui::Color32::GRAY),
            );
            ui.add_space(30.0);
        });
        return;
    }

    egui::ScrollArea::both()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            egui::Grid::new("dba_processlist_grid")
                .striped(true)
                .spacing([10.0, 6.0])
                .min_col_width(50.0)
                .show(ui, |ui| {
                    // Table Header
                    ui.label(egui::RichText::new("PID").strong());
                    ui.label(egui::RichText::new("User").strong());
                    ui.label(egui::RichText::new("Database").strong());
                    ui.label(egui::RichText::new("Host").strong());
                    ui.label(egui::RichText::new("State").strong());
                    ui.label(egui::RichText::new("Duration").strong());
                    ui.label(egui::RichText::new("Wait Event").strong());
                    ui.label(egui::RichText::new("Query Preview").strong());
                    ui.label(egui::RichText::new("Actions").strong());
                    ui.end_row();

                    let mut pid_to_confirm_cancel = None;
                    let mut pid_to_confirm_kill = None;

                    for p in filtered_processes {
                        let is_selected = state.selected_pid == Some(p.pid);

                        // PID
                        let pid_text = egui::RichText::new(p.pid.to_string())
                            .monospace()
                            .strong()
                            .color(if is_selected {
                                egui::Color32::from_rgb(100, 200, 255)
                            } else {
                                ui.visuals().text_color()
                            });
                        if ui.selectable_label(is_selected, pid_text).clicked() {
                            state.selected_pid = Some(p.pid);
                        }

                        // User & DB & Host
                        ui.label(
                            egui::RichText::new(&p.user)
                                .color(egui::Color32::from_rgb(180, 180, 220)),
                        );
                        ui.label(
                            egui::RichText::new(&p.db)
                                .color(egui::Color32::from_rgb(140, 210, 210)),
                        );
                        ui.label(
                            egui::RichText::new(&p.host)
                                .size(11.0)
                                .color(egui::Color32::GRAY),
                        );

                        // State Pill
                        let state_lower = p.state.to_lowercase();
                        let (state_bg, state_fg) = if p.is_blocking
                            || p.blocked_by.is_some()
                            || state_lower.contains("lock")
                        {
                            (egui::Color32::from_rgb(180, 40, 40), egui::Color32::WHITE)
                        } else if state_lower.contains("active") || state_lower.contains("running")
                        {
                            (egui::Color32::from_rgb(40, 140, 60), egui::Color32::WHITE)
                        } else if state_lower.contains("idle in transaction") {
                            (egui::Color32::from_rgb(180, 130, 30), egui::Color32::WHITE)
                        } else {
                            (
                                egui::Color32::from_rgb(70, 70, 70),
                                egui::Color32::LIGHT_GRAY,
                            )
                        };

                        ui.horizontal(|ui| {
                            let label = if p.is_blocking {
                                format!(
                                    "{} BLOCKER: {}",
                                    egui_icons::icons::ICON_ERROR.codepoint,
                                    p.state
                                )
                            } else if p.blocked_by.is_some() {
                                format!(
                                    "{} BLOCKED by {}",
                                    egui_icons::icons::ICON_HOURGLASS_EMPTY.codepoint,
                                    p.blocked_by.unwrap()
                                )
                            } else {
                                p.state.clone()
                            };

                            let frame = egui::Frame::group(ui.style())
                                .fill(state_bg)
                                .inner_margin(egui::Margin::symmetric(4, 1));
                            frame.show(ui, |ui| {
                                ui.label(
                                    egui::RichText::new(label)
                                        .color(state_fg)
                                        .size(10.0)
                                        .strong(),
                                );
                            });
                        });

                        // Duration
                        let dur_col = if p.duration_secs > 30.0 {
                            egui::Color32::from_rgb(240, 80, 80)
                        } else if p.duration_secs > 5.0 {
                            egui::Color32::from_rgb(240, 180, 50)
                        } else {
                            ui.visuals().text_color()
                        };
                        ui.label(
                            egui::RichText::new(format_duration(p.duration_secs))
                                .monospace()
                                .color(dur_col),
                        );

                        // Wait Event
                        let wait_text = p.wait_event.as_deref().unwrap_or("-");
                        ui.label(
                            egui::RichText::new(wait_text)
                                .size(11.0)
                                .color(egui::Color32::GRAY),
                        );

                        // Query Preview
                        let clean_query: String = p
                            .query
                            .lines()
                            .map(|l| l.trim())
                            .collect::<Vec<_>>()
                            .join(" ");
                        let truncated = if clean_query.len() > 60 {
                            format!("{}...", &clean_query[..57])
                        } else if clean_query.is_empty() {
                            "-".to_string()
                        } else {
                            clean_query
                        };

                        let mut query_resp = ui.add(
                            egui::Label::new(egui::RichText::new(truncated).monospace().size(11.0))
                                .sense(egui::Sense::click()),
                        );
                        if query_resp.clicked() {
                            state.selected_pid = Some(p.pid);
                        }
                        if !p.query.is_empty() {
                            query_resp = query_resp.on_hover_ui(|ui| {
                                ui.set_max_width(500.0);
                                ui.label(egui::RichText::new("Full Query:").strong());
                                ui.add(egui::Label::new(
                                    egui::RichText::new(&p.query).monospace().size(11.0),
                                ));
                            });
                        }

                        // Actions
                        ui.horizontal(|ui| {
                            if ui
                                .add(egui::Button::new(
                                    egui::RichText::new(format!(
                                        "{} Cancel",
                                        egui_icons::icons::ICON_CANCEL.codepoint
                                    ))
                                    .size(10.0),
                                ))
                                .on_hover_text("Cancel current running query")
                                .clicked()
                            {
                                pid_to_confirm_cancel = Some(p.pid);
                            }
                            if ui
                                .add(egui::Button::new(
                                    egui::RichText::new(format!(
                                        "{} Kill",
                                        egui_icons::icons::ICON_DELETE_FOREVER.codepoint
                                    ))
                                    .color(egui::Color32::from_rgb(240, 80, 80))
                                    .size(10.0),
                                ))
                                .on_hover_text("Terminate connection")
                                .clicked()
                            {
                                pid_to_confirm_kill = Some(p.pid);
                            }
                        });

                        ui.end_row();
                    }

                    if let Some(pid) = pid_to_confirm_cancel {
                        state.confirm_action = Some((pid, true));
                    }
                    if let Some(pid) = pid_to_confirm_kill {
                        state.confirm_action = Some((pid, false));
                    }
                });
        });
}

fn render_lock_tree_view(
    ui: &mut egui::Ui,
    state: &mut DbaMonitorState,
    _to_execute: &mut Option<DbaAction>,
) {
    let (trees, orphans) = build_lock_tree(&state.processes);
    // Tombol "Locks" mengosongkan `lock_details`; minta datanya sekali.
    if let Some(pid) = state.selected_pid
        && state
            .lock_details
            .as_ref()
            .is_none_or(|(loaded, _)| *loaded != pid)
        && !state.lock_details_loading
        && state.selected_tab == crate::models::enums::DbaMonitorTab::LockTree
    {
        state.lock_details_loading = true;
        *_to_execute = Some(DbaAction::LoadLockDetails(pid));
    }
    render_lock_details(ui, state);

    if trees.is_empty() && orphans.is_empty() {
        ui.vertical_centered(|ui| {
            ui.add_space(40.0);
            ui.label(
                egui::RichText::new(format!(
                    "{} No lock contention or deadlocks detected!",
                    egui_icons::icons::ICON_CHECK_CIRCLE.codepoint
                ))
                .color(egui::Color32::from_rgb(80, 200, 120))
                .size(14.0),
            );
            ui.label(
                egui::RichText::new(
                    "All database sessions are running smoothly without blocking each other.",
                )
                .color(egui::Color32::GRAY)
                .size(12.0),
            );
            ui.add_space(40.0);
        });
        return;
    }

    egui::ScrollArea::vertical().show(ui, |ui| {
        ui.label(
            egui::RichText::new(format!(
                "{} Active Lock Dependencies & Bottlenecks",
                egui_icons::icons::ICON_WARNING.codepoint
            ))
            .strong()
            .color(egui::Color32::from_rgb(240, 100, 100)),
        );
        ui.add_space(6.0);

        for tree in &trees {
            render_tree_node(ui, tree, 0, state);
            ui.add_space(6.0);
        }

        if !orphans.is_empty() {
            ui.add_space(10.0);
            ui.label(
                egui::RichText::new(format!(
                    "{} Other Waiting Sessions (Waiting for external / transaction locks)",
                    egui_icons::icons::ICON_HOURGLASS_EMPTY.codepoint
                ))
                .strong()
                .color(egui::Color32::from_rgb(220, 160, 50)),
            );
            for p in &orphans {
                egui::Frame::group(ui.style())
                    .fill(ui.visuals().faint_bg_color)
                    .inner_margin(egui::Margin::same(6))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                egui::RichText::new(format!("PID {}", p.pid))
                                    .strong()
                                    .monospace(),
                            );
                            ui.label(format!("User: {} | DB: {}", p.user, p.db));
                            ui.label(
                                egui::RichText::new(format!(
                                    "Waiting: {}",
                                    format_duration(p.duration_secs)
                                ))
                                .color(egui::Color32::from_rgb(240, 160, 50)),
                            );
                            if let Some(event) = &p.wait_event {
                                ui.label(
                                    egui::RichText::new(event)
                                        .size(11.0)
                                        .color(egui::Color32::GRAY),
                                );
                            }
                            if ui
                                .button(format!(
                                    "{} Kill",
                                    egui_icons::icons::ICON_DELETE_FOREVER.codepoint
                                ))
                                .clicked()
                            {
                                state.confirm_action = Some((p.pid, false));
                            }
                            if locks_button(ui) {
                                request_lock_details(state, p.pid);
                            }
                        });
                    });
            }
        }
    });
}

/// Tombol "Locks" di baris sesi.
fn locks_button(ui: &mut egui::Ui) -> bool {
    ui.button(format!("{} Locks", egui_icons::icons::ICON_LOCK.codepoint))
        .on_hover_text("Show the locks this session holds and waits for")
        .clicked()
}

/// Pilih sesi untuk panel Lock details (dimuat di frame berikutnya).
fn request_lock_details(state: &mut DbaMonitorState, pid: i64) {
    state.selected_pid = Some(pid);
    state.lock_details = None;
    state.lock_details_loading = false;
}

/// Panel lock milik sesi yang dipilih.
fn render_lock_details(ui: &mut egui::Ui, state: &mut DbaMonitorState) {
    use crate::window_egui::style::{self, Tone, tokens};
    let Some(pid) = state.selected_pid else {
        return;
    };
    let mut close = false;
    egui::Frame::group(ui.style())
        .inner_margin(egui::Margin::same(tokens::SPACE_MD as i8))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(format!("Lock details for PID {pid}")).strong());
                if state.lock_details_loading {
                    ui.spinner();
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if style::ai_icon_button(ui, egui_icons::icons::ICON_CLOSE.codepoint, "Close")
                        .clicked()
                    {
                        close = true;
                    }
                });
            });
            match &state.lock_details {
                Some((p, Ok(locks))) if *p == pid => {
                    if locks.is_empty() {
                        ui.label(
                            egui::RichText::new("This session holds no locks.")
                                .color(style::tone_color(ui.ctx(), Tone::Muted)),
                        );
                    } else {
                        egui::Grid::new("dba_lock_details")
                            .striped(true)
                            .num_columns(4)
                            .spacing([tokens::SPACE_LG, tokens::SPACE_XS])
                            .show(ui, |ui| {
                                for h in ["Resource", "Mode", "Status", "Object"] {
                                    ui.label(egui::RichText::new(h).strong());
                                }
                                ui.end_row();
                                for lock in locks {
                                    ui.label(&lock.resource);
                                    ui.label(&lock.mode);
                                    let (tone, text) = if lock.granted {
                                        (Tone::Success, "Held")
                                    } else {
                                        (Tone::Warning, "Waiting")
                                    };
                                    ui.label(
                                        egui::RichText::new(text)
                                            .color(style::tone_color(ui.ctx(), tone)),
                                    );
                                    ui.label(lock.object.as_deref().unwrap_or(""));
                                    ui.end_row();
                                }
                            });
                    }
                }
                Some((p, Err(e))) if *p == pid => {
                    ui.label(
                        egui::RichText::new(format!("Cannot read locks: {e}"))
                            .color(style::tone_color(ui.ctx(), Tone::Danger)),
                    );
                }
                _ => {}
            }
        });
    if close {
        state.selected_pid = None;
        state.lock_details = None;
        state.lock_details_loading = false;
    }
    ui.add_space(tokens::SPACE_SM);
}

fn render_tree_node(
    ui: &mut egui::Ui,
    node: &LockTreeNode,
    depth: usize,
    state: &mut DbaMonitorState,
) {
    let is_root = depth == 0;
    let bg_color = if is_root {
        egui::Color32::from_rgb(60, 20, 20)
    } else {
        egui::Color32::from_rgb(35, 35, 45)
    };

    let p = &node.info;
    let indent = (depth as f32) * 20.0;

    ui.horizontal(|ui| {
        if indent > 0.0 {
            ui.add_space(indent);
            ui.label(
                egui::RichText::new(format!(
                    "{} ",
                    egui_icons::icons::ICON_CHEVRON_RIGHT.codepoint
                ))
                .color(egui::Color32::from_rgb(240, 100, 100)),
            );
        }

        egui::Frame::group(ui.style())
            .fill(bg_color)
            .inner_margin(egui::Margin::same(6))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    if is_root {
                        ui.label(
                            egui::RichText::new(format!(
                                "{} ROOT BLOCKER",
                                egui_icons::icons::ICON_ERROR.codepoint
                            ))
                            .strong()
                            .color(egui::Color32::from_rgb(255, 80, 80)),
                        );
                    }
                    ui.label(
                        egui::RichText::new(format!("PID: {}", p.pid))
                            .monospace()
                            .strong(),
                    );
                    ui.label(format!("User: {} | DB: {}", p.user, p.db));
                    ui.label(egui::RichText::new(format_duration(p.duration_secs)).monospace());
                    ui.label(
                        egui::RichText::new(&p.state)
                            .size(11.0)
                            .color(egui::Color32::GRAY),
                    );

                    let clean_query: String = p
                        .query
                        .lines()
                        .map(|l| l.trim())
                        .collect::<Vec<_>>()
                        .join(" ");
                    let short_query = if clean_query.len() > 40 {
                        format!("{}...", &clean_query[..37])
                    } else {
                        clean_query
                    };
                    ui.label(
                        egui::RichText::new(short_query)
                            .monospace()
                            .size(11.0)
                            .color(egui::Color32::LIGHT_GRAY),
                    );

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .button(
                                egui::RichText::new(format!(
                                    "{} Terminate",
                                    egui_icons::icons::ICON_DELETE_FOREVER.codepoint
                                ))
                                .color(egui::Color32::from_rgb(255, 100, 100)),
                            )
                            .clicked()
                        {
                            state.confirm_action = Some((p.pid, false));
                        }
                        if ui
                            .button(format!(
                                "{} Cancel",
                                egui_icons::icons::ICON_CANCEL.codepoint
                            ))
                            .clicked()
                        {
                            state.confirm_action = Some((p.pid, true));
                        }
                        if locks_button(ui) {
                            request_lock_details(state, p.pid);
                        }
                    });
                });
            });
    });

    for child in &node.children {
        render_tree_node(ui, child, depth + 1, state);
    }
}

/// Tab Dashboard: metrik server real-time dan statement paling lambat (I3).
fn render_dashboard(
    ui: &mut egui::Ui,
    state: &mut DbaMonitorState,
    db_type: Option<&DatabaseType>,
    to_execute: &mut Option<DbaAction>,
) {
    use crate::server_metrics::{format_rate_bytes, is_supported, statements_label};
    use egui_plot::{Legend, Line, Plot, PlotPoints};

    let Some(db_type) = db_type.filter(|t| is_supported(t)) else {
        ui.label("The server dashboard is available for PostgreSQL, MySQL/MariaDB and SQL Server connections.");
        return;
    };
    let dash = &state.dashboard;
    if let Some(err) = &dash.error {
        ui.colored_label(
            egui::Color32::from_rgb(240, 80, 80),
            format!("Cannot read server metrics: {err}"),
        );
    }
    let latest = dash.samples.back().copied();
    let counters = dash.latest_counters().cloned().unwrap_or_default();
    let dim = egui::Color32::from_rgb(120, 120, 120);

    ui.horizontal_wrapped(|ui| {
        let rate = latest
            .and_then(|s| s.statements_per_sec)
            .map(|v| format!("{v:.1}"))
            .unwrap_or_else(|| "…".into());
        metric_card(
            ui,
            statements_label(db_type),
            &rate,
            egui::Color32::from_rgb(90, 140, 230),
        );
        let conns = match (counters.connections, counters.max_connections) {
            (Some(c), Some(m)) if m > 0.0 => format!("{c:.0} / {m:.0} ({:.0}%)", c / m * 100.0),
            (Some(c), _) => format!("{c:.0}"),
            _ => "—".into(),
        };
        metric_card(
            ui,
            "Connections",
            &conns,
            egui::Color32::from_rgb(140, 160, 220),
        );
        metric_card(
            ui,
            "Running",
            &counters
                .active
                .map(|v| format!("{v:.0}"))
                .unwrap_or_else(|| "—".into()),
            egui::Color32::from_rgb(80, 200, 120),
        );
        let hit = latest.and_then(|s| s.cache_hit_pct);
        metric_card(
            ui,
            "Buffer cache hit",
            &hit.map(|v| format!("{v:.1}%"))
                .unwrap_or_else(|| "—".into()),
            match hit {
                Some(v) if v < 90.0 => egui::Color32::from_rgb(240, 160, 50),
                Some(_) => egui::Color32::from_rgb(80, 200, 120),
                None => dim,
            },
        );
        if let Some(s) = latest
            && let (Some(i), Some(o)) = (s.bytes_in_per_sec, s.bytes_out_per_sec)
        {
            metric_card(
                ui,
                "Network in / out",
                &format!("{} / {}", format_rate_bytes(i), format_rate_bytes(o)),
                egui::Color32::from_rgb(180, 140, 220),
            );
        }
    });
    ui.add_space(4.0);

    let series = |f: fn(&crate::server_metrics::MetricsSample) -> Option<f64>| -> Vec<[f64; 2]> {
        state
            .dashboard
            .samples
            .iter()
            .filter_map(|s| f(s).map(|v| [s.t_secs, v]))
            .collect()
    };
    let stmt = series(|s| s.statements_per_sec);
    let conns = series(|s| s.connections);
    let active = series(|s| s.active);
    let hit = series(|s| s.cache_hit_pct);

    if stmt.is_empty() && conns.is_empty() {
        ui.label(
            egui::RichText::new(if state.auto_refresh {
                "Collecting samples… rates appear after the second refresh."
            } else {
                "Polling is paused. Press Refresh Now or resume polling to collect samples."
            })
            .color(dim),
        );
    } else {
        let plot_h = 150.0;
        ui.columns(2, |cols| {
            cols[0].label(
                egui::RichText::new(statements_label(db_type))
                    .strong()
                    .size(12.0),
            );
            Plot::new("dba_dash_statements")
                .height(plot_h)
                .allow_zoom(false)
                .allow_drag(false)
                .allow_scroll(false)
                .include_y(0.0)
                .show(&mut cols[0], |p| {
                    p.line(Line::new(
                        statements_label(db_type),
                        PlotPoints::from(stmt.clone()),
                    ));
                });
            cols[1].label(egui::RichText::new("Connections").strong().size(12.0));
            Plot::new("dba_dash_connections")
                .height(plot_h)
                .allow_zoom(false)
                .allow_drag(false)
                .allow_scroll(false)
                .include_y(0.0)
                .legend(Legend::default())
                .show(&mut cols[1], |p| {
                    p.line(Line::new("Open", PlotPoints::from(conns.clone())));
                    p.line(Line::new("Running", PlotPoints::from(active.clone())));
                });
        });
        if !hit.is_empty() {
            ui.label(
                egui::RichText::new("Buffer cache hit %")
                    .strong()
                    .size(12.0),
            );
            Plot::new("dba_dash_hit")
                .height(110.0)
                .allow_zoom(false)
                .allow_drag(false)
                .allow_scroll(false)
                .include_y(100.0)
                .show(ui, |p| {
                    p.line(Line::new("Hit %", PlotPoints::from(hit)));
                });
        }
    }

    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new("Slowest statements (server statistics)").strong());
        if state.dashboard.slow_loading {
            ui.spinner();
        } else if ui.small_button("Reload").clicked() {
            *to_execute = Some(DbaAction::RefreshSlowStatements);
        }
        ui.label(
            egui::RichText::new(match db_type {
                DatabaseType::PostgreSQL => "pg_stat_statements, current database",
                DatabaseType::MySQL => "performance_schema digests",
                _ => "sys.dm_exec_query_stats (plan cache)",
            })
            .size(11.0)
            .color(dim),
        );
    });
    if let Some(err) = &state.dashboard.slow_error {
        ui.colored_label(egui::Color32::from_rgb(220, 150, 50), err);
        return;
    }
    if state.dashboard.slow.is_empty() {
        ui.label(egui::RichText::new("No statement statistics yet.").color(dim));
        return;
    }
    egui::ScrollArea::vertical()
        .id_salt("dba_dash_slow")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            // Kolom angka lebar tetap; kolom Statement mengisi sisa lebar sehingga
            // tabel memenuhi panel.
            const COL_CALLS: f32 = 80.0;
            const COL_AVG: f32 = 80.0;
            const COL_TOTAL: f32 = 90.0;
            const COL_LAST: f32 = 150.0;
            const COL_ACTION: f32 = 56.0;
            const GAP: f32 = 14.0;
            let fixed = COL_CALLS + COL_AVG + COL_TOTAL + COL_LAST + COL_ACTION + GAP * 5.0;
            let stmt_w = (ui.available_width() - fixed).max(200.0);
            let cell = |ui: &mut egui::Ui, w: f32, add: &mut dyn FnMut(&mut egui::Ui)| {
                ui.allocate_ui_with_layout(
                    egui::vec2(w, 18.0),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        ui.set_width(w);
                        add(ui);
                    },
                );
            };
            egui::Grid::new("dba_dash_slow_grid")
                .striped(true)
                .spacing([GAP, 4.0])
                .show(ui, |ui| {
                    let widths = [stmt_w, COL_CALLS, COL_AVG, COL_TOTAL, COL_LAST, COL_ACTION];
                    let headers = ["Statement", "Calls", "Avg", "Total", "Last run", ""];
                    for (h, w) in headers.iter().zip(widths) {
                        cell(ui, w, &mut |ui| {
                            let resp = ui.label(egui::RichText::new(*h).strong());
                            if *h == "Last run" {
                                resp.on_hover_text(
                                    "Last execution in server time. PostgreSQL (pg_stat_statements) does not record it.",
                                );
                            }
                        });
                    }
                    ui.end_row();
                    for s in &state.dashboard.slow {
                        cell(ui, stmt_w, &mut |ui| {
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(&s.query)
                                        .family(egui::FontFamily::Monospace)
                                        .size(12.0),
                                )
                                .truncate(),
                            )
                            .on_hover_text(&s.query);
                        });
                        cell(ui, COL_CALLS, &mut |ui| {
                            ui.label(format!("{:.0}", s.calls));
                        });
                        cell(ui, COL_AVG, &mut |ui| {
                            ui.label(crate::query_stats::format_ms(s.avg_ms));
                        });
                        cell(ui, COL_TOTAL, &mut |ui| {
                            ui.label(crate::query_stats::format_ms(s.total_ms));
                        });
                        cell(ui, COL_LAST, &mut |ui| {
                            ui.label(s.last_seen.as_deref().unwrap_or("—"));
                        });
                        cell(ui, COL_ACTION, &mut |ui| {
                            if ui.small_button("Open").clicked() {
                                *to_execute = Some(DbaAction::OpenInSqlTab(s.query.clone()));
                            }
                        });
                        ui.end_row();
                    }
                });
        });
}

fn render_confirm_modal(
    ui: &mut egui::Ui,
    state: &mut DbaMonitorState,
    to_execute: &mut Option<DbaAction>,
) {
    if let Some((pid, is_cancel)) = state.confirm_action {
        let action_name = if is_cancel {
            "Cancel Query"
        } else {
            "Kill Process / Session"
        };
        let action_verb = if is_cancel { "Cancel" } else { "Kill" };

        let proc_info = state.processes.iter().find(|p| p.pid == pid).cloned();

        egui::Window::new(format!(
            "{} Confirm {}",
            egui_icons::icons::ICON_WARNING.codepoint,
            action_name
        ))
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .show(ui.ctx(), |ui| {
            ui.set_width(380.0);
            ui.vertical(|ui| {
                ui.label(
                    egui::RichText::new(format!(
                        "Are you sure you want to {} for PID {}?",
                        action_verb.to_lowercase(),
                        pid
                    ))
                    .strong()
                    .size(13.0),
                );
                ui.add_space(4.0);

                if let Some(p) = proc_info {
                    ui.label(format!("• User: {}", p.user));
                    ui.label(format!("• Database: {}", p.db));
                    ui.label(format!("• Duration: {}", format_duration(p.duration_secs)));
                    if !p.query.is_empty() {
                        ui.label(egui::RichText::new("• Query:").size(11.0));
                        egui::Frame::group(ui.style())
                            .fill(ui.visuals().faint_bg_color)
                            .show(ui, |ui| {
                                ui.label(egui::RichText::new(&p.query).monospace().size(11.0));
                            });
                    }
                }

                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button("No, Keep Running").clicked() {
                        state.confirm_action = None;
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let confirm_btn = egui::Button::new(
                            egui::RichText::new(format!("Yes, {}", action_verb))
                                .color(egui::Color32::WHITE),
                        )
                        .fill(egui::Color32::from_rgb(200, 40, 40));

                        if ui.add(confirm_btn).clicked() {
                            if is_cancel {
                                *to_execute = Some(DbaAction::CancelQuery(pid));
                            } else {
                                *to_execute = Some(DbaAction::KillProcess(pid));
                            }
                            state.confirm_action = None;
                        }
                    });
                });
            });
        });
    }
}
