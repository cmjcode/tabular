//! Form "Quick test" di tab Integration Testing: server, akun login, dan
//! bagian API yang dites, lalu satu tombol "Generate and run".
//!
//! Modul ini hanya menggambar form dan kartu progres. Aksinya
//! ([`QuickAct`]) dijalankan `integration_test_ui` yang memegang `&mut
//! Tabular`; bahan headless-nya ada di [`crate::http_test_quick`].

use std::collections::{HashMap, HashSet};

use eframe::egui;
use egui_icons::icons as ic;

use super::style;
use crate::business_flows::{BusinessFlow, BusinessFlowSet, resolve_step, resolved_count};
use crate::http_test_quick::{
    self as quick, FlowOutcome, LoginCandidate, QuickDepth, QuickSetup, endpoint_areas,
    filter_catalogs,
};
use crate::http_test_repo_plan::{
    LoginCheck, PlanApplied, RepoPlan, ServerCheck, UrlSource, apply_plan,
};
use crate::http_tests::FolderCatalog;
use crate::models::structs::FlowCard;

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
    /// Usulan AI dari repository yang sedang ditinjau (kartu usulan).
    pub plan: Option<RepoPlan>,
    /// Centang per alur usulan, sejajar `plan.set.flows`.
    pub plan_selected: Vec<bool>,
    /// Error terakhir membaca repository.
    pub plan_error: Option<String>,
    /// Hasil `apply_plan` terakhir (variabel yang ditambahkan, petunjuk user).
    pub plan_applied: Option<PlanApplied>,
    /// Alur project yang tersimpan (dimuat di load_quick_form).
    pub flows: BusinessFlowSet,
    /// Alur yang langkahnya sedang dibuka (id alur).
    pub open_flows: HashSet<String>,
    /// Setelah "Find endpoints": mulai membaca repo begitu katalog terisi.
    pub pending_repo_plan: bool,
    /// Repository project, dihitung di `load_quick_form` dan saat tombol
    /// repository diklik (bukan per frame: `project_repo` memeriksa disk).
    /// `folder_id`-nya folder yang ditunggu selama `pending_repo_plan`.
    pub repo: Option<super::integration_test_jobs::RepoRef>,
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

    /// Tampilkan usulan baru, error lama dibuang. K7: bila suite sudah punya
    /// pilihan (`setup.flow_ids`, id sudah diwarisi lewat `inherit_ids`), yang
    /// dicentang hanya alur terpilih itu ditambah alur yang baru ditemukan
    /// (tidak ada di set sebelumnya); alur lama yang tidak dipilih tetap kosong.
    /// Tanpa pilihan sebelumnya semua alur dicentang.
    pub fn set_plan(&mut self, plan: RepoPlan) {
        let chosen = &self.setup.flow_ids;
        let previous = &self.flows.flows;
        self.plan_selected = plan
            .set
            .flows
            .iter()
            .map(|f| {
                chosen.is_empty()
                    || chosen.contains(&f.id)
                    || !previous.iter().any(|p| p.id == f.id)
            })
            .collect();
        self.plan = Some(plan);
        self.plan_error = None;
    }

    /// Terapkan usulan ke form: `setup` diisi `apply_plan`, user diisi
    /// petunjuk AI hanya bila masih kosong, `updated_at` = `now` (K17), lalu
    /// set menjadi alur form dan kartu usulan ditutup. Pemanggil menyimpan
    /// set yang dikembalikan dan menambahkan `set_vars` ke suite.
    pub fn accept_plan(
        &mut self,
        catalogs: &[FolderCatalog],
        env_vars: &HashMap<String, String>,
        suite_vars: &[(String, String)],
        now: i64,
    ) -> (BusinessFlowSet, PlanApplied) {
        let Some(plan) = self.plan.take() else {
            return (self.flows.clone(), PlanApplied::default());
        };
        let applied = apply_plan(
            &plan,
            &self.plan_selected,
            catalogs,
            env_vars,
            suite_vars,
            &mut self.setup,
        );
        if self.user.trim().is_empty()
            && let Some(hint) = &applied.user_hint
        {
            self.user = hint.clone();
        }
        let mut set = plan.set;
        set.updated_at = now;
        self.flows = set.clone();
        self.plan_selected.clear();
        self.plan_error = None;
        self.check = None;
        self.plan_applied = Some(applied.clone());
        (set, applied)
    }

    /// [`plan_run_blocker`] untuk usulan yang sedang ditampilkan.
    pub fn run_blocker(&self) -> Option<String> {
        plan_run_blocker(self.plan.as_ref()?)
    }

    /// Jumlah alur usulan yang dicentang.
    fn plan_checked(&self) -> usize {
        self.plan_selected.iter().filter(|b| **b).count()
    }
}

