//! Form "Quick test" di tab Integration Testing: server, akun login, dan
//! bagian API yang dites, lalu satu tombol "Generate and run".
//!
//! Modul ini hanya menggambar form dan kartu progres. Aksinya
//! ([`QuickAct`]) dijalankan `integration_test_ui` yang memegang `&mut
//! Tabular`; bahan headless-nya ada di [`crate::http_test_quick`].

use std::collections::HashSet;

use eframe::egui;
use egui_icons::icons as ic;

use super::style;
use crate::http_test_quick::{
    self as quick, LoginCandidate, QuickDepth, QuickSetup, endpoint_areas, filter_catalogs,
};
use crate::http_tests::FolderCatalog;

/// Tahap pipeline Quick test yang sedang berjalan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuickStage {
    SigningIn,
    Generating,
    Validating,
    Running,
}

/// Isian form yang sedang diedit (disimpan ke suite saat dijalankan).
#[derive(Debug, Clone, Default)]
pub struct QuickForm {
    pub setup: QuickSetup,
    pub user: String,
    /// Password yang baru diketik. Tidak pernah diisi dari penyimpanan.
    pub password: String,
    /// Sudah ada password tersimpan (keychain atau variabel suite).
    pub password_saved: bool,
    /// Form sudah diisi dari suite/environment.
    pub loaded: bool,
    /// Folder yang areanya sedang dibuka.
    pub open_folders: HashSet<String>,
    /// Hasil "Check sign-in" terakhir.
    pub check: Option<Result<String, String>>,
}

impl QuickForm {
    /// Isi form dari suite dan environment. `candidates` = request login
    /// yang terdeteksi; yang pertama dipilih bila suite belum punya isian.
    pub fn load(
        &mut self,
        saved: Option<&QuickSetup>,
        user: Option<String>,
        password_saved: bool,
        candidates: &[LoginCandidate],
        ai_ready: bool,
    ) {
        self.setup = saved.cloned().unwrap_or_else(|| QuickSetup {
            login_request_id: candidates.first().map(|c| c.request_id.clone()),
            depth: if ai_ready {
                QuickDepth::Flows
            } else {
                QuickDepth::Smoke
            },
            ..Default::default()
        });
        self.user = user.unwrap_or_default();
        self.password.clear();
        self.password_saved = password_saved;
        self.check = None;
        self.loaded = true;
    }

    /// Login dipilih lewat request tertentu (bukan "tanpa login" / AI).
    pub fn uses_login_request(&self) -> bool {
        self.setup.login_request_id.is_some() && !self.setup.login_by_ai
    }
}

/// Data dari aplikasi untuk satu frame.
pub struct QuickView<'a> {
    pub catalogs: &'a [FolderCatalog],
    pub candidates: &'a [LoginCandidate],
    pub ai_ready: &'a Result<String, String>,
    pub project_name: Option<&'a str>,
    pub env_name: Option<&'a str>,
    pub env_production: bool,
    /// Kredensial disimpan di environment project (password di keychain).
    pub in_project: bool,
    pub checking_login: bool,
    pub stage: Option<QuickStage>,
    /// Status job yang sedang berjalan (generate, validasi, run).
    pub stage_status: String,
    /// Suite sudah punya langkah (form bisa ditutup).
    pub has_steps: bool,
}

/// Aksi form, dijalankan pemanggil.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuickAct {
    Start,
    CheckSignIn,
    Cancel,
    Close,
}

fn weak(ui: &mut egui::Ui, text: impl Into<String>) {
    ui.add(
        egui::Label::new(
            egui::RichText::new(text.into())
                .small()
                .color(ui.visuals().weak_text_color()),
        )
        .wrap(),
    );
}

fn step_title(ui: &mut egui::Ui, n: &str, title: &str) {
    ui.add_space(10.0);
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new(n)
                .strong()
                .size(15.0)
                .color(style::theme_accent(ui.ctx())),
        );
        ui.label(egui::RichText::new(title).strong().size(14.0));
    });
    ui.add_space(4.0);
}

/// Gambar form Quick test atau, saat pipeline berjalan, kartu progresnya.
pub fn render(ui: &mut egui::Ui, form: &mut QuickForm, view: &QuickView, acts: &mut Vec<QuickAct>) {
    egui::ScrollArea::vertical()
        .id_salt("it_quick")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.add_space(16.0);
            ui.vertical_centered(|ui| {
                ui.set_max_width(640.0);
                style::theme_card_frame(ui.ctx()).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                        match view.stage {
                            Some(stage) => progress(ui, stage, view, acts),
                            None => form_body(ui, form, view, acts),
                        }
                    });
                });
            });
            ui.add_space(16.0);
        });
}

