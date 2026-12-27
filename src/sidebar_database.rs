use std::sync::Arc;

use eframe::egui;
use log::{debug, error, info, warn};
use sqlx::{Row, SqlitePool};

use crate::{connection, directory, models, modules, sidebar_history, window_egui};

// Helper function to determine the sort order of database types
/// Penanda password pada URL koneksi yang ditampilkan di form.
const URL_PASSWORD_MASK: &str = "****";

/// Terapkan URL koneksi yang di-paste ke form. Password penanda (`****`) atau
/// kosong tidak menimpa password yang sudah ada, dan SSL hanya dinyalakan.
fn apply_parsed_dsn(
    connection: &mut models::structs::ConnectionConfig,
    parsed: crate::deeplink::ParsedDsn,
) {
    let is_sqlite = parsed.db_type == models::enums::DatabaseType::SQLite;
    connection.connection_type = parsed.db_type;
    if is_sqlite {
        // Form SQLite menyimpan path file di host dan database sekaligus.
        connection.host = parsed.database.clone();
    } else {
        connection.host = parsed.host;
    }
    connection.port = parsed.port;
    connection.username = parsed.username;
    if !parsed.password.is_empty() && parsed.password != URL_PASSWORD_MASK {
        connection.password = parsed.password;
    }
    connection.database = parsed.database;
    if parsed.ssl {
        connection.ssl_enabled = true;
    }
}

fn database_type_order(db_type: &models::enums::DatabaseType) -> u8 {
    match db_type {
        models::enums::DatabaseType::MySQL => 0,
        models::enums::DatabaseType::PostgreSQL => 1,
        models::enums::DatabaseType::SQLite => 2,
        models::enums::DatabaseType::Redis => 3,
        models::enums::DatabaseType::MsSQL => 4,
        models::enums::DatabaseType::MongoDB => 5,
        models::enums::DatabaseType::ApiHttp => 6,
        models::enums::DatabaseType::Plugin(_) => 7,
    }
}

// Helper function to sort connections in a folder by database type, then by name
fn sort_connections_in_folder(
    folder: &mut models::structs::TreeNode,
    connections: &[models::structs::ConnectionConfig],
) {
    folder.children.sort_by(|a, b| {
        // Get connection info for both nodes
        let conn_a = a
            .connection_id
            .and_then(|id| connections.iter().find(|c| c.id == Some(id)));
        let conn_b = b
            .connection_id
            .and_then(|id| connections.iter().find(|c| c.id == Some(id)));

        match (conn_a, conn_b) {
            (Some(ca), Some(cb)) => {
                // Compare by database type first, then by name
                match database_type_order(&ca.connection_type)
                    .cmp(&database_type_order(&cb.connection_type))
                {
                    std::cmp::Ordering::Equal => ca.name.cmp(&cb.name),
                    other => other,
                }
            }
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => a.name.cmp(&b.name),
        }
    });
}

/// Lebar tetap dialog Add/Edit Connection (isi window, tanpa margin frame).
const CONNECTION_DIALOG_WIDTH: f32 = 460.0;

/// Kunci status tampil/sembunyi password di dialog koneksi (per mode dialog).
pub(crate) fn connection_password_reveal_id(is_edit_mode: bool, ssh: bool) -> egui::Id {
    egui::Id::new(("connection_dialog_password_reveal", is_edit_mode, ssh))
}

pub(crate) fn render_connection_dialog(
    tabular: &mut window_egui::Tabular,
    ctx: &egui::Context,
    is_edit_mode: bool,
) {
    let should_show = if is_edit_mode {
        tabular.show_edit_connection
    } else {
        tabular.show_add_connection
    };

    if !should_show {
        // Dialog tertutup: password kembali tersembunyi saat dibuka berikutnya.
        for ssh in [false, true] {
            crate::window_egui::style::reset_password_reveal(
                ctx,
                connection_password_reveal_id(is_edit_mode, ssh),
            );
        }
        return;
    }

    let mut open = true;
    // Mode "Git Folder": setup otomatis dimulai dan dialog ditutup.
    let mut git_setup_started = false;
    let title = if is_edit_mode {
        "Edit Connection"
    } else {
        "Add New Connection"
    };

    // Clone the connection data to work with
    let mut connection_data = if is_edit_mode {
        tabular.edit_connection.clone()
    } else {
        tabular.new_connection.clone()
    };

    // Consume any picked SQLite file path
    if let Some(temp_path) = tabular.temp_sqlite_path.take() {
        if !temp_path.is_empty() {
            connection_data.database = temp_path.clone();
            connection_data.host = temp_path.clone();
            if connection_data.name.trim().is_empty() {
                if let Some(file_stem) = std::path::Path::new(&temp_path)
                    .file_stem()
                    .and_then(|s| s.to_str())
                {
                    connection_data.name = file_stem.to_string();
                }
            }
        }
    }

    // Profil untuk pemilih SSH/kredensial (dimuat di latar bila belum).
    crate::window_egui::profiles_ui::ensure_loaded(tabular);
    let ssh_profiles = tabular.profiles.ssh.clone();
    let credential_profiles = tabular.profiles.credentials.clone();

    crate::window_egui::style::render_modal_backdrop(ctx, "modal_backdrop_connection", should_show);

    egui::Window::new(title)
        .title_bar(false)
        .frame(crate::window_egui::style::modal_window_frame(ctx))
        .resizable(false)
        // Lebar dikunci: header dan baris tombol memakai layout right-to-left
        // yang melebar ke seluruh area tersedia, sehingga tanpa batas atas
        // window ikut melar selebar layar.
        .default_width(CONNECTION_DIALOG_WIDTH)
        .min_width(CONNECTION_DIALOG_WIDTH)
        .max_width(CONNECTION_DIALOG_WIDTH)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .collapsible(false)
        .show(ctx, |ui| {
            ui.set_width(CONNECTION_DIALOG_WIDTH);
            let mut close_dialog = false;
            crate::window_egui::style::render_modal_header(ui, title, &mut close_dialog);
            if close_dialog {
                open = false;
            }

            if !is_edit_mode {
                // Pilihan sumber: isi koneksi manual, atau bentuk semuanya
                // dari folder git (koneksi, API, diagram) di sebuah project.
                ui.horizontal(|ui| {
                    let git = &mut tabular.repo_setup.git_form.active;
                    if ui.selectable_label(!*git, "Database").clicked() {
                        *git = false;
                    }
                    if ui
                        .selectable_label(
                            *git,
                            format!("{} Git Folder", egui_icons::icons::ICON_FOLDER_OPEN.codepoint),
                        )
                        .on_hover_text(
                            "Create the connections, API folders and diagram of a repository from its .env, docker-compose and config files",
                        )
                        .clicked()
                    {
                        *git = true;
                    }
                });
                ui.add_space(4.0);
                if tabular.repo_setup.git_form.active {
                    git_setup_started =
                        crate::window_egui::repo_setup_jobs::render_git_folder_form(tabular, ui);
                    return;
                }
            }

            ui.vertical(|ui| {
                crate::window_egui::style::modal_card_frame(ui.ctx()).show(ui, |ui| {
                    egui::Grid::new("connection_form")
                        .num_columns(2)
                        .spacing([10.0, 8.0])
                        .show(ui, |ui| {
                            ui.label("Connection Type:");
                        egui::ComboBox::from_label("")
                            .selected_text(match &connection_data.connection_type {
                                models::enums::DatabaseType::ApiHttp => "API - HTTP".to_string(),
                                models::enums::DatabaseType::Plugin(_) => format!(
                                    "{} {}",
                                                egui_icons::icons::ICON_EXTENSION.codepoint,
                                    connection_data.connection_type.display_name()
                                ),
                                other => other.display_name(),
                            })
                            .show_ui(ui, |ui| {
                                ui.selectable_value(
                                    &mut connection_data.connection_type,
                                    models::enums::DatabaseType::MySQL,
                                    "MySQL",
                                );
                                ui.selectable_value(
                                    &mut connection_data.connection_type,
                                    models::enums::DatabaseType::PostgreSQL,
                                    "PostgreSQL",
                                );
                                ui.selectable_value(
                                    &mut connection_data.connection_type,
                                    models::enums::DatabaseType::SQLite,
                                    "SQLite",
                                );
                                ui.selectable_value(
                                    &mut connection_data.connection_type,
                                    models::enums::DatabaseType::Redis,
                                    "Redis",
                                );
                                ui.selectable_value(
                                    &mut connection_data.connection_type,
                                    models::enums::DatabaseType::MsSQL,
                                    "MsSQL",
                                );
                                ui.selectable_value(
                                    &mut connection_data.connection_type,
                                    models::enums::DatabaseType::MongoDB,
                                    "MongoDB",
                                );
                                ui.selectable_value(
                                    &mut connection_data.connection_type,
                                    models::enums::DatabaseType::ApiHttp,
                                    "🌐 API - HTTP",
                                );
                                crate::window_egui::plugin_connection_form::render_engine_choices(
                                    ui,
                                    &mut connection_data,
                                );
                            });
                        ui.end_row();


                        ui.label("Connection Name:");
                        ui.text_edit_singleline(&mut connection_data.name);
                        ui.end_row();

                        if connection_data.connection_type == models::enums::DatabaseType::SQLite {
                            connection_data.ssh_enabled = false;
                        }

                        match connection_data.connection_type {
                            models::enums::DatabaseType::SQLite => {
                                ui.label("Database File:");
                                ui.horizontal(|ui| {
                                    let resp = ui.text_edit_singleline(&mut connection_data.database);
                                    if resp.changed() {
                                        connection_data.host = connection_data.database.clone();
                                    }
                                    if ui.button("📂").on_hover_text("Browse SQLite database file").clicked()
                                        && let Some(sender) = &tabular.background_sender
                                    {
                                        let _ = sender
                                            .send(models::enums::BackgroundTask::PickSqlitePath);
                                    }
                                });
                                ui.end_row();
                            }
                            models::enums::DatabaseType::ApiHttp => {
                                // API-HTTP: only Connection Name + Folder needed
                            }
                            models::enums::DatabaseType::Plugin(ref engine_id) => {
                                let engine_id = engine_id.clone();
                                crate::window_egui::plugin_connection_form::render_plugin_fields(
                                    ui,
                                    &mut connection_data,
                                    &engine_id,
                                );
                            }
                            _ => {
                                ui.label("Host:");
                                ui.text_edit_singleline(&mut connection_data.host);
                                ui.end_row();

                                ui.label("Port:");
                                ui.text_edit_singleline(&mut connection_data.port);
                                ui.end_row();

                                let cred_linked = crate::window_egui::profiles_ui::credential_picker(
                                    ui,
                                    &mut connection_data,
                                    &credential_profiles,
                                );
                                ui.label("Username:");
                                ui.add_enabled(
                                    !cred_linked,
                                    egui::TextEdit::singleline(&mut connection_data.username),
                                );
                                ui.end_row();

                                ui.label("Password:");
                                if cred_linked {
                                    ui.add_enabled(
                                        false,
                                        egui::Label::new("From the credential profile"),
                                    );
                                } else {
                                    crate::window_egui::style::password_field_with_reveal(
                                        ui,
                                        &mut connection_data.password,
                                        connection_password_reveal_id(is_edit_mode, false),
                                    );
                                }
                                ui.end_row();

                                ui.label("Database:");
                                ui.text_edit_singleline(&mut connection_data.database);
                                ui.end_row();
                            }
                        }

                        // Folder field: standard organization folder in sidebar
                        ui.label("Folder (Optional):");
                        let mut folder_text = connection_data
                            .folder
                            .as_ref()
                            .unwrap_or(&String::new())
                            .clone();
                        ui.text_edit_singleline(&mut folder_text);
                        connection_data.folder = if folder_text.trim().is_empty() {
                            None
                        } else {
                            Some(folder_text.trim().to_string())
                        };
                        ui.end_row();

                        // Build and edit Connection URL inline (not shown for API-HTTP
                        // and plugin engines, whose URL format is engine-specific)
                        if connection_data.connection_type != models::enums::DatabaseType::ApiHttp
                            && connection_data.connection_type.plugin_id().is_none()
                        {
                        let full_url = {
                            let host = connection_data.host.trim();
                            let port = connection_data.port.trim();
                            let user = connection_data.username.trim();
                            // Password tidak pernah ditampilkan di URL; diganti penanda.
                            let pass = if connection_data.password.is_empty() {
                                String::new()
                            } else {
                                URL_PASSWORD_MASK.to_string()
                            };
                            let db = connection_data.database.trim();

                            match connection_data.connection_type {
                                models::enums::DatabaseType::MySQL => {
                                    let enc_user = modules::url_encode(user);
                                    let enc_pass = modules::url_encode(&pass);
                                    let path = if db.is_empty() {
                                        String::new()
                                    } else {
                                        format!("/{}", db)
                                    };
                                    let auth = if user.is_empty() {
                                        String::new()
                                    } else if pass.is_empty() {
                                        format!("{}@", enc_user)
                                    } else {
                                        format!("{}:{}@", enc_user, enc_pass)
                                    };
                                    format!("mysql://{}{}:{}{}", auth, host, port, path)
                                }
                                models::enums::DatabaseType::MongoDB => {
                                    let enc_user = modules::url_encode(user);
                                    let enc_pass = modules::url_encode(&pass);
                                    let auth = if user.is_empty() {
                                        String::new()
                                    } else if pass.is_empty() {
                                        format!("{}@", enc_user)
                                    } else {
                                        format!("{}:{}@", enc_user, enc_pass)
                                    };
                                    let path = if db.is_empty() {
                                        String::new()
                                    } else {
                                        format!("/{}", db)
                                    };
                                    format!("mongodb://{}{}:{}{}", auth, host, port, path)
                                }
                                models::enums::DatabaseType::PostgreSQL => {
                                    let path = if db.is_empty() {
                                        String::new()
                                    } else {
                                        format!("/{}", db)
                                    };
                                    let auth = if user.is_empty() {
                                        String::new()
                                    } else if pass.is_empty() {
                                        format!("{}@", user)
                                    } else {
                                        format!("{}:{}@", user, pass)
                                    };
                                    format!("postgresql://{}{}:{}{}", auth, host, port, path)
                                }
                                models::enums::DatabaseType::SQLite => {
                                    let file_path = if !db.is_empty() {
                                        db
                                    } else if !host.is_empty() && host != "localhost" {
                                        host
                                    } else {
                                        ""
                                    };
                                    if file_path.is_empty() {
                                        "sqlite:".to_string()
                                    } else if file_path.starts_with("sqlite:") {
                                        file_path.to_string()
                                    } else {
                                        format!("sqlite:{}", file_path)
                                    }
                                }
                                models::enums::DatabaseType::Redis => {
                                    if pass.is_empty() && user.is_empty() {
                                        format!("redis://{}:{}", host, port)
                                    } else if pass.is_empty() {
                                        format!("redis://{}@{}:{}", user, host, port)
                                    } else {
                                        format!("redis://{}:{}@{}:{}", user, pass, host, port)
                                    }
                                }
                                models::enums::DatabaseType::MsSQL => {
                                    let path = if db.is_empty() {
                                        String::new()
                                    } else {
                                        format!("/{}", db)
                                    };
                                    let auth = if user.is_empty() {
                                        String::new()
                                    } else if pass.is_empty() {
                                        format!("{}@", user)
                                    } else {
                                        format!("{}:{}@", user, pass)
                                    };
                                    format!("mssql://{}{}:{}{}", auth, host, port, path)
                                }
                                models::enums::DatabaseType::ApiHttp
                                | models::enums::DatabaseType::Plugin(_) => String::new(),
                            }
                        };

                        ui.label("Connection URL:");
                        let draft_id = egui::Id::new("connection_url_draft");
                        let mut url_text = ui
                            .ctx()
                            .data(|d| d.get_temp::<String>(draft_id))
                            .unwrap_or_else(|| full_url.clone());
                        let resp = ui.add(
                            egui::TextEdit::singleline(&mut url_text)
                                .hint_text("Paste postgres://, mysql://, jdbc:..., mongodb+srv://"),
                        )
                        .on_hover_text(
                            "Paste a connection URL to fill the fields above. The password is shown as ****.",
                        );
                        if resp.changed() {
                            ui.ctx().data_mut(|d| d.insert_temp(draft_id, url_text.clone()));
                            if let Ok(parsed) = crate::deeplink::parse_dsn(&url_text) {
                                apply_parsed_dsn(&mut connection_data, parsed);
                            }
                        }
                        if resp.lost_focus() {
                            ui.ctx().data_mut(|d| d.remove::<String>(draft_id));
                        }
                        ui.end_row();
                        } // end if != ApiHttp (Connection URL section)

                        let plugin_caps = connection_data
                            .connection_type
                            .plugin_id()
                            .map(crate::driver_api::query::capabilities);
                        let ssh_supported = connection_data.connection_type
                            != models::enums::DatabaseType::SQLite
                            && connection_data.connection_type
                                != models::enums::DatabaseType::ApiHttp
                            && plugin_caps.as_ref().is_none_or(|c| c.ssh_tunnel);

                        // SSH Tunnel section: not applicable for API-HTTP connections
                        if connection_data.connection_type != models::enums::DatabaseType::ApiHttp {
                        ui.label("SSH Tunnel:");
                        let mut ssh_checkbox_value = connection_data.ssh_enabled;
                        let ssh_checkbox = ui.add_enabled(
                            ssh_supported,
                            egui::Checkbox::new(&mut ssh_checkbox_value, "Enable SSH tunnel"),
                        );
                        if ssh_checkbox.changed() {
                            connection_data.ssh_enabled = ssh_checkbox_value;
                            if !ssh_checkbox_value {
                                // Tunnel dimatikan: tautan profil SSH ikut lepas.
                                connection_data.ssh_profile_id = None;
                            }
                        }
                        if !ssh_supported {
                            if connection_data.ssh_enabled {
                                connection_data.ssh_enabled = false;
                            }
                            ui.add_enabled(false, egui::Label::new("Not available for SQLite"));
                        }
                        ui.end_row();

                        if connection_data.ssh_enabled {
                            let ssh_linked = crate::window_egui::profiles_ui::ssh_picker(
                                ui,
                                &mut connection_data,
                                &ssh_profiles,
                            );
                            if ssh_linked {
                                crate::window_egui::profiles_ui::ssh_readonly_rows(
                                    ui,
                                    &connection_data,
                                );
                            } else {
                            ui.label("SSH Host:");
                            ui.text_edit_singleline(&mut connection_data.ssh_host);
                            ui.end_row();

                            ui.label("SSH Port:");
                            ui.text_edit_singleline(&mut connection_data.ssh_port);
                            ui.end_row();

                            ui.label("SSH Username:");
                            ui.text_edit_singleline(&mut connection_data.ssh_username);
                            ui.end_row();

                            ui.label("SSH Auth Method:");
                            egui::ComboBox::from_id_salt("ssh_auth_method_combo")
                                .selected_text(match connection_data.ssh_auth_method {
                                    models::enums::SshAuthMethod::Key => "Private key",
                                    models::enums::SshAuthMethod::Password => "Password",
                                })
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(
                                        &mut connection_data.ssh_auth_method,
                                        models::enums::SshAuthMethod::Key,
                                        "Private key",
                                    );
                                    ui.selectable_value(
                                        &mut connection_data.ssh_auth_method,
                                        models::enums::SshAuthMethod::Password,
                                        "Password",
                                    );
                                });
                            ui.end_row();

                            match connection_data.ssh_auth_method {
                                models::enums::SshAuthMethod::Key => {
                                    ui.label("SSH Key Path:");
                                    ui.text_edit_singleline(&mut connection_data.ssh_private_key);
                                    ui.end_row();
                                }
                                models::enums::SshAuthMethod::Password => {
                                    ui.label("SSH Password:");
                                    crate::window_egui::style::password_field_with_reveal(
                                        ui,
                                        &mut connection_data.ssh_password,
                                        connection_password_reveal_id(is_edit_mode, true),
                                    );
                                    ui.end_row();
                                }
                            }

                            ui.label("SSH Jump Host:");
                            ui.add(
                                egui::TextEdit::singleline(&mut connection_data.ssh_jump_host)
                                    .hint_text("bastion.corp.com:22 (optional multi-hop)"),
                            );
                            ui.end_row();

                            ui.label("SSH Options:");
                            ui.checkbox(
                                &mut connection_data.ssh_accept_unknown_host_keys,
                                "Allow unknown host keys",
                            );
                            ui.end_row();

                            ui.label("");
                            ui.label(
                                egui::RichText::new(
                                    "Requires local ssh binary. Password mode expects sshpass to be installed.",
                                )
                                .italics(),
                            );
                            ui.end_row();
                            } // end else (SSH fields without a profile)
                        }
                        } // end if != ApiHttp (SSH section)

                        // SSL / TLS Enterprise & mTLS section
                        let ssl_supported = matches!(
                            connection_data.connection_type,
                            models::enums::DatabaseType::MySQL | models::enums::DatabaseType::PostgreSQL
                        ) || plugin_caps.as_ref().is_some_and(|c| c.tls);
                        if ssl_supported {
                            ui.label("SSL / TLS:");
                            ui.checkbox(&mut connection_data.ssl_enabled, "Enable SSL / TLS & mTLS");
                            ui.end_row();

                            if connection_data.ssl_enabled {
                                ui.label("CA Certificate:");
                                ui.add(
                                    egui::TextEdit::singleline(&mut connection_data.ssl_ca_cert)
                                        .hint_text("Path to ca.pem or ca.crt"),
                                );
                                ui.end_row();

                                ui.label("Client Certificate:");
                                ui.add(
                                    egui::TextEdit::singleline(&mut connection_data.ssl_client_cert)
                                        .hint_text("Path to client-cert.pem (for mTLS)"),
                                );
                                ui.end_row();

                                ui.label("Client Private Key:");
                                ui.add(
                                    egui::TextEdit::singleline(&mut connection_data.ssl_client_key)
                                        .hint_text("Path to client-key.pem"),
                                );
                                ui.end_row();

                                ui.label("Verify Server:");
                                ui.checkbox(
                                    &mut connection_data.ssl_verify_server,
                                    "Verify Server Certificate (CA/Hostname)",
                                );
                                ui.end_row();
                            }
                        }

                        if connection_data.connection_type == models::enums::DatabaseType::MsSQL {
                            mssql_options_ui(ui, &mut connection_data);
                        }
                    });
                });

                ui.add_space(8.0);

                ui.horizontal(|ui| {
                    let save_button_text = if is_edit_mode { "Update" } else { "Save" };
                    if ui.button(save_button_text).clicked() && !connection_data.name.is_empty() {
                        if connection_data.connection_type == models::enums::DatabaseType::SQLite {
                            if !connection_data.database.is_empty() {
                                connection_data.host = connection_data.database.clone();
                            } else if !connection_data.host.is_empty() && connection_data.host != "localhost" {
                                connection_data.database = connection_data.host.clone();
                            }
                        }

                        if is_edit_mode {
                            // Update existing connection
                            if let Some(id) = connection_data.id {
                                // Gagal simpan: dialog tetap terbuka dan error sudah
                                // ditampilkan oleh fungsi update. Tidak ada fallback ke
                                // memori, karena perubahan itu akan hilang saat restart.
                                if crate::gui_glue::connection::update_connection_in_database(
                                    tabular,
                                    &connection_data,
                                ) {
                                    let _ = id;
                                    load_connections(tabular);
                                    update_connection_in_tree(tabular, &connection_data);
                                    tabular.engram_connection("Edited", &connection_data);
                                    tabular.show_edit_connection = false;
                                }
                            } else {
                                log::error!("[CONN] connection has no ID, cannot update");
                                tabular
                                    .toasts
                                    .error("Could not update connection: it has no saved ID.");
                            }
                        } else {
                            // Add new connection
                            let connection_to_add = connection_data.clone();
                            let is_api_http = connection_to_add.connection_type
                                == models::enums::DatabaseType::ApiHttp;

                            // Gagal simpan: error sudah tampil sebagai toast. Dialog tetap
                            // terbuka agar isian tidak hilang; tidak ada koneksi "sementara"
                            // di memori yang lenyap saat restart.
                            if let Some(id) = save_connection_to_database_id(tabular, &connection_to_add) {
                                // load_connections memanggil refresh_connections_tree, jadi
                                // add_connection_to_tree tidak perlu (akan menggandakan node).
                                load_connections(tabular);
                                tabular.engram_connection("Added", &connection_to_add);
                                let new_conn_id = Some(id);
                                let new_conn_name = tabular
                                    .connections
                                    .iter()
                                    .find(|c| c.id == new_conn_id)
                                    .map(|c| c.name.clone())
                                    .unwrap_or_else(|| connection_to_add.name.clone());

                                tabular.new_connection = models::structs::ConnectionConfig::default();
                                tabular.test_connection_status = None;
                                tabular.test_connection_in_progress = false;
                                tabular.show_add_connection = false;

                                // Sinkron cache skema di latar agar autocomplete langsung jalan
                                // (dilewati untuk koneksi API-HTTP).
                                debug!(
                                    "[AUTO-SYNC] Add Connection done: new_conn_id={:?} is_api_http={}",
                                    new_conn_id, is_api_http
                                );
                                tabular.maybe_auto_sync_connection(id);

                                // Koneksi API-HTTP langsung membuka tab HTTP client.
                                if is_api_http {
                                    tabular.selected_menu = "APIs".to_string();
                                    crate::editor::create_new_tab_with_connection(
                                        tabular,
                                        new_conn_name,
                                        String::new(),
                                        new_conn_id,
                                    );
                                    if let Some(tab) =
                                        tabular.query_tabs.get_mut(tabular.active_tab_index)
                                    {
                                        tab.http_client_state =
                                            Some(models::structs::HttpClientState::default());
                                    }
                                }
                            }
                        }
                    }

                    // Push Test Connection button ke kanan
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        // Test Connection button (tidak tersedia untuk API-HTTP)
                        if connection_data.connection_type != models::enums::DatabaseType::ApiHttp {
                            if tabular.test_connection_in_progress {
                                ui.spinner();
                                ui.label("Testing connection...");
                            } else if ui.button("Test Connection").clicked() {
                                tabular.test_connection_in_progress = true;
                                tabular.test_connection_status = None;
                                if let Some(sender) = &tabular.background_sender {
                                    if sender
                                        .send(models::enums::BackgroundTask::TestConnection {
                                            connection: Box::new(connection_data.clone()),
                                        })
                                        .is_err()
                                    {
                                        // Worker sudah mati: jangan biarkan spinner berputar terus.
                                        tabular.test_connection_in_progress = false;
                                        tabular.toasts.error(
                                            "Could not start the connection test: background worker is not running.",
                                        );
                                    }
                                } else {
                                    let result = connection::test_database_connection(&connection_data);
                                    tabular.test_connection_status = Some(result);
                                    tabular.test_connection_in_progress = false;
                                }
                            }
                        }
                    });
                });

                // Display test connection status (untuk kedua mode add dan edit)
                if let Some((success, message)) = &tabular.test_connection_status {
                    ui.separator();
                    if *success {
                        ui.horizontal(|ui| {
                            ui.colored_label(egui::Color32::from_rgb(50,205,50), egui_icons::icons::ICON_CHECK.codepoint);
                            ui.colored_label(egui::Color32::from_rgb(50,205,50), message);
                        });
                    } else {
                        ui.horizontal(|ui| {
                            ui.colored_label(egui::Color32::from_rgb(255, 0, 0), egui_icons::icons::ICON_CLOSE.codepoint);
                            ui.colored_label(egui::Color32::from_rgb(255, 0, 0), message);
                        });
                    }
                }
            });
        });

    // Update the original data with any changes made in the dialog
    if is_edit_mode {
        tabular.edit_connection = connection_data;
    } else {
        tabular.new_connection = connection_data;
    }

    if git_setup_started {
        tabular.new_connection = models::structs::ConnectionConfig::default();
        tabular.test_connection_status = None;
        tabular.test_connection_in_progress = false;
        tabular.show_add_connection = false;
    }

    // Handle window close via X button
    if !open {
        if is_edit_mode {
            tabular.show_edit_connection = false;
        } else {
            tabular.new_connection = models::structs::ConnectionConfig::default();
            tabular.test_connection_status = None;
            tabular.test_connection_in_progress = false;
            tabular.show_add_connection = false;
        }
    }
}

