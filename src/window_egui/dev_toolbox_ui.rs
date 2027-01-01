//! Tab Dev Toolbox: sembilan alat kecil yang bekerja offline (JWT,
//! Base64, URL, hash, UUID, timestamp, regex, JSON/YAML, cron).
//!
//! Logika ada di `crate::dev_tools` (headless). Hasil dihitung ulang di
//! thread UI hanya bila input berubah: semua alat murni CPU dan dibatasi
//! `MAX_INPUT_BYTES`, jadi tidak perlu job latar. Input tidak pernah
//! disimpan ke sesi (bisa berisi token atau kunci rahasia).

use std::hash::{Hash, Hasher};

use eframe::egui;
use egui_icons::icons;

use super::Tabular;
use super::style::{self, Tone, tokens};
use crate::dev_tools::{self, ToolError};

/// Alat yang tersedia, dalam urutan rail kiri.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, Hash, Default, serde::Serialize, serde::Deserialize,
)]
pub enum Tool {
    #[default]
    Jwt,
    Base64,
    Url,
    Hash,
    Uuid,
    Timestamp,
    Regex,
    JsonYaml,
    Cron,
}

impl Tool {
    pub const ALL: [Tool; 9] = [
        Tool::Jwt,
        Tool::Base64,
        Tool::Url,
        Tool::Hash,
        Tool::Uuid,
        Tool::Timestamp,
        Tool::Regex,
        Tool::JsonYaml,
        Tool::Cron,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Tool::Jwt => "JWT",
            Tool::Base64 => "Base64",
            Tool::Url => "URL Encode",
            Tool::Hash => "Hash",
            Tool::Uuid => "UUID",
            Tool::Timestamp => "Timestamp",
            Tool::Regex => "Regex",
            Tool::JsonYaml => "JSON / YAML",
            Tool::Cron => "Cron",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Tool::Jwt => icons::ICON_TOKEN.codepoint,
            Tool::Base64 => icons::ICON_DATA_OBJECT.codepoint,
            Tool::Url => icons::ICON_LINK.codepoint,
            Tool::Hash => icons::ICON_FINGERPRINT.codepoint,
            Tool::Uuid => icons::ICON_TAG.codepoint,
            Tool::Timestamp => icons::ICON_CALENDAR_CLOCK.codepoint,
            Tool::Regex => icons::ICON_REGULAR_EXPRESSION.codepoint,
            Tool::JsonYaml => icons::ICON_SWAP_HORIZ.codepoint,
            Tool::Cron => icons::ICON_SCHEDULE.codepoint,
        }
    }

    /// Kunci stabil untuk sesi (huruf kecil ASCII).
    pub fn key(self) -> &'static str {
        match self {
            Tool::Jwt => "jwt",
            Tool::Base64 => "base64",
            Tool::Url => "url",
            Tool::Hash => "hash",
            Tool::Uuid => "uuid",
            Tool::Timestamp => "timestamp",
            Tool::Regex => "regex",
            Tool::JsonYaml => "json_yaml",
            Tool::Cron => "cron",
        }
    }

    pub fn from_key(k: &str) -> Option<Tool> {
        Tool::ALL.into_iter().find(|t| t.key() == k)
    }

    /// Hasil alat ini berubah seiring waktu (status `exp`, "3 hours ago",
    /// jadwal berikutnya), jadi dihitung ulang tiap menit.
    fn depends_on_time(self) -> bool {
        matches!(self, Tool::Jwt | Tool::Timestamp | Tool::Cron)
    }

    fn hint(self) -> &'static str {
        match self {
            Tool::Jwt => "Decode a JSON Web Token and check an HMAC signature",
            Tool::Base64 => "Encode or decode Base64 (standard and URL-safe)",
            Tool::Url => "Percent-encode or decode text for URLs",
            Tool::Hash => "MD5, SHA-1 and SHA-2 digests, or HMAC with a key",
            Tool::Uuid => "Generate UUID v4/v7 or inspect a pasted UUID",
            Tool::Timestamp => "Convert Unix timestamps and dates",
            Tool::Regex => "Test a regular expression against sample text",
            Tool::JsonYaml => "Convert between JSON and YAML, keeping types",
            Tool::Cron => "Explain a cron expression and list its next runs",
        }
    }
}

/// Satu baris hasil: label, nilai, dan nada opsional.
#[derive(Clone, Debug, PartialEq)]
struct Row {
    label: String,
    value: String,
    tone: Option<Tone>,
}