fn progress(ui: &mut egui::Ui, stage: QuickStage, view: &QuickView, acts: &mut Vec<QuickAct>) {
    ui.label(egui::RichText::new("Testing the API").strong().size(16.0));
    weak(
        ui,
        "You can keep working; this continues in the background. Test data is removed at the end.",
    );
    ui.add_space(10.0);
    // Quick check tidak memakai AI: tahapnya Sign in lalu Run.
    let order: &[(QuickStage, &str)] = if stage == QuickStage::Running {
        &[
            (QuickStage::SigningIn, "Signing in"),
            (QuickStage::Running, "Running the tests"),
        ]
    } else {
        &[
            (QuickStage::SigningIn, "Signing in"),
            (QuickStage::Generating, "Designing tests with AI"),
            (
                QuickStage::Validating,
                "Running the tests and fixing what the AI got wrong",
            ),
        ]
    };
    let current = order.iter().position(|(s, _)| *s == stage).unwrap_or(0);
    for (i, (_, label)) in order.iter().enumerate() {
        ui.horizontal(|ui| {
            if i < current {
                ui.label(
                    egui::RichText::new(ic::ICON_CHECK_CIRCLE.codepoint)
                        .color(style::theme_success(ui.ctx())),
                );
                ui.label(*label);
            } else if i == current {
                ui.add(egui::Spinner::new().size(14.0));
                ui.label(egui::RichText::new(*label).strong());
                if !view.stage_status.is_empty() {
                    weak(ui, view.stage_status.clone());
                }
            } else {
                ui.label(
                    egui::RichText::new(ic::ICON_RADIO_BUTTON_UNCHECKED.codepoint)
                        .color(ui.visuals().weak_text_color()),
                );
                ui.label(egui::RichText::new(*label).color(ui.visuals().weak_text_color()));
            }
        });
        ui.add_space(2.0);
    }
    ui.add_space(10.0);
    if ui
        .button(format!("{} Cancel", ic::ICON_STOP.codepoint))
        .on_hover_text("Stop now. Test data that was already created is still removed.")
        .clicked()
    {
        acts.push(QuickAct::Cancel);
    }
}

