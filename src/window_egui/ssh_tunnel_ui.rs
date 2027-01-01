//! Antarmuka tunnel SSH di dalam proses (iPhone/iPad, ADR 0075): baris kunci privat di
//! form koneksi dan profil, serta dialog sidik jari server.

use eframe::egui;

use super::Tabular;
use crate::ssh_host_keys::{self, HostKeyPrompt};
use crate::window_egui::style::{self, ConfirmChoice, ConfirmSpec, ConfirmTone};

/// Batas ukuran berkas kunci; kunci RSA 16384 bit pun jauh di bawah ini.
const MAX_KEY_BYTES: u64 = 64 * 1024;

/// Tunnel berjalan di dalam aplikasi, jadi kunci diimpor ke keychain, bukan ditunjuk
/// dengan path. Ikut aktif di simulator perangkat.
pub(crate) fn in_process() -> bool {
    crate::platform_caps::MOBILE || super::phone_sim::size().is_some()
}

/// Teks yang aman ditampilkan untuk nilai kunci: path apa adanya, isi kunci tidak pernah.
pub(crate) fn key_label(key: &str) -> &str {
    if crate::ssh_tunnel::is_key_text(key) {
        "Private key saved"
    } else {
        key
    }
}

/// Isi kunci yang diterima, atau alasan penolakannya.
fn accept_key(text: &str) -> Result<String, &'static str> {
    let text = text.trim();
    if crate::ssh_tunnel::is_key_text(text) && !text.starts_with("-----BEGIN PUBLIC") {
        // Baris baru di akhir diperlukan sebagian pembaca PEM.
        Ok(format!("{text}\n"))
    } else if text.starts_with("ssh-")
        || text.starts_with("ecdsa-")
        || text.starts_with("-----BEGIN PUBLIC")
    {
        Err("This is the public key. Choose the private key, the file without .pub.")
    } else {
        Err("This is not an SSH private key.")
    }
}

fn read_key(path: &std::path::Path) -> Result<String, String> {
    let size = std::fs::metadata(path).map_err(|e| e.to_string())?.len();
    if size > MAX_KEY_BYTES {
        return Err("This file is too large to be an SSH private key.".to_string());
    }
    let text =
        std::fs::read_to_string(path).map_err(|_| "This is not an SSH private key.".to_string())?;
    // Picker iOS menaruh salinan di `tmp/`; kunci privat tidak boleh tertinggal di sana.
    #[cfg(target_os = "ios")]
    if let Err(e) = std::fs::remove_file(path) {
        log::warn!("[SSH] the temporary copy of the key was not removed: {e}");
    }
    accept_key(&text).map_err(str::to_string)
}

/// Baris kunci privat di grid form. Di desktop path berkas; di iPhone/iPad impor kunci dan
/// passphrase.
pub(crate) fn private_key_rows(
    ui: &mut egui::Ui,
    path_label: &str,
    key: &mut String,
    passphrase: &mut String,
    reveal_id: egui::Id,
) {
    if !in_process() {
        ui.label(path_label);
        ui.text_edit_singleline(key);
        ui.end_row();
        return;
    }
    let error_id = reveal_id.with("key_error");
    let mut result: Option<Result<String, String>> = None;
    ui.label("Private Key:");
    ui.vertical(|ui| {
        ui.label(if key.trim().is_empty() {
            "No key yet"
        } else {
            key_label(key)
        });
        ui.horizontal_wrapped(|ui| {
            if ui.add(style::btn_secondary("Choose File…")).clicked()
                && let Some(path) = crate::rfd::FileDialog::new()
                    .set_title("Choose an SSH private key")
                    .pick_file()
            {
                result = Some(read_key(&path));
            }
            if ui.add(style::btn_secondary("Paste")).clicked() {
                result = Some(match crate::editor::vim_input::read_clipboard() {
                    Some(text) => accept_key(&text).map_err(str::to_string),
                    None => Err("The clipboard has no text.".to_string()),
                });
            }
            if !key.is_empty() && ui.add(style::btn_secondary("Remove")).clicked() {
                key.clear();
                passphrase.clear();
            }
        });
        match result {
            Some(Ok(text)) => {
                *key = text;
                ui.data_mut(|d| d.remove::<String>(error_id));
            }
            Some(Err(e)) => {
                ui.data_mut(|d| d.insert_temp(error_id, e));
            }
            None => {}
        }
        if let Some(e) = ui.data(|d| d.get_temp::<String>(error_id)) {
            ui.colored_label(style::tone_color(ui.ctx(), style::Tone::Danger), e);
        }
    });
    ui.end_row();
    ui.label("Key Passphrase:");
    style::password_field_with_reveal(ui, passphrase, reveal_id);
    ui.end_row();
}

/// Label opsi `ssh_accept_unknown_host_keys`. Di dalam aplikasi opsi ini hanya melewati
/// pertanyaan pertama; kunci yang berubah tetap menghentikan koneksi.
pub(crate) fn accept_label() -> &'static str {
    if in_process() {
        "Trust new servers"
    } else {
        "Allow unknown host keys"
    }
}