fn row(label: impl Into<String>, value: impl Into<String>) -> Row {
    Row {
        label: label.into(),
        value: value.into(),
        tone: None,
    }
}

/// Hasil terakhir alat aktif.
#[derive(Clone, Debug, Default, PartialEq)]
struct Output {
    rows: Vec<Row>,
    /// Teks hasil utama (bisa disalin).
    text: Option<String>,
    error: Option<String>,
    /// Rentang byte kecocokan regex di teks contoh.
    highlights: Vec<std::ops::Range<usize>>,
}

impl Output {
    fn error(e: ToolError) -> Self {
        Output {
            error: Some(e.to_string()),
            ..Default::default()
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
enum Direction {
    #[default]
    Encode,
    Decode,
}

/// State tab Dev Toolbox. Semua input hanya ada di memori.
#[derive(Clone, Default)]
pub struct DevToolboxTabState {
    pub tool: Tool,
    pub jwt_token: String,
    pub jwt_secret: String,
    pub b64_input: String,
    b64_dir: Direction,
    pub b64_url_safe: bool,
    pub b64_no_pad: bool,
    pub url_input: String,
    url_dir: Direction,
    pub url_full: bool,
    pub url_plus_space: bool,
    pub hash_input: String,
    pub hash_key: String,
    pub uuid_input: String,
    uuid_generated: Vec<String>,
    pub ts_input: String,
    pub regex_pattern: String,
    pub regex_flags: dev_tools::regex_test::RegexFlags,
    pub regex_text: String,
    pub regex_replacement: String,
    pub yj_input: String,
    yj_to_json: bool,
    pub cron_input: String,
    cache_key: Option<u64>,
    output: Output,
}

/// Debug sengaja tidak mencetak input (token, kunci HMAC).
impl std::fmt::Debug for DevToolboxTabState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DevToolboxTabState")
            .field("tool", &self.tool)
            .finish_non_exhaustive()
    }
}

impl DevToolboxTabState {
    /// Sidik input alat aktif; hasil dihitung ulang hanya bila berubah.
    fn input_key(&self) -> u64 {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.tool.hash(&mut h);
        match self.tool {
            Tool::Jwt => (&self.jwt_token, &self.jwt_secret).hash(&mut h),
            Tool::Base64 => (
                &self.b64_input,
                self.b64_dir,
                self.b64_url_safe,
                self.b64_no_pad,
            )
                .hash(&mut h),
            Tool::Url => (
                &self.url_input,
                self.url_dir,
                self.url_full,
                self.url_plus_space,
            )
                .hash(&mut h),
            Tool::Hash => (&self.hash_input, &self.hash_key).hash(&mut h),
            Tool::Uuid => (&self.uuid_input, &self.uuid_generated).hash(&mut h),
            Tool::Timestamp => self.ts_input.hash(&mut h),
            Tool::Regex => (
                &self.regex_pattern,
                self.regex_flags,
                &self.regex_text,
                &self.regex_replacement,
            )
                .hash(&mut h),
            Tool::JsonYaml => (&self.yj_input, self.yj_to_json).hash(&mut h),
            Tool::Cron => self.cron_input.hash(&mut h),
        }
        h.finish()
    }

    /// Kunci cache: input alat aktif, plus menit sekarang untuk alat yang
    /// hasilnya bergantung pada waktu (JWT, Timestamp, Cron).
    fn cache_key(&self, now_unix: i64) -> u64 {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.input_key().hash(&mut h);
        if self.tool.depends_on_time() {
            now_unix.div_euclid(60).hash(&mut h);
        }
        h.finish()
    }