pub(crate) fn render_add_connection_dialog(
    tabular: &mut window_egui::Tabular,
    ctx: &egui::Context,
) {
    render_connection_dialog(tabular, ctx, false);
}

pub(crate) fn render_edit_connection_dialog(
    tabular: &mut window_egui::Tabular,
    ctx: &egui::Context,
) {
    render_connection_dialog(tabular, ctx, true);
}

pub(crate) fn load_connections(tabular: &mut window_egui::Tabular) {
    crate::log_startup_step("load_connections started");
    let rt = tabular.get_runtime();
    if let Some(ref pool) = tabular.db_pool {
        let pool_clone = pool.clone();
        let rewrite_pool = pool.clone();

        crate::log_startup_step("load_connections: fetching connections from SQLite");
        let connections_result = rt.block_on(async {
        sqlx::query(
            "SELECT id, name, host, port, username, password, database_name, connection_type, folder, \
             COALESCE(ssh_enabled, 0) AS ssh_enabled, \
             COALESCE(ssh_host, '') AS ssh_host, \
             COALESCE(ssh_port, '22') AS ssh_port, \
             COALESCE(ssh_username, '') AS ssh_username, \
             COALESCE(ssh_auth_method, 'key') AS ssh_auth_method, \
             COALESCE(ssh_private_key, '') AS ssh_private_key, \
             COALESCE(ssh_password, '') AS ssh_password, \
             COALESCE(ssh_password, '') AS ssh_password, \
             COALESCE(ssh_accept_unknown_host_keys, 0) AS ssh_accept_unknown_host_keys, \
             COALESCE(ssh_jump_host, '') AS ssh_jump_host, \
             COALESCE(ssl_enabled, 0) AS ssl_enabled, \
             COALESCE(ssl_ca_cert, '') AS ssl_ca_cert, \
             COALESCE(ssl_client_cert, '') AS ssl_client_cert, \
             COALESCE(ssl_client_key, '') AS ssl_client_key, \
             COALESCE(ssl_key_passphrase, '') AS ssl_key_passphrase, \
             COALESCE(ssl_verify_server, 1) AS ssl_verify_server, \
             COALESCE(custom_views, '[]') AS custom_views, \
             replication_master_id \
         FROM connections",
        )
        .fetch_all(pool_clone.as_ref())
        .await
    });
        crate::log_startup_step("load_connections: fetched SQL rows, resolving secrets");

        if let Ok(rows) = connections_result {
            // Legacy plaintext rows migrated to the secret store during this
            // load get their columns rewritten with the sentinel afterwards.
            let mut secret_rewrites: Vec<(i64, &'static str, String)> = Vec::new();
            tabular.connections = rows
                .into_iter()
                .filter_map(|row| {
                    let id = row.try_get::<i64, _>("id").ok()?;
                    let name = row.try_get::<String, _>("name").ok()?;
                    let host = row.try_get::<String, _>("host").ok()?;
                    let port = row.try_get::<String, _>("port").ok()?;
                    let username = row.try_get::<String, _>("username").ok()?;
                    let password = row.try_get::<String, _>("password").ok()?;
                    let database_name = row.try_get::<String, _>("database_name").ok()?;
                    let connection_type = row.try_get::<String, _>("connection_type").ok()?;
                    let folder = row.try_get::<Option<String>, _>("folder").ok()?;
                    let ssh_enabled = row.try_get::<i64, _>("ssh_enabled").ok()?;
                    let ssh_host = row.try_get::<String, _>("ssh_host").ok()?;
                    let ssh_port = row.try_get::<String, _>("ssh_port").ok()?;
                    let ssh_username = row.try_get::<String, _>("ssh_username").ok()?;
                    let ssh_auth_method = row.try_get::<String, _>("ssh_auth_method").ok()?;
                    let ssh_private_key = row.try_get::<String, _>("ssh_private_key").ok()?;
                    let ssh_password = row.try_get::<String, _>("ssh_password").ok()?;
                    let ssh_accept_unknown_host_keys =
                        row.try_get::<i64, _>("ssh_accept_unknown_host_keys").ok()?;
                    let ssh_jump_host = row
                        .try_get::<String, _>("ssh_jump_host")
                        .unwrap_or_default();
                    let ssl_enabled = row.try_get::<i64, _>("ssl_enabled").unwrap_or(0);
                    let ssl_ca_cert = row.try_get::<String, _>("ssl_ca_cert").unwrap_or_default();
                    let ssl_client_cert = row
                        .try_get::<String, _>("ssl_client_cert")
                        .unwrap_or_default();
                    let ssl_client_key = row
                        .try_get::<String, _>("ssl_client_key")
                        .unwrap_or_default();
                    let ssl_key_passphrase = row
                        .try_get::<String, _>("ssl_key_passphrase")
                        .unwrap_or_default();
                    let ssl_verify_server = row.try_get::<i64, _>("ssl_verify_server").unwrap_or(1);
                    let custom_views_json = row
                        .try_get::<String, _>("custom_views")
                        .ok()
                        .unwrap_or_else(|| "[]".to_string());
                    let replication_master_id = row
                        .try_get::<Option<i64>, _>("replication_master_id")
                        .ok()
                        .flatten();

                    let (password, pw_rewrite) = crate::secrets::resolve_stored(
                        &crate::secrets::connection_secret_name(id, "password"),
                        &password,
                    );
                    let (ssh_private_key, key_rewrite) = crate::secrets::resolve_stored(
                        &crate::secrets::connection_secret_name(id, "ssh_private_key"),
                        &ssh_private_key,
                    );
                    let (ssh_password, sshpw_rewrite) = crate::secrets::resolve_stored(
                        &crate::secrets::connection_secret_name(id, "ssh_password"),
                        &ssh_password,
                    );
                    for (field, rewrite) in [
                        ("password", pw_rewrite),
                        ("ssh_private_key", key_rewrite),
                        ("ssh_password", sshpw_rewrite),
                    ] {
                        if let Some(value) = rewrite {
                            secret_rewrites.push((id, field, value));
                        }
                    }

                    Some(models::structs::ConnectionConfig {
                        id: Some(id),
                        plugin_options: Default::default(),
                        name,
                        host,
                        port,
                        username,
                        password,
                        database: database_name,
                        connection_type: match models::enums::DatabaseType::from_db_str(
                            &connection_type,
                        ) {
                            Some(ty) => ty,
                            None => {
                                log::warn!(
                                    "[CONNECTIONS] Skipping connection {} with unknown type '{}'",
                                    id,
                                    connection_type
                                );
                                return None;
                            }
                        },
                        folder,
                        ssh_enabled: ssh_enabled != 0,
                        ssh_host,
                        ssh_port,
                        ssh_username,
                        ssh_auth_method: models::enums::SshAuthMethod::from_db_value(
                            &ssh_auth_method,
                        ),
                        ssh_private_key,
                        ssh_password,
                        ssh_accept_unknown_host_keys: ssh_accept_unknown_host_keys != 0,
                        ssh_jump_host,
                        ssl_enabled: ssl_enabled != 0,
                        ssl_ca_cert,
                        ssl_client_cert,
                        ssl_client_key,
                        ssl_key_passphrase,
                        ssl_verify_server: ssl_verify_server != 0,
                        custom_views: serde_json::from_str(&custom_views_json).unwrap_or_default(),
                        replication_master_id,
                        ssh_profile_id: None,
                        credential_profile_id: None,
                    })
                })
                .collect();
            rt.block_on(async {
                crate::driver_api::connect::fill_plugin_options(
                    rewrite_pool.as_ref(),
                    &mut tabular.connections,
                )
                .await;
                // Nilai profil yang ditautkan disalin ke config di memori.
                crate::connection_profiles::fill_profiles(
                    rewrite_pool.as_ref(),
                    &mut tabular.connections,
                )
                .await;
            });
            crate::log_startup_step(&format!(
                "load_connections: resolved secrets for {} connections",
                tabular.connections.len()
            ));

            for (id, field, value) in secret_rewrites {
                // Field names are fixed identifiers above, never user input.
                let _ = rt.block_on(async {
                    sqlx::query(sqlx::AssertSqlSafe(format!(
                        "UPDATE connections SET {} = ? WHERE id = ?",
                        field
                    )))
                    .bind(value)
                    .bind(id)
                    .execute(rewrite_pool.as_ref())
                    .await
                });
            }
        }
    }

    crate::log_startup_step("load_connections: refreshing connection tree");
    // Refresh the tree after loading connections
    refresh_connections_tree(tabular);
    crate::log_startup_step("load_connections: completed");
}

pub(crate) fn load_connection_folders(tabular: &mut window_egui::Tabular) {
    let rt = tabular.get_runtime();
    if let Some(ref pool) = tabular.db_pool {
        let pool_clone = pool.clone();
        if let Ok(rows) = rt.block_on(async {
            sqlx::query("SELECT path FROM connection_folders ORDER BY path")
                .fetch_all(pool_clone.as_ref())
                .await
        }) {
            tabular.connection_folders = rows
                .into_iter()
                .filter_map(|r| r.try_get::<String, _>("path").ok())
                .collect();
        }
    }
}

pub(crate) fn save_connection_folder(tabular: &mut window_egui::Tabular, path: &str) -> bool {
    let rt = tabular.get_runtime();
    if let Some(ref pool) = tabular.db_pool {
        let pool_clone = pool.clone();
        let path = path.to_string();
        let ok = rt
            .block_on(async {
                sqlx::query("INSERT OR IGNORE INTO connection_folders (path) VALUES (?)")
                    .bind(&path)
                    .execute(pool_clone.as_ref())
                    .await
            })
            .is_ok();
        if ok && !tabular.connection_folders.contains(&path) {
            tabular.connection_folders.push(path);
        }
        ok
    } else {
        false
    }
}

pub(crate) fn delete_connection_folder(tabular: &mut window_egui::Tabular, folder_path: &str) {
    let rt = tabular.get_runtime();
    if let Some(ref pool) = tabular.db_pool {
        let pool_clone = pool.clone();
        let path = folder_path.to_string();
        // Remove the folder and any subfolders from connection_folders
        let _ = rt.block_on(async {
            sqlx::query("DELETE FROM connection_folders WHERE path = ? OR path LIKE ?")
                .bind(&path)
                .bind(format!("{}/%", path))
                .execute(pool_clone.as_ref())
                .await
        });
        // Move all connections in this folder (or subfolders) to Default
        let _ = rt.block_on(async {
            sqlx::query(
                "UPDATE connections SET folder = 'Default' WHERE folder = ? OR folder LIKE ?",
            )
            .bind(&path)
            .bind(format!("{}/%", path))
            .execute(pool_clone.as_ref())
            .await
        });
    }
    // Remove deleted folder and subfolders from in-memory list so the tree
    // rebuild doesn't re-inject them as standalone empty folders.
    let prefix = format!("{}/", folder_path);
    tabular
        .connection_folders
        .retain(|f| f != folder_path && !f.starts_with(&prefix));
    // Reload connections (which also calls refresh_connections_tree at the end)
    load_connections(tabular);
}

pub(crate) fn rename_connection_folder(
    tabular: &mut window_egui::Tabular,
    old_path: &str,
    new_name: &str,
) -> Result<(), String> {
    let trimmed = new_name.trim();
    if trimmed.is_empty() {
        return Err("Folder name cannot be empty".to_string());
    }
    if trimmed.contains('/') {
        return Err("Folder name cannot contain '/'".to_string());
    }
    if trimmed == "Default" {
        return Err("Cannot use reserved name 'Default'".to_string());
    }

    let new_path = if let Some(parent_idx) = old_path.rfind('/') {
        format!("{}/{}", &old_path[..parent_idx], trimmed)
    } else {
        trimmed.to_string()
    };

    if new_path == old_path {
        return Ok(());
    }

    let rt = tabular.get_runtime();
    if let Some(ref pool) = tabular.db_pool {
        let pool_clone = pool.clone();
        let old_p = old_path.to_string();
        let new_p = new_path.clone();
        let old_prefix = format!("{}/", old_path);
        let new_prefix = format!("{}/", new_path);

        // 1. Update exact match in connection_folders
        let _ = rt.block_on(async {
            sqlx::query("UPDATE OR IGNORE connection_folders SET path = ? WHERE path = ?")
                .bind(&new_p)
                .bind(&old_p)
                .execute(pool_clone.as_ref())
                .await
        });
        let _ = rt.block_on(async {
            sqlx::query("DELETE FROM connection_folders WHERE path = ?")
                .bind(&old_p)
                .execute(pool_clone.as_ref())
                .await
        });

        // 2. Update subfolders in connection_folders
        let subfolder_rows: Vec<String> = rt.block_on(async {
            sqlx::query("SELECT path FROM connection_folders WHERE path LIKE ?")
                .bind(format!("{}%", old_prefix))
                .fetch_all(pool_clone.as_ref())
                .await
                .map(|rows| {
                    rows.into_iter()
                        .filter_map(|r| r.try_get::<String, _>("path").ok())
                        .collect()
                })
                .unwrap_or_default()
        });
        for sub in subfolder_rows {
            if let Some(suffix) = sub.strip_prefix(&old_prefix) {
                let updated_sub = format!("{}{}", new_prefix, suffix);
                let _ = rt.block_on(async {
                    sqlx::query("UPDATE OR IGNORE connection_folders SET path = ? WHERE path = ?")
                        .bind(&updated_sub)
                        .bind(&sub)
                        .execute(pool_clone.as_ref())
                        .await
                });
                let _ = rt.block_on(async {
                    sqlx::query("DELETE FROM connection_folders WHERE path = ?")
                        .bind(&sub)
                        .execute(pool_clone.as_ref())
                        .await
                });
            }
        }

        // 3. Update connections table for folder = old_path
        let _ = rt.block_on(async {
            sqlx::query("UPDATE connections SET folder = ? WHERE folder = ?")
                .bind(&new_p)
                .bind(&old_p)
                .execute(pool_clone.as_ref())
                .await
        });

        // 4. Update connections table for subfolders
        let conn_subfolders: Vec<String> = rt.block_on(async {
            sqlx::query("SELECT DISTINCT folder FROM connections WHERE folder LIKE ?")
                .bind(format!("{}%", old_prefix))
                .fetch_all(pool_clone.as_ref())
                .await
                .map(|rows| {
                    rows.into_iter()
                        .filter_map(|r| r.try_get::<String, _>("folder").ok())
                        .collect()
                })
                .unwrap_or_default()
        });
        for sub in conn_subfolders {
            if let Some(suffix) = sub.strip_prefix(&old_prefix) {
                let updated_sub = format!("{}{}", new_prefix, suffix);
                let _ = rt.block_on(async {
                    sqlx::query("UPDATE connections SET folder = ? WHERE folder = ?")
                        .bind(&updated_sub)
                        .bind(&sub)
                        .execute(pool_clone.as_ref())
                        .await
                });
            }
        }
    }

    // Update in-memory connection_folders
    let old_prefix = format!("{}/", old_path);
    let new_prefix = format!("{}/", new_path);
    for f in &mut tabular.connection_folders {
        if f == old_path {
            *f = new_path.clone();
        } else if let Some(suffix) = f.strip_prefix(&old_prefix) {
            *f = format!("{}{}", new_prefix, suffix);
        }
    }

    // Reload connections and refresh tree
    load_connections(tabular);
    tabular
        .toasts
        .success(format!("Renamed folder to '{}'", trimmed));
    Ok(())
}

/// Move a connection's credentials into the secret store and rewrite the row
/// so the columns only hold the sentinel (or plaintext if no backend worked).
pub(crate) fn externalize_connection_secrets(
    rt: &tokio::runtime::Runtime,
    pool: &std::sync::Arc<sqlx::SqlitePool>,
    connection_id: i64,
    password: &str,
    ssh_private_key: &str,
    ssh_password: &str,
) {
    let stored_password = crate::secrets::store_or_keep(
        &crate::secrets::connection_secret_name(connection_id, "password"),
        password,
    );
    let stored_key = crate::secrets::store_or_keep(
        &crate::secrets::connection_secret_name(connection_id, "ssh_private_key"),
        ssh_private_key,
    );
    let stored_ssh_password = crate::secrets::store_or_keep(
        &crate::secrets::connection_secret_name(connection_id, "ssh_password"),
        ssh_password,
    );
    if stored_password == password
        && stored_key == ssh_private_key
        && stored_ssh_password == ssh_password
    {
        return;
    }
    let _ = rt.block_on(async {
        sqlx::query(
            "UPDATE connections SET password = ?, ssh_private_key = ?, ssh_password = ? WHERE id = ?",
        )
        .bind(stored_password)
        .bind(stored_key)
        .bind(stored_ssh_password)
        .bind(connection_id)
        .execute(pool.as_ref())
        .await
    });
}

/// Folder data yang dikonfigurasi tidak bisa dibuka sehingga sesi ini memakai
/// `connections.db` di folder lokal: `(folder yang dikonfigurasi, folder yang dipakai)`.
/// Dibaca UI untuk menampilkan peringatan; koneksi yang tampil bukan milik folder asli.
static LOCAL_DB_FALLBACK: std::sync::Mutex<Option<(std::path::PathBuf, std::path::PathBuf)>> =
    std::sync::Mutex::new(None);

fn note_local_db_fallback(configured: &std::path::Path, used: &std::path::Path) {
    let mut slot = LOCAL_DB_FALLBACK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    *slot = Some((configured.to_path_buf(), used.to_path_buf()));
}

/// `Some((configured, used))` bila sesi ini berjalan di atas DB lokal pengganti.
pub(crate) fn local_db_fallback() -> Option<(std::path::PathBuf, std::path::PathBuf)> {
    LOCAL_DB_FALLBACK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
}

pub(crate) fn save_connection_to_database(
    tabular: &mut window_egui::Tabular,
    connection: &models::structs::ConnectionConfig,
) -> bool {
    save_connection_to_database_id(tabular, connection).is_some()
}

/// Simpan koneksi baru dan kembalikan id barisnya. Bila gagal, error ditampilkan
/// sebagai toast (dan dicatat ke log) lalu `None` dikembalikan; pemanggil tidak
/// boleh menganggap koneksi tersimpan.
pub(crate) fn save_connection_to_database_id(
    tabular: &mut window_egui::Tabular,
    connection: &models::structs::ConnectionConfig,
) -> Option<i64> {
    let display_name = connection.name.clone();
    if let Some(ref pool) = tabular.db_pool {
        let pool_clone = pool.clone();
        // Rahasia milik profil tidak disalin ke kolom/secret koneksi.
        let connection = &crate::connection_profiles::without_profile_secrets(connection);
        let secret_password = connection.password.clone();
        let secret_ssh_key = connection.ssh_private_key.clone();
        let secret_ssh_password = connection.ssh_password.clone();
        let with_options = connection.clone();
        let connection = connection.clone();
        let rt = tabular.get_runtime();

        let result = rt.block_on(async {
          sqlx::query(
          "INSERT INTO connections (name, host, port, username, password, database_name, connection_type, folder, ssh_enabled, ssh_host, ssh_port, ssh_username, ssh_auth_method, ssh_private_key, ssh_password, ssh_accept_unknown_host_keys, custom_views, replication_master_id, ssh_jump_host, ssl_enabled, ssl_ca_cert, ssl_client_cert, ssl_client_key, ssl_key_passphrase, ssl_verify_server, ssh_profile_id, credential_profile_id) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)"
          )
          .bind(connection.name)
          .bind(connection.host)
          .bind(connection.port)
          .bind(connection.username)
          .bind(connection.password)
          .bind(connection.database)
          .bind(connection.connection_type.as_db_str().into_owned())
          .bind(connection.folder)
          .bind(if connection.ssh_enabled { 1 } else { 0 })
          .bind(connection.ssh_host)
          .bind(connection.ssh_port)
          .bind(connection.ssh_username)
          .bind(connection.ssh_auth_method.as_db_value())
          .bind(connection.ssh_private_key)
            .bind(connection.ssh_password)
            .bind(if connection.ssh_accept_unknown_host_keys { 1 } else { 0 })
            .bind(serde_json::to_string(&connection.custom_views).unwrap_or_else(|_| "[]".to_string()))
            .bind(connection.replication_master_id)
            .bind(connection.ssh_jump_host)
            .bind(if connection.ssl_enabled { 1 } else { 0 })
            .bind(connection.ssl_ca_cert)
            .bind(connection.ssl_client_cert)
            .bind(connection.ssl_client_key)
            .bind(connection.ssl_key_passphrase)
            .bind(if connection.ssl_verify_server { 1 } else { 0 })
            .bind(connection.ssh_profile_id)
            .bind(connection.credential_profile_id)
            .execute(pool_clone.as_ref())
            .await
       });

        match result {
            Ok(res) => {
                // Row id is only known after the insert; move the freshly
                // written plaintext credentials into the secret store now.
                externalize_connection_secrets(
                    &rt,
                    &pool_clone,
                    res.last_insert_rowid(),
                    &secret_password,
                    &secret_ssh_key,
                    &secret_ssh_password,
                );
                if let Err(e) = rt.block_on(crate::driver_api::connect::save_plugin_options(
                    pool_clone.as_ref(),
                    &with_options,
                    res.last_insert_rowid(),
                )) {
                    log::warn!("[DRIVER-PLUGIN] Failed to save plugin options: {e}");
                    tabular.toasts.warning(format!(
                        "Connection \"{display_name}\" was saved, but its driver options were not: {e}"
                    ));
                }
                Some(res.last_insert_rowid())
            }
            Err(e) => {
                log::error!("[CONN] failed to save connection '{display_name}': {e}");
                tabular
                    .toasts
                    .error(format!("Could not save connection \"{display_name}\": {e}"));
                None
            }
        }
    } else {
        log::error!("[CONN] cannot save connection '{display_name}': local database not open");
        tabular.toasts.error(format!(
            "Could not save connection \"{display_name}\": the local database is not available."
        ));
        None
    }
}

// Externalize credentials to the secret store; columns get the
// sentinel (or plaintext when no backend is available).
pub(crate) fn externalize_credentials_for_update(
    connection: &models::structs::ConnectionConfig,
) -> (String, String, String) {
    externalize_credentials_with(connection, &mut crate::secrets::store_or_keep)
}

/// Inti [`externalize_credentials_for_update`] dengan penyimpan rahasia yang
/// bisa diganti (tes memakai penyimpan palsu). `store(nama, nilai)` mengembalikan
/// nilai yang ditulis ke kolom.
fn externalize_credentials_with(
    connection: &models::structs::ConnectionConfig,
    store: &mut dyn FnMut(&str, &str) -> String,
) -> (String, String, String) {
    // Rahasia milik profil tidak disalin ke kolom/secret koneksi.
    let connection = &crate::connection_profiles::without_profile_secrets(connection);
    match connection.id {
        Some(id) => (
            store(
                &crate::secrets::connection_secret_name(id, "password"),
                &connection.password,
            ),
            store(
                &crate::secrets::connection_secret_name(id, "ssh_private_key"),
                &connection.ssh_private_key,
            ),
            store(
                &crate::secrets::connection_secret_name(id, "ssh_password"),
                &connection.ssh_password,
            ),
        ),
        None => (
            connection.password.clone(),
            connection.ssh_private_key.clone(),
            connection.ssh_password.clone(),
        ),
    }
}

pub(crate) async fn exec_update_connection(
    pool: &SqlitePool,
    connection: models::structs::ConnectionConfig,
    password_stored: String,
    ssh_key_stored: String,
    ssh_password_stored: String,
) -> Result<(), sqlx::Error> {
    let with_options = connection.clone();
    sqlx::query(
          "UPDATE connections SET name = ?, host = ?, port = ?, username = ?, password = ?, database_name = ?, connection_type = ?, folder = ?, ssh_enabled = ?, ssh_host = ?, ssh_port = ?, ssh_username = ?, ssh_auth_method = ?, ssh_private_key = ?, ssh_password = ?, ssh_accept_unknown_host_keys = ?, custom_views = ?, replication_master_id = ?, ssh_jump_host = ?, ssl_enabled = ?, ssl_ca_cert = ?, ssl_client_cert = ?, ssl_client_key = ?, ssl_key_passphrase = ?, ssl_verify_server = ?, ssh_profile_id = ?, credential_profile_id = ? WHERE id = ?"
      )
      .bind(connection.name)
      .bind(connection.host)
      .bind(connection.port)
      .bind(connection.username)
      .bind(password_stored)
      .bind(connection.database)
      .bind(connection.connection_type.as_db_str().into_owned())
      .bind(connection.folder)
      .bind(if connection.ssh_enabled { 1 } else { 0 })
      .bind(connection.ssh_host)
      .bind(connection.ssh_port)
      .bind(connection.ssh_username)
      .bind(connection.ssh_auth_method.as_db_value())
      .bind(ssh_key_stored)
      .bind(ssh_password_stored)
      .bind(if connection.ssh_accept_unknown_host_keys { 1 } else { 0 })
      .bind(serde_json::to_string(&connection.custom_views).unwrap_or_else(|_| "[]".to_string()))
      .bind(connection.replication_master_id)
      .bind(connection.ssh_jump_host)
      .bind(if connection.ssl_enabled { 1 } else { 0 })
      .bind(connection.ssl_ca_cert)
      .bind(connection.ssl_client_cert)
      .bind(connection.ssl_client_key)
      .bind(connection.ssl_key_passphrase)
      .bind(if connection.ssl_verify_server { 1 } else { 0 })
      .bind(connection.ssh_profile_id)
      .bind(connection.credential_profile_id)
      .bind(connection.id)
      .execute(pool)
      .await?;
    if let Some(id) = with_options.id {
        crate::driver_api::connect::save_plugin_options(pool, &with_options, id).await?;
    }
    Ok(())
}

/// Non-blocking variant of [`crate::gui_glue::connection::update_connection_in_database`]: the UPDATE runs
/// on the shared runtime and its result arrives via
/// `custom_view_save_receiver`, so the UI thread never waits on the pool.
pub(crate) fn update_connection_in_database_background(
    tabular: &mut window_egui::Tabular,
    connection: &models::structs::ConnectionConfig,
) {
    let Some(pool_clone) = tabular.db_pool.clone() else {
        tabular
            .toasts
            .error("Cache database is not available; view not persisted");
        return;
    };
    let connection = connection.clone();
    let rt = tabular.get_runtime();

    let (password_stored, ssh_key_stored, ssh_password_stored) =
        externalize_credentials_for_update(&connection);

    let (tx, rx) = std::sync::mpsc::channel();
    tabular.custom_view_save_receiver = Some(rx);
    rt.spawn(async move {
        let result = exec_update_connection(
            pool_clone.as_ref(),
            connection,
            password_stored,
            ssh_key_stored,
            ssh_password_stored,
        )
        .await
        .map_err(|e| e.to_string());
        let _ = tx.send(result);
    });
}

pub(crate) fn start_edit_connection(tabular: &mut window_egui::Tabular, connection_id: i64) {
    // Find the connection to edit
    if let Some(connection) = tabular
        .connections
        .iter()
        .find(|c| c.id == Some(connection_id))
    {
        tabular.edit_connection = connection.clone();
        // Reset test connection status saat buka edit dialog
        tabular.test_connection_status = None;
        tabular.test_connection_in_progress = false;
        tabular.show_edit_connection = true;
    } else {
        for conn in &tabular.connections {
            debug!("  - {} (ID: {:?})", conn.name, conn.id);
        }
    }
}

pub(crate) fn copy_connection(tabular: &mut window_egui::Tabular, connection_id: i64) {
    // Find the connection to copy
    if let Some(connection) = tabular
        .connections
        .iter()
        .find(|c| c.id == Some(connection_id))
        .cloned()
    {
        let mut copied_connection = connection.clone();

        // Reset ID and modify name to indicate it's a copy
        copied_connection.id = None;
        copied_connection.name = format!("{} - Copy", copied_connection.name);

        // Gagal simpan sudah ditampilkan sebagai toast; tidak ada salinan
        // "sementara" di memori yang hilang saat restart.
        if save_connection_to_database_id(tabular, &copied_connection).is_some() {
            // load_connections membangun ulang tree dari database.
            load_connections(tabular);
        }
    } else {
        debug!(
            "❌ Connection with ID {} not found for copying",
            connection_id
        );
    }
}

pub struct DatabaseInitResult {
    pub db_pool: Arc<SqlitePool>,
    pub connections: Vec<models::structs::ConnectionConfig>,
    pub connection_folders: Vec<String>,
    pub history_items: Vec<models::structs::HistoryItem>,
    pub teams: Vec<crate::sync::api_client::RemoteTeam>,
    pub team_members:
        std::collections::HashMap<String, Vec<crate::sync::api_client::RemoteTeamMember>>,
    pub shared_folders_cache: Vec<crate::sync::api_client::RemoteSharedFolder>,
    pub sync_account: Option<crate::sync::TabularAccount>,
    pub connection_last_synced: std::collections::HashMap<i64, chrono::DateTime<chrono::Utc>>,
}

pub(crate) fn initialize_database_background() -> Option<DatabaseInitResult> {
    crate::log_startup_step("initialize_database_background thread started");
    if let Err(e) = directory::ensure_app_directories() {
        error!("Failed to create app directories: {}", e);
        return None;
    }

    let Some(rt) = crate::runtime::shared() else {
        error!("Failed to get the shared runtime for background db init");
        return None;
    };

    let data_dir = directory::get_data_dir();
    let db_path = data_dir.join("connections.db");
    let db_path_str = db_path.to_string_lossy();
    let connection_string = format!("sqlite://{}?mode=rwc", db_path_str);
    let connect_opts = match <sqlx::sqlite::SqliteConnectOptions as std::str::FromStr>::from_str(
        &connection_string,
    ) {
        Ok(opts) => opts
            .create_if_missing(true)
            .journal_mode(sqlx::sqlite::SqliteJournalMode::Wal)
            .synchronous(sqlx::sqlite::SqliteSynchronous::Normal)
            .busy_timeout(std::time::Duration::from_secs(5)),
        Err(e) => {
            error!("Invalid connections.db URL: {}", e);
            return None;
        }
    };

    // Busy/locked (mis. `tabular mcp` memegang write lock) bersifat sementara:
    // coba lagi dengan jeda, jangan diam-diam pindah ke DB lain yang kosong.
    let mut pool = Err(SqliteFailureKind::Other);
    for attempt in 0..DB_INIT_MAX_ATTEMPTS {
        let opts = connect_opts.clone();
        pool = rt
            .block_on(async {
                sqlx::sqlite::SqlitePoolOptions::new()
                    .max_connections(5)
                    .connect_with(opts)
                    .await
            })
            .map_err(|e| {
                let kind = sqlite_failure_kind(&e);
                warn!(
                    "[DB] background open of connections.db failed ({:?}): {}",
                    kind, e
                );
                kind
            });
        if !matches!(pool, Err(SqliteFailureKind::Busy)) {
            break;
        }
        if attempt + 1 < DB_INIT_MAX_ATTEMPTS {
            let delay = std::time::Duration::from_millis(250 * (1u64 << attempt));
            warn!(
                "[DB] connections.db is busy/locked (background attempt {}/{}); retrying in {:?}",
                attempt + 1,
                DB_INIT_MAX_ATTEMPTS,
                delay
            );
            std::thread::sleep(delay);
        }
    }

    let pool = match pool {
        Ok(p) => p,
        // Terkunci atau korup: serahkan ke jalur sinkron (`initialize_database`)
        // yang tahu cara menangani keduanya tanpa mengganti DB.
        Err(kind) if kind != SqliteFailureKind::Other => {
            error!(
                "[DB] background init gave up on connections.db ({:?}); the file was left untouched",
                kind
            );
            return None;
        }
        Err(_) => {
            let local_default_dir = crate::config::get_local_data_dir().join("data");
            if data_dir != local_default_dir {
                warn!(
                    "⚠️ Failed to connect to SQLite at {:?}. Retrying with local container fallback {:?}",
                    data_dir, local_default_dir
                );
                note_local_db_fallback(&data_dir, &local_default_dir);
                let _ = std::fs::create_dir_all(&local_default_dir);
                let fallback_db = local_default_dir.join("connections.db");
                let fallback_conn_str =
                    format!("sqlite://{}?mode=rwc", fallback_db.to_string_lossy());
                if let Ok(opts) =
                    <sqlx::sqlite::SqliteConnectOptions as std::str::FromStr>::from_str(
                        &fallback_conn_str,
                    )
                {
                    let opts = opts
                        .create_if_missing(true)
                        .journal_mode(sqlx::sqlite::SqliteJournalMode::Wal)
                        .synchronous(sqlx::sqlite::SqliteSynchronous::Normal)
                        .busy_timeout(std::time::Duration::from_secs(5));
                    rt.block_on(async {
                        sqlx::sqlite::SqlitePoolOptions::new()
                            .max_connections(5)
                            .connect_with(opts)
                            .await
                    })
                    .ok()?
                } else {
                    return None;
                }
            } else {
                return None;
            }
        }
    };

    // Table verification and creations in single transaction
    rt.block_on(async {
        let _ = sqlx::query(
            r#"
            CREATE TABLE IF NOT EXISTS connections (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                name TEXT NOT NULL,
                host TEXT NOT NULL,
                port TEXT NOT NULL,
                username TEXT NOT NULL,
                password TEXT NOT NULL,
                database_name TEXT NOT NULL,
                connection_type TEXT NOT NULL,
                folder TEXT DEFAULT NULL,
                ssh_enabled INTEGER NOT NULL DEFAULT 0,
                ssh_host TEXT NOT NULL DEFAULT '',
                ssh_port TEXT NOT NULL DEFAULT '22',
                ssh_username TEXT NOT NULL DEFAULT '',
                ssh_auth_method TEXT NOT NULL DEFAULT 'key',
                ssh_private_key TEXT NOT NULL DEFAULT '',
                ssh_password TEXT NOT NULL DEFAULT '',
                ssh_accept_unknown_host_keys INTEGER NOT NULL DEFAULT 0,
                ssh_jump_host TEXT NOT NULL DEFAULT '',
                ssl_enabled INTEGER NOT NULL DEFAULT 0,
                ssl_ca_cert TEXT NOT NULL DEFAULT '',
                ssl_client_cert TEXT NOT NULL DEFAULT '',
                ssl_client_key TEXT NOT NULL DEFAULT '',
                ssl_key_passphrase TEXT NOT NULL DEFAULT '',
                ssl_verify_server INTEGER NOT NULL DEFAULT 1,
                custom_views TEXT NOT NULL DEFAULT '[]',
                replication_master_id INTEGER DEFAULT NULL,
                plugin_options TEXT NOT NULL DEFAULT '{}'
            );
            CREATE TABLE IF NOT EXISTS connection_folders (path TEXT NOT NULL UNIQUE);
            CREATE TABLE IF NOT EXISTS database_cache (id INTEGER PRIMARY KEY AUTOINCREMENT, connection_id INTEGER NOT NULL, database_name TEXT NOT NULL, created_at DATETIME DEFAULT CURRENT_TIMESTAMP, FOREIGN KEY (connection_id) REFERENCES connections (id) ON DELETE CASCADE, UNIQUE(connection_id, database_name));
            CREATE TABLE IF NOT EXISTS table_cache (id INTEGER PRIMARY KEY AUTOINCREMENT, connection_id INTEGER NOT NULL, database_name TEXT NOT NULL, table_name TEXT NOT NULL, table_type TEXT NOT NULL, created_at DATETIME DEFAULT CURRENT_TIMESTAMP, FOREIGN KEY (connection_id) REFERENCES connections (id) ON DELETE CASCADE, UNIQUE(connection_id, database_name, table_name, table_type));
            CREATE TABLE IF NOT EXISTS column_cache (id INTEGER PRIMARY KEY AUTOINCREMENT, connection_id INTEGER NOT NULL, database_name TEXT NOT NULL, table_name TEXT NOT NULL, column_name TEXT NOT NULL, data_type TEXT NOT NULL, ordinal_position INTEGER NOT NULL, is_primary_key INTEGER NOT NULL DEFAULT 0, is_indexed INTEGER NOT NULL DEFAULT 0, created_at DATETIME DEFAULT CURRENT_TIMESTAMP, FOREIGN KEY (connection_id) REFERENCES connections (id) ON DELETE CASCADE, UNIQUE(connection_id, database_name, table_name, column_name));
            CREATE TABLE IF NOT EXISTS query_history (id INTEGER PRIMARY KEY AUTOINCREMENT, query_text TEXT NOT NULL, connection_id INTEGER NOT NULL, connection_name TEXT NOT NULL, executed_at DATETIME DEFAULT CURRENT_TIMESTAMP, FOREIGN KEY (connection_id) REFERENCES connections (id) ON DELETE CASCADE);
            CREATE TABLE IF NOT EXISTS row_cache (id INTEGER PRIMARY KEY AUTOINCREMENT, connection_id INTEGER NOT NULL, database_name TEXT NOT NULL, table_name TEXT NOT NULL, headers_json TEXT NOT NULL, rows_json TEXT NOT NULL, updated_at DATETIME DEFAULT CURRENT_TIMESTAMP, FOREIGN KEY (connection_id) REFERENCES connections (id) ON DELETE CASCADE, UNIQUE(connection_id, database_name, table_name));
            CREATE TABLE IF NOT EXISTS index_cache (id INTEGER PRIMARY KEY AUTOINCREMENT, connection_id INTEGER NOT NULL, database_name TEXT NOT NULL, table_name TEXT NOT NULL, index_name TEXT NOT NULL, method TEXT NULL, is_unique INTEGER NOT NULL DEFAULT 0, columns_json TEXT NOT NULL DEFAULT '[]', created_at DATETIME DEFAULT CURRENT_TIMESTAMP, FOREIGN KEY (connection_id) REFERENCES connections (id) ON DELETE CASCADE, UNIQUE(connection_id, database_name, table_name, index_name));
            CREATE TABLE IF NOT EXISTS partition_cache (id INTEGER PRIMARY KEY AUTOINCREMENT, connection_id INTEGER NOT NULL, database_name TEXT NOT NULL, table_name TEXT NOT NULL, partition_name TEXT NOT NULL, partition_type TEXT NULL, partition_expression TEXT NULL, subpartition_type TEXT NULL, created_at DATETIME DEFAULT CURRENT_TIMESTAMP, FOREIGN KEY (connection_id) REFERENCES connections (id) ON DELETE CASCADE, UNIQUE(connection_id, database_name, table_name, partition_name));
            CREATE TABLE IF NOT EXISTS foreign_key_cache (id INTEGER PRIMARY KEY AUTOINCREMENT, connection_id INTEGER NOT NULL, database_name TEXT NOT NULL, table_name TEXT NOT NULL, column_name TEXT NOT NULL, referenced_table_name TEXT NOT NULL, referenced_column_name TEXT NOT NULL, constraint_name TEXT NOT NULL DEFAULT '', created_at DATETIME DEFAULT CURRENT_TIMESTAMP, FOREIGN KEY (connection_id) REFERENCES connections (id) ON DELETE CASCADE, UNIQUE(connection_id, database_name, table_name, column_name, referenced_table_name, referenced_column_name));
            CREATE TABLE IF NOT EXISTS connection_sync_cache (connection_id INTEGER PRIMARY KEY, last_synced_at DATETIME NOT NULL, FOREIGN KEY (connection_id) REFERENCES connections (id) ON DELETE CASCADE);
            "#
        ).execute(&pool).await;

        // Ensure missing columns exist in existing database schema
        for migration in [
            "ALTER TABLE connections ADD COLUMN folder TEXT DEFAULT NULL",
            "ALTER TABLE connections ADD COLUMN ssh_enabled INTEGER NOT NULL DEFAULT 0",
            "ALTER TABLE connections ADD COLUMN ssh_host TEXT NOT NULL DEFAULT ''",
            "ALTER TABLE connections ADD COLUMN ssh_port TEXT NOT NULL DEFAULT '22'",
            "ALTER TABLE connections ADD COLUMN ssh_username TEXT NOT NULL DEFAULT ''",
            "ALTER TABLE connections ADD COLUMN custom_views TEXT NOT NULL DEFAULT '[]'",
            "ALTER TABLE connections ADD COLUMN ssh_auth_method TEXT NOT NULL DEFAULT 'key'",
            "ALTER TABLE connections ADD COLUMN ssh_private_key TEXT NOT NULL DEFAULT ''",
            "ALTER TABLE connections ADD COLUMN ssh_password TEXT NOT NULL DEFAULT ''",
            "ALTER TABLE connections ADD COLUMN ssh_accept_unknown_host_keys INTEGER NOT NULL DEFAULT 0",
            "ALTER TABLE connections ADD COLUMN replication_master_id INTEGER DEFAULT NULL",
            "ALTER TABLE connections ADD COLUMN ssh_jump_host TEXT NOT NULL DEFAULT ''",
            "ALTER TABLE connections ADD COLUMN ssl_enabled INTEGER NOT NULL DEFAULT 0",
            "ALTER TABLE connections ADD COLUMN ssl_ca_cert TEXT NOT NULL DEFAULT ''",
            "ALTER TABLE connections ADD COLUMN ssl_client_cert TEXT NOT NULL DEFAULT ''",
            "ALTER TABLE connections ADD COLUMN ssl_client_key TEXT NOT NULL DEFAULT ''",
            "ALTER TABLE connections ADD COLUMN ssl_key_passphrase TEXT NOT NULL DEFAULT ''",
            "ALTER TABLE connections ADD COLUMN ssl_verify_server INTEGER NOT NULL DEFAULT 1",
            "ALTER TABLE connections ADD COLUMN plugin_options TEXT NOT NULL DEFAULT '{}'",
        ] {
            let _ = sqlx::query(migration).execute(&pool).await;
        }
        ensure_table_group_schema(&pool).await;
        crate::connection_profiles::ensure_schema(&pool).await;

        let _ = crate::sync::sync_teams_cache::init_teams_cache_tables(&pool).await;

        // iOS only, and only when it has never been seeded: gives a first-time
        // user something to open without a file picker, which iOS does not have.
        crate::sample_data::ensure_sample_database(&pool).await;
    });

    // Load connections
    let (connections, secret_rewrites) = rt.block_on(async {
        let rows = sqlx::query(
            "SELECT id, name, host, port, username, password, database_name, connection_type, folder, \
             COALESCE(ssh_enabled, 0) AS ssh_enabled, \
             COALESCE(ssh_host, '') AS ssh_host, \
             COALESCE(ssh_port, '22') AS ssh_port, \
             COALESCE(ssh_username, '') AS ssh_username, \
             COALESCE(ssh_auth_method, 'key') AS ssh_auth_method, \
             COALESCE(ssh_private_key, '') AS ssh_private_key, \
             COALESCE(ssh_password, '') AS ssh_password, \
             COALESCE(ssh_accept_unknown_host_keys, 0) AS ssh_accept_unknown_host_keys, \
             COALESCE(ssh_jump_host, '') AS ssh_jump_host, \
             COALESCE(ssl_enabled, 0) AS ssl_enabled, \
             COALESCE(ssl_ca_cert, '') AS ssl_ca_cert, \
             COALESCE(ssl_client_cert, '') AS ssl_client_cert, \
             COALESCE(ssl_client_key, '') AS ssl_client_key, \
             COALESCE(ssl_key_passphrase, '') AS ssl_key_passphrase, \
             COALESCE(ssl_verify_server, 1) AS ssl_verify_server, \
             COALESCE(custom_views, '[]') AS custom_views, \
             replication_master_id \
         FROM connections",
        )
        .fetch_all(&pool)
        .await
        .unwrap_or_default();

        let mut rewrites: Vec<(i64, &'static str, String)> = Vec::new();
        let conns: Vec<models::structs::ConnectionConfig> = rows
            .into_iter()
            .filter_map(|row| {
                let id = row.try_get::<i64, _>("id").ok()?;
                let name = row.try_get::<String, _>("name").ok()?;
                let host = row.try_get::<String, _>("host").ok()?;
                let port = row.try_get::<String, _>("port").ok()?;
                let username = row.try_get::<String, _>("username").ok()?;
                let password = row.try_get::<String, _>("password").ok()?;
                let database_name = row.try_get::<String, _>("database_name").ok()?;
                let connection_type = row.try_get::<String, _>("connection_type").ok()?;
                let folder = row.try_get::<Option<String>, _>("folder").ok()?;
                let ssh_enabled = row.try_get::<i64, _>("ssh_enabled").ok()?;
                let ssh_host = row.try_get::<String, _>("ssh_host").ok()?;
                let ssh_port = row.try_get::<String, _>("ssh_port").ok()?;
                let ssh_username = row.try_get::<String, _>("ssh_username").ok()?;
                let ssh_auth_method = row.try_get::<String, _>("ssh_auth_method").ok()?;
                let ssh_private_key = row.try_get::<String, _>("ssh_private_key").ok()?;
                let ssh_password = row.try_get::<String, _>("ssh_password").ok()?;
                let ssh_accept_unknown_host_keys =
                    row.try_get::<i64, _>("ssh_accept_unknown_host_keys").ok()?;
                let ssh_jump_host = row.try_get::<String, _>("ssh_jump_host").unwrap_or_default();
                let ssl_enabled = row.try_get::<i64, _>("ssl_enabled").unwrap_or(0);
                let ssl_ca_cert = row.try_get::<String, _>("ssl_ca_cert").unwrap_or_default();
                let ssl_client_cert = row.try_get::<String, _>("ssl_client_cert").unwrap_or_default();
                let ssl_client_key = row.try_get::<String, _>("ssl_client_key").unwrap_or_default();
                let ssl_key_passphrase = row.try_get::<String, _>("ssl_key_passphrase").unwrap_or_default();
                let ssl_verify_server = row.try_get::<i64, _>("ssl_verify_server").unwrap_or(1);
                let custom_views_json = row.try_get::<String, _>("custom_views").ok().unwrap_or_else(|| "[]".to_string());
                let replication_master_id = row.try_get::<Option<i64>, _>("replication_master_id").ok().flatten();

                let (password, pw_rewrite) = crate::secrets::resolve_stored(
                    &crate::secrets::connection_secret_name(id, "password"),
                    &password,
                );
                let (ssh_private_key, key_rewrite) = crate::secrets::resolve_stored(
                    &crate::secrets::connection_secret_name(id, "ssh_private_key"),
                    &ssh_private_key,
                );
                let (ssh_password, sshpw_rewrite) = crate::secrets::resolve_stored(
                    &crate::secrets::connection_secret_name(id, "ssh_password"),
                    &ssh_password,
                );
                for (field, rewrite) in [
                    ("password", pw_rewrite),
                    ("ssh_private_key", key_rewrite),
                    ("ssh_password", sshpw_rewrite),
                ] {
                    if let Some(value) = rewrite {
                        rewrites.push((id, field, value));
                    }
                }

                Some(models::structs::ConnectionConfig {
                    id: Some(id),
                    plugin_options: Default::default(),
                    name,
                    host,
                    port,
                    username,
                    password,
                    database: database_name,
                    connection_type: match models::enums::DatabaseType::from_db_str(&connection_type) {
                        Some(ty) => ty,
                        None => {
                            log::warn!("[CONNECTIONS] Skipping connection {} with unknown type '{}'", id, connection_type);
                            return None;
                        }
                    },
                    folder,
                    ssh_enabled: ssh_enabled != 0,
                    ssh_host,
                    ssh_port,
                    ssh_username,
                    ssh_auth_method: models::enums::SshAuthMethod::from_db_value(&ssh_auth_method),
                    ssh_private_key,
                    ssh_password,
                    ssh_accept_unknown_host_keys: ssh_accept_unknown_host_keys != 0,
                    ssh_jump_host,
                    ssl_enabled: ssl_enabled != 0,
                    ssl_ca_cert,
                    ssl_client_cert,
                    ssl_client_key,
                    ssl_key_passphrase,
                    ssl_verify_server: ssl_verify_server != 0,
                    custom_views: serde_json::from_str(&custom_views_json).unwrap_or_default(),
                    replication_master_id,
                    ssh_profile_id: None,
                    credential_profile_id: None,
                })
            })
            .collect();
        (conns, rewrites)
    });

    for (id, field, value) in secret_rewrites {
        let _ = rt.block_on(async {
            sqlx::query(sqlx::AssertSqlSafe(format!(
                "UPDATE connections SET {} = ? WHERE id = ?",
                field
            )))
            .bind(value)
            .bind(id)
            .execute(&pool)
            .await
        });
    }
    let mut connections = connections;
    rt.block_on(async {
        crate::driver_api::connect::fill_plugin_options(&pool, &mut connections).await;
        crate::connection_profiles::fill_profiles(&pool, &mut connections).await;
    });

    // Load connection folders
    let connection_folders: Vec<String> = rt.block_on(async {
        sqlx::query("SELECT path FROM connection_folders ORDER BY path")
            .fetch_all(&pool)
            .await
            .map(|rows| {
                rows.into_iter()
                    .filter_map(|r| r.try_get::<String, _>("path").ok())
                    .collect()
            })
            .unwrap_or_default()
    });

    // Load history
    let history_items: Vec<models::structs::HistoryItem> = rt.block_on(async {
        sqlx::query_as::<_, (i64, String, i64, String, String)>(
            "SELECT id, query_text, connection_id, connection_name, executed_at FROM query_history ORDER BY executed_at DESC LIMIT 100"
        )
        .fetch_all(&pool)
        .await
        .map(|rows| {
            rows.into_iter().map(|r| models::structs::HistoryItem {
                id: Some(r.0),
                query: r.1,
                connection_id: r.2,
                connection_name: r.3,
                executed_at: r.4,
            }).collect()
        })
        .unwrap_or_default()
    });

    // Load cached Teams, Members, and Shared Folders from SQLite
    let teams = rt.block_on(crate::sync::sync_teams_cache::load_teams_from_cache(&pool));
    let team_members = rt.block_on(crate::sync::sync_teams_cache::load_team_members_from_cache(
        &pool,
    ));
    let shared_folders_cache =
        rt.block_on(crate::sync::sync_teams_cache::load_shared_folders_from_cache(&pool));
    let sync_account = crate::sync::api_client::load_account();

    // Load connection_sync_cache
    let connection_last_synced: std::collections::HashMap<i64, chrono::DateTime<chrono::Utc>> = rt
        .block_on(async {
            let rows = sqlx::query_as::<_, (i64, String)>(
                "SELECT connection_id, last_synced_at FROM connection_sync_cache",
            )
            .fetch_all(&pool)
            .await
            .unwrap_or_default();
            let mut map = std::collections::HashMap::new();
            for (id, ts_str) in rows {
                let dt_opt = chrono::DateTime::parse_from_rfc3339(&ts_str)
                    .map(|dt| dt.with_timezone(&chrono::Utc))
                    .ok()
                    .or_else(|| {
                        chrono::NaiveDateTime::parse_from_str(&ts_str, "%Y-%m-%d %H:%M:%S")
                            .map(|ndt| ndt.and_utc())
                            .ok()
                    });
                if let Some(dt) = dt_opt {
                    map.insert(id, dt);
                }
            }
            map
        });

    crate::log_startup_step("initialize_database_background completed");
    Some(DatabaseInitResult {
        db_pool: Arc::new(pool),
        connections,
        connection_folders,
        history_items,
        teams,
        team_members,
        shared_folders_cache,
        sync_account,
        connection_last_synced,
    })
}

/// Mengembalikan `None` bila pool berhasil dibuka, atau jenis kegagalan
/// terakhir supaya pemanggil bisa memutuskan tindakan pemulihan.
pub(crate) fn initialize_database(tabular: &mut window_egui::Tabular) -> Option<SqliteFailureKind> {
    initialize_database_impl(tabular, true)
}

/// `allow_corrupt_reset = false` dipakai untuk percobaan kedua setelah file
/// rusak disisihkan, supaya tidak ada rekursi tanpa akhir.
fn initialize_database_impl(
    tabular: &mut window_egui::Tabular,
    allow_corrupt_reset: bool,
) -> Option<SqliteFailureKind> {
    crate::log_startup_step("initialize_database started");
    // Ensure app directories exist
    if let Err(e) = directory::ensure_app_directories() {
        error!("Failed to create app directories: {}", e);
        return Some(SqliteFailureKind::Other);
    }
    crate::log_startup_step("ensure_app_directories completed");

    // Initialize SQLite database
    let rt = tabular.get_runtime();
    crate::log_startup_step("connecting to connections.db SQLitePool");
    // Jenis kegagalan percobaan terakhir: menentukan apakah boleh mencoba lagi
    // (busy/locked) atau membuat ulang file (hanya bila benar-benar korup).
    let init_failure = std::cell::Cell::new(SqliteFailureKind::Other);
    let run_attempt = || {
        rt.block_on(async {
            // Get the data directory path
            let data_dir = directory::get_data_dir();
            let db_path = data_dir.join("connections.db");

            // Convert path to string and use file:// prefix for SQLite
            let db_path_str = db_path.to_string_lossy();
            let connection_string = format!("sqlite://{}?mode=rwc", db_path_str);
            let connect_opts = match <sqlx::sqlite::SqliteConnectOptions as std::str::FromStr>::from_str(&connection_string) {
                Ok(opts) => opts
                    .create_if_missing(true)
                    .journal_mode(sqlx::sqlite::SqliteJournalMode::Wal)
                    .synchronous(sqlx::sqlite::SqliteSynchronous::Normal)
                    .busy_timeout(std::time::Duration::from_secs(5)),
                Err(e) => {
                    error!("Invalid connections.db URL: {}", e);
                    return None;
                }
            };
            let pool = sqlx::sqlite::SqlitePoolOptions::new()
                .max_connections(5)
                .connect_with(connect_opts)
                .await;

            let pool = match pool {
                Ok(p) => Ok(p),
                Err(e) => {
                    let local_default_dir = crate::config::get_local_data_dir().join("data");
                    // Fallback ke folder lokal hanya untuk folder yang tidak bisa
                    // dipakai; DB yang terkunci atau korup jangan diam-diam
                    // diganti dengan DB lain yang kosong.
                    if data_dir != local_default_dir
                        && sqlite_failure_kind(&e) == SqliteFailureKind::Other
                    {
                        warn!(
                            "⚠️ Failed to connect to SQLite at {:?}: {}. Retrying with local container fallback {:?}",
                            data_dir, e, local_default_dir
                        );
                        note_local_db_fallback(&data_dir, &local_default_dir);
                        let _ = std::fs::create_dir_all(&local_default_dir);
                        let fallback_db = local_default_dir.join("connections.db");
                        let fallback_conn_str = format!("sqlite://{}?mode=rwc", fallback_db.to_string_lossy());
                        match <sqlx::sqlite::SqliteConnectOptions as std::str::FromStr>::from_str(&fallback_conn_str) {
                            Ok(opts) => {
                                let opts = opts
                                    .create_if_missing(true)
                                    .journal_mode(sqlx::sqlite::SqliteJournalMode::Wal)
                                    .synchronous(sqlx::sqlite::SqliteSynchronous::Normal)
                                    .busy_timeout(std::time::Duration::from_secs(5));
                                sqlx::sqlite::SqlitePoolOptions::new()
                                    .max_connections(5)
                                    .connect_with(opts)
                                    .await
                            }
                            Err(url_err) => Err(url_err),
                        }
                    } else {
                        Err(e)
                    }
                }
            };

            match pool {
                Ok(pool) => {
                    crate::log_startup_step("connections.db connected, verifying/creating tables");

                    // Create connections table
                    let create_connections_result = sqlx::query(
                        r#"
                        CREATE TABLE IF NOT EXISTS connections (
                            id INTEGER PRIMARY KEY AUTOINCREMENT,
                            name TEXT NOT NULL,
                            host TEXT NOT NULL,
                            port TEXT NOT NULL,
                            username TEXT NOT NULL,
                            password TEXT NOT NULL,
                            database_name TEXT NOT NULL,
                            connection_type TEXT NOT NULL,
                            folder TEXT DEFAULT NULL,
                            ssh_enabled INTEGER NOT NULL DEFAULT 0,
                            ssh_host TEXT NOT NULL DEFAULT '',
                            ssh_port TEXT NOT NULL DEFAULT '22',
                            ssh_username TEXT NOT NULL DEFAULT '',
                            ssh_auth_method TEXT NOT NULL DEFAULT 'key',
                            ssh_private_key TEXT NOT NULL DEFAULT '',
                            ssh_password TEXT NOT NULL DEFAULT '',
                            ssh_accept_unknown_host_keys INTEGER NOT NULL DEFAULT 0,
                            custom_views TEXT NOT NULL DEFAULT '[]'
                        )
                        "#
                    )
                    .execute(&pool)
                    .await;

                    // Add folder column if it doesn't exist (for existing databases)
                    let _ = sqlx::query(
                        "ALTER TABLE connections ADD COLUMN folder TEXT DEFAULT NULL"
                    )
                    .execute(&pool)
                    .await;

                    let _ = sqlx::query(
                        "ALTER TABLE connections ADD COLUMN ssh_enabled INTEGER NOT NULL DEFAULT 0"
                    )
                    .execute(&pool)
                    .await;

                    let _ = sqlx::query(
                        "ALTER TABLE connections ADD COLUMN ssh_host TEXT NOT NULL DEFAULT ''"
                    )
                    .execute(&pool)
                    .await;

                    let _ = sqlx::query(
                        "ALTER TABLE connections ADD COLUMN ssh_port TEXT NOT NULL DEFAULT '22'"
                    )
                    .execute(&pool)
                    .await;

                    let _ = sqlx::query(
                        "ALTER TABLE connections ADD COLUMN ssh_username TEXT NOT NULL DEFAULT ''"
                    )
                    .execute(&pool)
                    .await;

                    let _ = sqlx::query(
                        "ALTER TABLE connections ADD COLUMN custom_views TEXT NOT NULL DEFAULT '[]'"
                    )
                    .execute(&pool)
                    .await;

                    let _ = sqlx::query(
                        "ALTER TABLE connections ADD COLUMN ssh_auth_method TEXT NOT NULL DEFAULT 'key'"
                    )
                    .execute(&pool)
                    .await;

                    let _ = sqlx::query(
                        "ALTER TABLE connections ADD COLUMN ssh_private_key TEXT NOT NULL DEFAULT ''"
                    )
                    .execute(&pool)
                    .await;

                    let _ = sqlx::query(
                        "ALTER TABLE connections ADD COLUMN ssh_password TEXT NOT NULL DEFAULT ''"
                    )
                    .execute(&pool)
                    .await;

                    let _ = sqlx::query(
                        "ALTER TABLE connections ADD COLUMN ssh_accept_unknown_host_keys INTEGER NOT NULL DEFAULT 0"
                    )
                    .execute(&pool)
                    .await;

                    let _ = sqlx::query(
                        "ALTER TABLE connections ADD COLUMN replication_master_id INTEGER DEFAULT NULL"
                    )
                    .execute(&pool)
                    .await;

                    let _ = sqlx::query(
                        "ALTER TABLE connections ADD COLUMN ssh_jump_host TEXT NOT NULL DEFAULT ''"
                    )
                    .execute(&pool)
                    .await;

                    let _ = sqlx::query(
                        "ALTER TABLE connections ADD COLUMN ssl_enabled INTEGER NOT NULL DEFAULT 0"
                    )
                    .execute(&pool)
                    .await;

                    let _ = sqlx::query(
                        "ALTER TABLE connections ADD COLUMN ssl_ca_cert TEXT NOT NULL DEFAULT ''"
                    )
                    .execute(&pool)
                    .await;

                    let _ = sqlx::query(
                        "ALTER TABLE connections ADD COLUMN ssl_client_cert TEXT NOT NULL DEFAULT ''"
                    )
                    .execute(&pool)
                    .await;

                    let _ = sqlx::query(
                        "ALTER TABLE connections ADD COLUMN ssl_client_key TEXT NOT NULL DEFAULT ''"
                    )
                    .execute(&pool)
                    .await;

                    let _ = sqlx::query(
                        "ALTER TABLE connections ADD COLUMN ssl_key_passphrase TEXT NOT NULL DEFAULT ''"
                    )
                    .execute(&pool)
                    .await;

                    let _ = sqlx::query(
                        "ALTER TABLE connections ADD COLUMN ssl_verify_server INTEGER NOT NULL DEFAULT 1"
                    )
                    .execute(&pool)
                    .await;

                    let _ = sqlx::query(
                        "ALTER TABLE connections ADD COLUMN plugin_options TEXT NOT NULL DEFAULT '{}'"
                    )
                    .execute(&pool)
                    .await;

                    crate::connection_profiles::ensure_schema(&pool).await;

                    // Create standalone folder paths table (folders that exist without connections)
                    let _ = sqlx::query(
                        r#"
                        CREATE TABLE IF NOT EXISTS connection_folders (
                            path TEXT NOT NULL UNIQUE
                        )
                        "#
                    )
                    .execute(&pool)
                    .await;


                    // Create database cache table
                    let create_db_cache_result = sqlx::query(
                        r#"
                        CREATE TABLE IF NOT EXISTS database_cache (
                            id INTEGER PRIMARY KEY AUTOINCREMENT,
                            connection_id INTEGER NOT NULL,
                            database_name TEXT NOT NULL,
                            created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
                            FOREIGN KEY (connection_id) REFERENCES connections (id) ON DELETE CASCADE,
                            UNIQUE(connection_id, database_name)
                        )
                        "#
                    )
                    .execute(&pool)
                    .await;

                    // Create table cache table
                    let create_table_cache_result = sqlx::query(
                        r#"
                        CREATE TABLE IF NOT EXISTS table_cache (
                            id INTEGER PRIMARY KEY AUTOINCREMENT,
                            connection_id INTEGER NOT NULL,
                            database_name TEXT NOT NULL,
                            table_name TEXT NOT NULL,
                            table_type TEXT NOT NULL, -- 'table', 'view', 'procedure', etc.
                            created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
                            FOREIGN KEY (connection_id) REFERENCES connections (id) ON DELETE CASCADE,
                            UNIQUE(connection_id, database_name, table_name, table_type)
                        )
                        "#
                    )
                    .execute(&pool)
                    .await;

                    // Create column cache table
                    let create_column_cache_result = sqlx::query(
                        r#"
                        CREATE TABLE IF NOT EXISTS column_cache (
                            id INTEGER PRIMARY KEY AUTOINCREMENT,
                            connection_id INTEGER NOT NULL,
                            database_name TEXT NOT NULL,
                            table_name TEXT NOT NULL,
                            column_name TEXT NOT NULL,
                            data_type TEXT NOT NULL,
                            ordinal_position INTEGER NOT NULL,
                            -- New flags for schema insights
                            is_primary_key INTEGER NOT NULL DEFAULT 0, -- 0 = false, 1 = true
                            is_indexed INTEGER NOT NULL DEFAULT 0,     -- 0 = false, 1 = true
                            created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
                            FOREIGN KEY (connection_id) REFERENCES connections (id) ON DELETE CASCADE,
                            UNIQUE(connection_id, database_name, table_name, column_name)
                        )
                        "#
                    )
                    .execute(&pool)
                    .await;

                    // Create query history table
                    let create_history_result = sqlx::query(
                        r#"
                        CREATE TABLE IF NOT EXISTS query_history (
                            id INTEGER PRIMARY KEY AUTOINCREMENT,
                            query_text TEXT NOT NULL,
                            connection_id INTEGER NOT NULL,
                            connection_name TEXT NOT NULL,
                            executed_at DATETIME DEFAULT CURRENT_TIMESTAMP,
                            FOREIGN KEY (connection_id) REFERENCES connections (id) ON DELETE CASCADE
                        )
                        "#
                    )
                    .execute(&pool)
                    .await;

                    // Create row cache table for cached table data (first 100 rows)
                    let create_row_cache_result = sqlx::query(
                        r#"
                        CREATE TABLE IF NOT EXISTS row_cache (
                            id INTEGER PRIMARY KEY AUTOINCREMENT,
                            connection_id INTEGER NOT NULL,
                            database_name TEXT NOT NULL,
                            table_name TEXT NOT NULL,
                            headers_json TEXT NOT NULL,
                            rows_json TEXT NOT NULL,
                            updated_at DATETIME DEFAULT CURRENT_TIMESTAMP,
                            FOREIGN KEY (connection_id) REFERENCES connections (id) ON DELETE CASCADE,
                            UNIQUE(connection_id, database_name, table_name)
                        )
                        "#
                    )
                    .execute(&pool)
                    .await;

                    // Create index cache table for cached index metadata
                    let create_index_cache_result = sqlx::query(
                        r#"
                        CREATE TABLE IF NOT EXISTS index_cache (
                            id INTEGER PRIMARY KEY AUTOINCREMENT,
                            connection_id INTEGER NOT NULL,
                            database_name TEXT NOT NULL,
                            table_name TEXT NOT NULL,
                            index_name TEXT NOT NULL,
                            method TEXT NULL,
                            is_unique INTEGER NOT NULL DEFAULT 0,
                            columns_json TEXT NOT NULL DEFAULT '[]',
                            created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
                            FOREIGN KEY (connection_id) REFERENCES connections (id) ON DELETE CASCADE,
                            UNIQUE(connection_id, database_name, table_name, index_name)
                        )
                        "#
                    )
                    .execute(&pool)
                    .await;

                    // Create partition cache table for cached partition metadata
                    let create_partition_cache_result = sqlx::query(
                        r#"
                        CREATE TABLE IF NOT EXISTS partition_cache (
                            id INTEGER PRIMARY KEY AUTOINCREMENT,
                            connection_id INTEGER NOT NULL,
                            database_name TEXT NOT NULL,
                            table_name TEXT NOT NULL,
                            partition_name TEXT NOT NULL,
                            partition_type TEXT NULL,
                            partition_expression TEXT NULL,
                            subpartition_type TEXT NULL,
                            created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
                            FOREIGN KEY (connection_id) REFERENCES connections (id) ON DELETE CASCADE,
                            UNIQUE(connection_id, database_name, table_name, partition_name)
                        )
                        "#
                    )
                    .execute(&pool)
                    .await;

                    // Create foreign key cache table for SQL-editor autocomplete (JOIN ON suggestions)
                    let create_fk_cache_result = sqlx::query(
                        r#"
                        CREATE TABLE IF NOT EXISTS foreign_key_cache (
                            id INTEGER PRIMARY KEY AUTOINCREMENT,
                            connection_id INTEGER NOT NULL,
                            database_name TEXT NOT NULL,
                            table_name TEXT NOT NULL,
                            column_name TEXT NOT NULL,
                            referenced_table_name TEXT NOT NULL,
                            referenced_column_name TEXT NOT NULL,
                            constraint_name TEXT NOT NULL DEFAULT '',
                            created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
                            FOREIGN KEY (connection_id) REFERENCES connections (id) ON DELETE CASCADE,
                            UNIQUE(connection_id, database_name, table_name, column_name, referenced_table_name, referenced_column_name)
                        )
                        "#
                    )
                    .execute(&pool)
                    .await;

                    // Create connection sync cache table
                    let create_sync_cache_result = sqlx::query(
                        r#"
                        CREATE TABLE IF NOT EXISTS connection_sync_cache (
                            connection_id INTEGER PRIMARY KEY,
                            last_synced_at DATETIME NOT NULL,
                            FOREIGN KEY (connection_id) REFERENCES connections (id) ON DELETE CASCADE
                        )
                        "#
                    )
                    .execute(&pool)
                    .await;

                    // Log exactly which table(s) failed instead of a vague message.
                    let mut startup_corruption_detected = false;
                    let mut startup_busy_detected = false;
                    for (name, res) in [
                        ("connections", &create_connections_result),
                        ("database_cache", &create_db_cache_result),
                        ("table_cache", &create_table_cache_result),
                        ("column_cache", &create_column_cache_result),
                        ("query_history", &create_history_result),
                        ("row_cache", &create_row_cache_result),
                        ("index_cache", &create_index_cache_result),
                        ("partition_cache", &create_partition_cache_result),
                        ("fk_cache", &create_fk_cache_result),
                        ("sync_cache", &create_sync_cache_result),
                    ] {
                        if let Err(e) = res {
                            warn!("Failed to create/verify table '{}': {}", name, e);
                            match sqlite_failure_kind(e) {
                                SqliteFailureKind::Corrupt => startup_corruption_detected = true,
                                SqliteFailureKind::Busy => startup_busy_detected = true,
                                SqliteFailureKind::Other => {}
                            }
                        }
                    }

                    if startup_corruption_detected {
                        warn!("⚠️ [init_db] SQLite database corruption detected during startup table verification!");
                    }

                    // The pool is usable as long as the essential `connections` table exists.
                    if create_connections_result.is_ok() && !startup_corruption_detected {
                        Some(pool)
                    } else if startup_corruption_detected {
                        error!("[DB] connections.db image is corrupted on disk");
                        init_failure.set(SqliteFailureKind::Corrupt);
                        pool.close().await;
                        None
                    } else {
                        error!("[DB] essential table 'connections' could not be created or verified; connections.db is left untouched");
                        init_failure.set(if startup_busy_detected {
                            SqliteFailureKind::Busy
                        } else {
                            SqliteFailureKind::Other
                        });
                        pool.close().await;
                        None
                    }
                },
                Err(e) => {
                    error!("Database connection failed: {}", e);
                    init_failure.set(sqlite_failure_kind(&e));
                    None
                }
            }
        })
    };

    // Busy/locked (mis. `tabular mcp` sedang memegang write lock) bersifat
    // sementara: coba lagi dengan jeda, jangan pernah menyentuh filenya.
    let mut pool_result = None;
    for attempt in 0..DB_INIT_MAX_ATTEMPTS {
        init_failure.set(SqliteFailureKind::Other);
        pool_result = run_attempt();
        if pool_result.is_some() || init_failure.get() != SqliteFailureKind::Busy {
            break;
        }
        if attempt + 1 < DB_INIT_MAX_ATTEMPTS {
            let delay = std::time::Duration::from_millis(250 * (1u64 << attempt));
            warn!(
                "[DB] connections.db is busy/locked (attempt {}/{}); retrying in {:?}",
                attempt + 1,
                DB_INIT_MAX_ATTEMPTS,
                delay
            );
            std::thread::sleep(delay);
        }
    }

    if let Some(pool) = pool_result {
        tabular.set_db_pool(Some(Arc::new(pool)));
        crate::log_startup_step("running column_cache / teams migrations");
        // Best-effort migrations for new columns (idempotent): add flags to column_cache
        // Ignore errors if columns already exist
        if let Some(ref pool) = tabular.db_pool {
            rt.block_on(async {
                let _ = sqlx::query(
                    "ALTER TABLE column_cache ADD COLUMN is_primary_key INTEGER NOT NULL DEFAULT 0",
                )
                .execute(pool.as_ref())
                .await;
                let _ = sqlx::query(
                    "ALTER TABLE column_cache ADD COLUMN is_indexed INTEGER NOT NULL DEFAULT 0",
                )
                .execute(pool.as_ref())
                .await;
                ensure_table_group_schema(pool.as_ref()).await;
                let _ = crate::sync::sync_teams_cache::init_teams_cache_tables(pool.as_ref()).await;
            });
        }
        crate::log_startup_step("calling load_connections");
        // Load existing connections from database
        load_connections(tabular);
        crate::log_startup_step("calling load_connection_folders");
        // Load standalone folder paths
        load_connection_folders(tabular);
        crate::log_startup_step("calling sidebar_history::load_query_history");
        // Load query history from database
        sidebar_history::load_query_history(tabular);
        crate::log_startup_step("loading cached teams/members/shares");

        // Load cached Teams, Members, and Shared Folders from SQLite
        if let Some(ref pool) = tabular.db_pool.clone() {
            let teams = rt.block_on(crate::sync::sync_teams_cache::load_teams_from_cache(
                pool.as_ref(),
            ));
            let members = rt.block_on(crate::sync::sync_teams_cache::load_team_members_from_cache(
                pool.as_ref(),
            ));
            let shares = rt.block_on(
                crate::sync::sync_teams_cache::load_shared_folders_from_cache(pool.as_ref()),
            );
            if !teams.is_empty() {
                tabular.teams = teams;
            }
            if !members.is_empty() {
                tabular.team_members = members;
            }
            if !shares.is_empty() {
                tabular.shared_folders_cache = shares;
            }

            // Load connection sync timestamps
            let rows = rt.block_on(async {
                sqlx::query_as::<_, (i64, String)>(
                    "SELECT connection_id, last_synced_at FROM connection_sync_cache",
                )
                .fetch_all(pool.as_ref())
                .await
                .unwrap_or_default()
            });
            for (id, ts_str) in rows {
                let dt_opt = chrono::DateTime::parse_from_rfc3339(&ts_str)
                    .map(|dt| dt.with_timezone(&chrono::Utc))
                    .ok()
                    .or_else(|| {
                        chrono::NaiveDateTime::parse_from_str(&ts_str, "%Y-%m-%d %H:%M:%S")
                            .map(|ndt| ndt.and_utc())
                            .ok()
                    });
                if let Some(dt) = dt_opt {
                    tabular.connection_last_synced.insert(id, dt);
                }
            }
        }
        crate::log_startup_step("initialize_database completed successfully");
        None
    } else {
        let data_dir = directory::get_data_dir();
        let db_path = data_dir.join("connections.db");
        let failure = init_failure.get();
        match failure {
            // Hanya korupsi sungguhan yang boleh memicu pembuatan ulang file.
            SqliteFailureKind::Corrupt if allow_corrupt_reset && db_path.exists() => {
                match backup_sqlite_files(&db_path) {
                    Ok(backup_path) => {
                        warn!(
                            "[DB] connections.db is corrupted; backed up to {:?} and recreating a fresh database",
                            backup_path
                        );
                        tabular.toasts.warning(format!(
                            "The local database was corrupted and has been recreated. The damaged file was kept at {}.",
                            backup_path.display()
                        ));
                        let _ = initialize_database_impl(tabular, false);
                        if tabular.db_pool.is_some() {
                            info!("[DB] created fresh connections.db after corruption recovery");
                        }
                    }
                    Err(e) => {
                        error!(
                            "[DB] connections.db is corrupted but could not be backed up ({}); leaving it in place",
                            e
                        );
                        tabular.toasts.error(format!(
                            "The local database is corrupted and could not be backed up: {}",
                            e
                        ));
                    }
                }
            }
            SqliteFailureKind::Corrupt => {
                error!("[DB] connections.db is still unusable after corruption recovery");
                tabular
                    .toasts
                    .error("The local database could not be recreated after corruption.");
            }
            SqliteFailureKind::Busy => {
                error!(
                    "[DB] connections.db stayed locked after {} attempts; the file was left untouched",
                    DB_INIT_MAX_ATTEMPTS
                );
                tabular.toasts.error(
                    "The local database is locked by another Tabular process. Close it (for example a running `tabular mcp`) and restart.",
                );
            }
            SqliteFailureKind::Other => {
                error!(
                    "[DB] connections.db could not be opened at {:?}; the file was left untouched",
                    db_path
                );
                tabular.toasts.error(
                    "The local database could not be opened (check disk space and file permissions). Your saved connections were not modified.",
                );
            }
        }
        // Pemulihan korupsi di atas bisa saja berhasil membuat pool baru.
        if tabular.db_pool.is_some() {
            None
        } else {
            Some(failure)
        }
    }
}

pub(crate) fn refresh_connections_tree(tabular: &mut window_egui::Tabular) {
    // Save current expansion states before rebuilding
    let expansion_states = save_tree_expansion_states(&tabular.items_tree);

    // Clear existing tree
    tabular.items_tree.clear();

    // Create folder structure for connections
    tabular.items_tree = create_connections_folder_structure(tabular);

    // Restore expansion states
    restore_tree_expansion_states(&mut tabular.items_tree, &expansion_states);
}

// Helper to save expansion states recursively
fn save_tree_expansion_states(
    tree: &[models::structs::TreeNode],
) -> std::collections::HashMap<String, bool> {
    let mut states = std::collections::HashMap::new();

    fn collect_states(
        node: &models::structs::TreeNode,
        states: &mut std::collections::HashMap<String, bool>,
        path: String,
    ) {
        if node.is_expanded {
            states.insert(path.clone(), true);
        }
        for child in &node.children {
            let child_path = if path.is_empty() {
                child.name.clone()
            } else {
                format!("{}>{}", path, child.name)
            };
            collect_states(child, states, child_path);
        }
    }

    for node in tree {
        collect_states(node, &mut states, node.name.clone());
    }

    states
}

// Helper to restore expansion states recursively
fn restore_tree_expansion_states(
    tree: &mut [models::structs::TreeNode],
    states: &std::collections::HashMap<String, bool>,
) {
    fn restore_states(
        node: &mut models::structs::TreeNode,
        states: &std::collections::HashMap<String, bool>,
        path: String,
    ) {
        if let Some(&expanded) = states.get(&path) {
            node.is_expanded = expanded;
        }
        for child in &mut node.children {
            let child_path = if path.is_empty() {
                child.name.clone()
            } else {
                format!("{}>{}", path, child.name)
            };
            restore_states(child, states, child_path);
        }
    }

    for node in tree {
        restore_states(node, states, node.name.clone());
    }
}

// Incremental update: Update an existing connection in the tree
pub(crate) fn update_connection_in_tree(
    tabular: &mut window_egui::Tabular,
    connection: &models::structs::ConnectionConfig,
) {
    if let Some(id) = connection.id {
        let new_folder = connection
            .folder
            .as_ref()
            .unwrap_or(&"Default".to_string())
            .clone();

        let new_display_name = connection.name.clone();

        // Find and remove the old node (might be in different folder)
        let mut old_node_state: Option<(models::structs::TreeNode, String)> = None;

        for folder in &mut tabular.items_tree {
            if let Some(pos) = folder
                .children
                .iter()
                .position(|n| n.connection_id == Some(id))
            {
                old_node_state = Some((folder.children.remove(pos), folder.name.clone()));
                break;
            }
        }

        // Create updated node, preserving expansion state
        let mut updated_node = models::structs::TreeNode::new_connection(new_display_name, id);
        if let Some((old_node, old_folder)) = old_node_state {
            // Preserve expansion state and children if expanded
            updated_node.is_expanded = old_node.is_expanded;
            updated_node.is_loaded = old_node.is_loaded;
            updated_node.children = old_node.children;

            // Add to the new folder
            if let Some(folder) = tabular.items_tree.iter_mut().find(|n| n.name == new_folder) {
                folder.children.push(updated_node);
                sort_connections_in_folder(folder, &tabular.connections);
            } else {
                // Create new folder if it doesn't exist
                let mut new_folder_node = models::structs::TreeNode::new(
                    new_folder.clone(),
                    models::enums::NodeType::CustomFolder,
                );
                new_folder_node.children.push(updated_node);
                tabular.items_tree.push(new_folder_node);

                // Re-sort folders
                tabular.items_tree.sort_by(|a, b| {
                    if a.name == "Default" {
                        std::cmp::Ordering::Less
                    } else if b.name == "Default" {
                        std::cmp::Ordering::Greater
                    } else {
                        a.name.cmp(&b.name)
                    }
                });
            }

            // Clean up empty folder if old folder is now empty
            if old_folder != new_folder
                && let Some(pos) = tabular
                    .items_tree
                    .iter()
                    .position(|f| f.name == old_folder && f.children.is_empty())
            {
                tabular.items_tree.remove(pos);
            }
        }
    }
}

// Incremental update: Remove a connection from the tree
pub(crate) fn remove_connection_from_tree(tabular: &mut window_egui::Tabular, connection_id: i64) {
    // Find and remove the connection node
    for folder in &mut tabular.items_tree {
        if let Some(pos) = folder
            .children
            .iter()
            .position(|n| n.connection_id == Some(connection_id))
        {
            folder.children.remove(pos);
            break;
        }
    }

    // Remove empty folders (except Default)
    tabular
        .items_tree
        .retain(|folder| !folder.children.is_empty() || folder.name == "Default");
}

pub fn get_default_dba_views(
    driver: &models::enums::DatabaseType,
) -> Vec<(&'static str, models::enums::NodeType, &'static str)> {
    use models::enums::{DatabaseType, NodeType};
    match driver {
        DatabaseType::MySQL => vec![
            (
                "Users",
                NodeType::UsersFolder,
                "SELECT Host, User, plugin, account_locked, password_expired, password_last_changed FROM mysql.user ORDER BY User, Host;",
            ),
            (
                "Privileges",
                NodeType::PrivilegesFolder,
                "SELECT GRANTEE, PRIVILEGE_TYPE, IS_GRANTABLE FROM INFORMATION_SCHEMA.USER_PRIVILEGES ORDER BY GRANTEE, PRIVILEGE_TYPE;",
            ),
            (
                "Processes",
                NodeType::ProcessesFolder,
                "SHOW FULL PROCESSLIST;",
            ),
            ("Status", NodeType::StatusFolder, "SHOW GLOBAL STATUS;"),
            (
                "Blocked Query",
                NodeType::BlockedQueriesFolder,
                "SELECT * FROM information_schema.PROCESSLIST WHERE STATE LIKE '%lock%';",
            ),
            (
                "Replication Status",
                NodeType::ReplicationStatusFolder,
                "SHOW REPLICA STATUS;",
            ),
            (
                "Master Status",
                NodeType::MasterStatusFolder,
                "SHOW MASTER STATUS;",
            ),
            (
                "User Active",
                NodeType::MetricsUserActiveFolder,
                "SELECT USER, COUNT(*) AS session_count FROM information_schema.PROCESSLIST GROUP BY USER ORDER BY session_count DESC;",
            ),
        ],
        DatabaseType::PostgreSQL => vec![
            (
                "Users",
                NodeType::UsersFolder,
                "SELECT usename AS user, usesysid, usecreatedb, usesuper FROM pg_user ORDER BY usename;",
            ),
            (
                "Privileges",
                NodeType::PrivilegesFolder,
                "SELECT grantee, table_catalog, table_schema, table_name, privilege_type FROM information_schema.table_privileges ORDER BY grantee, table_schema, table_name;",
            ),
            (
                "Processes",
                NodeType::ProcessesFolder,
                "SELECT pid, usename, application_name, client_addr, state, query_start, query FROM pg_stat_activity ORDER BY query_start DESC NULLS LAST;",
            ),
            (
                "Status",
                NodeType::StatusFolder,
                "SELECT name, setting FROM pg_settings ORDER BY name;",
            ),
            (
                "Blocked Query",
                NodeType::BlockedQueriesFolder,
                "SELECT\n    blocked.pid AS blocked_pid,\n    blocked.usename AS blocked_user,\n    blocked.application_name AS blocked_app,\n    blocked.client_addr AS blocked_client,\n    blocked.wait_event_type,\n    blocked.wait_event,\n    blocked.query_start AS blocked_query_start,\n    blocked.query AS blocked_query,\n    blocking.pid AS blocking_pid,\n    blocking.usename AS blocking_user,\n    blocking.application_name AS blocking_app,\n    blocking.client_addr AS blocking_client,\n    blocking.query_start AS blocking_query_start,\n    blocking.query AS blocking_query\nFROM pg_stat_activity blocked\nJOIN pg_locks blocked_locks ON blocked.pid = blocked_locks.pid AND NOT blocked_locks.granted\nJOIN pg_locks blocking_locks ON blocking_locks.locktype = blocked_locks.locktype\n    AND blocking_locks.database IS NOT DISTINCT FROM blocked_locks.database\n    AND blocking_locks.relation IS NOT DISTINCT FROM blocked_locks.relation\n    AND blocking_locks.page IS NOT DISTINCT FROM blocked_locks.page\n    AND blocking_locks.tuple IS NOT DISTINCT FROM blocked_locks.tuple\n    AND blocking_locks.virtualxid IS NOT DISTINCT FROM blocked_locks.virtualxid\n    AND blocking_locks.transactionid IS NOT DISTINCT FROM blocked_locks.transactionid\n    AND blocking_locks.classid IS NOT DISTINCT FROM blocked_locks.classid\n    AND blocking_locks.objid IS NOT DISTINCT FROM blocked_locks.objid\n    AND blocking_locks.objsubid IS NOT DISTINCT FROM blocked_locks.objsubid\nJOIN pg_stat_activity blocking ON blocking.pid = blocking_locks.pid\nWHERE blocked.wait_event_type IS NOT NULL\nORDER BY blocked.query_start;",
            ),
            (
                "User Active",
                NodeType::MetricsUserActiveFolder,
                "SELECT usename AS user, COUNT(*) AS session_count FROM pg_stat_activity GROUP BY usename ORDER BY session_count DESC;",
            ),
        ],
        DatabaseType::MsSQL => vec![
            (
                "Users",
                NodeType::UsersFolder,
                "SELECT name, type_desc, create_date, modify_date FROM sys.server_principals WHERE type IN ('S','U','G') AND name NOT LIKE '##MS_%' ORDER BY name;",
            ),
            (
                "Privileges",
                NodeType::PrivilegesFolder,
                "SELECT dp.name AS principal_name, sp.permission_name, sp.state_desc FROM sys.server_permissions sp JOIN sys.server_principals dp ON sp.grantee_principal_id = dp.principal_id ORDER BY dp.name, sp.permission_name;",
            ),
            (
                "Processes",
                NodeType::ProcessesFolder,
                "SELECT session_id, login_name, host_name, status, program_name, cpu_time, memory_usage FROM sys.dm_exec_sessions ORDER BY cpu_time DESC;",
            ),
            (
                "Status",
                NodeType::StatusFolder,
                "SELECT TOP 200 counter_name, instance_name, cntr_value FROM sys.dm_os_performance_counters ORDER BY counter_name;",
            ),
            (
                "Blocked Query",
                NodeType::BlockedQueriesFolder,
                "SELECT\n    blocked_req.session_id AS blocked_session_id,\n    blocked.login_name AS blocked_login,\n    blocked.status AS blocked_status,\n    blocked_req.wait_time AS blocked_wait_ms,\n    blocked_req.last_wait_type AS blocked_last_wait_type,\n    DB_NAME(blocked_req.database_id) AS database_name,\n    blocked_text.text AS blocked_query,\n    blocked_req.blocking_session_id AS blocking_session_id,\n    blocking.login_name AS blocking_login,\n    blocking.status AS blocking_status,\n    blocking_text.text AS blocking_query\nFROM sys.dm_exec_requests blocked_req\nJOIN sys.dm_exec_sessions blocked ON blocked_req.session_id = blocked.session_id\nLEFT JOIN sys.dm_exec_sessions blocking ON blocked_req.blocking_session_id = blocking.session_id\nLEFT JOIN sys.dm_exec_requests blocking_req ON blocked_req.blocking_session_id = blocking_req.session_id\nOUTER APPLY sys.dm_exec_sql_text(blocked_req.sql_handle) AS blocked_text\nOUTER APPLY sys.dm_exec_sql_text(blocking_req.sql_handle) AS blocking_text\nWHERE blocked_req.blocking_session_id <> 0\nORDER BY blocked_req.wait_time DESC;",
            ),
            (
                "User Active",
                NodeType::MetricsUserActiveFolder,
                "SELECT login_name AS [user], COUNT(*) AS session_count FROM sys.dm_exec_sessions GROUP BY login_name ORDER BY session_count DESC;",
            ),
        ],
        _ => vec![],
    }
}

/// Normalizes a folder path: strips leading/trailing slashes, collapses empty segments.
/// Returns "Default" for empty/None paths.
fn normalize_folder_path(path: Option<&str>) -> String {
    let raw = path.unwrap_or("Default");
    let trimmed = raw.trim();
    let segs: Vec<&str> = trimmed.split('/').filter(|s| !s.is_empty()).collect();
    if segs.is_empty() {
        "Default".to_string()
    } else {
        segs.join("/")
    }
}

/// Recursively builds subfolder/connection nodes under `folder_base`.
/// `folder_base` is the normalized path to the folder being built (e.g. "Work/Production").
/// `all_connections` are connections whose normalized paths start with (or equal) `folder_base`.
/// Depth limit prevents any chance of infinite recursion.
fn build_folder_nodes_for_level(
    all_connections: &[&models::structs::ConnectionConfig],
    folder_base: &str,
    depth: usize,
) -> Vec<models::structs::TreeNode> {
    if depth > 20 {
        // Safety fallback: treat all remaining as direct connections
        return all_connections
            .iter()
            .filter_map(|conn| {
                conn.id
                    .map(|id| models::structs::TreeNode::new_connection(conn.name.clone(), id))
            })
            .collect();
    }

    let mut direct: Vec<(
        models::structs::TreeNode,
        models::enums::DatabaseType,
        String,
    )> = Vec::new();
    let mut sub_groups: std::collections::HashMap<String, Vec<&models::structs::ConnectionConfig>> =
        std::collections::HashMap::new();

    for conn in all_connections {
        // Always normalize — removes any leading/trailing slashes in stored data
        let full_path = normalize_folder_path(conn.folder.as_deref());

        // Compute the path relative to folder_base
        let relative: String = if full_path == folder_base {
            // Connection lives directly in this folder
            String::new()
        } else if folder_base.is_empty() {
            // We are at the root level
            full_path.clone()
        } else if let Some(rest) = full_path.strip_prefix(&format!("{}/", folder_base)) {
            rest.to_string()
        } else {
            // Not under this folder_base — treat as direct child (defensive)
            String::new()
        };

        if relative.is_empty() {
            if let Some(id) = conn.id {
                let node = models::structs::TreeNode::new_connection(conn.name.clone(), id);
                direct.push((node, conn.connection_type.clone(), conn.name.clone()));
            }
        } else {
            // Find the FIRST non-empty segment (guards against paths like "/foo")
            if let Some(seg) = relative.split('/').find(|s| !s.is_empty()) {
                sub_groups.entry(seg.to_string()).or_default().push(conn);
            } else {
                // No valid segment found; fall back to direct child
                if let Some(id) = conn.id {
                    let node = models::structs::TreeNode::new_connection(conn.name.clone(), id);
                    direct.push((node, conn.connection_type.clone(), conn.name.clone()));
                }
            }
        }
    }

    // Sort direct connections: by DB type order, then name
    direct.sort_by(
        |a, b| match database_type_order(&a.1).cmp(&database_type_order(&b.1)) {
            std::cmp::Ordering::Equal => a.2.cmp(&b.2),
            other => other,
        },
    );
    let connections_vec: Vec<models::structs::TreeNode> =
        direct.into_iter().map(|(n, _, _)| n).collect();

    // Build subfolder nodes (sorted alphabetically), then append direct connections
    let mut subfolder_nodes: Vec<models::structs::TreeNode> = sub_groups
        .into_iter()
        .map(|(seg, conns)| {
            let child_base = if folder_base.is_empty() {
                seg.clone()
            } else {
                format!("{}/{}", folder_base, seg)
            };
            let mut subfolder =
                models::structs::TreeNode::new(seg.clone(), models::enums::NodeType::CustomFolder);
            subfolder.is_expanded = false;
            subfolder.file_path = Some(child_base.clone());
            subfolder.children = build_folder_nodes_for_level(&conns, &child_base, depth + 1);
            subfolder
        })
        .collect();
    subfolder_nodes.sort_by(|a, b| a.name.cmp(&b.name));
    subfolder_nodes.extend(connections_vec);
    subfolder_nodes
}

/// Ensures a full folder path exists in the tree, inserting empty CustomFolder nodes as needed.
/// `full_path` is a normalized path like "Work/Sub/Empty".
/// `current_prefix` is the path of the current level ("" at root).
fn ensure_folder_exists_in_tree(
    nodes: &mut Vec<models::structs::TreeNode>,
    full_path: &str,
    current_prefix: &str,
) {
    let relative = if current_prefix.is_empty() {
        full_path.to_string()
    } else {
        match full_path.strip_prefix(&format!("{}/", current_prefix)) {
            Some(rest) => rest.to_string(),
            None => return, // not under this prefix
        }
    };

    let seg = match relative.split('/').find(|s| !s.is_empty()) {
        Some(s) => s,
        None => return,
    };

    let node_path = if current_prefix.is_empty() {
        seg.to_string()
    } else {
        format!("{}/{}", current_prefix, seg)
    };

    let pos = nodes
        .iter()
        .position(|n| n.name == seg && n.node_type == models::enums::NodeType::CustomFolder);

    let idx = match pos {
        Some(i) => i,
        None => {
            let mut node = models::structs::TreeNode::new(
                seg.to_string(),
                models::enums::NodeType::CustomFolder,
            );
            node.is_expanded = false;
            node.file_path = Some(node_path.clone());
            nodes.push(node);
            nodes.len() - 1
        }
    };

    if nodes[idx].file_path.is_none() {
        nodes[idx].file_path = Some(node_path.clone());
    }

    // Recurse if there's still more path to create
    if node_path != full_path {
        let children = std::mem::take(&mut nodes[idx].children);
        let mut children = children;
        ensure_folder_exists_in_tree(&mut children, full_path, &node_path);
        nodes[idx].children = children;
    }
}

pub(crate) fn create_connections_folder_structure(
    tabular: &mut window_egui::Tabular,
) -> Vec<models::structs::TreeNode> {
    // Group connections by the top-level folder segment
    let mut root_groups: std::collections::HashMap<
        String,
        Vec<&models::structs::ConnectionConfig>,
    > = std::collections::HashMap::new();

    for conn in &tabular.connections {
        let full_path = normalize_folder_path(conn.folder.as_deref());
        // Top-level segment — guaranteed non-empty after normalize_folder_path
        let top = full_path
            .split('/')
            .find(|s| !s.is_empty())
            .unwrap_or("Default")
            .to_string();
        root_groups.entry(top).or_default().push(conn);
    }

    let mut result: Vec<models::structs::TreeNode> = root_groups
        .into_iter()
        .filter(|(_, conns)| !conns.is_empty())
        .map(|(folder_name, conns)| {
            let mut folder_node = models::structs::TreeNode::new(
                folder_name.clone(),
                models::enums::NodeType::CustomFolder,
            );
            folder_node.is_expanded = true;
            folder_node.file_path = Some(folder_name.clone());
            folder_node.children = build_folder_nodes_for_level(&conns, &folder_name, 0);
            folder_node
        })
        .collect();

    // Sort folders alphabetically, putting "Default" first
    result.sort_by(|a, b| {
        if a.name == "Default" {
            std::cmp::Ordering::Less
        } else if b.name == "Default" {
            std::cmp::Ordering::Greater
        } else {
            a.name.cmp(&b.name)
        }
    });

    // Inject standalone (empty) folder paths so they appear even without connections
    let standalone_folders = tabular.connection_folders.clone();
    for folder_path in &standalone_folders {
        let normalized = normalize_folder_path(Some(folder_path));
        if normalized == "Default" {
            continue;
        }
        ensure_folder_exists_in_tree(&mut result, &normalized, "");
    }
    // Re-sort after injecting standalone folders (they may have added new top-level entries)
    result.sort_by(|a, b| {
        if a.name == "Default" {
            std::cmp::Ordering::Less
        } else if b.name == "Default" {
            std::cmp::Ordering::Greater
        } else {
            a.name.cmp(&b.name)
        }
    });

    if result.is_empty() {
        debug!("No connections found, returning empty tree");
    }

    result
}

pub(crate) fn render_create_subfolder_dialog(
    tabular: &mut window_egui::Tabular,
    ctx: &egui::Context,
) {
    if !tabular.show_create_subfolder_dialog {
        return;
    }
    let mut open = true;
    let parent = tabular.subfolder_parent_path.clone();
    let title = if parent.is_empty() {
        "Create New Folder".to_string()
    } else {
        format!("Create Subfolder in \"{}\"", parent)
    };
    crate::window_egui::style::render_modal_backdrop(
        ctx,
        "modal_create_subfolder",
        tabular.show_create_subfolder_dialog,
    );
    let mut close_dialog = false;

    egui::Window::new(&title)
        .title_bar(false)
        .frame(crate::window_egui::style::modal_window_frame(ctx))
        .resizable(false)
        .default_width(340.0)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .collapsible(false)
        .open(&mut open)
        .show(ctx, |ui| {
            crate::window_egui::style::render_modal_header(ui, &title, &mut close_dialog);

            crate::window_egui::style::modal_card_frame(ui.ctx()).show(ui, |ui| {
                ui.label("Folder name:");
                let resp = ui.text_edit_singleline(&mut tabular.new_subfolder_name);
                resp.request_focus();
            });

            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let ok = !tabular.new_subfolder_name.trim().is_empty();
                ui.add_enabled_ui(ok, |ui| {
                    if ui.button("Create Folder").clicked() {
                        let path = if tabular.subfolder_parent_path.is_empty() {
                            // Top-level folder: just use the name directly
                            tabular.new_subfolder_name.trim().to_string()
                        } else {
                            format!(
                                "{}/{}",
                                tabular.subfolder_parent_path.trim_end_matches('/'),
                                tabular.new_subfolder_name.trim()
                            )
                        };
                        save_connection_folder(tabular, &path);
                        refresh_connections_tree(tabular);
                        tabular.show_create_subfolder_dialog = false;
                        tabular.new_subfolder_name.clear();
                    }
                });
            });
        });
    if !open || close_dialog {
        tabular.show_create_subfolder_dialog = false;
        tabular.new_subfolder_name.clear();
    }
}