/// Alasan "Use this and run" ditahan menurut pengecekan usulan: server
/// tidak menjawab atau sign-in gagal. `NotChecked` tidak menahan. Fungsi
/// murni atas `plan` karena kartu memegang usulan yang diambil dari form.
pub fn plan_run_blocker(plan: &RepoPlan) -> Option<String> {
    if let Some(row) = plan
        .precheck
        .servers
        .iter()
        .find(|r| matches!(r.check, ServerCheck::Unreachable(_)))
    {
        return Some(format!(
            "The server at {} is not responding. Start it or fix the address first.",
            row.url
        ));
    }
    if let LoginCheck::Failed(e) = &plan.precheck.login {
        return Some(format!(
            "The sign-in failed ({e}). Fix the account under Sign in first."
        ));
    }
    None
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
    /// Repository project yang bisa dibaca AI (path/URL tersamar).
    pub repo_label: Option<&'a str>,
    /// Status job baca repository yang sedang berjalan.
    pub repo_status: Option<&'a str>,
    /// FlowCard diagram per request id (penjelasan "what happens inside").
    pub flow_cards: &'a HashMap<String, FlowCard>,
    /// Hasil per alur dari run terakhir.
    pub flow_outcomes: &'a [(String, FlowOutcome)],
    /// Project dibagikan pemiliknya (punya `owner_id`).
    pub project_shared: bool,
    /// Project dibagikan baca-saja (`Project::is_read_only`).
    pub project_read_only: bool,
}

/// Aksi form, dijalankan pemanggil.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuickAct {
    Start,
    CheckSignIn,
    Cancel,
    Close,
    /// Minta AI membaca repository project dan mengusulkan alur.
    ReadRepo,
    /// Hentikan baca repository (termasuk menunggu "Find endpoints").
    CancelRepo,
    /// Pakai kartu usulan; `run` = langsung jalankan Quick test.
    AcceptPlan {
        run: bool,
    },
    DiscardPlan,
    /// Project belum punya request API: cari endpoint di repository dulu.
    FindEndpoints,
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

    if form.plan.is_some() {
        plan_card(ui, form, view, acts);
        return;
    }
    repo_bar(ui, form, view, acts);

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
    let flow_selected = flow_list(ui, form, view);
    let folder_selected = what_to_test(ui, form, view);
    let selected = flow_selected.unwrap_or(folder_selected);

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