    fn refresh(&mut self) {
        let now = chrono::Utc::now();
        let key = self.cache_key(now.timestamp());
        if self.cache_key != Some(key) {
            self.output = compute(self, now);
            self.cache_key = Some(key);
        }
    }
}

/// Hitung hasil alat aktif (murni, tanpa UI).
fn compute(s: &DevToolboxTabState, now: chrono::DateTime<chrono::Utc>) -> Output {
    use dev_tools::*;
    match s.tool {
        Tool::Jwt => {
            if s.jwt_token.trim().is_empty() {
                return Output::default();
            }
            let parts = match jwt::decode(&s.jwt_token, now.timestamp()) {
                Ok(p) => p,
                Err(e) => return Output::error(e),
            };
            let mut rows = vec![row(
                "Algorithm",
                if parts.alg.is_empty() {
                    "(none)"
                } else {
                    &parts.alg
                },
            )];
            for c in &parts.claims {
                let (note, tone) = match c.status {
                    jwt::ClaimStatus::Expired => (" (expired)", Some(Tone::Danger)),
                    jwt::ClaimStatus::NotYetValid => (" (not yet valid)", Some(Tone::Warning)),
                    jwt::ClaimStatus::Ok => ("", Some(Tone::Success)),
                    jwt::ClaimStatus::Info => ("", None),
                };
                rows.push(Row {
                    label: c.name.to_string(),
                    value: format!("{} ({}){note}", c.utc, c.unix),
                    tone,
                });
            }
            if !s.jwt_secret.is_empty() {
                let (value, tone) = match jwt::verify(&s.jwt_token, s.jwt_secret.as_bytes()) {
                    jwt::Verify::Valid => ("Valid".to_string(), Tone::Success),
                    jwt::Verify::Invalid => ("Invalid".to_string(), Tone::Danger),
                    jwt::Verify::NotChecked(why) => (why, Tone::Muted),
                };
                rows.push(Row {
                    label: "Signature".into(),
                    value,
                    tone: Some(tone),
                });
            }
            let pretty = |v: &serde_json::Value| {
                serde_json::to_string_pretty(v).unwrap_or_else(|_| v.to_string())
            };
            Output {
                rows,
                text: Some(format!(
                    "// Header\n{}\n\n// Payload\n{}",
                    pretty(&parts.header),
                    pretty(&parts.payload)
                )),
                ..Default::default()
            }
        }
        Tool::Base64 => {
            if s.b64_input.is_empty() {
                return Output::default();
            }
            match s.b64_dir {
                Direction::Encode => {
                    if let Err(e) = check_input(&s.b64_input) {
                        return Output::error(e);
                    }
                    let variant = if s.b64_url_safe {
                        codec::B64Variant::UrlSafe
                    } else {
                        codec::B64Variant::Standard
                    };
                    text_output(codec::base64_encode(
                        s.b64_input.as_bytes(),
                        variant,
                        !s.b64_no_pad,
                    ))
                }
                Direction::Decode => match codec::base64_decode(&s.b64_input) {
                    Ok(bytes) => decoded_output(codec::show_bytes(bytes)),
                    Err(e) => Output::error(e),
                },
            }
        }
        Tool::Url => {
            if s.url_input.is_empty() {
                return Output::default();
            }
            match s.url_dir {
                Direction::Encode => match check_input(&s.url_input) {
                    Ok(()) => text_output(codec::url_encode(&s.url_input, !s.url_full)),
                    Err(e) => Output::error(e),
                },
                Direction::Decode => match codec::url_decode(&s.url_input, s.url_plus_space) {
                    Ok(t) => text_output(t),
                    Err(e) => Output::error(e),
                },
            }
        }
        Tool::Hash => {
            if let Err(e) = check_input(&s.hash_input) {
                return Output::error(e);
            }
            let rows = hash::HashAlg::ALL
                .into_iter()
                .map(|alg| {
                    let v = if s.hash_key.is_empty() {
                        hash::digest_hex(alg, s.hash_input.as_bytes())
                    } else {
                        hash::hmac_hex(alg, s.hash_key.as_bytes(), s.hash_input.as_bytes())
                    };
                    let label = if s.hash_key.is_empty() {
                        alg.label().to_string()
                    } else {
                        format!("HMAC-{}", alg.label())
                    };
                    row(label, v)
                })
                .collect();
            Output {
                rows,
                ..Default::default()
            }
        }
        Tool::Uuid => {
            let mut out = Output::default();
            if !s.uuid_input.trim().is_empty() {
                match ids::inspect_uuid(&s.uuid_input) {
                    Ok(info) => {
                        out.rows.push(row("Canonical", info.canonical));
                        out.rows.push(row(
                            "Version",
                            info.version
                                .map(|v| v.to_string())
                                .unwrap_or_else(|| "nil / unknown".into()),
                        ));
                        out.rows.push(row("Variant", info.variant));
                        if let Some(ms) = info.unix_ms {
                            let at = chrono::DateTime::from_timestamp_millis(ms)
                                .map(|d| d.to_rfc3339())
                                .unwrap_or_default();
                            out.rows.push(row("Created", format!("{at} ({ms} ms)")));
                        }
                    }
                    Err(e) => out.error = Some(e.to_string()),
                }
            }
            if !s.uuid_generated.is_empty() {
                out.text = Some(s.uuid_generated.join("\n"));
            }
            out
        }
        Tool::Timestamp => {
            if s.ts_input.trim().is_empty() {
                return Output::default();
            }
            match time::parse_time(&s.ts_input, now) {
                Ok(v) => {
                    let mut rows = Vec::new();
                    if let Some(unit) = v.unit {
                        rows.push(row("Read as", unit.label()));
                    }
                    rows.push(row("UTC", v.utc_rfc3339));
                    rows.push(row("Local", v.local));
                    rows.push(row("Unix seconds", v.unix_s.to_string()));
                    rows.push(row("Unix milliseconds", v.unix_ms.to_string()));
                    rows.push(row("Relative", v.relative));
                    Output {
                        rows,
                        ..Default::default()
                    }
                }
                Err(e) => Output::error(e),
            }
        }
        Tool::Regex => {
            if s.regex_pattern.is_empty() {
                return Output::default();
            }
            let report = match regex_test::run_regex(&s.regex_pattern, s.regex_flags, &s.regex_text)
            {
                Ok(r) => r,
                Err(e) => return Output::error(e),
            };
            let mut rows = vec![row(
                "Matches",
                if report.truncated {
                    format!(
                        "{}+ (showing the first {})",
                        report.matches.len(),
                        report.matches.len()
                    )
                } else {
                    report.matches.len().to_string()
                },
            )];
            for (i, m) in report.matches.iter().take(50).enumerate() {
                let whole = s.regex_text.get(m.range.clone()).unwrap_or_default();
                rows.push(row(format!("#{}", i + 1), whole));
                for (gi, (name, range)) in m.groups.iter().enumerate() {
                    let label = match name {
                        Some(n) => format!("  {n}"),
                        None => format!("  ${}", gi + 1),
                    };
                    let value = range
                        .clone()
                        .and_then(|r| s.regex_text.get(r))
                        .unwrap_or("(no match)");
                    rows.push(row(label, value));
                }
            }
            let text = if s.regex_replacement.is_empty() {
                None
            } else {
                match regex_test::replace_all(
                    &s.regex_pattern,
                    s.regex_flags,
                    &s.regex_text,
                    &s.regex_replacement,
                ) {
                    Ok(t) => Some(t),
                    Err(e) => return Output::error(e),
                }
            };
            Output {
                rows,
                text,
                highlights: report.matches.iter().map(|m| m.range.clone()).collect(),
                ..Default::default()
            }
        }
        Tool::JsonYaml => {
            if s.yj_input.trim().is_empty() {
                return Output::default();
            }
            let r = if s.yj_to_json {
                yaml_json::yaml_to_json(&s.yj_input, true)
            } else {
                yaml_json::json_to_yaml(&s.yj_input)
            };
            match r {
                Ok(t) => text_output(t),
                Err(e) => Output::error(e),
            }
        }
        Tool::Cron => {
            if s.cron_input.trim().is_empty() {
                return Output::default();
            }
            match cron::parse_cron(&s.cron_input) {
                Ok(spec) => {
                    let mut rows = vec![row("Meaning", cron::describe(&spec))];
                    let local_now = now.with_timezone(&chrono::Local);
                    let runs = cron::next_runs(&spec, &local_now, 5);
                    if runs.is_empty() {
                        rows.push(row("Next runs", "None in the next 4 years"));
                    }
                    for (i, r) in runs.iter().enumerate() {
                        rows.push(row(
                            format!("Run {}", i + 1),
                            r.format("%Y-%m-%d %H:%M %a (%:z)").to_string(),
                        ));
                    }
                    Output {
                        rows,
                        ..Default::default()
                    }
                }
                Err(e) => Output::error(e),
            }
        }
    }
}

fn check_input(s: &str) -> Result<(), ToolError> {
    if s.len() > dev_tools::MAX_INPUT_BYTES {
        Err(ToolError::TooLarge(dev_tools::MAX_INPUT_BYTES / 1024))
    } else {
        Ok(())
    }
}

fn text_output(text: String) -> Output {
    Output {
        text: Some(text),
        ..Default::default()
    }
}

fn decoded_output(d: dev_tools::codec::Decoded) -> Output {
    match d {
        dev_tools::codec::Decoded::Text(t) => text_output(t),
        dev_tools::codec::Decoded::Binary { hex, len } => Output {
            rows: vec![row(
                "Binary",
                format!("{len} bytes, not UTF-8 text; shown as hex"),
            )],
            text: Some(hex),
            ..Default::default()
        },
    }
}

/// Potong teks panjang untuk ditampilkan; nilai penuh tetap untuk Copy.
fn elide(s: &str, max_chars: usize) -> String {
    match s.char_indices().nth(max_chars) {
        None => s.to_string(),
        Some((cut, _)) => {
            let rest = s[cut..].chars().count();
            format!("{}… ({rest} more characters)", &s[..cut])
        }
    }
}

/// Panjang maksimum nilai yang ditampilkan di tabel hasil.
const MAX_SHOWN_CHARS: usize = 200;

/// Buka tab Dev Toolbox (satu tab saja); buka ulang = aktifkan tab yang ada
/// dan ganti alat bila `tool` diisi.
pub fn open(t: &mut Tabular, tool: Option<Tool>) {
    if let Some(idx) = t
        .query_tabs
        .iter()
        .position(|tab| tab.dev_toolbox_state.is_some())
    {
        crate::editor::switch_to_tab(t, idx);
        if let (Some(tool), Some(state)) = (
            tool,
            t.query_tabs
                .get_mut(idx)
                .and_then(|tab| tab.dev_toolbox_state.as_mut()),
        ) {
            state.tool = tool;
        }
        return;
    }
    crate::editor::create_new_tab(
        t,
        format!("{} Dev Toolbox", icons::ICON_HANDYMAN.codepoint),
        String::new(),
    );
    if let Some(tab) = t.query_tabs.get_mut(t.active_tab_index) {
        tab.dev_toolbox_state = Some(DevToolboxTabState {
            tool: tool.unwrap_or_default(),
            ..Default::default()
        });
    }
}

/// Lebar rail daftar alat.
const RAIL_WIDTH: f32 = 170.0;

pub fn render_active_tab(t: &mut Tabular, ui: &mut egui::Ui) {
    let idx = t.active_tab_index;
    let Some(state) = t
        .query_tabs
        .get_mut(idx)
        .and_then(|tab| tab.dev_toolbox_state.as_mut())
    else {
        return;
    };
    state.refresh();
    if state.tool.depends_on_time() {
        let secs = 60 - chrono::Utc::now().timestamp().rem_euclid(60);
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_secs(secs.unsigned_abs()));
    }
    let mut copied = false;
    let narrow = ui.available_width() < 3.0 * RAIL_WIDTH;
    if narrow {
        // Ponsel: daftar alat menjadi satu pilihan di atas isi.
        let text = |tool: Tool| format!("{}  {}", tool.icon(), tool.label());
        ui.add_space(tokens::SPACE_MD);
        egui::ComboBox::from_id_salt("dev_toolbox_tool")
            .width(ui.available_width() - 2.0 * ui.spacing().button_padding.x - tokens::SPACE_MD)
            .selected_text(text(state.tool))
            .show_ui(ui, |ui| {
                for tool in Tool::ALL {
                    ui.selectable_value(&mut state.tool, tool, text(tool));
                }
            });
    }
    ui.horizontal_top(|ui| {
        if !narrow {
            ui.allocate_ui_with_layout(
                egui::vec2(RAIL_WIDTH, ui.available_height()),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.set_width(RAIL_WIDTH);
                    ui.add_space(tokens::SPACE_MD);
                    for tool in Tool::ALL {
                        let text = format!("{}  {}", tool.icon(), tool.label());
                        if ui
                            .add_sized(
                                [RAIL_WIDTH - tokens::SPACE_MD, 26.0],
                                egui::Button::selectable(state.tool == tool, text),
                            )
                            .clicked()
                        {
                            state.tool = tool;
                        }
                    }
                },
            );
            ui.separator();
        }
        egui::ScrollArea::vertical()
            .id_salt("dev_toolbox_pane")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_max_width(ui.available_width() - tokens::SPACE_LG);
                // ScrollArea mewarisi arah mendatar dari induknya.
                ui.vertical(|ui| {
                    let tool = state.tool;
                    style::section_header(ui, tool.icon(), tool.label(), Some(tool.hint()));
                    render_inputs(state, ui);
                    state.refresh();
                    ui.add_space(tokens::SPACE_MD);
                    copied = render_output(state, ui);
                });
            });
    });
    if copied {
        t.toasts.success("Copied to the clipboard");
    }
}