pub(crate) fn render_rename_connection_folder_dialog(
    tabular: &mut window_egui::Tabular,
    ctx: &egui::Context,
) {
    let Some((folder_path, current_name, mut edit_name)) =
        tabular.pending_rename_connection_folder.clone()
    else {
        return;
    };

    let mut close_dialog = false;
    let mut confirm_rename = false;

    crate::window_egui::style::render_modal_backdrop(ctx, "modal_rename_connection_folder", true);

    egui::Window::new("Rename Connection Folder")
        .title_bar(false)
        .frame(crate::window_egui::style::modal_window_frame(ctx))
        .resizable(false)
        .default_width(340.0)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .collapsible(false)
        .show(ctx, |ui| {
            crate::window_egui::style::render_modal_header(
                ui,
                "✏️ Rename Folder",
                &mut close_dialog,
            );

            crate::window_egui::style::modal_card_frame(ui.ctx()).show(ui, |ui| {
                ui.label(format!("Current folder: {}", current_name));
                ui.add_space(4.0);

                ui.label("New folder name:");
                let resp = ui.text_edit_singleline(&mut edit_name);
                resp.request_focus();

                if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    confirm_rename = true;
                    close_dialog = true;
                }
            });

            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let trimmed = edit_name.trim();
                let valid = !trimmed.is_empty()
                    && trimmed != current_name
                    && !trimmed.contains('/')
                    && trimmed != "Default";
                ui.add_enabled_ui(valid, |ui| {
                    if ui.button("Rename").clicked() {
                        confirm_rename = true;
                        close_dialog = true;
                    }
                });
            });
        });

    if confirm_rename {
        let trimmed = edit_name.trim().to_string();
        if !trimmed.is_empty() && trimmed != current_name {
            if let Err(e) = rename_connection_folder(tabular, &folder_path, &trimmed) {
                tabular.toasts.error(e);
            }
        }
        tabular.pending_rename_connection_folder = None;
    } else if close_dialog {
        tabular.pending_rename_connection_folder = None;
    } else {
        tabular.pending_rename_connection_folder = Some((folder_path, current_name, edit_name));
    }
}

