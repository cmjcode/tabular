//! Bagian "Active API tests" di setup Security Audit (ADR 0053): gerbang per
//! environment, persetujuan dengan mengetik nama environment, akun kedua,
//! dan target probe. Murni render: mengembalikan aksi, tanpa I/O.

use crate::window_egui::style::WindowFit as _;
use eframe::egui;
use egui_icons::icons as ic;

use super::style;
use crate::http_collection::SavedRequest;
use crate::http_tests::HttpTestSuite;
use crate::models::structs::HttpMethod;
use crate::security_audit::AuditSettings;
use crate::security_audit::active::{self, ActiveConsent};

/// Keadaan UI bagian ini. Password akun B dikosongkan segera setelah disimpan.
#[derive(Clone, Default)]
pub(crate) struct ActiveUiState {
    pub confirm_open: bool,
    pub user_b: String,
    pub pass_b: String,
    /// Pilihan langkah untuk ditambahkan sebagai target mass assignment.
    pub mass_pick: Option<usize>,
}

pub(crate) enum ActiveAction {
    Allow,
    Revoke,
    SaveAccountB { user: String, password: String },
    PickLogin(String),
    AddMassTarget(String, String),
    RemoveMassTarget(usize),
    PickRateLimit(Option<String>),
}

/// Bahan render, dihitung dari data yang sudah dimuat (tanpa I/O).
pub(crate) struct ActiveContext<'a> {
    pub env_name: Option<String>,
    /// Gerbang `active::allowed`.
    pub gate: Result<(), String>,
    /// Production, tanpa jenis, atau tidak ada: tanpa kontrol sama sekali.
    pub blocked: Option<String>,
    pub consent: Option<&'a ActiveConsent>,
    /// (id request, label)
    pub logins: Vec<(String, String)>,
    pub login_selected: Option<&'a str>,
    /// (suite id, step id, label) langkah POST/PUT/PATCH.
    pub write_steps: Vec<(String, String, String)>,
    pub mass_targets: &'a [(String, String)],
    /// (id request, label) request GET.
    pub gets: Vec<(String, String)>,
    pub rate_selected: Option<&'a str>,
    pub has_user_b: bool,
}

impl<'a> ActiveContext<'a> {
    pub fn new(
        project: &crate::project::Project,
        env_name: Option<String>,
        settings: &'a AuditSettings,
        requests: &[SavedRequest],
        suites: &[HttpTestSuite],
    ) -> Self {
        let now = chrono::Utc::now();
        let (gate, blocked) = match env_name.as_deref() {
            None => {
                let m = "choose one environment above to use active tests".to_string();
                (Err(m.clone()), Some(m))
            }
            Some(env) => (
                active::allowed(project, env, settings, now),
                active::env_blocked(project, env),
            ),
        };
        let catalog = crate::http_tests::FolderCatalog {
            folder_id: String::new(),
            folder_name: String::new(),
            base_var: String::new(),
            base_url: String::new(),
            requests: requests.to_vec(),
        };
        let logins = crate::http_test_quick::detect_login_requests(&[catalog])
            .into_iter()
            .map(|c| (c.request_id, c.label))
            .collect();
        let write_steps = suites
            .iter()
            .flat_map(|s| {
                s.steps
                    .iter()
                    .filter(|st| {
                        matches!(
                            st.request.method,
                            HttpMethod::POST | HttpMethod::PUT | HttpMethod::PATCH
                        )
                    })
                    .map(|st| {
                        (
                            s.id.clone(),
                            st.id.clone(),
                            format!("{} / {}", s.name, st.name),
                        )
                    })
            })
            .collect();
        let gets = requests
            .iter()
            .filter(|r| r.method == HttpMethod::GET)
            .map(|r| (r.id.clone(), r.display_name()))
            .collect();
        let has_user_b = env_name
            .as_deref()
            .and_then(|e| project.env(e))
            .is_some_and(|e| {
                e.variables
                    .iter()
                    .any(|v| v.key.trim() == active::USER_B_VAR && !v.value.trim().is_empty())
            });
        Self {
            consent: env_name
                .as_deref()
                .and_then(|e| active::consent_for(settings, e)),
            env_name,
            gate,
            blocked,
            logins,
            login_selected: settings.active.login_request_id.as_deref(),
            write_steps,
            mass_targets: &settings.active.mass_assignment,
            gets,
            rate_selected: settings.active.rate_limit_request_id.as_deref(),
            has_user_b,
        }
    }
}