/// Bar "Read the repository" di bawah judul form (tanpa kartu usulan).
fn repo_bar(ui: &mut egui::Ui, form: &QuickForm, view: &QuickView, acts: &mut Vec<QuickAct>) {
    ui.add_space(6.0);
    if view.repo_status.is_some() || form.pending_repo_plan {
        ui.horizontal(|ui| {
            ui.add(egui::Spinner::new().size(13.0));
            let status = view
                .repo_status
                .unwrap_or("Finding endpoints in the repository");
            ui.label(egui::RichText::new(status).small());
            if ui
                .small_button("Cancel")
                .on_hover_text("Stop reading the repository")
                .clicked()
            {
                acts.push(QuickAct::CancelRepo);
            }
        });
    } else if let Some(label) = view.repo_label {
        let blocker: Option<String> = match view.ai_ready {
            Err(e) if e.trim().is_empty() => Some("Set up an AI backend first".into()),
            Err(e) => Some(format!("AI not ready: {e}")),
            Ok(_) if view.project_name.is_none() => {
                Some("Add the suite to a project to read its repository".into())
            }
            Ok(_) => None,
        };
        let act = if view.catalogs.is_empty() {
            QuickAct::FindEndpoints
        } else {
            QuickAct::ReadRepo
        };
        let again = !form.flows.flows.is_empty();
        let button = if again {
            egui::Button::new("Read the repository again").small()
        } else {
            egui::Button::new(format!(
                "{} Read the repository",
                ic::ICON_AUTO_AWESOME.codepoint
            ))
        };
        let resp = ui.add_enabled(blocker.is_none(), button);
        let resp = match &blocker {
            Some(why) => resp.on_disabled_hover_text(why.as_str()),
            None if view.catalogs.is_empty() => resp.on_hover_text(
                "The project has no API requests yet. Tabular finds them in the repository first.",
            ),
            None => resp,
        };
        if resp.clicked() {
            acts.push(act);
        }
        if !again {
            weak(
                ui,
                format!("Let AI read {label}, find the app's flows and fill this form."),
            );
        }
    } else {
        weak(
            ui,
            "Set a repository on an API folder or in the project to let AI fill this form.",
        );
    }
    if let Some(e) = &form.plan_error {
        ui.add(
            egui::Label::new(
                egui::RichText::new(e.as_str())
                    .small()
                    .color(style::theme_danger(ui.ctx())),
            )
            .wrap(),
        );
    }
}

/// Teks kecil monospace redup (path, lokasi kode).
fn mono_weak(ui: &mut egui::Ui, text: impl Into<String>) {
    ui.add(
        egui::Label::new(
            egui::RichText::new(text.into())
                .family(egui::FontFamily::Monospace)
                .size(10.5)
                .color(ui.visuals().weak_text_color()),
        )
        .wrap(),
    );
}

/// Tombol panah buka/tutup. `true` bila diklik.
fn chevron(ui: &mut egui::Ui, open: bool, hover: &str) -> bool {
    let icon = if open {
        ic::ICON_EXPAND_MORE.codepoint
    } else {
        ic::ICON_CHEVRON_RIGHT.codepoint
    };
    ui.add(egui::Button::new(icon).frame(false))
        .on_hover_text(hover)
        .clicked()
}

fn toggle_open(open: &mut HashSet<String>, id: &str) {
    if !open.remove(id) {
        open.insert(id.to_string());
    }
}

/// Ikon status + teks hasil pengecekan: `Some(true)` berhasil, `Some(false)`
/// gagal, `None` tidak dicek.
fn check_label(ui: &mut egui::Ui, ok: Option<bool>, text: String) {
    let (icon, color) = match ok {
        Some(true) => (
            ic::ICON_CHECK_CIRCLE.codepoint,
            style::theme_success(ui.ctx()),
        ),
        Some(false) => (ic::ICON_ERROR.codepoint, style::theme_danger(ui.ctx())),
        None => (ic::ICON_HELP.codepoint, ui.visuals().weak_text_color()),
    };
    ui.label(egui::RichText::new(icon).color(color));
    ui.add(egui::Label::new(egui::RichText::new(text).small().color(color)).wrap());
}

fn server_status(ui: &mut egui::Ui, check: &ServerCheck) {
    match check {
        ServerCheck::Reachable(code) => {
            check_label(ui, Some(true), format!("responding (HTTP {code})"))
        }
        ServerCheck::Unreachable(e) => check_label(ui, Some(false), format!("not responding: {e}")),
        ServerCheck::NotChecked(r) => check_label(ui, None, format!("not checked: {r}")),
    }
}

fn login_status(ui: &mut egui::Ui, check: &LoginCheck) {
    match check {
        LoginCheck::SignedIn(t) if t == "no token" => {
            check_label(ui, Some(true), "signed in, no token found".into())
        }
        LoginCheck::SignedIn(t) => check_label(ui, Some(true), format!("signed in, token at {t}")),
        LoginCheck::Failed(e) => check_label(ui, Some(false), format!("sign-in failed: {e}")),
        LoginCheck::NotChecked(r) => check_label(ui, None, format!("not checked: {r}")),
    }
}

fn card_heading(ui: &mut egui::Ui, title: &str) {
    ui.add_space(8.0);
    ui.label(egui::RichText::new(title).strong());
    ui.add_space(2.0);
}