/// Jumlah percobaan membuka `connections.db` saat file sedang busy/locked.
const DB_INIT_MAX_ATTEMPTS: u32 = 3;

/// Penggolongan kegagalan SQLite untuk memutuskan tindakan pemulihan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SqliteFailureKind {
    /// Isi file benar-benar rusak (SQLITE_CORRUPT / SQLITE_NOTADB): satu-satunya
    /// kasus yang boleh memicu pembuatan ulang file.
    Corrupt,
    /// File sedang dikunci proses lain (SQLITE_BUSY / SQLITE_LOCKED): coba lagi.
    Busy,
    /// Lainnya (izin, disk penuh, I/O): file tidak boleh disentuh.
    Other,
}

/// Golongkan kegagalan dari kode hasil SQLite (boleh extended) dan pesannya.
pub(crate) fn classify_sqlite_failure(code: Option<&str>, message: &str) -> SqliteFailureKind {
    // Kode extended menyimpan kode utama di 8 bit terbawah.
    match code
        .and_then(|c| c.trim().parse::<u32>().ok())
        .map(|c| c & 0xff)
    {
        Some(11) | Some(26) => return SqliteFailureKind::Corrupt,
        Some(5) | Some(6) => return SqliteFailureKind::Busy,
        _ => {}
    }
    let msg = message.to_lowercase();
    if msg.contains("malformed")
        || msg.contains("not a database")
        || msg.contains("database corrupt")
        || msg.contains("database is corrupt")
    {
        SqliteFailureKind::Corrupt
    } else if msg.contains("database is locked")
        || msg.contains("database table is locked")
        || msg.contains("database is busy")
    {
        SqliteFailureKind::Busy
    } else {
        SqliteFailureKind::Other
    }
}