fn hint(ui: &mut egui::Ui, text: &str) {
    ui.label(
        egui::RichText::new(text)
            .size(style::tokens::TEXT_SMALL)
            .color(style::theme_muted_text(ui.ctx())),
    );
}

fn date(rfc: &str, plus_days: i64) -> String {
    chrono::DateTime::parse_from_rfc3339(rfc)
        .map(|d| {
            (d + chrono::Duration::days(plus_days))
                .format("%Y-%m-%d")
                .to_string()
        })
        .unwrap_or_else(|_| "unknown".into())
}

pub(crate) fn active_section(
    ui: &mut egui::Ui,
    st: &mut ActiveUiState,
    ctx: &ActiveContext,
) -> Vec<ActiveAction> {
    let mut out = Vec::new();
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(ic::ICON_GAVEL.codepoint));
        ui.label(egui::RichText::new("Active API tests").strong());
    });
    if let Some(msg) = &ctx.blocked {
        ui.horizontal_wrapped(|ui| {
            let danger = style::tone_color(ui.ctx(), style::Tone::Danger);
            ui.label(egui::RichText::new(ic::ICON_WARNING.codepoint).color(danger));
            ui.label(egui::RichText::new(msg).color(danger));
        });
        return out;
    }
    let env = ctx.env_name.clone().unwrap_or_default();
    match (&ctx.gate, ctx.consent) {
        (Err(reason), _) => {
            hint(
                ui,
                "Sends crafted requests: a second account reads account A's objects, extra fields on one write step, short request bursts and detection-only payloads. At most 300 requests, 10 per second. Never on Production.",
            );
            hint(ui, reason);
            if ui.button(format!("Allow active tests on {env}…")).clicked() {
                st.confirm_open = true;
            }
        }
        (Ok(()), consent) => {
            if let Some(c) = consent {
                hint(
                    ui,
                    &format!(
                        "Allowed by {} on {}, expires {}.",
                        c.operator,
                        date(&c.at, 0),
                        date(&c.at, active::CONSENT_DAYS)
                    ),
                );
            }
            if ui.button("Revoke").clicked() {
                out.push(ActiveAction::Revoke);
            }
            ui.add_space(style::tokens::SPACE_XS);
            ui.label("Account B (second test user)");
            if ctx.has_user_b {
                hint(
                    ui,
                    "Saved for this environment. Enter new values to replace it.",
                );
            }
            ui.add(
                egui::TextEdit::singleline(&mut st.user_b)
                    .hint_text(active::USER_B_VAR)
                    .desired_width(f32::INFINITY),
            );
            ui.add(
                egui::TextEdit::singleline(&mut st.pass_b)
                    .password(true)
                    .hint_text(active::PASSWORD_B_VAR)
                    .desired_width(f32::INFINITY),
            );
            if ui
                .add_enabled(
                    !st.user_b.trim().is_empty() && !st.pass_b.is_empty(),
                    egui::Button::new("Save account B"),
                )
                .clicked()
            {
                out.push(ActiveAction::SaveAccountB {
                    user: st.user_b.trim().to_string(),
                    password: std::mem::take(&mut st.pass_b),
                });
            }
            ui.add_space(style::tokens::SPACE_XS);
            let login_label = ctx
                .login_selected
                .and_then(|id| ctx.logins.iter().find(|(i, _)| i == id))
                .map(|(_, l)| l.clone())
                .unwrap_or_else(|| "Detected automatically".into());
            egui::ComboBox::from_id_salt("sa_active_login")
                .width(ui.available_width() - 8.0)
                .selected_text(format!("Sign-in: {login_label}"))
                .show_ui(ui, |ui| {
                    for (id, label) in &ctx.logins {
                        if ui
                            .selectable_label(ctx.login_selected == Some(id.as_str()), label)
                            .clicked()
                        {
                            out.push(ActiveAction::PickLogin(id.clone()));
                        }
                    }
                });
            let rate_label = ctx
                .rate_selected
                .and_then(|id| ctx.gets.iter().find(|(i, _)| i == id))
                .map(|(_, l)| l.clone())
                .unwrap_or_else(|| "First GET request".into());
            egui::ComboBox::from_id_salt("sa_active_rate")
                .width(ui.available_width() - 8.0)
                .selected_text(format!("Rate limit: {rate_label}"))
                .show_ui(ui, |ui| {
                    if ui
                        .selectable_label(ctx.rate_selected.is_none(), "First GET request")
                        .clicked()
                    {
                        out.push(ActiveAction::PickRateLimit(None));
                    }
                    for (id, label) in &ctx.gets {
                        if ui
                            .selectable_label(ctx.rate_selected == Some(id.as_str()), label)
                            .clicked()
                        {
                            out.push(ActiveAction::PickRateLimit(Some(id.clone())));
                        }
                    }
                });
            ui.add_space(style::tokens::SPACE_XS);
            ui.label("Mass assignment steps");
            for (i, (sid, step)) in ctx.mass_targets.iter().enumerate() {
                let label = ctx
                    .write_steps
                    .iter()
                    .find(|(s, t, _)| s == sid && t == step)
                    .map(|(_, _, l)| l.clone())
                    .unwrap_or_else(|| format!("{sid} / {step} (missing)"));
                ui.horizontal(|ui| {
                    ui.label(label);
                    if ui
                        .small_button(egui::RichText::new(ic::ICON_CLOSE.codepoint))
                        .on_hover_text("Remove")
                        .clicked()
                    {
                        out.push(ActiveAction::RemoveMassTarget(i));
                    }
                });
            }
            ui.horizontal(|ui| {
                let picked = st
                    .mass_pick
                    .and_then(|i| ctx.write_steps.get(i))
                    .map(|(_, _, l)| l.clone())
                    .unwrap_or_else(|| "Choose a POST, PUT or PATCH step".into());
                egui::ComboBox::from_id_salt("sa_active_mass")
                    .selected_text(picked)
                    .show_ui(ui, |ui| {
                        for (i, (_, _, label)) in ctx.write_steps.iter().enumerate() {
                            ui.selectable_value(&mut st.mass_pick, Some(i), label);
                        }
                    });
                if ui
                    .add_enabled(st.mass_pick.is_some(), egui::Button::new("Add"))
                    .clicked()
                    && let Some((s, t, _)) = st.mass_pick.and_then(|i| ctx.write_steps.get(i))
                {
                    out.push(ActiveAction::AddMassTarget(s.clone(), t.clone()));
                    st.mass_pick = None;
                }
            });
        }
    }
    if st.confirm_open {
        let mut open = true;
        egui::Window::new("Allow active API tests")
            .title_bar(false)
            .frame(crate::window_egui::style::modal_window_frame(ui.ctx()))
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show_fit(ui.ctx(), |ui| {
                let mut header_close = false;
                crate::window_egui::style::render_modal_header(
                    ui,
                    "Allow active API tests",
                    &mut header_close,
                );
                if header_close {
                    open = false;
                }

                ui.set_max_width(420.0);
                ui.label(format!(
                    "Active tests send crafted requests to '{env}', including one write step of a test suite. Tell your team first: injection payloads can raise security alarms."
                ));
                ui.add_space(style::tokens::SPACE_SM);
                let ok = style::type_to_confirm(ui, "active_consent", &env);
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(ok, egui::Button::new(egui::RichText::new("Allow").strong()))
                        .clicked()
                    {
                        out.push(ActiveAction::Allow);
                        st.confirm_open = false;
                        style::clear_type_to_confirm(ui.ctx(), "active_consent");
                    }
                    if ui.button("Cancel").clicked() {
                        st.confirm_open = false;
                        style::clear_type_to_confirm(ui.ctx(), "active_consent");
                    }
                });
            });
        if !open {
            st.confirm_open = false;
            style::clear_type_to_confirm(ui.ctx(), "active_consent");
        }
    }
    out
}