/// Langkah satu alur: request lokal beserta penjelasannya dari FlowCard
/// diagram, atau langkah yang belum ada di workspace API.
fn flow_steps(ui: &mut egui::Ui, flow: &BusinessFlow, view: &QuickView) {
    for (i, s) in flow.steps.iter().enumerate() {
        let Some((_, req)) = resolve_step(s, view.catalogs) else {
            ui.horizontal_wrapped(|ui| {
                mono_weak(
                    ui,
                    format!("{} {}", s.method.trim().to_uppercase(), s.path.trim()),
                );
                weak(ui, "Not in your API requests yet");
            });
            continue;
        };
        ui.horizontal_wrapped(|ui| {
            ui.label(
                egui::RichText::new(format!("{:<6}", req.method.label()))
                    .family(egui::FontFamily::Monospace)
                    .size(11.0)
                    .strong(),
            );
            ui.label(
                egui::RichText::new(quick::request_path(req))
                    .family(egui::FontFamily::Monospace)
                    .size(11.0),
            );
            let purpose = if !s.purpose.trim().is_empty() {
                s.purpose.trim()
            } else {
                req.name.trim()
            };
            if !purpose.is_empty() {
                weak(ui, purpose);
            }
        });
        ui.indent(("it_quick_flow_step", flow.id.as_str(), i), |ui| {
            match view.flow_cards.get(&req.id) {
                Some(card) => {
                    let inside: Vec<&str> = card
                        .steps
                        .iter()
                        .map(|x| x.title.trim())
                        .filter(|t| !t.is_empty())
                        .take(6)
                        .collect();
                    // Monospace: panah hanya ada di font Hack, bukan Proportional.
                    if !inside.is_empty() {
                        mono_weak(ui, format!("what happens inside: {}", inside.join(" → ")));
                    }
                    if let Some(src) = card.source.as_deref().filter(|s| !s.trim().is_empty()) {
                        mono_weak(ui, src);
                    }
                }
                None => {
                    if !req.description.trim().is_empty() {
                        weak(ui, req.description.trim());
                    }
                    if let Some(src) = req.source.as_deref().filter(|s| !s.trim().is_empty()) {
                        mono_weak(ui, src);
                    }
                }
            }
        });
    }
}

/// Asal URL server untuk baris kartu usulan.
fn url_origin(plan: &RepoPlan, folder_id: &str, source: UrlSource) -> String {
    match source {
        UrlSource::Environment => "from the project environment".into(),
        UrlSource::Suite => "from the suite".into(),
        UrlSource::Repository => plan
            .set
            .servers
            .iter()
            .find(|s| s.folder_id == folder_id && !s.evidence.trim().is_empty())
            .map(|s| format!("from {}", s.evidence.trim()))
            .unwrap_or_else(|| "from the repository".into()),
        UrlSource::SavedRequests => "from the saved requests".into(),
    }
}

/// Kartu usulan AI; menggantikan bagian 1–3 selama `form.plan` ada.
fn plan_card(ui: &mut egui::Ui, form: &mut QuickForm, view: &QuickView, acts: &mut Vec<QuickAct>) {
    let Some(plan) = form.plan.take() else {
        return;
    };
    plan_card_body(ui, &plan, form, view, acts);
    form.plan = Some(plan);
}