fn form_body(ui: &mut egui::Ui, form: &mut QuickForm, view: &QuickView, acts: &mut Vec<QuickAct>) {
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new(ic::ICON_AUTO_AWESOME.codepoint)
                .size(18.0)
                .color(style::theme_accent(ui.ctx())),
        );
        ui.label(egui::RichText::new("Quick test").strong().size(17.0));
        if view.has_steps {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .small_button("Back to steps")
                    .on_hover_text("Close this form without running anything")
                    .clicked()
                {
                    acts.push(QuickAct::Close);
                }
            });
        }
    });
    weak(
        ui,
        "Tell Tabular how to sign in and what to test. It designs the tests, runs them against the server, removes the test data and shows what needs fixing.",
    );

    // 1. Server
    step_title(ui, "1", "Server");
    let env = view.env_name.unwrap_or("no environment");
    match view.project_name {
        Some(p) => {
            let text = format!("{p} · {env}");
            let rt = if view.env_production {
                egui::RichText::new(text).color(style::theme_danger(ui.ctx()))
            } else {
                egui::RichText::new(text)
            };
            ui.label(rt);
        }
        None => weak(ui, "No project. Values come from the suite variables."),
    }
    for c in view.catalogs.iter().take(6) {
        ui.label(
            egui::RichText::new(format!("{} = {}", c.base_var, c.base_url))
                .family(egui::FontFamily::Monospace)
                .size(11.0)
                .color(ui.visuals().weak_text_color()),
        );
    }
    if view.env_production {
        ui.label(
            egui::RichText::new(
                "Switch the project to Development or Staging. Tests create and delete data.",
            )
            .color(style::theme_danger(ui.ctx())),
        );
    }
    if view.catalogs.is_empty() {
        ui.add(
            egui::Label::new(
                egui::RichText::new(
                    "The project has no API requests yet. Generate endpoints from the repository or add requests to the project's API workspace first.",
                )
                .color(style::theme_warning(ui.ctx())),
            )
            .wrap(),
        );
    }

    // 2. Sign in
    step_title(ui, "2", "Sign in");
    sign_in(ui, form, view, acts);

    // 3. What to test
    step_title(ui, "3", "What to test");
    let selected = what_to_test(ui, form, view);

    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.label("Depth");
        ui.radio_value(&mut form.setup.depth, QuickDepth::Flows, "Full flows")
            .on_hover_text(
                "AI designs create, read, update and delete flows plus error cases, checks them on the server and fixes what it got wrong",
            );
        ui.radio_value(&mut form.setup.depth, QuickDepth::Smoke, "Quick check")
            .on_hover_text(
                "Every read endpoint without parameters must answer without an error. No AI needed, no data is created.",
            );
    });
    if form.setup.depth == QuickDepth::Flows {
        ui.add(
            egui::TextEdit::multiline(&mut form.setup.focus)
                .desired_rows(2)
                .desired_width(f32::INFINITY)
                .hint_text(
                    "Focus (optional), e.g. purchase order approval, include validation errors",
                ),
        );
    }

    // Tombol utama.
    ui.add_space(10.0);
    let blocker = start_blocker(form, view, selected);
    ui.horizontal(|ui| {
        let resp = ui.add_enabled(
            blocker.is_none(),
            crate::diagram_repo::accent_button(
                ui,
                format!("{} Generate and run", ic::ICON_PLAY_ARROW.codepoint),
            ),
        );
        let resp = match &blocker {
            Some(why) => resp.on_disabled_hover_text(why.as_str()),
            None => resp.on_hover_text(
                "Design the tests, run them, remove the test data and open the results",
            ),
        };
        if resp.clicked() {
            acts.push(QuickAct::Start);
        }
        weak(ui, format!("{selected} request(s) selected"));
    });
    if let Some(why) = &blocker {
        weak(ui, why.clone());
    }
    match view.ai_ready {
        Ok(label) => weak(ui, format!("AI: {label}")),
        Err(e) if form.setup.depth == QuickDepth::Flows => {
            ui.add(
                egui::Label::new(
                    egui::RichText::new(format!(
                        "AI not ready: {e}. Quick check works without AI."
                    ))
                    .small()
                    .color(style::theme_warning(ui.ctx())),
                )
                .wrap(),
            );
        }
        Err(_) => {}
    }
}

/// Alasan tombol "Generate and run" belum bisa dipakai.
fn start_blocker(form: &QuickForm, view: &QuickView, selected: usize) -> Option<String> {
    if view.env_production {
        return Some("The active environment is Production".into());
    }
    if view.catalogs.is_empty() {
        return Some("The project has no API requests".into());
    }
    if selected == 0 {
        return Some("Pick at least one part of the API to test".into());
    }
    if form.setup.depth == QuickDepth::Flows && view.ai_ready.is_err() {
        return Some("Full flows needs an AI backend; choose Quick check or set up AI".into());
    }
    if form.uses_login_request() {
        if form.user.trim().is_empty() {
            return Some("Enter the user name to sign in with".into());
        }
        if form.password.is_empty() && !form.password_saved {
            return Some("Enter the password to sign in with".into());
        }
    }
    None
}