fn mono() -> egui::FontId {
    egui::FontId::new(tokens::TEXT_BODY, egui::FontFamily::Monospace)
}

fn input_box(ui: &mut egui::Ui, text: &mut String, hint: &str, rows: usize) {
    ui.add(
        egui::TextEdit::multiline(text)
            .font(mono())
            .hint_text(hint)
            .desired_rows(rows)
            .desired_width(f32::INFINITY),
    );
}

fn line_box(ui: &mut egui::Ui, text: &mut String, hint: &str) {
    ui.add(
        egui::TextEdit::singleline(text)
            .font(mono())
            .hint_text(hint)
            .desired_width(f32::INFINITY),
    );
}

fn direction_switch(ui: &mut egui::Ui, dir: &mut Direction) {
    ui.selectable_value(dir, Direction::Encode, "Encode");
    ui.selectable_value(dir, Direction::Decode, "Decode");
}

fn label(ui: &mut egui::Ui, text: &str) {
    ui.label(
        egui::RichText::new(text)
            .size(tokens::TEXT_SMALL)
            .color(style::tone_color(ui.ctx(), Tone::Muted)),
    );
}

fn render_inputs(s: &mut DevToolboxTabState, ui: &mut egui::Ui) {
    match s.tool {
        Tool::Jwt => {
            label(ui, "Token");
            input_box(
                ui,
                &mut s.jwt_token,
                "eyJhbGciOi... (a leading Bearer is ignored)",
                4,
            );
            label(
                ui,
                "HMAC secret (optional, to check HS256/384/512 signatures)",
            );
            ui.add(
                egui::TextEdit::singleline(&mut s.jwt_secret)
                    .font(mono())
                    .password(true)
                    .desired_width(f32::INFINITY),
            );
        }
        Tool::Base64 => {
            ui.horizontal(|ui| {
                direction_switch(ui, &mut s.b64_dir);
                ui.add_space(tokens::SPACE_LG);
                if s.b64_dir == Direction::Encode {
                    ui.checkbox(&mut s.b64_url_safe, "URL-safe alphabet");
                    ui.checkbox(&mut s.b64_no_pad, "No padding");
                }
            });
            input_box(
                ui,
                &mut s.b64_input,
                "Text to encode, or Base64 to decode",
                6,
            );
        }
        Tool::Url => {
            ui.horizontal(|ui| {
                direction_switch(ui, &mut s.url_dir);
                ui.add_space(tokens::SPACE_LG);
                match s.url_dir {
                    Direction::Encode => {
                        ui.checkbox(&mut s.url_full, "Whole URL (keep / ? & =)");
                    }
                    Direction::Decode => {
                        ui.checkbox(&mut s.url_plus_space, "Treat + as space");
                    }
                }
            });
            input_box(ui, &mut s.url_input, "Text or URL", 4);
        }
        Tool::Hash => {
            label(ui, "Input");
            input_box(ui, &mut s.hash_input, "Text to hash", 4);
            label(ui, "HMAC key (optional)");
            ui.add(
                egui::TextEdit::singleline(&mut s.hash_key)
                    .font(mono())
                    .password(true)
                    .desired_width(f32::INFINITY),
            );
        }
        Tool::Uuid => {
            ui.horizontal(|ui| {
                if ui.button("Generate v4").clicked() {
                    s.uuid_generated.insert(0, dev_tools::ids::uuid_v4());
                }
                if ui.button("Generate v7").clicked() {
                    s.uuid_generated.insert(0, dev_tools::ids::uuid_v7());
                }
                if !s.uuid_generated.is_empty() && ui.button("Clear").clicked() {
                    s.uuid_generated.clear();
                }
                s.uuid_generated.truncate(20);
            });
            label(ui, "Inspect a UUID");
            line_box(
                ui,
                &mut s.uuid_input,
                "6ba7b810-9dad-11d1-80b4-00c04fd430c8",
            );
        }
        Tool::Timestamp => {
            ui.horizontal(|ui| {
                if ui.button("Now").clicked() {
                    s.ts_input = chrono::Utc::now().timestamp().to_string();
                }
            });
            line_box(
                ui,
                &mut s.ts_input,
                "1700000000, 1700000000000, 2023-11-14T22:13:20Z or 2023-11-14",
            );
        }
        Tool::Regex => {
            label(ui, "Pattern");
            line_box(ui, &mut s.regex_pattern, r"(?P<year>\d{4})-(\d{2})");
            ui.horizontal_wrapped(|ui| {
                ui.checkbox(&mut s.regex_flags.case_insensitive, "Ignore case (i)");
                ui.checkbox(&mut s.regex_flags.multi_line, "Multi-line (m)");
                ui.checkbox(&mut s.regex_flags.dot_all, "Dot matches newline (s)");
                ui.checkbox(&mut s.regex_flags.ignore_whitespace, "Verbose (x)");
            });
            label(ui, "Sample text");
            let highlights = s.output.highlights.clone();
            let mut layouter = move |ui: &egui::Ui, buf: &dyn egui::TextBuffer, wrap: f32| {
                let mut job = highlight_job(ui, buf.as_str(), &highlights);
                job.wrap.max_width = wrap;
                ui.fonts_mut(|f| f.layout_job(job))
            };
            ui.add(
                egui::TextEdit::multiline(&mut s.regex_text)
                    .font(mono())
                    .hint_text("Text to search")
                    .desired_rows(6)
                    .desired_width(f32::INFINITY)
                    .layouter(&mut layouter),
            );
            label(ui, "Replace with (optional, $1 or ${name} for groups)");
            line_box(ui, &mut s.regex_replacement, "");
        }
        Tool::JsonYaml => {
            ui.horizontal(|ui| {
                ui.selectable_value(&mut s.yj_to_json, false, "JSON to YAML");
                ui.selectable_value(&mut s.yj_to_json, true, "YAML to JSON");
            });
            let hint = if s.yj_to_json {
                "key: value"
            } else {
                "{\"key\": \"value\"}"
            };
            input_box(ui, &mut s.yj_input, hint, 10);
        }
        Tool::Cron => {
            line_box(
                ui,
                &mut s.cron_input,
                "*/15 * * * *  or  0 9 * * MON-FRI  or  @daily",
            );
            label(
                ui,
                "Five fields: minute hour day-of-month month weekday. Times are local.",
            );
        }
    }
}