fn plan_card_body(
    ui: &mut egui::Ui,
    plan: &RepoPlan,
    form: &mut QuickForm,
    view: &QuickView,
    acts: &mut Vec<QuickAct>,
) {
    let set = &plan.set;
    ui.add_space(10.0);
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new("What the AI found").strong().size(14.0));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .small_button("Discard")
                .on_hover_text("Close this proposal and keep the form as it was")
                .clicked()
            {
                acts.push(QuickAct::DiscardPlan);
            }
        });
    });
    if !set.summary.trim().is_empty() {
        ui.add(egui::Label::new(set.summary.trim()).wrap());
    }

    card_heading(ui, "Server");
    for row in &plan.precheck.servers {
        let name = view
            .catalogs
            .iter()
            .find(|c| c.folder_id == row.folder_id)
            .map(|c| c.folder_name.as_str())
            .unwrap_or(row.base_var.as_str());
        ui.horizontal_wrapped(|ui| {
            ui.label(name);
            let url = if row.url.trim().is_empty() {
                "(no address)"
            } else {
                row.url.as_str()
            };
            ui.label(
                egui::RichText::new(url)
                    .family(egui::FontFamily::Monospace)
                    .size(11.0),
            );
            server_status(ui, &row.check);
        });
        ui.indent(("it_quick_plan_server", row.folder_id.as_str()), |ui| {
            weak(ui, url_origin(plan, &row.folder_id, row.source));
        });
    }

    card_heading(ui, "Sign in");
    match &set.login {
        Some(l) => {
            let what = quick::find_request(view.catalogs, &l.request_id)
                .map(|(_, r)| format!("{} {}", r.method.label(), quick::request_path(r)))
                .unwrap_or_else(|| l.request_id.clone());
            let who = if form.user.trim().is_empty() {
                l.user_hint.trim()
            } else {
                form.user.trim()
            };
            let text = if who.is_empty() {
                what
            } else {
                format!("{what} as {who}")
            };
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    egui::RichText::new(text)
                        .family(egui::FontFamily::Monospace)
                        .size(11.0),
                );
                login_status(ui, &plan.precheck.login);
            });
            if !l.evidence.trim().is_empty() {
                ui.indent("it_quick_plan_login", |ui| weak(ui, l.evidence.trim()));
            }
        }
        None => weak(
            ui,
            "No sign-in request found. The tests call the API without signing in.",
        ),
    }

    card_heading(ui, "Flows to test");
    if set.flows.is_empty() {
        weak(ui, "The AI found no flows to test.");
    }
    for (i, flow) in set.flows.iter().enumerate() {
        let resolved = resolved_count(flow, view.catalogs);
        // K15: alur tanpa request lokal tidak bisa dites di komputer ini.
        if resolved == 0
            && let Some(b) = form.plan_selected.get_mut(i)
        {
            *b = false;
        }
        let mut on = form.plan_selected.get(i).copied().unwrap_or(false);
        let open = form.open_flows.contains(&flow.id);
        ui.horizontal(|ui| {
            let resp = ui.add_enabled(
                resolved > 0,
                egui::Checkbox::new(&mut on, flow.title.as_str()),
            );
            let resp = if resolved == 0 {
                resp.on_disabled_hover_text(NO_RESOLVED_HOVER)
            } else if flow.why.trim().is_empty() {
                resp
            } else {
                resp.on_hover_text(flow.why.trim())
            };
            if resp.changed()
                && let Some(b) = form.plan_selected.get_mut(i)
            {
                *b = on;
            }
            if chevron(ui, open, "Show the requests of this flow") {
                toggle_open(&mut form.open_flows, &flow.id);
            }
            if !open {
                weak(ui, request_count(resolved, flow.steps.len()));
            }
        });
        if open {
            ui.indent(("it_quick_plan_flow", flow.id.as_str()), |ui| {
                flow_steps(ui, flow, view)
            });
        }
    }
    if !set.notes.is_empty() {
        ui.add_space(6.0);
        ui.add(
            egui::Label::new(
                egui::RichText::new(format!("Notes: {}", set.notes.join(" "))).small(),
            )
            .wrap(),
        );
    }
    if view.project_read_only {
        weak(
            ui,
            "This project is shared read-only. Your flows stay on this computer and are replaced when the owner updates them.",
        );
    }

    let checked = form.plan_checked();
    // Kartu menggantikan bagian Sign in: tanpa password tersimpan, run akan gagal.
    let login_ready = set.login.as_ref().is_none_or(|l| {
        quick::find_request(view.catalogs, &l.request_id).is_none()
            || !form.password.is_empty()
            || form.password_saved
    });
    let run_block = if view.env_production {
        Some("The active environment is Production".to_string())
    } else if checked == 0 {
        Some("Check at least one flow".to_string())
    } else if let Some(why) = plan_run_blocker(plan) {
        Some(why)
    } else if !login_ready {
        Some(
            "No saved sign-in password yet. Choose Use without running and enter it under Sign in."
                .to_string(),
        )
    } else {
        None
    };
    ui.add_space(10.0);
    ui.horizontal(|ui| {
        let resp = ui.add_enabled(
            run_block.is_none(),
            crate::diagram_repo::accent_button(
                ui,
                format!("{} Use this and run", ic::ICON_PLAY_ARROW.codepoint),
            ),
        );
        let resp = match &run_block {
            Some(why) => resp.on_disabled_hover_text(why.as_str()),
            None => resp
                .on_hover_text("Fill the form with this, save the flows and start the quick test"),
        };
        if resp.clicked() {
            acts.push(QuickAct::AcceptPlan { run: true });
        }
        let resp = ui.add_enabled(checked > 0, egui::Button::new("Use without running"));
        let resp = if checked == 0 {
            resp.on_disabled_hover_text("Check at least one flow")
        } else {
            resp.on_hover_text("Fill the form with this and save the flows without running")
        };
        if resp.clicked() {
            acts.push(QuickAct::AcceptPlan { run: false });
        }
    });
    if let Some(why) = &run_block {
        weak(ui, why.clone());
    }
}