fn sign_in(ui: &mut egui::Ui, form: &mut QuickForm, view: &QuickView, acts: &mut Vec<QuickAct>) {
    let current = if form.setup.login_by_ai {
        "Let AI find it".to_string()
    } else {
        match &form.setup.login_request_id {
            None => "No sign-in needed".to_string(),
            Some(id) => quick::find_request(view.catalogs, id)
                .map(|(c, r)| quick::candidate_for(c, r).label)
                .unwrap_or_else(|| "Request not found".to_string()),
        }
    };
    let mut pick: Option<(Option<String>, bool)> = None;
    ui.horizontal(|ui| {
        ui.label("Sign-in request");
        egui::ComboBox::from_id_salt("it_quick_login")
            .selected_text(current)
            .width(360.0)
            .show_ui(ui, |ui| {
                for c in view.candidates {
                    let on = !form.setup.login_by_ai
                        && form.setup.login_request_id.as_deref() == Some(c.request_id.as_str());
                    if ui.selectable_label(on, c.label.as_str()).clicked() {
                        pick = Some((Some(c.request_id.clone()), false));
                    }
                }
                if !view.candidates.is_empty() {
                    ui.separator();
                }
                if ui
                    .selectable_label(
                        form.setup.login_request_id.is_none() && !form.setup.login_by_ai,
                        "No sign-in needed",
                    )
                    .clicked()
                {
                    pick = Some((None, false));
                }
                if ui
                    .selectable_label(form.setup.login_by_ai, "Let AI find it")
                    .on_hover_text("The AI picks the login endpoint itself")
                    .clicked()
                {
                    pick = Some((None, true));
                }
                ui.menu_button("Other request", |ui| {
                    egui::ScrollArea::vertical()
                        .max_height(320.0)
                        .show(ui, |ui| {
                            for c in view.catalogs {
                                for r in c.requests.iter().filter(|r| {
                                    r.method == crate::models::structs::HttpMethod::POST
                                }) {
                                    if ui.button(quick::candidate_for(c, r).label).clicked() {
                                        pick = Some((Some(r.id.clone()), false));
                                        ui.close();
                                    }
                                }
                            }
                        });
                });
            });
    });
    if let Some((id, by_ai)) = pick {
        form.setup.login_request_id = id;
        form.setup.login_by_ai = by_ai;
        form.check = None;
    }
    if form.setup.login_request_id.is_none() && !form.setup.login_by_ai {
        weak(ui, "The tests call the API without signing in.");
        return;
    }
    egui::Grid::new("it_quick_creds")
        .num_columns(2)
        .spacing([10.0, 6.0])
        .show(ui, |ui| {
            ui.label("User name");
            ui.add(
                egui::TextEdit::singleline(&mut form.user)
                    .desired_width(260.0)
                    .hint_text("e.g. qa@example.com"),
            );
            ui.end_row();
            ui.label("Password");
            let hint = if form.password_saved {
                "Saved; type to replace"
            } else {
                "Password"
            };
            ui.add(
                egui::TextEdit::singleline(&mut form.password)
                    .password(true)
                    .desired_width(260.0)
                    .hint_text(hint),
            );
            ui.end_row();
        });
    if view.in_project {
        weak(
            ui,
            "The password is kept in the system keychain for this project environment and is never sent to the AI.",
        );
    } else {
        weak(
            ui,
            "Stored in the suite file. Add the suite to a project to keep the password in the system keychain. It is never sent to the AI.",
        );
    }
    if !form.uses_login_request() {
        return;
    }
    ui.horizontal(|ui| {
        let ready =
            !form.user.trim().is_empty() && (!form.password.is_empty() || form.password_saved);
        if view.checking_login {
            ui.add(egui::Spinner::new().size(13.0));
            weak(ui, "Signing in");
        } else if ui
            .add_enabled(
                ready && !view.env_production,
                egui::Button::new(format!("{} Check sign-in", ic::ICON_LOGIN.codepoint)),
            )
            .on_hover_text("Send only the sign-in request and look for the token")
            .clicked()
        {
            acts.push(QuickAct::CheckSignIn);
        }
        match &form.check {
            Some(Ok(m)) => {
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(m)
                            .small()
                            .color(style::theme_success(ui.ctx())),
                    )
                    .wrap(),
                );
            }
            Some(Err(e)) => {
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(e)
                            .small()
                            .color(style::theme_danger(ui.ctx())),
                    )
                    .wrap(),
                );
            }
            None => {}
        }
    });
}

/// Pilihan folder setelah centang folder diubah. Semua folder = kosong;
/// tidak ada folder = `[""]` (id yang tidak pernah cocok), karena daftar
/// kosong berarti semua.
fn toggle_folder(folders: &[String], all: &[String], id: &str, on: bool) -> Vec<String> {
    let mut out: Vec<String> = if folders.is_empty() {
        all.to_vec()
    } else {
        folders.to_vec()
    };
    out.retain(|f| f != id && !f.is_empty());
    if on {
        out.push(id.to_string());
    }
    if all.iter().all(|a| out.contains(a)) {
        Vec::new()
    } else if out.is_empty() {
        vec![String::new()]
    } else {
        out
    }
}

