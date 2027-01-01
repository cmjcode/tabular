//! Dialog masuk (askpass) untuk fetch/pull/push/clone yang dimulai pengguna,
//! dan baris progres operasi jaringan.
//!
//! Render hanya membaca state dan mengirim jawaban lewat
//! [`git_jobs::answer_ask`]; tidak ada I/O di sini. Isi kolom tidak pernah
//! di-log dan ditimpa nol setelah dikirim.

use crate::window_egui::style::WindowFit as _;
use eframe::egui;
use egui_icons::icons as i;

use super::git_jobs::{self, PendingAsk};
use super::style::{self, tokens};
use crate::git::askpass::{AskRequest, PromptKind};
use crate::git::progress::Progress;
use crate::window_egui::Tabular;

/// Host dari URL di dalam prompt git (`Password for 'https://u@host': `).
pub(crate) fn prompt_host(prompt: &str) -> Option<String> {
    let start = prompt.find("://")? + 3;
    let rest = &prompt[start..];
    let end = rest
        .find(|c: char| c == '/' || c == '\'' || c == '"' || c.is_whitespace())
        .unwrap_or(rest.len());
    let authority = &rest[..end];
    let host = authority.rsplit('@').next().unwrap_or(authority);
    (!host.is_empty()).then(|| host.to_string())
}

/// Judul dialog per jenis prompt.
pub(crate) fn dialog_title(req: &AskRequest) -> String {
    match req.kind {
        PromptKind::HostKey => "Trust this host?".to_string(),
        PromptKind::Passphrase => "Unlock SSH key".to_string(),
        _ => match prompt_host(&req.prompt) {
            Some(host) => format!("Sign in to {host}"),
            None => "Git needs your input".to_string(),
        },
    }
}

/// Pertanyaan yang ditampilkan: clone dulu, lalu repository (urut kunci).
fn current_key(t: &Tabular) -> Option<Option<String>> {
    if t.git.clone_ask.is_some() {
        return Some(None);
    }
    let mut keys: Vec<&String> = t
        .git
        .repo_ui
        .iter()
        .filter(|(_, u)| u.ask.is_some())
        .map(|(k, _)| k)
        .collect();
    keys.sort();
    keys.first().map(|k| Some((*k).clone()))
}

fn pending_mut<'a>(t: &'a mut Tabular, key: &Option<String>) -> Option<&'a mut PendingAsk> {
    match key {
        None => t.git.clone_ask.as_mut(),
        Some(k) => t.git.repo_ui.get_mut(k).and_then(|u| u.ask.as_mut()),
    }
}

enum Choice {
    Submit,
    Trust,
    Cancel,
}