pub(crate) fn sqlite_failure_kind(e: &sqlx::Error) -> SqliteFailureKind {
    match e {
        sqlx::Error::Database(db_err) => {
            classify_sqlite_failure(db_err.code().as_deref(), db_err.message())
        }
        // Semua koneksi pool sedang dipakai/terkunci: sementara, bukan korup.
        sqlx::Error::PoolTimedOut => SqliteFailureKind::Busy,
        _ => SqliteFailureKind::Other,
    }
}

pub(crate) fn is_sqlite_corrupt(e: &sqlx::Error) -> bool {
    sqlite_failure_kind(e) == SqliteFailureKind::Corrupt
}

/// Pindahkan satu file; bila rename gagal (mis. beda volume) salin lalu hapus.
fn move_file_aside(from: &std::path::Path, to: &std::path::Path) -> std::io::Result<()> {
    if std::fs::rename(from, to).is_ok() {
        return Ok(());
    }
    std::fs::copy(from, to)?;
    std::fs::remove_file(from)
}

/// Sisihkan `connections.db` beserta `-wal` dan `-shm` sebagai satu kesatuan:
/// WAL bisa berisi transaksi yang belum di-checkpoint, jadi cadangan tanpa WAL
/// tidak lengkap, dan WAL lama di samping DB baru bisa merusak DB baru itu.
/// File utama tidak pernah dihapus bila cadangannya gagal dibuat.
pub(crate) fn backup_sqlite_files(
    db_path: &std::path::Path,
) -> std::io::Result<std::path::PathBuf> {
    let file_name = db_path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "connections.db".to_string());
    let timestamp = chrono::Local::now().format("%Y%m%d_%H%M%S%3f").to_string();
    let backup_path = db_path.with_file_name(format!("{}.corrupt_{}.bak", file_name, timestamp));

    move_file_aside(db_path, &backup_path)?;

    for suffix in ["-wal", "-shm"] {
        let side = db_path.with_file_name(format!("{}{}", file_name, suffix));
        if !side.exists() {
            continue;
        }
        // Nama `<backup>-wal` membuat cadangan tetap bisa dibuka SQLite.
        let side_backup = backup_path.with_file_name(format!(
            "{}{}",
            backup_path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default(),
            suffix
        ));
        if let Err(e) = move_file_aside(&side, &side_backup) {
            warn!("[DB] could not move {:?} next to the backup: {}", side, e);
        }
    }
    Ok(backup_path)
}