/// Teks contoh dengan latar berwarna pada setiap kecocokan regex.
fn highlight_job(
    ui: &egui::Ui,
    text: &str,
    ranges: &[std::ops::Range<usize>],
) -> egui::text::LayoutJob {
    let color = ui.visuals().text_color();
    let bg = style::tone_color(ui.ctx(), Tone::Info).gamma_multiply(40.0 / 255.0);
    let plain = egui::TextFormat::simple(mono(), color);
    let marked = egui::TextFormat {
        background: bg,
        ..plain.clone()
    };
    let mut job = egui::text::LayoutJob::default();
    let mut at = 0;
    for r in ranges {
        // Rentang lama bisa tidak cocok lagi dengan teks yang baru diketik.
        if r.start < at
            || r.end > text.len()
            || !text.is_char_boundary(r.start)
            || !text.is_char_boundary(r.end)
        {
            continue;
        }
        job.append(&text[at..r.start], 0.0, plain.clone());
        job.append(&text[r.start..r.end], 0.0, marked.clone());
        at = r.end;
    }
    job.append(&text[at..], 0.0, plain);
    job
}

/// Tampilkan hasil; `true` bila user menyalin sesuatu.
fn render_output(s: &DevToolboxTabState, ui: &mut egui::Ui) -> bool {
    let out = &s.output;
    let ctx = ui.ctx().clone();
    let mut copied = false;
    if let Some(err) = &out.error {
        ui.label(
            egui::RichText::new(err)
                .size(tokens::TEXT_BODY)
                .color(style::tone_color(&ctx, Tone::Danger)),
        );
        return false;
    }
    if out.rows.is_empty() && out.text.is_none() {
        ui.add_space(tokens::SPACE_2XL);
        style::empty_state(
            ui,
            s.tool.icon(),
            "Nothing to show yet",
            "Type or paste input above. Everything runs on this machine.",
        );
        return false;
    }
    if !out.rows.is_empty() {
        egui::Grid::new("dev_toolbox_rows")
            .num_columns(3)
            .spacing([tokens::SPACE_LG, tokens::SPACE_XS])
            .show(ui, |ui| {
                for r in &out.rows {
                    label(ui, &r.label);
                    let mut text =
                        egui::RichText::new(elide(&r.value, MAX_SHOWN_CHARS)).font(mono());
                    if let Some(tone) = r.tone {
                        text = text.color(style::tone_color(&ctx, tone));
                    }
                    ui.label(text);
                    if style::ai_icon_button(ui, icons::ICON_CONTENT_COPY.codepoint, "Copy")
                        .clicked()
                    {
                        ctx.copy_text(r.value.clone());
                        copied = true;
                    }
                    ui.end_row();
                }
            });
    }
    if let Some(text) = &out.text {
        ui.add_space(tokens::SPACE_MD);
        ui.horizontal(|ui| {
            label(ui, "Output");
            if style::ai_icon_button(ui, icons::ICON_CONTENT_COPY.codepoint, "Copy").clicked() {
                ctx.copy_text(text.clone());
                copied = true;
            }
        });
        let mut view = text.as_str();
        ui.add(
            egui::TextEdit::multiline(&mut view)
                .font(mono())
                .desired_rows(4)
                .desired_width(f32::INFINITY),
        );
    }
    copied
}