/// Checklist folder dan area. Mengembalikan jumlah request terpilih.
fn what_to_test(ui: &mut egui::Ui, form: &mut QuickForm, view: &QuickView) -> usize {
    let all_ids: Vec<String> = view.catalogs.iter().map(|c| c.folder_id.clone()).collect();
    for c in view.catalogs {
        let areas = endpoint_areas(c);
        let prefix = format!("{}/", c.folder_id);
        let picked_areas: Vec<String> = form
            .setup
            .areas
            .iter()
            .filter(|a| a.starts_with(&prefix))
            .cloned()
            .collect();
        let mut on = form.setup.folders.is_empty() || form.setup.folders.contains(&c.folder_id);
        let open = form.open_folders.contains(&c.folder_id);
        ui.horizontal(|ui| {
            if areas.len() > 1 {
                let chevron = if open {
                    ic::ICON_EXPAND_MORE.codepoint
                } else {
                    ic::ICON_CHEVRON_RIGHT.codepoint
                };
                if ui
                    .add(egui::Button::new(chevron).frame(false))
                    .on_hover_text("Pick parts of this folder")
                    .clicked()
                {
                    if open {
                        form.open_folders.remove(&c.folder_id);
                    } else {
                        form.open_folders.insert(c.folder_id.clone());
                    }
                }
            }
            let count = if picked_areas.is_empty() {
                c.requests.len().to_string()
            } else {
                let n: usize = areas
                    .iter()
                    .filter(|a| picked_areas.contains(&a.key))
                    .map(|a| a.request_ids.len())
                    .sum();
                format!("{n} of {}", c.requests.len())
            };
            if ui
                .checkbox(&mut on, format!("{}  ({count} request(s))", c.folder_name))
                .changed()
            {
                form.setup.folders = toggle_folder(&form.setup.folders, &all_ids, &c.folder_id, on);
                form.setup.areas.retain(|a| !a.starts_with(&prefix));
            }
        });
        if !open || !on || areas.len() <= 1 {
            continue;
        }
        ui.indent(("it_quick_areas", c.folder_id.as_str()), |ui| {
            ui.horizontal_wrapped(|ui| {
                for a in &areas {
                    let mut a_on = picked_areas.is_empty() || picked_areas.contains(&a.key);
                    if !ui
                        .checkbox(&mut a_on, format!("{} ({})", a.name, a.request_ids.len()))
                        .changed()
                    {
                        continue;
                    }
                    let mut keys: Vec<String> = if picked_areas.is_empty() {
                        areas.iter().map(|x| x.key.clone()).collect()
                    } else {
                        picked_areas.clone()
                    };
                    keys.retain(|k| k != &a.key);
                    if a_on {
                        keys.push(a.key.clone());
                    }
                    form.setup.areas.retain(|k| !k.starts_with(&prefix));
                    // Semua area = tanpa entri; tidak ada area = folder tidak dipilih.
                    if keys.is_empty() {
                        form.setup.folders =
                            toggle_folder(&form.setup.folders, &all_ids, &c.folder_id, false);
                    } else if keys.len() < areas.len() {
                        form.setup.areas.extend(keys);
                    }
                }
            });
        });
    }
    filter_catalogs(view.catalogs, &form.setup.folders, &form.setup.areas)
        .iter()
        .map(|c| c.requests.len())
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn load_picks_first_candidate_and_depth_by_ai() {
        let cand = LoginCandidate {
            request_id: "login".into(),
            folder_id: "f".into(),
            label: "POST /login".into(),
            user_key: None,
            pass_key: None,
            score: 9,
        };
        let mut f = QuickForm::default();
        f.load(None, Some("qa".into()), true, &[cand], false);
        assert_eq!(f.setup.login_request_id.as_deref(), Some("login"));
        assert_eq!(f.setup.depth, QuickDepth::Smoke);
        assert!(f.uses_login_request());
        assert!(f.password_saved);
        assert!(f.password.is_empty());

        let saved = QuickSetup {
            depth: QuickDepth::Flows,
            ..Default::default()
        };
        f.load(Some(&saved), None, false, &[], false);
        assert_eq!(f.setup.depth, QuickDepth::Flows);
        assert!(!f.uses_login_request());
    }

    #[test]
    fn folder_toggle_collapses_to_all() {
        let all = vec!["a".to_string(), "b".to_string()];
        let only_b = toggle_folder(&[], &all, "a", false);
        assert_eq!(only_b, ["b"]);
        assert!(toggle_folder(&only_b, &all, "a", true).is_empty());
        assert_eq!(toggle_folder(&only_b, &all, "b", false), [""]);
        assert_eq!(toggle_folder(&[String::new()], &all, "a", true), ["a"]);
    }
}