pub(crate) fn reset_corrupted_sqlite_db(tabular: &mut window_egui::Tabular) -> bool {
    warn!(
        "⚠️ [reset_sqlite] Corruption (code 11) detected on connections.db! Recreating fresh database file while preserving all connections and history in memory..."
    );

    let data_dir = directory::get_data_dir();
    let db_path = data_dir.join("connections.db");

    // Preserve existing in-memory state
    let preserved_connections = tabular.connections.clone();
    let preserved_history = tabular.history_items.clone();

    // Clear active pool so file handle is released
    tabular.set_db_pool(None);

    // Sisihkan file korup (beserta -wal/-shm). Bila cadangan gagal dibuat,
    // file TIDAK dihapus: lebih baik gagal daripada menghilangkan data user.
    if db_path.exists() {
        match backup_sqlite_files(&db_path) {
            Ok(backup_path) => {
                info!(
                    "[DB] corrupted connections.db backed up to {:?}",
                    backup_path
                );
            }
            Err(e) => {
                error!(
                    "[DB] could not back up corrupt connections.db ({}); leaving it in place",
                    e
                );
                // Buka lagi pool lama supaya aplikasi tidak tertinggal tanpa DB.
                initialize_database_impl(tabular, false);
                return false;
            }
        }
    }

    // Re-initialize a fresh connections.db with clean tables
    let _ = initialize_database(tabular);

    // If new pool was initialized, restore preserved data back into fresh SQLite DB
    if let Some(pool) = tabular.db_pool.clone() {
        // Kredensial di memori adalah nilai asli; kolom harus tetap memuat
        // sentinel (secret store), bukan plaintext.
        let conns_to_insert: Vec<(models::structs::ConnectionConfig, String, String, String)> =
            preserved_connections
                .iter()
                .map(|conn| {
                    // Secret milik profil tidak boleh disalin ke secret koneksi.
                    let conn = &crate::connection_profiles::without_profile_secrets(conn);
                    let (pw, key, ssh_pw) = match conn.id {
                        Some(id) => (
                            crate::secrets::store_or_keep(
                                &crate::secrets::connection_secret_name(id, "password"),
                                &conn.password,
                            ),
                            crate::secrets::store_or_keep(
                                &crate::secrets::connection_secret_name(id, "ssh_private_key"),
                                &conn.ssh_private_key,
                            ),
                            crate::secrets::store_or_keep(
                                &crate::secrets::connection_secret_name(id, "ssh_password"),
                                &conn.ssh_password,
                            ),
                        ),
                        None => (
                            conn.password.clone(),
                            conn.ssh_private_key.clone(),
                            conn.ssh_password.clone(),
                        ),
                    };
                    (conn.clone(), pw, key, ssh_pw)
                })
                .collect();
        let hist_to_insert = preserved_history.clone();
        let rt = tabular.get_runtime();
        let failures: Vec<String> = rt.block_on(async move {
            let mut failures = Vec::new();
            let _ = sqlx::query("PRAGMA foreign_keys = OFF").execute(pool.as_ref()).await;

            // Restore connections
            for (conn, password, ssh_key, ssh_password) in &conns_to_insert {
                let res = sqlx::query(
                    r#"
                    INSERT OR REPLACE INTO connections (
                        id, name, host, port, username, password, database_name, connection_type,
                        folder, ssh_enabled, ssh_host, ssh_port, ssh_username, ssh_auth_method,
                        ssh_private_key, ssh_password, ssh_accept_unknown_host_keys, custom_views, replication_master_id,
                        ssh_jump_host, ssl_enabled, ssl_ca_cert, ssl_client_cert, ssl_client_key, ssl_key_passphrase, ssl_verify_server,
                        ssh_profile_id, credential_profile_id
                    ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                    "#
                )
                .bind(conn.id)
                .bind(&conn.name)
                .bind(&conn.host)
                .bind(&conn.port)
                .bind(&conn.username)
                .bind(password)
                .bind(&conn.database)
                .bind(conn.connection_type.as_db_str().into_owned())
                .bind(&conn.folder)
                .bind(if conn.ssh_enabled { 1 } else { 0 })
                .bind(&conn.ssh_host)
                .bind(&conn.ssh_port)
                .bind(&conn.ssh_username)
                .bind(conn.ssh_auth_method.as_db_value())
                .bind(ssh_key)
                .bind(ssh_password)
                .bind(if conn.ssh_accept_unknown_host_keys { 1 } else { 0 })
                .bind(serde_json::to_string(&conn.custom_views).unwrap_or_else(|_| "[]".to_string()))
                .bind(conn.replication_master_id)
                .bind(&conn.ssh_jump_host)
                .bind(if conn.ssl_enabled { 1 } else { 0 })
                .bind(&conn.ssl_ca_cert)
                .bind(&conn.ssl_client_cert)
                .bind(&conn.ssl_client_key)
                .bind(&conn.ssl_key_passphrase)
                .bind(if conn.ssl_verify_server { 1 } else { 0 })
                .bind(conn.ssh_profile_id)
                .bind(conn.credential_profile_id)
                .execute(pool.as_ref())
                .await;
                match res {
                    Ok(_) => {
                        if let Some(id) = conn.id
                            && let Err(e) = crate::driver_api::connect::save_plugin_options(
                                pool.as_ref(),
                                conn,
                                id,
                            )
                            .await
                        {
                            failures.push(format!("driver options of \"{}\": {e}", conn.name));
                        }
                    }
                    Err(e) => failures.push(format!("connection \"{}\": {e}", conn.name)),
                }
            }

            // Restore query history
            let mut history_failed = 0usize;
            for hist in &hist_to_insert {
                if sqlx::query(
                    "INSERT INTO query_history (query_text, connection_id, connection_name, executed_at) VALUES (?, ?, ?, ?)"
                )
                .bind(&hist.query)
                .bind(hist.connection_id)
                .bind(&hist.connection_name)
                .bind(&hist.executed_at)
                .execute(pool.as_ref())
                .await
                .is_err()
                {
                    history_failed += 1;
                }
            }
            if history_failed > 0 {
                failures.push(format!("{history_failed} history item(s)"));
            }

            let _ = sqlx::query("PRAGMA foreign_keys = ON").execute(pool.as_ref()).await;
            failures
        });

        // Restore connections & history back into Tabular state
        tabular.connections = preserved_connections;
        tabular.history_items = preserved_history;
        sidebar_history::load_query_history(tabular);
        if failures.is_empty() {
            info!(
                "[reset_sqlite] recreated connections.db and restored all connections and history"
            );
        } else {
            error!(
                "[reset_sqlite] recreated connections.db but could not restore: {}",
                failures.join("; ")
            );
            tabular.toasts.error(format!(
                "connections.db was rebuilt after corruption, but {} item(s) could not be restored: {}. The corrupt file was kept as a backup next to it.",
                failures.len(),
                failures.join("; ")
            ));
        }
        // DB baru aktif dan dipakai; kegagalan sebagian sudah dilaporkan di atas.
        true
    } else {
        error!(
            "❌ [reset_sqlite] Failed to initialize new connections.db pool after corruption reset"
        );
        false
    }
}

pub(crate) fn check_and_recover_sqlite_corruption(
    tabular: &mut window_egui::Tabular,
    err: &sqlx::Error,
) -> bool {
    if is_sqlite_corrupt(err) {
        warn!(
            "⚠️ [check_and_recover_sqlite_corruption] SQLite database error detected: {} — triggering automatic recovery with RAM preservation",
            err
        );
        return reset_corrupted_sqlite_db(tabular);
    }
    false
}

/// Pastikan skema pendukung table grouping tersedia: kolom `table_cache.comment`
/// dan tabel `table_group_settings`. Idempoten; wajib dipanggil di SEMUA jalur
/// inisialisasi `connections.db` (startup background maupun restore sinkron).
pub(crate) async fn ensure_table_group_schema(pool: &sqlx::SqlitePool) {
    // Gagal bila kolom sudah ada; itu memang yang diharapkan.
    let _ = sqlx::query("ALTER TABLE table_cache ADD COLUMN comment TEXT")
        .execute(pool)
        .await;
    if let Err(e) = sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS table_group_settings (
            connection_id INTEGER NOT NULL,
            database_name TEXT NOT NULL DEFAULT '',
            pattern TEXT NOT NULL,
            enabled INTEGER NOT NULL DEFAULT 1,
            PRIMARY KEY(connection_id, database_name)
        )
        "#,
    )
    .execute(pool)
    .await
    {
        error!("[TABLE_GROUP] Failed to create table_group_settings: {}", e);
    }
}