#[cfg(test)]
mod tests {
    use super::*;

    fn isolated() -> Tabular {
        let mut t = Tabular::new();
        t.projects.loaded = true;
        t.projects.list.clear();
        t.projects.ui.active_id = None;
        t
    }

    fn toolbox_tabs(t: &Tabular) -> usize {
        t.query_tabs
            .iter()
            .filter(|q| q.dev_toolbox_state.is_some())
            .count()
    }

    #[test]
    fn tool_keys_round_trip() {
        for tool in Tool::ALL {
            assert_eq!(Tool::from_key(tool.key()), Some(tool));
            assert!(
                tool.key()
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b == b'_' || b.is_ascii_digit()),
                "{}",
                tool.key()
            );
        }
        assert_eq!(Tool::from_key("nope"), None);
    }

    #[test]
    fn opening_twice_reuses_the_tab() {
        let mut t = isolated();
        open(&mut t, None);
        open(&mut t, None);
        assert_eq!(toolbox_tabs(&t), 1);
        let idx = t.active_tab_index;
        assert_eq!(
            t.query_tabs[idx].dev_toolbox_state.as_ref().map(|s| s.tool),
            Some(Tool::Jwt)
        );
        open(&mut t, Some(Tool::Cron));
        assert_eq!(toolbox_tabs(&t), 1);
        assert_eq!(t.active_tab_index, idx);
        assert_eq!(
            t.query_tabs[idx].dev_toolbox_state.as_ref().map(|s| s.tool),
            Some(Tool::Cron)
        );
    }

    #[test]
    fn tool_icons_are_icon_font() {
        for tool in Tool::ALL {
            let mut chars = tool.icon().chars();
            let c = chars.next().expect("icon has a char") as u32;
            assert!(chars.next().is_none());
            assert!(
                (0xE000..=0xF8FF).contains(&c) || (0xF0000..=0xFFFFD).contains(&c),
                "{:?} uses U+{c:04X}",
                tool
            );
        }
    }

    #[test]
    fn output_is_cached_until_input_changes() {
        let mut s = DevToolboxTabState {
            tool: Tool::Base64,
            b64_input: "hello".into(),
            ..Default::default()
        };
        s.refresh();
        assert_eq!(s.output.text.as_deref(), Some("aGVsbG8="));
        s.b64_dir = Direction::Decode;
        s.b64_input = "aGVsbG8".into();
        s.refresh();
        assert_eq!(s.output.text.as_deref(), Some("hello"));
        assert!(
            !format!("{s:?}").contains("aGVs"),
            "Debug must not print inputs"
        );
    }

    #[test]
    fn time_tools_key_changes_each_minute() {
        for tool in [Tool::Jwt, Tool::Timestamp, Tool::Cron] {
            let s = DevToolboxTabState {
                tool,
                ..Default::default()
            };
            assert_eq!(s.cache_key(60), s.cache_key(119), "{tool:?}");
            assert_ne!(s.cache_key(119), s.cache_key(120), "{tool:?}");
        }
        let s = DevToolboxTabState {
            tool: Tool::Base64,
            ..Default::default()
        };
        assert_eq!(s.cache_key(0), s.cache_key(600));
    }

    #[test]
    fn long_values_are_elided_for_display() {
        assert_eq!(elide("abc", 200), "abc");
        let long = "\u{e9}".repeat(1000);
        let shown = elide(&long, 200);
        assert!(shown.starts_with(&"\u{e9}".repeat(200)));
        assert!(shown.chars().count() < 260, "{}", shown.chars().count());
        assert!(shown.contains("800 more characters"), "{shown}");
    }
}