/// Render dialog pertanyaan askpass yang menunggu (bila ada). Dipanggil
/// sekali per frame dari `git_sidebar::render_dialogs`.
pub(crate) fn render(t: &mut Tabular, ctx: &egui::Context) {
    let Some(key) = current_key(t) else {
        return;
    };
    let repo_name = key
        .as_ref()
        .and_then(|k| t.git.entry(k).map(|e| e.name.clone()));
    let Some(ask) = pending_mut(t, &key) else {
        return;
    };
    let title = dialog_title(&ask.req);
    let kind = ask.req.kind;
    let prompt = ask.req.prompt.trim().to_string();
    // Id kolom tetap per pertanyaan supaya state TextEdit (termasuk riwayat
    // undo yang menyimpan salinan teks) bisa dihapus setelah dijawab.
    let field_id = egui::Id::new(("git_askpass_input", ask.req.id.clone(), key.clone()));
    let mut choice: Option<Choice> = None;
    let mut close = false;
    style::render_modal_backdrop(ctx, "git_askpass", true);
    egui::Window::new("git_askpass_dialog")
        .id(egui::Id::new(("git_askpass", ask.req.id.clone(), key.clone())))
        .title_bar(false)
        .frame(style::modal_window_frame(ctx))
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .default_width(420.0)
        .show_fit(ctx, |ui| {
            style::render_modal_header(ui, title.as_str(), &mut close);
            ui.add_space(tokens::SPACE_MD);
            let muted = style::theme_muted_text(ui.ctx());
            if let Some(name) = &repo_name {
                ui.label(
                    egui::RichText::new(format!("Repository: {name}"))
                        .size(tokens::TEXT_SMALL)
                        .color(muted),
                );
            }
            if kind == PromptKind::HostKey {
                ui.label(
                    egui::RichText::new(&prompt)
                        .family(egui::FontFamily::Monospace)
                        .size(tokens::TEXT_SMALL),
                );
                ui.add_space(tokens::SPACE_SM);
                ui.label(
                    egui::RichText::new(
                        "Check the fingerprint with the server's owner before you trust it.",
                    )
                    .size(tokens::TEXT_SMALL)
                    .color(muted),
                );
            } else {
                ui.label(
                    egui::RichText::new(&prompt)
                        .size(tokens::TEXT_SMALL)
                        .color(muted),
                );
                ui.add_space(tokens::SPACE_XS);
                let field = egui::TextEdit::singleline(&mut ask.input)
                    .id(field_id)
                    .password(kind != PromptKind::Username)
                    .desired_width(f32::INFINITY);
                let resp = ui.add(field);
                if !resp.has_focus() && !resp.lost_focus() {
                    resp.request_focus();
                }
                if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    choice = Some(Choice::Submit);
                }
            }
            ui.add_space(tokens::SPACE_MD);
            ui.label(
                egui::RichText::new(
                    "Tabular passes this to git only and does not save it. Your git credential helper may remember it.",
                )
                .size(tokens::TEXT_CAPTION)
                .color(muted),
            );
            ui.add_space(tokens::SPACE_MD);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let primary = if kind == PromptKind::HostKey {
                    "Trust and connect"
                } else {
                    "Continue"
                };
                if ui.add(style::btn_primary_ctx(ui.ctx(), primary)).clicked() {
                    choice = Some(if kind == PromptKind::HostKey {
                        Choice::Trust
                    } else {
                        Choice::Submit
                    });
                }
                if ui.button("Cancel").clicked() {
                    choice = Some(Choice::Cancel);
                }
            });
        });
    if close {
        choice = Some(Choice::Cancel);
    }
    if choice.is_none() {
        return;
    }
    // Buang state TextEdit (undo menyimpan salinan isi kolom) di memori egui.
    ctx.data_mut(|d| d.remove::<egui::text_edit::TextEditState>(field_id));
    let value = match choice {
        None => return,
        Some(Choice::Cancel) => None,
        Some(Choice::Trust) => Some("yes".to_string()),
        Some(Choice::Submit) => pending_mut(t, &key).map(|a| std::mem::take(&mut a.input)),
    };
    git_jobs::answer_ask(t, key.as_deref(), value);
}

/// Baris progres operasi jaringan. `true` bila Cancel diklik.
pub(crate) fn progress_row(ui: &mut egui::Ui, label: &str, progress: Option<&Progress>) -> bool {
    let mut cancel = false;
    ui.horizontal(|ui| {
        match progress.and_then(|p| p.percent) {
            Some(pct) => {
                ui.add(
                    egui::ProgressBar::new(f32::from(pct) / 100.0)
                        .desired_width(90.0)
                        .show_percentage(),
                );
            }
            None => {
                ui.spinner();
            }
        }
        let text = match progress {
            Some(p) => p.phase.clone(),
            None => format!("{label}…"),
        };
        ui.add(egui::Label::new(egui::RichText::new(text).size(tokens::TEXT_CAPTION)).truncate());
        if ui
            .small_button(i::ICON_CLOSE.codepoint)
            .on_hover_text("Cancel")
            .clicked()
        {
            cancel = true;
        }
    });
    cancel
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(prompt: &str) -> AskRequest {
        AskRequest {
            id: "1".into(),
            prompt: prompt.into(),
            kind: crate::git::askpass::classify(prompt),
        }
    }

    #[test]
    fn titles_per_prompt() {
        assert_eq!(
            dialog_title(&req("Password for 'https://me@github.com': ")),
            "Sign in to github.com"
        );
        assert_eq!(
            dialog_title(&req("Username for 'https://gitlab.example.com:8443': ")),
            "Sign in to gitlab.example.com:8443"
        );
        assert_eq!(
            dialog_title(&req(
                "Enter passphrase for key '/Users/x/.ssh/id_ed25519': "
            )),
            "Unlock SSH key"
        );
        assert_eq!(
            dialog_title(&req(
                "Are you sure you want to continue connecting (yes/no/[fingerprint])? "
            )),
            "Trust this host?"
        );
        assert_eq!(dialog_title(&req("PIN: ")), "Git needs your input");
    }
}