/// Ambil konfigurasi table grouping untuk koneksi/database tertentu dari SQLite `connections.db`.
pub async fn get_table_group_config_async(
    pool: &sqlx::SqlitePool,
    connection_id: i64,
    database_name: &str,
) -> Option<crate::table_group::TableGroupConfig> {
    let row = sqlx::query_as::<_, (String, i32)>(
        "SELECT pattern, enabled FROM table_group_settings WHERE connection_id = ? AND database_name = ?",
    )
    .bind(connection_id)
    .bind(database_name)
    .fetch_optional(pool)
    .await
    .ok()?;

    let (pattern, enabled) = if let Some(r) = row {
        r
    } else {
        sqlx::query_as::<_, (String, i32)>(
            "SELECT pattern, enabled FROM table_group_settings WHERE connection_id = ? AND database_name = ''",
        )
        .bind(connection_id)
        .fetch_optional(pool)
        .await
        .ok()??
    };

    Some(crate::table_group::TableGroupConfig {
        pattern,
        enabled: enabled != 0,
    })
}

/// Versi sinkron untuk `get_table_group_config_async`.
pub fn get_table_group_config_sync(
    pool: &sqlx::SqlitePool,
    connection_id: i64,
    database_name: &str,
) -> Option<crate::table_group::TableGroupConfig> {
    if let Ok(handle) = tokio::runtime::Handle::try_current() {
        tokio::task::block_in_place(|| {
            handle.block_on(get_table_group_config_async(
                pool,
                connection_id,
                database_name,
            ))
        })
    } else if let Some(rt) = crate::runtime::shared() {
        rt.block_on(get_table_group_config_async(
            pool,
            connection_id,
            database_name,
        ))
    } else {
        None
    }
}