/// Catatan di bawah opsi SSH.
pub(crate) fn hint(ui: &mut egui::Ui) {
    if !in_process() {
        ui.label(
            egui::RichText::new(
                "Requires local ssh binary. Password mode expects sshpass to be installed.",
            )
            .italics(),
        );
        return;
    }
    // Sel grid tidak membungkus teks sendiri; tanpa batas ini form melebar melewati layar.
    let width = ui.spacing().text_edit_width;
    ui.vertical(|ui| {
        ui.set_max_width(width);
        ui.add(
            egui::Label::new(
                egui::RichText::new(
                    "Keys and passwords are kept in the Keychain. Tabular asks before it connects to a new server.",
                )
                .size(style::tokens::TEXT_SMALL)
                .weak(),
            )
            .wrap(),
        );
    });
}

fn prompt_text(p: &HostKeyPrompt) -> (&'static str, String, &'static str, ConfirmTone) {
    let kind = ssh_host_keys::algorithm(&p.key);
    let fingerprint = ssh_host_keys::fingerprint(&p.key);
    match &p.previous {
        None => (
            "Trust this SSH server?",
            format!(
                "Tabular has not connected to {} before.\n\n{kind}\n{fingerprint}\n\nCompare this fingerprint with the one from whoever runs the server.",
                p.host
            ),
            "Trust and Connect",
            ConfirmTone::Neutral,
        ),
        Some(previous) => (
            "The SSH server's key has changed",
            format!(
                "{} now uses a different key. The server may have been reinstalled, or someone may be intercepting the connection.\n\nNew: {kind}\n{fingerprint}\n\nTrusted before: {}\n{}\n\nReplace it only if you know why it changed.",
                p.host,
                ssh_host_keys::algorithm(previous),
                ssh_host_keys::fingerprint(previous)
            ),
            "Replace Key",
            ConfirmTone::Destructive,
        ),
    }
}

impl Tabular {
    /// Tanyakan kunci host yang belum dipercaya, lalu sambung ulang bila disetujui.
    pub(crate) fn render_ssh_host_key_dialog(&mut self, ctx: &egui::Context) {
        if self.platform_ui.ssh_host_prompt.is_none() {
            self.platform_ui.ssh_host_prompt = ssh_host_keys::take_prompt();
        }
        let Some(prompt) = self.platform_ui.ssh_host_prompt.clone() else {
            return;
        };
        let (title, body, action_label, tone) = prompt_text(&prompt);
        let spec = ConfirmSpec {
            title,
            body: &body,
            action_label,
            tone,
            irreversible: false,
        };
        match style::confirm_dialog_with(ctx, "ssh_host_key", &spec) {
            ConfirmChoice::Pending => return,
            ConfirmChoice::Cancelled => {}
            ConfirmChoice::Confirmed => match ssh_host_keys::trust(&prompt.host, &prompt.key) {
                Ok(()) => self.reconnect_after_trust(&prompt),
                // Kunci tidak tersimpan: jangan berpura-pura sudah dipercaya.
                Err(e) => self.toasts.error(e),
            },
        }
        self.platform_ui.ssh_host_prompt = None;
    }

    fn reconnect_after_trust(&mut self, prompt: &HostKeyPrompt) {
        let saved = prompt
            .connection_id
            .filter(|id| self.connections.iter().any(|c| c.id == Some(*id)));
        let Some(id) = saved else {
            // Koneksi belum disimpan (Test Connection): pengguna mengulang tesnya.
            self.toasts
                .success(format!("{} is trusted now. Connect again.", prompt.host));
            return;
        };
        self.connection_errors.remove(&id);
        self.auto_sync_disabled.remove(&id);
        crate::gui_glue::connection::ensure_background_pool_creation(self, id);
        self.toasts
            .success(format!("{} is trusted now. Connecting…", prompt.host));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_private_keys_are_accepted() {
        let key = "-----BEGIN OPENSSH PRIVATE KEY-----\nabc\n-----END OPENSSH PRIVATE KEY-----";
        assert_eq!(accept_key(&format!("  {key}\n\n")), Ok(format!("{key}\n")));
        for public in ["ssh-ed25519 AAAA me", "-----BEGIN PUBLIC KEY-----\nx"] {
            assert!(accept_key(public).unwrap_err().contains("public key"));
        }
        assert!(accept_key("hello").is_err());
    }

    #[test]
    fn key_text_is_never_shown() {
        assert_eq!(key_label("/keys/id_ed25519"), "/keys/id_ed25519");
        assert!(!key_label("-----BEGIN OPENSSH PRIVATE KEY-----\nabc").contains("abc"));
    }

    #[test]
    fn a_changed_key_is_shown_as_a_danger_with_both_fingerprints() {
        let mut p = HostKeyPrompt {
            connection_id: None,
            host: "bastion:22".into(),
            key: "ssh-ed25519 AAAA".into(),
            previous: None,
        };
        let (_, body, _, tone) = prompt_text(&p);
        assert!(tone == ConfirmTone::Neutral);
        assert!(body.contains("bastion:22") && body.contains(&ssh_host_keys::fingerprint(&p.key)));
        p.previous = Some("ssh-rsa BBBB".into());
        let (_, body, _, tone) = prompt_text(&p);
        assert!(tone == ConfirmTone::Destructive);
        assert!(body.contains(&ssh_host_keys::fingerprint("ssh-rsa BBBB")));
    }
}