/// Tanggal singkat dari RFC 3339 (mis. "Dec 10, 2026").
fn short_date(rfc3339: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(rfc3339)
        .map(|d| d.format("%b %-d, %Y").to_string())
        .unwrap_or_else(|_| rfc3339.chars().take(10).collect())
}

const NO_RESOLVED_HOVER: &str = "None of this flow's requests are in your API workspace. Sync HTTP requests or find endpoints in the repository.";

/// "n request(s)" atau "r of n request(s)" bila sebagian belum ada lokal.
fn request_count(resolved: usize, n: usize) -> String {
    if resolved < n {
        format!("{resolved} of {n} request(s)")
    } else {
        format!("{n} request(s)")
    }
}

/// Daftar alur project di bagian 3, di atas checklist folder. `Some(n)` bila
/// ada alur dicentang (n = jumlah request alur yang ada di workspace API).
/// Alur hanya berlaku untuk "Full flows"; pada "Quick check" daftar diredupkan
/// dan hasilnya `None` (jumlah folder yang dipakai).
fn flow_list(ui: &mut egui::Ui, form: &mut QuickForm, view: &QuickView) -> Option<usize> {
    if form.flows.flows.is_empty() {
        return None;
    }
    let flows_on = form.setup.depth == QuickDepth::Flows;
    // Dipindah sementara agar `setup`/`open_flows` bisa diubah dalam loop.
    let flows = std::mem::take(&mut form.flows);
    ui.add_enabled_ui(flows_on, |ui| {
        for flow in &flows.flows {
            let resolved = resolved_count(flow, view.catalogs);
            let mut on = form.setup.flow_ids.contains(&flow.id);
            let open = form.open_flows.contains(&flow.id);
            ui.horizontal(|ui| {
                let resp = ui.add_enabled(
                    resolved > 0,
                    egui::Checkbox::new(&mut on, flow.title.as_str()),
                );
                let resp = if resolved == 0 {
                    resp.on_disabled_hover_text(NO_RESOLVED_HOVER)
                } else if !flow.why.trim().is_empty() {
                    resp.on_hover_text(flow.why.trim())
                } else {
                    resp
                };
                if resp.changed() {
                    // Urutan mengikuti urutan alur di set.
                    form.setup.flow_ids = flows
                        .flows
                        .iter()
                        .filter(|f| {
                            if f.id == flow.id {
                                on
                            } else {
                                form.setup.flow_ids.contains(&f.id)
                            }
                        })
                        .map(|f| f.id.clone())
                        .collect();
                }
                if chevron(ui, open, "Show the requests of this flow") {
                    toggle_open(&mut form.open_flows, &flow.id);
                }
                match view.flow_outcomes.iter().find(|(id, _)| *id == flow.id) {
                    Some((_, FlowOutcome::Passed)) => {
                        ui.label(
                            egui::RichText::new("Passed")
                                .small()
                                .color(style::theme_success(ui.ctx())),
                        );
                    }
                    Some((_, FlowOutcome::FailedAt(step))) => {
                        ui.label(
                            egui::RichText::new(format!("Failed at: {step}"))
                                .small()
                                .color(style::theme_danger(ui.ctx())),
                        );
                    }
                    _ => {}
                }
                if !open {
                    weak(ui, request_count(resolved, flow.steps.len()));
                }
            });
            if open {
                ui.indent(("it_quick_flow", flow.id.as_str()), |ui| {
                    flow_steps(ui, flow, view)
                });
            }
        }
    });
    if flows_on {
        weak(
            ui,
            "Flows from the repository. The folders below are used when no flow is checked.",
        );
    } else {
        weak(ui, "Flows are used with Full flows.");
    }
    if view.project_shared && !flows.backend.trim().is_empty() {
        weak(
            ui,
            format!(
                "Shared with the project. Read by {} on {}.",
                flows.backend.trim(),
                short_date(&flows.generated_at)
            ),
        );
    }
    ui.add_space(6.0);
    let chosen: Vec<&BusinessFlow> = flows
        .flows
        .iter()
        .filter(|f| form.setup.flow_ids.contains(&f.id))
        .collect();
    let n = (!chosen.is_empty()).then(|| {
        chosen
            .iter()
            .map(|f| resolved_count(f, view.catalogs))
            .sum()
    });
    form.flows = flows;
    n.filter(|_| flows_on)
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

    use crate::business_flows::{BusinessFlow, BusinessFlowSet, FlowLogin, FlowRequest};
    use crate::http_collection::SavedRequest;
    use crate::http_test_repo_plan::{
        LoginCheck, Precheck, RepoPlan, ServerCheck, ServerRow, UrlSource,
    };
    use crate::models::structs::HttpMethod;

    fn req(id: &str, method: HttpMethod, route: &str) -> SavedRequest {
        SavedRequest {
            id: id.into(),
            method,
            route: Some(route.into()),
            ..Default::default()
        }
    }

    fn catalogs() -> Vec<FolderCatalog> {
        vec![FolderCatalog {
            folder_id: "f1".into(),
            folder_name: "Shop API".into(),
            base_var: "base_url_shop_api".into(),
            base_url: "http://staging.example.com".into(),
            requests: vec![
                req("r_login", HttpMethod::POST, "/auth/login"),
                req("r_vendor", HttpMethod::POST, "/vendors"),
                req("r_order", HttpMethod::POST, "/orders"),
            ],
        }]
    }

    fn step(id: &str, method: &str, path: &str) -> FlowRequest {
        FlowRequest {
            request_id: id.into(),
            method: method.into(),
            path: path.into(),
            purpose: String::new(),
        }
    }

    fn plan(server: ServerCheck, login: LoginCheck) -> RepoPlan {
        RepoPlan {
            set: BusinessFlowSet {
                project_id: "p1".into(),
                summary: "Purchasing app".into(),
                login: Some(FlowLogin {
                    request_id: "r_login".into(),
                    user_hint: "admin@example.com".into(),
                    evidence: String::new(),
                }),
                flows: vec![
                    BusinessFlow {
                        id: "bf_1".into(),
                        title: "Create a vendor".into(),
                        why: String::new(),
                        steps: vec![step("r_vendor", "POST", "/vendors")],
                    },
                    BusinessFlow {
                        id: "bf_2".into(),
                        title: "Create an order".into(),
                        why: String::new(),
                        steps: vec![step("r_order", "POST", "/orders")],
                    },
                ],
                ..Default::default()
            },
            precheck: Precheck {
                servers: vec![ServerRow {
                    folder_id: "f1".into(),
                    base_var: "base_url_shop_api".into(),
                    url: "http://localhost:8080".into(),
                    source: UrlSource::Repository,
                    check: server,
                }],
                login,
            },
        }
    }

    fn ok_plan() -> RepoPlan {
        plan(
            ServerCheck::Reachable(200),
            LoginCheck::SignedIn("json:$.token".into()),
        )
    }

    #[test]
    fn accept_plan_fills_user_only_when_empty() {
        let mut f = QuickForm::default();
        f.set_plan(ok_plan());
        f.accept_plan(&catalogs(), &HashMap::new(), &[], 1);
        assert_eq!(f.user, "admin@example.com");

        let mut f = QuickForm {
            user: "qa@example.com".into(),
            ..Default::default()
        };
        f.set_plan(ok_plan());
        f.accept_plan(&catalogs(), &HashMap::new(), &[], 1);
        assert_eq!(f.user, "qa@example.com");
    }

    #[test]
    fn accept_plan_returns_set_and_clears_plan() {
        let mut f = QuickForm {
            plan_error: Some("old".into()),
            ..Default::default()
        };
        f.set_plan(ok_plan());
        assert_eq!(f.plan_selected, [true, true]);
        assert!(f.plan_error.is_none());
        f.plan_selected[1] = false;
        let (set, applied) = f.accept_plan(&catalogs(), &HashMap::new(), &[], 1_700_000_000);
        assert_eq!(f.setup.flow_ids, ["bf_1"]);
        assert_eq!(set.flows.len(), 2);
        assert_eq!(set.updated_at, 1_700_000_000);
        assert_eq!(f.flows, set);
        assert!(f.plan.is_none());
        assert_eq!(f.setup.login_request_id.as_deref(), Some("r_login"));
        assert_eq!(applied.user_hint.as_deref(), Some("admin@example.com"));
        assert_eq!(f.plan_applied, Some(applied));
    }

    #[test]
    fn set_plan_keeps_previous_choice() {
        // Alur lama bf_1 tidak dicentang, bf_2 dicentang; bf_3 baru ditemukan.
        let mut f = QuickForm {
            flows: ok_plan().set,
            setup: QuickSetup {
                flow_ids: vec!["bf_2".into()],
                ..Default::default()
            },
            ..Default::default()
        };
        let mut p = ok_plan();
        p.set.flows.push(BusinessFlow {
            id: "bf_3".into(),
            title: "Pay an invoice".into(),
            why: String::new(),
            steps: vec![step("r_order", "POST", "/orders")],
        });
        f.set_plan(p);
        assert_eq!(f.plan_selected, [false, true, true]);

        // Tanpa pilihan sebelumnya: semua dicentang.
        let mut f = QuickForm::default();
        f.set_plan(ok_plan());
        assert_eq!(f.plan_selected, [true, true]);
    }

    #[test]
    fn accept_run_blocked_when_server_unreachable() {
        let mut f = QuickForm::default();
        f.set_plan(plan(
            ServerCheck::Unreachable("connection refused".into()),
            LoginCheck::SignedIn("no token".into()),
        ));
        assert!(f.run_blocker().is_some_and(|m| m.contains("server")));

        f.set_plan(plan(
            ServerCheck::Reachable(200),
            LoginCheck::Failed("HTTP 401".into()),
        ));
        assert!(f.run_blocker().is_some_and(|m| m.contains("sign-in")));

        f.set_plan(ok_plan());
        assert!(f.run_blocker().is_none());
        f.set_plan(plan(
            ServerCheck::NotChecked("production".into()),
            LoginCheck::NotChecked("no saved password".into()),
        ));
        assert!(f.run_blocker().is_none());
        assert!(QuickForm::default().run_blocker().is_none());
    }

    #[test]
    fn card_gate_uses_plan_taken_from_form() {
        // Kartu mengambil usulan dari form sebelum menggambar; gerbangnya
        // harus tetap melihat hasil pengecekan.
        let cases = [
            (
                plan(
                    ServerCheck::Unreachable("connection refused".into()),
                    LoginCheck::SignedIn("no token".into()),
                ),
                Some("server"),
            ),
            (
                plan(
                    ServerCheck::Reachable(200),
                    LoginCheck::Failed("HTTP 401".into()),
                ),
                Some("sign-in"),
            ),
            (ok_plan(), None),
            (
                plan(
                    ServerCheck::NotChecked("production".into()),
                    LoginCheck::NotChecked("no saved password".into()),
                ),
                None,
            ),
        ];
        for (p, want) in cases {
            let mut f = QuickForm::default();
            f.set_plan(p);
            let taken = f.plan.take().expect("plan");
            let got = plan_run_blocker(&taken);
            match want {
                Some(word) => assert!(got.is_some_and(|m| m.contains(word))),
                None => assert!(got.is_none()),
            }
        }
    }
}