/// Simpan konfigurasi table grouping ke SQLite `connections.db`.
pub async fn save_table_group_config(
    pool: &sqlx::SqlitePool,
    connection_id: i64,
    database_name: &str,
    cfg: &crate::table_group::TableGroupConfig,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        r#"
        INSERT INTO table_group_settings (connection_id, database_name, pattern, enabled)
        VALUES (?, ?, ?, ?)
        ON CONFLICT(connection_id, database_name) DO UPDATE SET
            pattern = excluded.pattern,
            enabled = excluded.enabled
        "#,
    )
    .bind(connection_id)
    .bind(database_name)
    .bind(&cfg.pattern)
    .bind(if cfg.enabled { 1 } else { 0 })
    .execute(pool)
    .await?;

    Ok(())
}

/// Baris form khusus MsSQL: mode enkripsi dan versi TDS (untuk server lama).
/// Nilai disimpan di `plugin_options`; nilai bawaan tidak ditulis supaya
/// koneksi lama tetap identik.
fn mssql_options_ui(ui: &mut egui::Ui, connection_data: &mut models::structs::ConnectionConfig) {
    use crate::driver_mssql::{
        MssqlEncryption, MssqlOptions, OPT_ENCRYPTION, OPT_TDS_VERSION, TDS_VERSION_CHOICES,
    };

    let current = MssqlOptions::from_connection(connection_data);
    let mut encryption = current.encryption;
    ui.label("Encryption:");
    egui::ComboBox::from_id_salt("mssql_encryption_combo")
        .selected_text(encryption.label())
        .show_ui(ui, |ui| {
            for mode in MssqlEncryption::ALL {
                ui.selectable_value(&mut encryption, mode, mode.label());
            }
        });
    ui.end_row();
    if encryption != current.encryption {
        if encryption == MssqlEncryption::Tls {
            connection_data.plugin_options.remove(OPT_ENCRYPTION);
        } else {
            connection_data
                .plugin_options
                .insert(OPT_ENCRYPTION.to_string(), encryption.as_key().to_string());
        }
    }
    if encryption == MssqlEncryption::Disabled {
        ui.label("");
        ui.label(
            egui::RichText::new(
                "No TLS: login and data are sent unencrypted (like jTDS ssl=off). \
                 Needed for SQL Server 2008 R2 and older, which only support TLS 1.0/1.1. \
                 Use only on a trusted network or through an SSH tunnel.",
            )
            .small()
            .color(ui.visuals().warn_fg_color),
        );
        ui.end_row();
    }

    let mut tds = connection_data
        .plugin_options
        .get(OPT_TDS_VERSION)
        .cloned()
        .unwrap_or_default();
    let tds_before = tds.clone();
    let selected = TDS_VERSION_CHOICES
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(&tds))
        .map(|(_, label)| *label)
        .unwrap_or("Auto");
    ui.label("TDS Version:");
    egui::ComboBox::from_id_salt("mssql_tds_version_combo")
        .selected_text(selected)
        .show_ui(ui, |ui| {
            for (key, label) in TDS_VERSION_CHOICES {
                ui.selectable_value(&mut tds, key.to_string(), label);
            }
        });
    ui.end_row();
    if tds != tds_before {
        if tds.is_empty() {
            connection_data.plugin_options.remove(OPT_TDS_VERSION);
        } else {
            connection_data
                .plugin_options
                .insert(OPT_TDS_VERSION.to_string(), tds);
        }
    }
}

#[cfg(test)]
mod table_group_tests {
    use super::*;

    /// `connections.db` lama (tanpa kolom `comment` dan tanpa `table_group_settings`)
    /// harus bisa menyimpan lalu membaca konfigurasi setelah migrasi.
    #[tokio::test]
    async fn config_roundtrip_on_legacy_schema() {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .expect("in-memory pool");
        sqlx::query("CREATE TABLE table_cache (id INTEGER PRIMARY KEY, table_name TEXT NOT NULL)")
            .execute(&pool)
            .await
            .expect("legacy table_cache");

        // Dipanggil dua kali untuk memastikan idempoten.
        ensure_table_group_schema(&pool).await;
        ensure_table_group_schema(&pool).await;

        sqlx::query("INSERT INTO table_cache (table_name, comment) VALUES ('t', '[A]-[B]-[c]')")
            .execute(&pool)
            .await
            .expect("comment column exists");

        assert!(get_table_group_config_async(&pool, 1, "db").await.is_none());
        let cfg = crate::table_group::TableGroupConfig {
            pattern: "[GROUP]/[SUB GROUP]".to_string(),
            enabled: true,
        };
        save_table_group_config(&pool, 1, "db", &cfg)
            .await
            .expect("save config");
        assert_eq!(
            get_table_group_config_async(&pool, 1, "db").await,
            Some(cfg)
        );
    }
}

#[cfg(test)]
mod sqlite_failure_tests {
    use super::*;

    #[test]
    fn corruption_codes_and_messages_are_corrupt() {
        for code in ["11", "26", "267", "523"] {
            assert_eq!(
                classify_sqlite_failure(Some(code), ""),
                SqliteFailureKind::Corrupt,
                "code {code}"
            );
        }
        for msg in [
            "database disk image is malformed",
            "file is not a database",
            "File Is Not A Database",
        ] {
            assert_eq!(
                classify_sqlite_failure(None, msg),
                SqliteFailureKind::Corrupt,
                "{msg}"
            );
        }
    }

    #[test]
    fn busy_and_locked_are_never_corrupt() {
        // 5 = BUSY, 6 = LOCKED, 261 = BUSY_RECOVERY, 517 = BUSY_SNAPSHOT.
        for code in ["5", "6", "261", "517"] {
            assert_eq!(
                classify_sqlite_failure(Some(code), "database is locked"),
                SqliteFailureKind::Busy,
                "code {code}"
            );
        }
        assert_eq!(
            classify_sqlite_failure(None, "database is locked"),
            SqliteFailureKind::Busy
        );
        assert_eq!(
            classify_sqlite_failure(None, "database table is locked: connections"),
            SqliteFailureKind::Busy
        );
    }

    #[test]
    fn other_failures_do_not_trigger_reset() {
        // 14 = CANTOPEN, 13 = FULL, 8 = READONLY, 10 = IOERR, 1 = ERROR.
        for (code, msg) in [
            ("14", "unable to open database file"),
            ("13", "database or disk is full"),
            ("8", "attempt to write a readonly database"),
            ("10", "disk I/O error"),
            ("1", "table connections already exists"),
        ] {
            assert_eq!(
                classify_sqlite_failure(Some(code), msg),
                SqliteFailureKind::Other,
                "{msg}"
            );
        }
        assert_eq!(
            sqlite_failure_kind(&sqlx::Error::PoolTimedOut),
            SqliteFailureKind::Busy
        );
        assert!(!is_sqlite_corrupt(&sqlx::Error::PoolTimedOut));
        assert!(!is_sqlite_corrupt(&sqlx::Error::RowNotFound));
    }

    /// File yang bukan database harus terdeteksi sebagai korup lewat error
    /// sqlx yang sebenarnya, bukan hanya lewat string buatan.
    #[tokio::test]
    async fn real_not_a_database_error_is_corrupt() {
        let dir = std::env::temp_dir().join(format!(
            "tabular-sqlite-failure-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let db = dir.join("connections.db");
        std::fs::write(&db, vec![b'x'; 4096]).expect("garbage file");
        let opts = sqlx::sqlite::SqliteConnectOptions::new().filename(&db);
        let result = async {
            let pool = sqlx::sqlite::SqlitePoolOptions::new()
                .max_connections(1)
                .connect_with(opts)
                .await?;
            sqlx::query("CREATE TABLE IF NOT EXISTS t (id INTEGER)")
                .execute(&pool)
                .await?;
            Ok::<(), sqlx::Error>(())
        }
        .await;
        let err = result.expect_err("garbage file must not open as a database");
        assert_eq!(
            sqlite_failure_kind(&err),
            SqliteFailureKind::Corrupt,
            "{err}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn backup_moves_db_wal_and_shm_together() {
        let dir = std::env::temp_dir().join(format!(
            "tabular-sqlite-backup-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let db = dir.join("connections.db");
        std::fs::write(&db, "db").expect("db");
        std::fs::write(dir.join("connections.db-wal"), "wal").expect("wal");
        std::fs::write(dir.join("connections.db-shm"), "shm").expect("shm");

        let backup = backup_sqlite_files(&db).expect("backup");
        assert!(!db.exists());
        assert!(!dir.join("connections.db-wal").exists());
        assert!(!dir.join("connections.db-shm").exists());
        assert_eq!(std::fs::read_to_string(&backup).expect("db backup"), "db");
        let name = backup
            .file_name()
            .expect("name")
            .to_string_lossy()
            .to_string();
        assert_eq!(
            std::fs::read_to_string(dir.join(format!("{name}-wal"))).expect("wal backup"),
            "wal"
        );
        assert_eq!(
            std::fs::read_to_string(dir.join(format!("{name}-shm"))).expect("shm backup"),
            "shm"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod update_connection_tests {
    use super::*;

    /// Koneksi yang tertaut profil: password profil tidak boleh sampai ke
    /// secret koneksi, dan kedua id profil ikut tersimpan.
    #[tokio::test]
    async fn linked_connection_update_keeps_profile_secrets_out() {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .expect("in-memory pool");
        sqlx::query(
            "CREATE TABLE connections (id INTEGER PRIMARY KEY, name TEXT, host TEXT, port TEXT, username TEXT, password TEXT, database_name TEXT, connection_type TEXT, folder TEXT, ssh_enabled INTEGER, ssh_host TEXT, ssh_port TEXT, ssh_username TEXT, ssh_auth_method TEXT, ssh_private_key TEXT, ssh_password TEXT, ssh_accept_unknown_host_keys INTEGER, custom_views TEXT, replication_master_id INTEGER, ssh_jump_host TEXT, ssl_enabled INTEGER, ssl_ca_cert TEXT, ssl_client_cert TEXT, ssl_client_key TEXT, ssl_key_passphrase TEXT, ssl_verify_server INTEGER, ssh_profile_id INTEGER, credential_profile_id INTEGER, plugin_options TEXT)",
        )
        .execute(&pool)
        .await
        .expect("connections table");
        sqlx::query("INSERT INTO connections (id, name, password) VALUES (7, 'old', '')")
            .execute(&pool)
            .await
            .expect("seed row");

        let conn = models::structs::ConnectionConfig {
            id: Some(7),
            name: "linked".to_string(),
            // Nilai ini disalin dari profil saat koneksi dimuat.
            password: "profile-db-secret".to_string(),
            ssh_password: "profile-ssh-secret".to_string(),
            ssh_private_key: "own-key".to_string(),
            ssh_profile_id: Some(3),
            credential_profile_id: Some(4),
            ..Default::default()
        };

        let mut stored: Vec<(String, String)> = Vec::new();
        let mut fake_store = |name: &str, value: &str| -> String {
            stored.push((name.to_string(), value.to_string()));
            if value.is_empty() {
                String::new()
            } else {
                "__fake_sentinel__".to_string()
            }
        };
        let (pw, key, ssh_pw) = externalize_credentials_with(&conn, &mut fake_store);
        assert!(pw.is_empty());
        assert!(ssh_pw.is_empty());
        assert_eq!(key, "__fake_sentinel__");
        for (name, value) in &stored {
            assert!(
                !value.contains("profile-"),
                "profile secret reached connection secret {name}"
            );
        }

        exec_update_connection(&pool, conn, pw, key, ssh_pw)
            .await
            .expect("update");
        let row: (String, String, Option<i64>, Option<i64>) = sqlx::query_as(
            "SELECT password, ssh_password, ssh_profile_id, credential_profile_id FROM connections WHERE id = 7",
        )
        .fetch_one(&pool)
        .await
        .expect("row");
        assert_eq!(row.0, "");
        assert_eq!(row.1, "");
        assert_eq!(row.2, Some(3));
        assert_eq!(row.3, Some(4));
    }
}
