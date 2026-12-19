use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::sync::{Arc, Mutex, mpsc};

use crate::models::{self, enums::NodeType};

// ─── HTTP Client types ──────────────────────────────────────────────────────

#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub enum HttpMethod {
    #[default]
    GET,
    POST,
    PUT,
    DELETE,
    PATCH,
    HEAD,
    OPTIONS,
}

impl HttpMethod {
    pub fn label(&self) -> &'static str {
        match self {
            HttpMethod::GET => "GET",
            HttpMethod::POST => "POST",
            HttpMethod::PUT => "PUT",
            HttpMethod::DELETE => "DELETE",
            HttpMethod::PATCH => "PATCH",
            HttpMethod::HEAD => "HEAD",
            HttpMethod::OPTIONS => "OPTIONS",
        }
    }
}

/// Jenis request di tab REST client: HTTP biasa atau stream.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum RequestKind {
    #[default]
    Http,
    WebSocket,
    Sse,
}

impl RequestKind {
    /// Label badge: method untuk HTTP, "WS" atau "SSE" untuk stream.
    pub fn badge(self, method: &HttpMethod) -> &'static str {
        match self {
            RequestKind::Http => method.label(),
            RequestKind::WebSocket => "WS",
            RequestKind::Sse => "SSE",
        }
    }

    /// WebSocket atau SSE (koneksi panjang, bukan satu respons).
    pub fn is_stream(self) -> bool {
        self != RequestKind::Http
    }

    /// Untuk `skip_serializing_if`: request HTTP tidak menulis field `kind`.
    pub fn is_http(&self) -> bool {
        *self == RequestKind::Http
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub enum HttpBodyType {
    // Form Data
    UrlEncoded,
    MultiPart,
    // Text Content
    GraphQL,
    Json,
    Xml,
    OtherText,
    // Other
    BinaryFile,
    #[default]
    NoBody,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub enum HttpAuthType {
    ApiKey,
    AwsSignature,
    BasicAuth,
    BearerToken,
    /// Token di header kustom, bawaan `X-Internal-Token` (layanan internal).
    InternalToken,
    DigestAuth,
    JwtBearer,
    OAuth1,
    OAuth2,
    NtlmAuth,
    InheritParent,
    #[default]
    NoAuth,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub enum HttpRequestTab {
    #[default]
    Body,
    /// Composer pesan WebSocket.
    Message,
    Params,
    Headers,
    Auth,
    /// Script deklaratif: before send, simpan dari respons, checks.
    Scripts,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub enum HttpResponseTab {
    #[default]
    Body,
    Headers,
    Raw,
    /// Penjelasan response dari AI.
    Ai,
    /// Cookie yang dikirim server lewat `Set-Cookie`.
    Cookies,
    /// Hasil checks dan variabel yang disimpan dari script request.
    Checks,
    /// Riwayat respons request ini.
    History,
}

fn default_http_split_ratio() -> f32 {
    0.5
}

/// Target language/tool for the "Copy as Code" request-export dialog.
#[derive(Clone, Debug, PartialEq, Default)]
pub enum CodeLang {
    #[default]
    Curl,
    Python,
    JavaScript,
    NodeJs,
    Go,
    Php,
    Rust,
}

impl CodeLang {
    pub fn label(&self) -> &'static str {
        match self {
            CodeLang::Curl => "cURL",
            CodeLang::Python => "Python",
            CodeLang::JavaScript => "JavaScript (fetch)",
            CodeLang::NodeJs => "Node.js (axios)",
            CodeLang::Go => "Go",
            CodeLang::Php => "PHP",
            CodeLang::Rust => "Rust (reqwest)",
        }
    }

    pub fn all() -> [CodeLang; 7] {
        [
            CodeLang::Curl,
            CodeLang::Python,
            CodeLang::JavaScript,
            CodeLang::NodeJs,
            CodeLang::Go,
            CodeLang::Php,
            CodeLang::Rust,
        ]
    }
}

/// Sent from the background thread back to the UI thread.
#[derive(Debug, Clone, Default)]
pub struct HttpClientResponse {
    pub status: u16,
    pub status_text: String,
    pub body: String,
    pub headers: Vec<(String, String)>,
    pub time_ms: u128,
    pub size_bytes: usize,
    pub error: Option<String>,
    /// Byte mentah body bila bukan teks (gambar, PDF, octet-stream, UTF-8 rusak).
    pub body_bytes: Option<Arc<Vec<u8>>>,
    /// Body dipotong di `http_send::MAX_BODY_BYTES`.
    pub truncated: bool,
    /// Rincian waktu (DNS, connect + TLS, menunggu, unduh) bila terukur.
    pub timing: Option<crate::http_timing::RequestTiming>,
    /// Body JSON yang sudah di-parse di thread kirim (≤ `MAX_TREE_BYTES`),
    /// untuk tampilan pohon tanpa parsing di thread UI.
    pub json: Option<Arc<serde_json::Value>>,
    /// Entri riwayat (sudah disamarkan) yang dibangun di thread kirim.
    pub history_entry: Option<Arc<crate::http_history::HistoryEntry>>,
    /// Token OAuth 2.0 baru bila kirim ini melakukan refresh.
    pub oauth_update: Option<crate::http_auth::OAuthUpdate>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HttpClientState {
    pub url: String,
    pub method: HttpMethod,
    /// HTTP, WebSocket, atau SSE.
    #[serde(default)]
    pub kind: RequestKind,

    // Request config tabs
    pub active_tab: HttpRequestTab,

    // Body
    pub body_type: HttpBodyType,
    pub body_text: String,
    pub form_data: Vec<(String, String, bool)>, // (key, value, enabled)
    /// File yang dikirim sebagai body "Binary".
    #[serde(default)]
    pub body_file: Option<std::path::PathBuf>,
    /// Bagian file multipart: (nama field, path, aktif).
    #[serde(default)]
    pub form_files: Vec<(String, std::path::PathBuf, bool)>,
    /// Body GraphQL (query, variables, operation name). Kosong pada request
    /// lama; dimigrasi dari `body_text` saat dibuka.
    #[serde(default)]
    pub graphql: crate::graphql::GraphqlBody,
    /// State editor GraphQL (skema, explorer, popup). Tidak disimpan.
    #[serde(skip)]
    pub graphql_ui: crate::graphql::GraphqlUiState,
    /// Koneksi WebSocket/SSE dan log pesannya. Tidak disimpan; clone tanpa
    /// koneksi.
    #[serde(skip)]
    pub stream: crate::http_stream::StreamUiState,
    /// Lingkup pewarisan auth: (workspace_id, folder_id) tempat request ini
    /// berada. Diisi saat request dibuka dari collection atau langkah suite;
    /// tetap ada walau `saved_*` dikosongkan (tab langkah suite).
    #[serde(default)]
    pub inherit_scope: Option<(String, Option<String>)>,
    /// Auth induk dari collection terkini milik aplikasi, dihitung ulang tiap
    /// frame oleh `render_http_client` (lihat
    /// [`crate::http_send::refresh_live_parent_auth`]). `None` = belum
    /// dihitung; `Some(None)` = tidak ada auth yang diwarisi.
    #[serde(skip)]
    pub live_parent_auth: Option<Option<(String, crate::http_collection::ParentAuth)>>,

    // Params
    pub params: Vec<(String, String, bool)>,

    // Headers
    pub headers: Vec<(String, String, bool)>,

    // Auth
    pub auth_type: HttpAuthType,
    pub bearer_token: String,
    pub basic_user: String,
    pub basic_pass: String,
    pub api_key_name: String,
    pub api_key_value: String,
    pub api_key_in_header: bool, // true = Header, false = Query Param
    /// Konfigurasi jenis auth lain (X-Internal-Token, Digest, OAuth, AWS, NTLM).
    #[serde(default)]
    pub auth: crate::http_auth::HttpAuthExtra,
    /// Script deklaratif request (tab Scripts).
    #[serde(default)]
    pub script: crate::http_script::RequestScript,

    // Response
    pub response_status: Option<u16>,
    pub response_status_text: String,
    pub response_body: String,
    pub response_headers: Vec<(String, String)>,
    pub response_time_ms: Option<u128>,
    pub response_size_bytes: Option<usize>,
    pub response_error: Option<String>,
    pub response_tab: HttpResponseTab,
    pub is_loading: bool,

    // ── Layout editor ────────────────────────────────────────────────────────
    /// Porsi panel request (0..1) terhadap panel response; bisa digeser user.
    #[serde(default = "default_http_split_ratio")]
    pub split_ratio: f32,
    /// true = request di atas, response di bawah.
    #[serde(default)]
    pub layout_vertical: bool,
    /// Wrap baris panjang pada body response.
    #[serde(default = "default_true")]
    pub response_wrap: bool,
    /// Teks pencarian di body response (transient).
    #[serde(skip)]
    pub response_search: String,
    /// Waktu mulai request yang sedang berjalan, untuk timer live.
    #[serde(skip)]
    pub request_started: Option<std::time::Instant>,
    /// Bantuan AI (prompt, jawaban tertunda, penjelasan). Tidak disimpan.
    #[serde(skip)]
    pub ai: crate::http_ai::HttpAiState,
    /// Variabel `{{KEY}}` dari environment project aktif; diisi ulang setiap
    /// frame dan dipakai saat request dikirim. Tidak disimpan.
    #[serde(skip)]
    pub env_vars: std::collections::HashMap<String, String>,
    /// Nama variabel environment yang ditandai secret; diisi ulang setiap
    /// frame. Copy as Code (mode placeholder) tidak menyalin nilainya.
    #[serde(skip)]
    pub env_secret_keys: std::collections::HashSet<String>,

    /// Channel receiver from background HTTP thread (Arc so Clone works).
    /// Skipped during serialization — recreated at runtime.
    #[serde(skip)]
    pub response_receiver: Option<Arc<Mutex<mpsc::Receiver<HttpClientResponse>>>>,

    /// Byte mentah body respons terakhir (hanya untuk konten biner).
    #[serde(skip)]
    pub response_bytes: Option<Arc<Vec<u8>>>,
    /// Respons terakhir dipotong di batas ukuran body.
    #[serde(skip)]
    pub response_truncated: bool,
    /// Rincian waktu respons terakhir.
    #[serde(skip)]
    pub response_timing: Option<crate::http_timing::RequestTiming>,
    /// Nilai cookie di tab Cookies ditampilkan tanpa samaran.
    #[serde(skip)]
    pub cookies_revealed: bool,
    /// Diminta membuka jendela Cookie Jar untuk jar tab ini (diproses
    /// pemanggil yang punya akses ke `Tabular`).
    #[serde(skip)]
    pub open_cookie_jar: bool,
    /// Hasil script (extract + checks) dari respons terakhir.
    #[serde(skip)]
    pub last_script: Option<crate::http_script::ScriptOutcome>,
    /// Variabel sesi baru dari script, menunggu dipindah ke
    /// `Tabular::http_runtime_vars` oleh pemanggil.
    #[serde(skip)]
    pub pending_vars: Vec<(String, String)>,
    /// Diminta menghapus semua variabel sesi collection tab ini.
    #[serde(skip)]
    pub pending_vars_clear: bool,
    /// Nama variabel sesi yang diminta dihapus satu per satu.
    #[serde(skip)]
    pub pending_vars_remove: Vec<String>,
    /// Buka popover Variables pada frame berikutnya (perintah palette).
    #[serde(skip)]
    pub open_vars_popover: bool,
    /// Salinan variabel sesi collection ini untuk popover; diisi tiap frame.
    #[serde(skip)]
    pub session_vars: Vec<(String, String)>,
    /// Salinan variabel environment project (tanpa nilai sesi); diisi tiap frame.
    #[serde(skip)]
    pub environment_vars: Vec<(String, String)>,
    /// Kunci scope variabel sesi tab ini (collection + environment); diisi
    /// tiap frame, dipakai perintah Clear HTTP Session Variables.
    #[serde(skip)]
    pub vars_scope: String,

    // ── Collection / Saved-request sidebar ───────────────────────────────────
    /// All imported/saved workspaces. Skipped from JSON (loaded separately).
    #[serde(skip)]
    pub workspaces: Vec<crate::http_collection::HttpWorkspace>,

    /// UI state for the collection panel.
    pub collection_panel: crate::http_collection::CollectionPanelState,

    /// If this state comes from or was saved to a collection request, store its tracking metadata.
    #[serde(skip)]
    pub saved_request_id: Option<String>,
    #[serde(skip)]
    pub saved_workspace_id: Option<String>,
    #[serde(skip)]
    pub saved_folder_id: Option<String>,

    /// Transient flag: show the "Save Request" dialog.
    #[serde(skip)]
    pub show_save_dialog: bool,
    /// Collection untuk dialog Save sudah dimuat sekali saat dialog dibuka
    /// (bukan tiap frame); direset saat dialog tertutup.
    #[serde(skip)]
    pub save_dialog_loaded: bool,

    /// Name typed in the save-request dialog.
    #[serde(skip)]
    pub save_dialog_name: String,

    /// Dialog "Save as Example" terbuka dengan nama contoh ini. Tidak disimpan.
    #[serde(skip)]
    pub save_example_dialog: Option<String>,

    /// Pilihan "Use as default" di dialog "Save as Example".
    #[serde(skip)]
    pub save_example_default: bool,

    /// Transient flag: show the "Copy as Code" dialog.
    #[serde(skip)]
    pub show_code_dialog: bool,

    /// Language currently selected in the "Copy as Code" dialog.
    #[serde(skip)]
    pub code_dialog_lang: CodeLang,
    /// "Include secrets" di Copy as Code; selalu mati saat dibuka ulang.
    #[serde(skip)]
    pub code_dialog_include_secrets: bool,

    /// Tab ini mengedit satu langkah integration test; simpan menulis ke
    /// langkah tersebut, bukan ke collection. Tidak disimpan.
    #[serde(skip)]
    pub test_step: Option<crate::http_tests::TestStepRef>,

    /// Environment host aktif hasil resolusi (Folder → Workspace → Global).
    /// Diperbarui tiap frame oleh renderer. Tidak disimpan.
    #[serde(skip)]
    pub resolved_env: Option<crate::http_env::ResolvedApiEnv>,

    /// True saat menunggu konfirmasi user untuk kirim write request ke Production.
    #[serde(skip)]
    pub pending_prod_confirm: bool,

    /// Scope yang sedang dipilih di popover environment URL bar.
    #[serde(skip)]
    pub env_popover_scope: Option<crate::http_env::EnvScopeKind>,

    /// Sedang menampilkan input tambah environment kustom di popover.
    #[serde(skip)]
    pub env_adding_custom: bool,

    /// Nama environment kustom yang sedang diketik di popover.
    #[serde(skip)]
    pub env_new_name: String,

    // ── Riwayat, diff, pohon JSON, pratinjau respons ─────────────────────────
    /// Riwayat respons (terbaru di depan). `None` = belum dimuat.
    #[serde(skip)]
    pub history: Option<Vec<Arc<crate::http_history::HistoryEntry>>>,
    /// Entri dari respons terakhir, menunggu disimpan oleh pemanggil.
    #[serde(skip)]
    pub history_pending: Option<Arc<crate::http_history::HistoryEntry>>,
    /// Riwayat sedang dimuat dari disk.
    #[serde(skip)]
    pub history_loading: bool,
    /// Index entri riwayat yang sedang ditampilkan di Body/Headers/Raw.
    #[serde(skip)]
    pub viewing_history: Option<usize>,
    /// Entri riwayat yang dicentang untuk dibandingkan (`at_ms`).
    #[serde(skip)]
    pub history_checked: Vec<i64>,
    /// Aksi riwayat yang diminta UI, dijalankan pemanggil yang punya `Tabular`.
    #[serde(skip)]
    pub history_action: Option<HistoryAction>,
    /// Dialog konfirmasi "Clear History" sedang terbuka.
    #[serde(skip)]
    pub history_clear_confirm: bool,
    /// Berkas riwayat tidak terbaca (rusak); ditampilkan di tab History
    /// dengan pilihan Clear History / Move Aside.
    #[serde(skip)]
    pub history_error: Option<String>,
    /// Teks Raw entri riwayat yang sedang dilihat (`at_ms`, teks), supaya
    /// tidak dibangun ulang tiap frame.
    #[serde(skip)]
    pub history_raw_cache: Option<(i64, Arc<str>)>,
    /// Tampilan body: teks, pohon, atau pratinjau.
    #[serde(skip)]
    pub response_view: crate::data_table::json_tree::ResponseView,
    /// Status lipatan dan pencarian pohon JSON body.
    #[serde(skip)]
    pub json_tree: crate::data_table::json_tree::JsonTreeState,
    /// Body JSON respons terakhir yang sudah di-parse (thread kirim).
    #[serde(skip)]
    pub response_json: Option<Arc<serde_json::Value>>,
    /// Pratinjau gambar/SVG/HTML respons terakhir.
    #[serde(skip)]
    pub preview: crate::http_preview::PreviewState,
    /// Ukuran file upload (body Binary, file multipart), dibaca di thread
    /// latar supaya render tidak menyentuh disk.
    #[serde(skip)]
    pub upload_sizes: crate::http_client::UploadSizes,
    /// Sign-in browser / refresh manual OAuth 2.0 yang sedang berjalan.
    #[serde(skip)]
    pub(crate) oauth_flow: Option<crate::window_egui::http_oauth_jobs::OAuthFlowJob>,
    /// Token baru dari kirim terakhir, ditulis oleh `http_oauth_jobs::tick`.
    #[serde(skip)]
    pub pending_oauth_update: Option<crate::http_auth::OAuthUpdate>,
    /// Aksi tombol editor auth, diproses `http_oauth_jobs::tick`.
    #[serde(skip)]
    pub(crate) oauth_action: Option<crate::http_client::AuthEditorAction>,
}

/// Aksi riwayat respons dari panel, diproses `http_history_jobs::tick`.
#[derive(Clone, Debug, PartialEq)]
pub enum HistoryAction {
    /// Hapus seluruh riwayat request ini (sudah dikonfirmasi user).
    Clear,
    /// Pindahkan berkas riwayat yang rusak ke `<id>.json.corrupt`.
    MoveAside,
    /// Buka jendela diff: (lama, baru).
    Compare(
        Arc<crate::http_history::HistoryEntry>,
        Arc<crate::http_history::HistoryEntry>,
    ),
}

impl Default for HttpClientState {
    fn default() -> Self {
        Self {
            url: String::new(),
            method: HttpMethod::GET,
            kind: RequestKind::Http,
            active_tab: HttpRequestTab::Body,
            body_type: HttpBodyType::NoBody,
            body_text: String::new(),
            form_data: vec![("".to_string(), "".to_string(), true)],
            body_file: None,
            form_files: Vec::new(),
            graphql: Default::default(),
            graphql_ui: Default::default(),
            stream: Default::default(),
            inherit_scope: None,
            live_parent_auth: None,
            params: vec![("".to_string(), "".to_string(), true)],
            headers: vec![("Accept".to_string(), "*/*".to_string(), true)],
            auth_type: HttpAuthType::NoAuth,
            bearer_token: String::new(),
            basic_user: String::new(),
            basic_pass: String::new(),
            api_key_name: String::new(),
            api_key_value: String::new(),
            api_key_in_header: true,
            auth: Default::default(),
            script: Default::default(),
            response_status: None,
            response_status_text: String::new(),
            response_body: String::new(),
            response_headers: Vec::new(),
            response_time_ms: None,
            response_size_bytes: None,
            response_error: None,
            response_tab: HttpResponseTab::Body,
            is_loading: false,
            split_ratio: default_http_split_ratio(),
            layout_vertical: false,
            response_wrap: true,
            response_search: String::new(),
            request_started: None,
            ai: Default::default(),
            env_vars: Default::default(),
            env_secret_keys: Default::default(),
            response_receiver: None,
            response_bytes: None,
            response_truncated: false,
            response_timing: None,
            cookies_revealed: false,
            open_cookie_jar: false,
            last_script: None,
            pending_vars: Vec::new(),
            pending_vars_clear: false,
            pending_vars_remove: Vec::new(),
            open_vars_popover: false,
            session_vars: Vec::new(),
            environment_vars: Vec::new(),
            vars_scope: String::new(),
            workspaces: Vec::new(),
            collection_panel: crate::http_collection::CollectionPanelState::default(),
            saved_request_id: None,
            saved_workspace_id: None,
            saved_folder_id: None,
            show_save_dialog: false,
            save_dialog_loaded: false,
            save_dialog_name: String::new(),
            save_example_dialog: None,
            save_example_default: false,
            show_code_dialog: false,
            code_dialog_lang: CodeLang::default(),
            code_dialog_include_secrets: false,
            test_step: None,
            resolved_env: None,
            pending_prod_confirm: false,
            env_popover_scope: None,
            env_adding_custom: false,
            env_new_name: String::new(),
            history: None,
            history_pending: None,
            history_loading: false,
            viewing_history: None,
            history_checked: Vec::new(),
            history_action: None,
            history_clear_confirm: false,
            history_error: None,
            history_raw_cache: None,
            response_view: Default::default(),
            json_tree: Default::default(),
            response_json: None,
            preview: Default::default(),
            upload_sizes: Default::default(),
            oauth_flow: None,
            pending_oauth_update: None,
            oauth_action: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum RedisBrowserTypeFilter {
    #[default]
    All,
    String,
    Hash,
    List,
    Set,
    SortedSet,
    Stream,
    Other,
}

impl RedisBrowserTypeFilter {
    pub fn label(&self) -> &'static str {
        match self {
            RedisBrowserTypeFilter::All => "All Key Types",
            RedisBrowserTypeFilter::String => "Strings",
            RedisBrowserTypeFilter::Hash => "Hashes",
            RedisBrowserTypeFilter::List => "Lists",
            RedisBrowserTypeFilter::Set => "Sets",
            RedisBrowserTypeFilter::SortedSet => "Sorted Sets",
            RedisBrowserTypeFilter::Stream => "Streams",
            RedisBrowserTypeFilter::Other => "Other",
        }
    }

    pub fn matches_type(&self, key_type: &str) -> bool {
        match self {
            RedisBrowserTypeFilter::All => true,
            RedisBrowserTypeFilter::String => key_type.eq_ignore_ascii_case("string"),
            RedisBrowserTypeFilter::Hash => key_type.eq_ignore_ascii_case("hash"),
            RedisBrowserTypeFilter::List => key_type.eq_ignore_ascii_case("list"),
            RedisBrowserTypeFilter::Set => key_type.eq_ignore_ascii_case("set"),
            RedisBrowserTypeFilter::SortedSet => {
                key_type.eq_ignore_ascii_case("zset") || key_type.eq_ignore_ascii_case("sorted_set")
            }
            RedisBrowserTypeFilter::Stream => key_type.eq_ignore_ascii_case("stream"),
            RedisBrowserTypeFilter::Other => ![
                "string",
                "hash",
                "list",
                "set",
                "zset",
                "sorted_set",
                "stream",
            ]
            .iter()
            .any(|candidate| key_type.eq_ignore_ascii_case(candidate)),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct RedisBrowserKeyEntry {
    pub key_name: String,
    pub key_type: String,
    pub ttl_label: String,
    pub size_label: String,
}

#[derive(Clone, Debug, Default)]
pub struct RedisBrowserPreview {
    pub key_name: String,
    pub key_type: String,
    pub database_name: String,
    pub ttl_label: String,
    pub size_label: String,
    pub length_label: String,
    pub json_text: String,
    /// Halaman nilai pertama (dan berikutnya lewat "Load more"); `None`
    /// bila preview belum memuat halaman.
    pub page: Option<crate::redis_ops::RedisValuePage>,
}

#[derive(Clone, Debug, Default)]
pub struct RedisBrowserState {
    pub available_keyspaces: Vec<String>,
    pub keyspace_label: String,
    pub keys: Vec<RedisBrowserKeyEntry>,
    pub filter_text: String,
    pub type_filter: RedisBrowserTypeFilter,
    pub remote_search_in_progress: bool,
    pub last_remote_search: Option<String>,
    pub auto_refresh_enabled: bool,
    pub auto_refresh_interval_seconds: u32,
    pub auto_refresh_last_run: Option<std::time::Instant>,
    pub selected_key: Option<String>,
    pub selected_key_type: Option<String>,
    pub preview: Option<RedisBrowserPreview>,
    /// Preview key sedang diambil di latar.
    pub preview_loading: bool,
    pub last_error: Option<String>,
    pub status_text: String,
    /// Koneksi dalam Safety mode Read-only: semua kontrol edit nonaktif.
    pub read_only: bool,
    /// Perubahan yang menunggu konfirmasi (`style::confirm_dialog`),
    /// diterapkan berurutan.
    pub pending_confirm: Option<Vec<crate::redis_ops::RedisEdit>>,
    /// Isi dialog konfirmasi (alasan dari Safety mode).
    pub pending_confirm_reason: Option<String>,
    /// Teks editor nilai string; `Some` selama sedang diedit.
    pub edit_buffer: Option<String>,
    /// Baris halaman yang sedang diedit: indeks baris dan nilai sel baru.
    pub row_edit: Option<(usize, Vec<String>)>,
    /// Isian baris baru (tombol Add).
    pub new_row: Vec<String>,
    /// Isian TTL (detik).
    pub ttl_input: String,
    /// Nama baru saat Rename terbuka.
    pub rename_input: Option<String>,
    /// Halaman berikutnya ("Load more") sedang dimuat.
    pub page_loading: bool,
    /// Perubahan sedang dikirim ke server.
    pub edit_in_flight: bool,
}

#[derive(Clone)]
pub struct TreeNode {
    pub name: String,
    pub children: Vec<TreeNode>,
    pub is_expanded: bool,
    pub(crate) node_type: NodeType,
    pub connection_id: Option<i64>,    // For connection nodes
    pub is_loaded: bool,               // For tracking if tables/columns are loaded
    pub database_name: Option<String>, // For storing database context
    pub file_path: Option<String>,     // For query files
    pub table_name: Option<String>,    // For storing table context for subfolders/items
    pub query: Option<String>,         // For storing custom view queries
    pub description: Option<String>,   // Optional description / table comment
}

impl TreeNode {
    pub fn new(name: String, node_type: NodeType) -> Self {
        Self {
            name,
            children: Vec::new(),
            is_expanded: false,
            node_type,
            connection_id: None,
            is_loaded: true, // Regular nodes are always loaded
            database_name: None,
            file_path: None,
            table_name: None,
            query: None,
            description: None,
        }
    }

    pub fn with_children(name: String, node_type: NodeType, children: Vec<TreeNode>) -> Self {
        Self {
            name,
            children,
            is_expanded: false,
            node_type,
            connection_id: None,
            is_loaded: true,
            database_name: None,
            file_path: None,
            table_name: None,
            query: None,
            description: None,
        }
    }

    pub fn new_connection(name: String, connection_id: i64) -> Self {
        Self {
            name,
            children: Vec::new(),
            is_expanded: false,
            node_type: NodeType::Connection,
            connection_id: Some(connection_id),
            is_loaded: false, // Connection nodes need to load tables
            database_name: None,
            file_path: None,
            table_name: None,
            query: None,
            description: None,
        }
    }

    /// Recursively auto-expand all nested folders in the tree node hierarchy.
    pub fn expand_all_folders(&mut self) {
        if self.node_type.is_folder() {
            self.is_expanded = true;
        }
        for child in &mut self.children {
            child.expand_all_folders();
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ForeignKey {
    pub constraint_name: String,
    pub table_name: String,
    pub column_name: String,
    pub referenced_table_name: String,
    pub referenced_column_name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ForeignKeyRelation {
    pub source_col: String,
    pub target_table: String,
    pub target_col: String,
    pub target_schema: Option<String>,
}

impl ForeignKeyRelation {
    pub fn new(
        source_col: impl Into<String>,
        target_table: impl Into<String>,
        target_col: impl Into<String>,
        target_schema: Option<String>,
    ) -> Self {
        Self {
            source_col: source_col.into(),
            target_table: target_table.into(),
            target_col: target_col.into(),
            target_schema,
        }
    }
}

/// Penanda sel SQL NULL di baris hasil query (`Vec<Vec<String>>`). Diawali
/// byte NUL, yang tidak sah dalam teks SQL, sehingga tidak mungkin bertabrakan
/// dengan string `'NULL'` sungguhan dari database. Semua driver menghasilkan
/// nilai ini untuk NULL; jangan ditampilkan mentah, pakai [`cell_display`]
/// atau `data_table::grid_model::display_value`.
pub const NULL_CELL: &str = "\0NULL";

/// Teks yang ditampilkan atau diekspor untuk sel NULL.
pub const NULL_DISPLAY: &str = "NULL";

/// Apakah sel adalah SQL NULL (bukan teks `NULL`).
pub fn is_null_cell(cell: &str) -> bool {
    cell == NULL_CELL
}

/// Teks sel untuk tampilan/ekspor: NULL menjadi [`NULL_DISPLAY`], sisanya
/// apa adanya.
pub fn cell_display(cell: &str) -> &str {
    if is_null_cell(cell) {
        NULL_DISPLAY
    } else {
        cell
    }
}

/// Zero-copy & memory-efficient cell representation for large payloads (JSON, BLOB, Text)
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub enum CellValue {
    #[default]
    Null,
    Text(String),
    Number(f64),
    Integer(i64),
    Boolean(bool),
    Json(String),
    Bytes(Arc<[u8]>),
}

/// Type alias for SQL values and query parameters
pub type SqlValue = CellValue;

impl std::fmt::Display for CellValue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CellValue::Null => write!(f, "NULL"),
            CellValue::Text(s) => write!(f, "{}", s),
            CellValue::Number(n) => write!(f, "{}", n),
            CellValue::Integer(i) => write!(f, "{}", i),
            CellValue::Boolean(b) => write!(f, "{}", b),
            CellValue::Json(j) => write!(f, "{}", j),
            CellValue::Bytes(b) => write!(f, "<BLOB {} bytes>", b.len()),
        }
    }
}

impl CellValue {
    pub fn is_null(&self) -> bool {
        matches!(self, CellValue::Null)
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            CellValue::Text(s) | CellValue::Json(s) => Some(s.as_str()),
            _ => None,
        }
    }

    pub fn to_display_string(&self) -> String {
        match self {
            CellValue::Null => "NULL".to_string(),
            CellValue::Text(s) => s.clone(),
            CellValue::Number(n) => n.to_string(),
            CellValue::Integer(i) => i.to_string(),
            CellValue::Boolean(b) => b.to_string(),
            CellValue::Json(j) => j.clone(),
            CellValue::Bytes(b) => format!("<BLOB {} bytes>", b.len()),
        }
    }

    pub fn as_bytes(&self) -> Option<&[u8]> {
        match self {
            CellValue::Bytes(b) => Some(b.as_ref()),
            CellValue::Text(s) | CellValue::Json(s) => Some(s.as_bytes()),
            _ => None,
        }
    }

    pub fn from_str_lossy(s: &str) -> Self {
        if s.eq_ignore_ascii_case("null") {
            CellValue::Null
        } else {
            CellValue::Text(s.to_string())
        }
    }
}

impl From<String> for CellValue {
    fn from(s: String) -> Self {
        CellValue::Text(s)
    }
}

impl From<&str> for CellValue {
    fn from(s: &str) -> Self {
        CellValue::Text(s.to_string())
    }
}

impl From<i64> for CellValue {
    fn from(i: i64) -> Self {
        CellValue::Integer(i)
    }
}

impl From<i32> for CellValue {
    fn from(i: i32) -> Self {
        CellValue::Integer(i as i64)
    }
}

impl From<f64> for CellValue {
    fn from(f: f64) -> Self {
        CellValue::Number(f)
    }
}

impl From<bool> for CellValue {
    fn from(b: bool) -> Self {
        CellValue::Boolean(b)
    }
}

impl From<Vec<u8>> for CellValue {
    fn from(v: Vec<u8>) -> Self {
        CellValue::Bytes(Arc::from(v.into_boxed_slice()))
    }
}

impl From<Arc<[u8]>> for CellValue {
    fn from(b: Arc<[u8]>) -> Self {
        CellValue::Bytes(b)
    }
}

impl From<Option<String>> for CellValue {
    fn from(opt: Option<String>) -> Self {
        match opt {
            Some(s) => CellValue::Text(s),
            None => CellValue::Null,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CustomView {
    pub name: String,
    pub query: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DiagramGroup {
    pub id: String,
    pub title: String,
    #[serde(with = "serde_color")]
    pub color: eframe::egui::Color32,
    #[serde(default)]
    #[serde(with = "serde_option_pos2")]
    pub manual_pos: Option<eframe::egui::Pos2>, // For empty groups or manual overriding
    // nodes are linked by group_id in DiagramNode
    /// URL repository git berisi kode yang memakai tabel-tabel group ini.
    /// Ikut disimpan dan disinkron bersama diagram, jadi berlaku untuk semua
    /// user yang punya akses database dan git.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo_url: Option<String>,
    // Folder project lokal sengaja TIDAK disimpan di sini: sifatnya personal
    // per komputer, lihat `crate::diagram_repo_paths`.
}

impl DiagramGroup {
    /// URL git bersama (ikut diagram) yang tidak kosong.
    pub fn shared_repo_url(&self) -> Option<&str> {
        self.repo_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }

    /// Folder project personal group ini di komputer ini.
    pub fn local_repo_path(&self) -> Option<String> {
        crate::diagram_repo_paths::local_repo_path(&self.id)
    }

    /// Group punya URL bersama atau folder project personal.
    pub fn has_repository(&self) -> bool {
        self.shared_repo_url().is_some() || self.local_repo_path().is_some()
    }

    /// Kunci repository (URL git ternormalisasi) untuk tautan ke folder HTTP API.
    pub fn repo_key(&self) -> Option<String> {
        crate::repo_scan::repo_key_for(self.shared_repo_url(), self.local_repo_path().as_deref())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DiagramNode {
    pub id: String, // usually table name
    pub title: String,
    #[serde(with = "serde_pos2")]
    pub pos: eframe::egui::Pos2,
    #[serde(with = "serde_vec2")]
    pub size: eframe::egui::Vec2,
    pub columns: Vec<String>,
    pub foreign_keys: Vec<ForeignKey>, // FKs originating from this table
    #[serde(default)]
    pub group_ids: Vec<String>,
    #[serde(default)]
    pub group_id: Option<String>,
    /// Tipe/PK/nullable per kolom. Kosong untuk file diagram lama atau engine
    /// yang belum mendukung; `columns` tetap sumber urutan nama kolom.
    #[serde(default)]
    pub column_meta: Vec<DiagramColumn>,
    /// Tabel yang tidak ada di database (mis. hasil impor Mermaid). Tidak
    /// dibuang saat diagram disinkronkan ulang dengan skema database.
    #[serde(default)]
    pub detached: bool,
    /// Nama database asal tabel ini (opsional untuk backward compatibility).
    #[serde(default)]
    pub database_name: Option<String>,
    /// ID koneksi asal tabel ini.
    #[serde(default)]
    pub connection_id: Option<i64>,
    /// Nama label koneksi asal (misal "Production Postgres").
    #[serde(default)]
    pub connection_name: Option<String>,
    /// Kolom yang disembunyikan di tampilan diagram (hanya tampilan; search,
    /// relasi, ekspor teks dan DDL tetap melihat semua kolom).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hidden_columns: Vec<String>,
    /// Tampilkan hanya kolom PK dan FK.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub keys_only: bool,
    /// Struktur yang diinginkan (forward engineering). Kolom live tetap di
    /// `columns`/`column_meta`; design adalah target skrip DDL. Client lama
    /// mengabaikan field ini.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub design: Option<TableDesign>,
}

impl Default for DiagramNode {
    fn default() -> Self {
        Self {
            id: String::new(),
            title: String::new(),
            pos: eframe::egui::pos2(0.0, 0.0),
            size: eframe::egui::vec2(150.0, 100.0),
            columns: Vec::new(),
            foreign_keys: Vec::new(),
            group_ids: Vec::new(),
            group_id: None,
            column_meta: Vec::new(),
            detached: false,
            database_name: None,
            connection_id: None,
            connection_name: None,
            hidden_columns: Vec::new(),
            keys_only: false,
            design: None,
        }
    }
}

impl DiagramNode {
    /// Ada kolom yang mungkin disembunyikan (jalur cepat untuk tabel biasa).
    pub fn hides_columns(&self) -> bool {
        self.keys_only || !self.hidden_columns.is_empty()
    }

    /// Kolom ini disembunyikan di tampilan: ada di `hidden_columns`, atau
    /// mode `keys_only` dan kolomnya bukan PK maupun FK.
    pub fn is_column_hidden(&self, name: &str) -> bool {
        self.hidden_columns.iter().any(|c| c == name)
            // Tanpa metadata kolom PK tidak diketahui: keys_only tidak berefek.
            || (self.keys_only
                && !self.column_meta.is_empty()
                && !self.column_info(name).is_some_and(|c| c.is_pk)
                && !self.is_fk_column(name))
    }

    /// Kolom yang tampil, berurutan: (indeks asli, nama).
    pub fn visible_columns(&self) -> Vec<(usize, &str)> {
        let hides = self.hides_columns();
        self.columns
            .iter()
            .enumerate()
            .filter(|(_, c)| !hides || !self.is_column_hidden(c))
            .map(|(i, c)| (i, c.as_str()))
            .collect()
    }

    /// Jumlah kolom yang disembunyikan.
    pub fn hidden_count(&self) -> usize {
        if !self.hides_columns() {
            return 0;
        }
        self.columns
            .iter()
            .filter(|c| self.is_column_hidden(c))
            .count()
    }

    /// Urutan baris tampil kolom ke-`index` (kolom tersembunyi sebelumnya
    /// tidak dihitung).
    pub fn visible_row_of(&self, index: usize) -> usize {
        if !self.hides_columns() {
            return index;
        }
        index
            - self.columns[..index.min(self.columns.len())]
                .iter()
                .filter(|c| self.is_column_hidden(c))
                .count()
    }

    /// Jumlah baris isi tabel di tampilan: kolom tampil plus satu baris
    /// footer "+n hidden columns" bila ada yang disembunyikan.
    pub fn visible_row_count(&self) -> usize {
        let hidden = self.hidden_count();
        self.columns.len() - hidden + usize::from(hidden > 0)
    }

    /// Metadata kolom berdasarkan nama, bila tersedia.
    pub fn column_info(&self, name: &str) -> Option<&DiagramColumn> {
        self.column_meta.iter().find(|c| c.name == name)
    }

    /// Kolom ini sumber foreign key dari tabel ini.
    pub fn is_fk_column(&self, name: &str) -> bool {
        self.foreign_keys
            .iter()
            .any(|fk| fk.column_name == name && fk.table_name == self.id)
    }

    /// Cek apakah tabel ini tergabung dalam group dengan ID tertentu.
    pub fn is_in_group(&self, group_id: &str) -> bool {
        self.group_ids.iter().any(|g| g == group_id) || self.group_id.as_deref() == Some(group_id)
    }

    /// Tambahkan tabel ke suatu group bila belum ada.
    pub fn add_to_group(&mut self, group_id: String) {
        self.ensure_groups_migrated();
        if !self.group_ids.contains(&group_id) {
            self.group_ids.push(group_id);
        }
        self.group_id = self.group_ids.first().cloned();
    }

    /// Hapus tabel dari suatu group.
    pub fn remove_from_group(&mut self, group_id: &str) {
        self.ensure_groups_migrated();
        self.group_ids.retain(|g| g != group_id);
        self.group_id = self.group_ids.first().cloned();
    }

    /// Migrasikan `group_id` tunggal lama ke `group_ids` bila perlu.
    pub fn ensure_groups_migrated(&mut self) {
        if self.group_ids.is_empty() {
            if let Some(gid) = &self.group_id {
                self.group_ids.push(gid.clone());
            }
        } else if self.group_id.is_none() {
            self.group_id = self.group_ids.first().cloned();
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiagramColumn {
    pub name: String,
    #[serde(default)]
    pub type_name: String,
    #[serde(default)]
    pub is_pk: bool,
    /// `None` = tidak diketahui (impor Mermaid, file lama tanpa field ini);
    /// relasi lalu digambar wajib (tepat satu), bukan opsional.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nullable: Option<bool>,
}

/// Foreign key yang dirancang: `column` menunjuk `ref_table.ref_column`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DesignForeignKey {
    pub column: String,
    pub ref_table: String,
    pub ref_column: String,
}

/// Struktur tabel yang diinginkan (forward engineering). Kolom live tetap di `column_meta`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TableDesign {
    pub columns: Vec<DiagramColumn>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub foreign_keys: Vec<DesignForeignKey>,
    /// Tabel dibuat oleh editor design (New Table). Hanya tabel seperti ini
    /// yang ikut dihapus saat design dibuang; tabel impor (DBML/DDL/Mermaid)
    /// juga `detached` tetapi bukan milik design. Berkas lama: `false`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub created_here: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DiagramEdge {
    pub source: String,
    pub target: String,
    pub label: String,
}

/// Asal relasi yang tidak berasal dari foreign key database.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RelationOrigin {
    /// Disarankan dari kemiripan nama kolom lalu diterima user.
    Inferred,
    /// Dibuat manual (Shift+klik kolom).
    Manual,
    /// Berasal dari impor Mermaid.
    Imported,
}

/// Relasi `child.child_column -> parent.parent_column` tanpa FK di database.
/// Disimpan di file diagram, jadi tetap ada saat diagram dibuka ulang.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VirtualRelation {
    pub child: String,
    pub child_column: String,
    pub parent: String,
    pub parent_column: String,
    pub origin: RelationOrigin,
}

/// Status sinkronisasi diagram dengan tabel `diagram_by_tabular` di
/// database target (runtime saja, diisi app).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum DiagramDbStatus {
    /// Belum diperiksa.
    #[default]
    Unknown,
    /// Sedang membandingkan salinan lokal dengan database.
    Checking,
    /// Sedang menyimpan ke database.
    Saving,
    /// Salinan lokal sama dengan database pada revision ini.
    Synced {
        revision: i64,
        updated_by: Option<String>,
        updated_at: Option<String>,
    },
    /// Diagram belum pernah disimpan ke database ini.
    NotInDatabase,
    /// Database tidak bisa dibaca/ditulis; perubahan hanya tersimpan lokal.
    LocalOnly(String),
    /// Ada konflik dengan versi database yang belum diselesaikan.
    MergePending,
}

/// Konflik dengan versi database yang menunggu keputusan user.
#[derive(Clone, Debug)]
pub struct DiagramPendingMerge {
    pub result: crate::diagram_sync::MergeResult,
    pub remote: crate::diagram_storage::DiagramRecord,
    /// Popup merge sedang tampil (ditutup = diputuskan nanti).
    pub visible: bool,
}

/// Status materialisasi sebuah link database (runtime saja).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum LinkStatus {
    /// Belum dimuat sejak diagram dibuka.
    #[default]
    Pending,
    /// Isi kontainer sudah dimuat dari diagram sumber.
    Loaded,
    /// Gagal dimuat (koneksi tidak ditemukan / offline). Relasi lintas
    /// database ke link ini dibiarkan dorman, tidak dibuang.
    Failed(String),
}

/// Referensi ke diagram database lain yang ditampilkan sebagai kontainer.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LinkedDatabase {
    /// Namespace stabil untuk id node/group/relasi (`{link_id}::{table}`).
    /// Tidak bergantung pada `connection_id` supaya relasi lintas database
    /// tetap valid saat diagram dibuka di mesin lain.
    pub link_id: String,
    /// ID koneksi lokal; hanya valid di mesin pembuatnya.
    #[serde(default)]
    pub connection_id: Option<i64>,
    /// Nama koneksi, dipakai sebagai fallback resolusi antar mesin.
    #[serde(default)]
    pub connection_name: String,
    pub database_name: String,
    /// Posisi pojok kiri atas kontainer di kanvas host.
    #[serde(with = "serde_pos2")]
    pub offset: eframe::egui::Pos2,
    #[serde(with = "serde_color")]
    pub color: eframe::egui::Color32,
    #[serde(skip)]
    pub status: LinkStatus,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DiagramState {
    pub nodes: Vec<DiagramNode>,
    pub edges: Vec<DiagramEdge>,
    pub groups: Vec<DiagramGroup>,
    /// ID group turunan skema (komentar/prefix tabel) yang dihapus user.
    /// Tanpa penanda ini `merge_schema` akan membuatnya lagi di sinkron berikutnya.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub deleted_group_ids: Vec<String>,
    #[serde(with = "serde_vec2")]
    pub pan: eframe::egui::Vec2,
    pub zoom: f32,
    #[serde(skip)]
    pub dragging_node: Option<String>,
    #[serde(skip)]
    pub dragging_offset: eframe::egui::Vec2,
    #[serde(skip)]
    pub last_mouse_pos: Option<eframe::egui::Pos2>,
    pub is_centered: bool,
    #[serde(skip)]
    pub save_requested: bool,
    #[serde(skip)]
    pub db_status: DiagramDbStatus,
    /// Waktu perubahan terakhir yang belum dikirim ke database (autosave
    /// ke database menunggu beberapa detik tanpa perubahan).
    #[serde(skip)]
    pub db_dirty_since: Option<std::time::Instant>,
    #[serde(skip)]
    pub pending_merge: Option<Box<DiagramPendingMerge>>,
    #[serde(skip)]
    pub renaming_group: Option<String>,
    #[serde(skip)]
    pub selected_edge: Option<(String, String)>, // (source_id, target_id)
    #[serde(skip)]
    pub selected_column: Option<(String, String)>, // (table_name, column_name)
    #[serde(skip)]
    pub add_group_popup: Option<eframe::egui::Pos2>, // Popup for adding group
    #[serde(skip)]
    pub new_group_buffer: String,
    #[serde(skip)]
    pub table_comments: std::collections::HashMap<String, String>,
    #[serde(skip)]
    pub group_pattern: Option<String>,
    #[serde(skip)]
    pub search_query: String,
    #[serde(skip)]
    pub show_search: bool,
    #[serde(skip, default = "default_true")]
    pub search_tables: bool,
    #[serde(skip, default = "default_true")]
    pub search_columns: bool,
    #[serde(skip, default = "default_true")]
    pub search_groups: bool,
    /// Tampilkan grid latar.
    #[serde(default = "default_true")]
    pub show_grid: bool,
    /// Mencegah tabel tumpang tindih (anti-overlap / collision avoidance).
    #[serde(default = "default_true")]
    pub prevent_overlap: bool,
    /// Tampilkan garis relasi / link kolom antar tabel.
    #[serde(default = "default_true")]
    pub show_relations: bool,
    /// Tampilkan relasi foreign key database.
    #[serde(default = "default_true")]
    pub show_fk_relations: bool,
    /// Notasi ujung relasi (titik atau crow's foot). Preferensi tampilan lokal.
    #[serde(default, skip_serializing_if = "is_default")]
    pub relation_notation: crate::diagram_notation::RelationNotation,
    /// Tampilkan minimap di pojok kanan bawah. Preferensi tampilan lokal.
    #[serde(default = "default_true")]
    pub show_minimap: bool,
    /// Tampilkan relasi virtual (disarankan, manual, impor).
    #[serde(default = "default_true")]
    pub show_virtual_relations: bool,
    /// Tampilkan relasi bawaan database yang di-link.
    #[serde(default = "default_true")]
    pub show_linked_relations: bool,
    /// Simpan otomatis setiap perubahan layout. Bila mati, perubahan hanya
    /// disimpan lewat tombol Save / Cmd S.
    #[serde(default = "default_true")]
    pub auto_save: bool,
    /// Ada perubahan yang belum disimpan karena auto save mati.
    #[serde(skip)]
    pub unsaved_changes: bool,
    /// Paksa simpan walau auto save mati (mis. toggle auto save, link database).
    #[serde(skip)]
    pub force_save: bool,
    /// Relasi tanpa FK database (disarankan, manual, atau hasil impor).
    #[serde(default)]
    pub virtual_relations: Vec<VirtualRelation>,
    #[serde(skip)]
    pub selected_virtual: Option<usize>,
    /// Jendela saran relasi yang sedang terbuka: (saran, dicentang).
    #[serde(skip)]
    pub relation_suggestions: Option<Vec<(crate::diagram_relations::RelationSuggestion, bool)>>,
    /// Pencarian saran relasi seluruh diagram yang sedang berjalan di background.
    #[serde(skip)]
    pub relation_suggest_job: Option<crate::diagram_relations::RelationSuggestJob>,
    /// Judul / target kolom pencarian relasi (misal "devices.imei" atau "imei").
    #[serde(skip)]
    pub relation_suggestions_title: Option<String>,
    /// Teks input pencarian relasi berdasarkan nama kolom.
    #[serde(skip)]
    pub relation_column_search_query: String,
    /// Filter database pada jendela saran relasi (None = semua database).
    #[serde(skip)]
    pub relation_database_filter: Option<String>,
    /// Ambang minimum skor kecocokan (persen, 0 = tampilkan semua) pada jendela saran relasi.
    #[serde(skip)]
    pub relation_min_match: u8,
    /// Mode Source → Destination pada jendela saran relasi (false = cari nama kolom).
    #[serde(skip)]
    pub relation_pair_mode: bool,
    /// Tabel + kolom sumber (parent) pada mode Source → Destination, mis. `users.id`.
    #[serde(skip)]
    pub relation_source_table: Option<String>,
    #[serde(skip)]
    pub relation_source_column: Option<String>,
    /// Tabel tujuan (None = semua tabel) pada mode Source → Destination.
    #[serde(skip)]
    pub relation_dest_table: Option<String>,
    /// Pola kolom tujuan (child), dipisah koma, mendukung wildcard `*`.
    #[serde(skip)]
    pub relation_dest_columns: String,
    /// Mode navigasi Hand Tool (geser kanvas bebas tanpa memindahkan tabel).
    #[serde(skip)]
    pub hand_tool: bool,
    /// Database lain yang di-link ke diagram ini. Hanya referensinya yang
    /// disimpan; isi kontainernya dimaterialisasi ulang dari diagram sumber.
    #[serde(default)]
    pub linked_databases: Vec<LinkedDatabase>,
    /// Relasi virtual bawaan diagram sumber (read-only, tidak disimpan).
    /// Relasi yang dibuat di diagram gabungan tetap di `virtual_relations`.
    #[serde(skip)]
    pub linked_relations: Vec<VirtualRelation>,
    /// Modal dialog "Link Database" yang sedang aktif.
    #[serde(skip)]
    pub show_link_modal: bool,
    /// ID koneksi yang dipilih dalam modal dialog.
    #[serde(skip)]
    pub link_modal_conn: Option<i64>,
    /// Nama database yang dipilih dalam modal dialog.
    #[serde(skip)]
    pub link_modal_db: String,
    /// Bila `Some`, modal mengganti koneksi link yang sudah ada (relink)
    /// sehingga id node dan relasi lintas database tetap utuh.
    #[serde(skip)]
    pub link_modal_relink: Option<String>,
    /// Daftar database koneksi terpilih di modal (dimuat sekali per koneksi).
    #[serde(skip)]
    pub link_modal_db_options: Vec<String>,
    /// Koneksi asal `link_modal_db_options`; beda dengan koneksi terpilih
    /// berarti daftar perlu dimuat ulang.
    #[serde(skip)]
    pub link_modal_db_options_for: Option<i64>,
    /// Paksa muat ulang daftar database langsung dari server.
    #[serde(skip)]
    pub link_modal_db_reload: bool,
    /// Judul kustom dokumen diagram (opsional).
    #[serde(default)]
    pub diagram_title: Option<String>,
    /// Remote ID jika diagram ini disinkronkan ke server.
    #[serde(default)]
    pub remote_id: Option<String>,
    /// Skema live sedang diambil di background; tampilan masih dari cache.
    #[serde(skip)]
    pub schema_syncing: bool,
    /// Mode fokus: hanya tabel ini dan tabel yang berelasi yang tampil
    /// normal, sisanya diredupkan.
    #[serde(skip)]
    pub focus_table: Option<String>,
    /// Mode fokus group: anggota group ini dan tabel yang berelasi dengan
    /// anggotanya tampil normal, sisanya diredupkan. Tidak pernah aktif
    /// bersamaan dengan `focus_table`.
    #[serde(skip)]
    pub focus_group: Option<String>,
    /// Animasi pan/zoom viewport yang sedang berjalan (mis. setelah
    /// double-click judul tabel).
    #[serde(skip)]
    pub view_anim: Option<DiagramViewAnimation>,
    /// Animasi aliran data di relasi kolom milik tabel ini.
    #[serde(skip)]
    pub flow_anim: Option<DiagramFlowAnimation>,
    /// Panel daftar relasi untuk tabel ini (None = panel tertutup).
    #[serde(skip)]
    pub relations_panel: Option<String>,
    /// Teks pencarian di panel relasi.
    #[serde(skip)]
    pub relations_panel_query: String,
    /// Bila `Some(tabel)`, diagram ini adalah subset hasil "Open in new tab"
    /// dari mode fokus: hanya tabel tersebut dan tabel yang berelasi. Tab
    /// seperti ini bukan host database-nya, jadi tidak pernah disimpan,
    /// disinkronkan skema, atau dipakai sebagai sumber link.
    #[serde(skip)]
    pub scoped_to: Option<String>,
    /// Engine database diagram ini (diisi app dari koneksi) agar design
    /// dibandingkan dengan aturan tipe engine yang benar.
    #[serde(skip)]
    pub engine: Option<crate::models::enums::DatabaseType>,
    /// Modal editor design tabel yang sedang terbuka.
    #[serde(skip)]
    pub design_editor: Option<crate::diagram_design_view::DesignDraft>,
    /// Tabel asal diagram fokus (tab "<tabel> + related"); digambar dengan
    /// glow agar mudah ditemukan di antara tabel yang berelasi.
    #[serde(skip)]
    pub focus_origin: Option<String>,
    /// Modal pengaturan repository group yang sedang terbuka.
    #[serde(skip)]
    pub group_repo_editor: Option<GroupRepoDraft>,
    /// Jendela saran tabel dari repository (sedang memindai atau hasil).
    #[serde(skip)]
    pub group_table_suggestions: Option<GroupTableSuggestions>,
    /// Popup "Search Table to Add" untuk memilih tabel diagram ke sebuah group.
    #[serde(skip)]
    pub group_table_picker: Option<GroupTablePicker>,
    /// Sticky note Markdown yang ditempel ke tabel atau group. Ikut disimpan
    /// dan disinkron bersama diagram, jadi bisa dibaca semua user yang
    /// membuka diagram database ini.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<DiagramNote>,
    /// Tampilkan kartu note di kanvas.
    #[serde(default = "default_true")]
    pub show_notes: bool,
    /// Note yang sedang dibuka di kanvas oleh user ini (tidak disimpan;
    /// note `pinned` selalu tampil).
    #[serde(skip)]
    pub open_notes: std::collections::HashSet<String>,
    /// Jendela daftar note: `Some(None)` = semua note, `Some(Some(a))` =
    /// hanya note milik anchor `a`.
    #[serde(skip)]
    pub notes_panel: Option<Option<NoteAnchor>>,
    #[serde(skip)]
    pub notes_panel_query: String,
    /// Modal editor note yang sedang terbuka.
    #[serde(skip)]
    pub note_editor: Option<NoteDraft>,
    /// Modal edit relasi virtual yang sedang terbuka (double-click garis relasi).
    #[serde(skip)]
    pub relation_editor: Option<RelationEditDraft>,
    /// Endpoint HTTP API yang memakai tabel diagram ini (hasil generate dari
    /// repository group atau ditautkan manual). Ikut disimpan dan disinkron.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub endpoint_links: Vec<EndpointLink>,
    /// Tampilkan badge endpoint di header tabel.
    #[serde(default = "default_true")]
    pub show_endpoints: bool,
    /// Panel daftar endpoint untuk tabel ini (None = tertutup).
    #[serde(skip)]
    pub endpoints_panel: Option<String>,
    #[serde(skip)]
    pub endpoints_panel_query: String,
    /// Proses bisnis (flow card) beserta langkahnya. Card HTTP tanpa langkah
    /// dibuat dari `endpoint_links` oleh `diagram_flow::sync_cards_from_links`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub flow_cards: Vec<FlowCard>,
    /// Cara endpoint ditampilkan; `show_endpoints` tetap saklar tampil/sembunyi.
    #[serde(default, skip_serializing_if = "is_default")]
    pub endpoint_display: EndpointDisplay,
    /// Flow card terpilih.
    #[serde(skip)]
    pub selected_flow: Option<String>,
    /// Indeks langkah card terpilih yang detailnya sedang dibuka di card.
    #[serde(skip)]
    pub flow_open_step: Option<usize>,
    /// Tinggi bagian bawah card terpilih (tombol + tabel) terukur di frame
    /// terakhir, koordinat diagram; card memanjang setinggi ini.
    #[serde(skip)]
    pub flow_footer_h: f32,
    /// Posisi card (koordinat diagram) yang digeser pengguna, per id card.
    /// Card tanpa entri ditata otomatis di samping tabelnya.
    #[serde(skip)]
    pub flow_card_pos: std::collections::HashMap<String, eframe::egui::Pos2>,
    /// Flow card yang sedang difokuskan (meredupkan lainnya). Tidak pernah
    /// aktif bersamaan dengan `focus_table` atau `focus_group`.
    #[serde(skip)]
    pub focus_flow: Option<String>,
    /// Pemutaran animasi langkah flow card.
    #[serde(skip)]
    pub flow_play: Option<FlowPlayback>,
    /// Jendela progress generate alur bisnis (AI).
    #[serde(skip)]
    pub flow_gen: Option<FlowGenWindow>,
    /// Riwayat undo/redo dokumen diagram (runtime saja, tidak disimpan).
    #[serde(skip)]
    pub history: crate::diagram_history::DiagramHistory,
    /// Perintah dari menu bar / command palette yang menunggu dijalankan
    /// `render_diagram` pada frame berikutnya.
    #[serde(skip)]
    pub pending_commands: Vec<crate::diagram_commands::DiagramCommand>,
    /// Search box diagram fokus pada frame ini (bukan "sedang mengetik"
    /// untuk riwayat undo).
    #[serde(skip)]
    pub search_focused: bool,
    /// Tabel terpilih di kanvas (id node). Runtime saja.
    #[serde(skip)]
    pub selected_nodes: std::collections::BTreeSet<String>,
    /// Persegi marquee (awal, ujung) dalam koordinat diagram selama Shift+drag
    /// di latar kosong.
    #[serde(skip)]
    pub marquee: Option<(eframe::egui::Pos2, eframe::egui::Pos2)>,
}

/// Endpoint HTTP API yang membaca/menulis sebuah tabel diagram.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EndpointLink {
    /// Id node tabel di diagram.
    pub table: String,
    /// Method HTTP, huruf besar (`GET`, `POST`, …).
    pub method: String,
    /// Path route, mis. `/users/{id}`.
    pub path: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub summary: String,
    /// Id `SavedRequest` di collection HTTP (hanya ada di komputer yang
    /// punya collection-nya).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    /// Kunci repository asal (lihat `repo_scan::repo_key`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo_key: Option<String>,
    /// Lokasi definisi route di repository (`path/file:line`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

impl EndpointLink {
    /// Identitas logis link: tabel + method + path.
    pub fn same_endpoint(&self, other: &EndpointLink) -> bool {
        self.table == other.table
            && self.method.eq_ignore_ascii_case(&other.method)
            && self.path == other.path
    }
}

/// Cara endpoint HTTP ditampilkan di kanvas diagram.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EndpointDisplay {
    /// Panel "API rail" di kiri kanvas, tanpa badge di tabel; di kanvas
    /// hanya card endpoint terpilih yang tampil, di samping tabel-tabelnya.
    /// `cards` adalah mode pita API yang sudah dihapus; file lama yang
    /// memakainya dibaca sebagai rail.
    #[serde(alias = "cards")]
    Rail,
    /// Hanya badge "API n" di header tabel; tanpa rail dan tanpa card.
    Badges,
    /// Rail plus badge. Sebagai default nilainya tidak ditulis ke file.
    #[default]
    Both,
}

impl EndpointDisplay {
    /// Panel rail tampil, dan card endpoint terpilih bisa tampil di kanvas.
    pub fn shows_rail(self) -> bool {
        matches!(self, Self::Rail | Self::Both)
    }

    pub fn shows_badges(self) -> bool {
        matches!(self, Self::Badges | Self::Both)
    }
}

/// Jenis pemicu sebuah flow.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum FlowTriggerKind {
    #[default]
    Http,
    Job,
    Queue,
    Cron,
    Event,
    Cli,
    /// Jenis dari versi Tabular yang lebih baru.
    #[serde(other)]
    Unknown,
}

/// Pemicu flow: endpoint HTTP, job, topik queue, jadwal cron, dan lain-lain.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlowTrigger {
    #[serde(default)]
    pub kind: FlowTriggerKind,
    /// Method HTTP huruf besar; kosong untuk trigger non-HTTP.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub method: String,
    /// Path route (`/users/{id}`), nama job, topik queue, atau ekspresi cron.
    #[serde(default)]
    pub target: String,
}

/// Resource yang disentuh sebuah langkah. Ditulis sebagai
/// `{"kind": "table", "id": "users"}`.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, schemars::JsonSchema)]
#[serde(tag = "kind", content = "id", rename_all = "snake_case")]
pub enum FlowTarget {
    /// Id node tabel di diagram.
    Table(String),
    /// Layanan luar, mis. "Stripe API".
    External(String),
    Queue(String),
    Cache(String),
    /// Id `FlowCard` lain (proses bersambung).
    Flow(String),
    /// Jenis target dari versi Tabular yang lebih baru.
    Unknown,
}

impl<'de> Deserialize<'de> for FlowTarget {
    /// `#[serde(other)]` menolak target asing yang membawa `id`, jadi jenis
    /// yang tidak dikenal ditangkap lewat varian untagged.
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(tag = "kind", content = "id", rename_all = "snake_case")]
        enum Known {
            Table(String),
            External(String),
            Queue(String),
            Cache(String),
            Flow(String),
        }
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Raw {
            Known(Known),
            Other(serde::de::IgnoredAny),
        }
        Ok(match Raw::deserialize(d)? {
            Raw::Known(Known::Table(id)) => FlowTarget::Table(id),
            Raw::Known(Known::External(id)) => FlowTarget::External(id),
            Raw::Known(Known::Queue(id)) => FlowTarget::Queue(id),
            Raw::Known(Known::Cache(id)) => FlowTarget::Cache(id),
            Raw::Known(Known::Flow(id)) => FlowTarget::Flow(id),
            Raw::Other(_) => FlowTarget::Unknown,
        })
    }
}

impl FlowTarget {
    /// Id tabel bila target ini tabel diagram.
    pub fn table(&self) -> Option<&str> {
        match self {
            FlowTarget::Table(t) => Some(t),
            _ => None,
        }
    }
}

/// Operasi sebuah langkah terhadap targetnya.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FlowOp {
    Read,
    Insert,
    Update,
    Delete,
    Upsert,
    Call,
    Publish,
    Consume,
    /// Operasi dari versi Tabular yang lebih baru.
    #[serde(other)]
    Unknown,
}

/// Jenis langkah di dalam flow.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum FlowStepKind {
    Auth,
    Validate,
    Db,
    External,
    Queue,
    Cache,
    #[default]
    Logic,
    Branch,
    Respond,
    /// Jenis dari versi Tabular yang lebih baru.
    #[serde(other)]
    Unknown,
}

/// Satu langkah di dalam flow.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct FlowStep {
    #[serde(default)]
    pub kind: FlowStepKind,
    #[serde(default)]
    pub title: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub detail: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<FlowTarget>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub op: Option<FlowOp>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub columns: Vec<String>,
    /// `path/file:line` di repository.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// Syarat langkah ini dijalankan, mis. "if coupon present".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub condition: Option<String>,
}

/// Asal-usul alur hasil generate.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlowMeta {
    /// Commit HEAD saat generate (informasi saja).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    /// RFC 3339.
    #[serde(default)]
    pub generated_at: String,
    #[serde(default)]
    pub backend: String,
    /// AI hanya melihat cuplikan, bukan seluruh repository.
    #[serde(default)]
    pub partial: bool,
    /// File yang dibaca AI untuk alur ini (relatif ke root repository).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub source_files: Vec<String>,
    /// md5 gabungan isi `source_files`; beda berarti alur perlu di-generate ulang.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source_hash: String,
}

/// Satu proses bisnis yang tampil sebagai card di kanvas diagram.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct FlowCard {
    /// Id stabil (`flw_<n>`), lihat `diagram_flow::new_flow_id`.
    pub id: String,
    #[serde(default)]
    pub trigger: FlowTrigger,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub summary: String,
    /// Kunci repository asal (lihat `repo_scan::repo_key`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo_key: Option<String>,
    /// Lokasi definisi route di repository (`path/file:line`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// Id `SavedRequest`; hanya ada di komputer yang punya collection-nya.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<FlowStep>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meta: Option<FlowMeta>,
}

/// Pemutaran animasi langkah sebuah flow card (runtime saja).
#[derive(Clone, Debug, PartialEq)]
pub struct FlowPlayback {
    pub card_id: String,
    /// Posisi waktu di timeline (detik), sudah memperhitungkan kecepatan.
    pub position: f64,
    /// `egui::InputState::time` pada frame terakhir; `None` saat jeda atau
    /// sebelum frame pertama pemutaran.
    pub last_tick: Option<f64>,
    pub speed: f32,
    /// `false` = dijeda (juga setelah sampai `Done`).
    pub playing: bool,
}

/// Jendela progress job generate alur bisnis sebuah diagram (runtime saja).
/// Job-nya sendiri ada di `window_egui::diagram::DiagramFlowGenJob`.
#[derive(Clone, Debug, Default)]
pub struct FlowGenWindow {
    /// Judul group atau folder repository yang sedang diproses.
    pub scope: String,
    /// Label repository (path lokal atau URL tanpa kredensial).
    pub repo_label: String,
    /// Repository ke-`repo_index` (mulai 1) dari `repo_total`.
    pub repo_index: usize,
    pub repo_total: usize,
    /// Jumlah card yang diminta.
    pub card_count: usize,
    /// Tahapan kemajuan repository yang sedang diproses.
    pub progress: Vec<crate::agent::harness::ProgressStep>,
    /// `true` selama job background belum selesai.
    pub running: bool,
    /// Pesan gagal job (bukan kegagalan per card).
    pub error: Option<String>,
    /// Catatan tambahan, mis. AI hanya melihat cuplikan.
    pub note: Option<String>,
    /// Card yang alurnya berhasil di-generate.
    pub generated: usize,
    /// Card yang dilewati karena file sumbernya tidak berubah.
    pub skipped_fresh: usize,
    /// (label endpoint, pesan) untuk card yang gagal.
    pub failed: Vec<(String, String)>,
    /// Permintaan batal dari user; dibaca oleh poller job.
    pub cancel_requested: bool,
    /// `true` = jendela disembunyikan; job tetap berjalan dan terlihat di
    /// panel Background Processes. Hasilnya dilaporkan lewat toast.
    pub hidden: bool,
    /// Entri job ini di `window_egui::background_tasks`.
    pub task_id: Option<u64>,
    pub started_at: Option<std::time::Instant>,
    pub last_activity_at: Option<std::time::Instant>,
    pub elapsed: Option<std::time::Duration>,
}

/// Draft modal edit relasi virtual: tabel tetap, kolom kedua ujung bisa diganti.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelationEditDraft {
    /// Indeks di `virtual_relations` saat modal dibuka.
    pub index: usize,
    /// Relasi saat modal dibuka; bila isinya sudah berubah, modal ditutup
    /// supaya tidak menimpa relasi lain.
    pub original: VirtualRelation,
    pub child_column: String,
    pub parent_column: String,
    pub child_filter: String,
    pub parent_filter: String,
    /// Pesan validasi terakhir (mis. relasi duplikat).
    pub error: Option<String>,
    /// Kolom terpilih sudah di-scroll ke tampilan (frame pertama).
    pub scrolled: bool,
}

/// Tempat sebuah note ditempelkan.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", content = "id", rename_all = "snake_case")]
pub enum NoteAnchor {
    /// Id node tabel.
    Table(String),
    /// Id group.
    Group(String),
}

impl NoteAnchor {
    pub fn id(&self) -> &str {
        match self {
            NoteAnchor::Table(id) | NoteAnchor::Group(id) => id,
        }
    }
}

/// Sticky note Markdown. Link `[[tabel]]` gaya Obsidian di `body` digambar
/// sebagai garis putus-putus dari kartu ke tabel tujuan.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DiagramNote {
    pub id: String,
    pub anchor: NoteAnchor,
    #[serde(default)]
    pub title: String,
    /// Isi Markdown.
    #[serde(default)]
    pub body: String,
    #[serde(with = "serde_color")]
    pub color: eframe::egui::Color32,
    /// Posisi kartu relatif ke pojok kiri atas anchor (koordinat diagram).
    /// `None` = belum ditata; ditata otomatis saat pertama tampil.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset: Option<[f32; 2]>,
    /// Ukuran kartu (koordinat diagram).
    #[serde(default = "default_note_size")]
    pub size: [f32; 2],
    /// Selalu tampil di kanvas untuk semua user.
    #[serde(default)]
    pub pinned: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    /// RFC 3339.
    #[serde(default)]
    pub created_at: String,
    /// RFC 3339.
    #[serde(default)]
    pub updated_at: String,
}

fn default_note_size() -> [f32; 2] {
    crate::diagram_notes::DEFAULT_NOTE_SIZE
}

/// Isi modal editor note. `note_id` = `None` berarti note baru.
#[derive(Clone, Debug, PartialEq)]
pub struct NoteDraft {
    pub note_id: Option<String>,
    pub anchor: NoteAnchor,
    pub title: String,
    pub body: String,
    pub color: eframe::egui::Color32,
    pub pinned: bool,
    /// Tampilkan pratinjau Markdown di samping editor.
    pub preview: bool,
    /// Konfirmasi hapus sedang ditampilkan.
    pub confirm_delete: bool,
}

/// Isi modal "Group Repository" yang sedang diedit.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GroupRepoDraft {
    pub group_id: String,
    /// Folder project lokal.
    pub path: String,
    /// URL git.
    pub url: String,
    /// `url` diisi otomatis dari `.git/config` folder (belum diubah user),
    /// jadi boleh diganti lagi saat folder berubah.
    pub url_auto: bool,
}

/// Status popup "Search Table to Add" untuk satu group.
#[derive(Clone, Debug, Default)]
pub struct GroupTablePicker {
    pub group_id: String,
    pub group_title: String,
    /// Teks pencarian nama tabel.
    pub query: String,
    /// Id tabel yang dicentang.
    pub selected: std::collections::HashSet<String>,
}

/// Status jendela "Suggested tables" untuk satu group.
#[derive(Clone, Debug, Default)]
pub struct GroupTableSuggestions {
    pub group_id: String,
    pub group_title: String,
    /// Tahapan kemajuan selama pemindaian berjalan.
    pub progress: Vec<crate::agent::harness::ProgressStep>,
    /// `true` selama job background belum selesai.
    pub running: bool,
    /// Pesan gagal (pemindaian atau AI); hasil grep tetap bisa tampil.
    pub error: Option<String>,
    /// Catatan tambahan, mis. AI gagal dan hasil memakai pencarian teks saja.
    pub note: Option<String>,
    /// Saran tabel beserta status centang.
    pub items: Vec<(crate::repo_scan::TableSuggestion, bool)>,
    /// Nama tabel yang disebut kode tetapi tidak ada di diagram.
    pub unknown: Vec<String>,
    /// Permintaan batal dari user; dibaca oleh poller job.
    pub cancel_requested: bool,
    /// `true` = jendela disembunyikan; pemindaian tetap berjalan dan terlihat
    /// di panel Background Processes.
    pub hidden: bool,
    /// Entri job ini di `window_egui::background_tasks`.
    pub task_id: Option<u64>,
    /// Waktu pemindaian dimulai (untuk menampilkan durasi).
    pub started_at: Option<std::time::Instant>,
    /// Waktu event kemajuan terakhir diterima (untuk mendeteksi macet).
    pub last_activity_at: Option<std::time::Instant>,
    /// Durasi total setelah selesai.
    pub elapsed: Option<std::time::Duration>,
}

/// Tween viewport diagram dari (pan, zoom) awal ke tujuan.
#[derive(Clone, Debug, PartialEq)]
pub struct DiagramViewAnimation {
    pub from_pan: eframe::egui::Vec2,
    pub to_pan: eframe::egui::Vec2,
    pub from_zoom: f32,
    pub to_zoom: f32,
    /// Waktu mulai (detik, dari `egui::InputState::time`).
    pub start_time: f64,
    pub duration: f64,
}

/// Partikel aliran data yang bergerak di relasi kolom sebuah tabel.
#[derive(Clone, Debug, PartialEq)]
pub struct DiagramFlowAnimation {
    pub table_id: String,
    /// Waktu mulai (detik, dari `egui::InputState::time`).
    pub start_time: f64,
}

impl Default for DiagramState {
    fn default() -> Self {
        Self {
            nodes: Vec::new(),
            edges: Vec::new(),
            groups: Vec::new(),
            pan: eframe::egui::Vec2::ZERO,
            zoom: 1.0,
            dragging_node: None,
            dragging_offset: eframe::egui::Vec2::ZERO,
            last_mouse_pos: None,
            is_centered: false,
            save_requested: false,
            db_status: DiagramDbStatus::Unknown,
            db_dirty_since: None,
            pending_merge: None,
            renaming_group: None,
            selected_edge: None,
            selected_column: None,
            add_group_popup: None,
            new_group_buffer: String::new(),
            table_comments: std::collections::HashMap::new(),
            group_pattern: None,
            deleted_group_ids: Vec::new(),
            search_query: String::new(),
            show_search: false,
            search_tables: true,
            search_columns: true,
            search_groups: true,
            show_grid: true,
            prevent_overlap: true,
            show_relations: true,
            relation_notation: Default::default(),
            show_minimap: true,
            show_fk_relations: true,
            show_virtual_relations: true,
            show_linked_relations: true,
            auto_save: true,
            unsaved_changes: false,
            force_save: false,
            virtual_relations: Vec::new(),
            selected_virtual: None,
            relation_suggestions: None,
            relation_suggest_job: None,
            relation_suggestions_title: None,
            relation_column_search_query: String::new(),
            relation_database_filter: None,
            relation_min_match: 0,
            relation_pair_mode: false,
            relation_source_table: None,
            relation_source_column: None,
            relation_dest_table: None,
            relation_dest_columns: String::new(),
            hand_tool: false,
            linked_databases: Vec::new(),
            linked_relations: Vec::new(),
            show_link_modal: false,
            link_modal_conn: None,
            link_modal_db: String::new(),
            link_modal_relink: None,
            link_modal_db_options: Vec::new(),
            link_modal_db_options_for: None,
            link_modal_db_reload: false,
            diagram_title: None,
            remote_id: None,
            schema_syncing: false,
            focus_table: None,
            focus_group: None,
            view_anim: None,
            flow_anim: None,
            relations_panel: None,
            relations_panel_query: String::new(),
            scoped_to: None,
            engine: None,
            design_editor: None,
            focus_origin: None,
            group_repo_editor: None,
            group_table_suggestions: None,
            group_table_picker: None,
            notes: Vec::new(),
            show_notes: true,
            open_notes: std::collections::HashSet::new(),
            notes_panel: None,
            notes_panel_query: String::new(),
            note_editor: None,
            relation_editor: None,
            endpoint_links: Vec::new(),
            show_endpoints: true,
            endpoints_panel: None,
            endpoints_panel_query: String::new(),
            flow_cards: Vec::new(),
            endpoint_display: EndpointDisplay::default(),
            selected_flow: None,
            flow_open_step: None,
            flow_footer_h: 0.0,
            flow_card_pos: std::collections::HashMap::new(),
            focus_flow: None,
            flow_play: None,
            flow_gen: None,
            history: Default::default(),
            pending_commands: Vec::new(),
            search_focused: false,
            selected_nodes: Default::default(),
            marquee: None,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ColumnMetadata {
    pub name: String,
    pub type_name: String,
    pub table_name: Option<String>, // Source table name if available
    pub original_name: Option<String>, // Original column name if aliased
    pub is_primary_key: bool,
}

/// Jenis pernyataan SQL (SELECT, INSERT, UPDATE, DELETE, DDL, dll.)
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum StatementType {
    #[default]
    Select,
    Insert,
    Update,
    Delete,
    Ddl,
    Transaction,
    Show,
    Other,
}

impl StatementType {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Select => "SELECT",
            Self::Insert => "INSERT",
            Self::Update => "UPDATE",
            Self::Delete => "DELETE",
            Self::Ddl => "DDL",
            Self::Transaction => "TRANSACTION",
            Self::Show => "SHOW",
            Self::Other => "QUERY",
        }
    }

    pub fn is_mutation(&self) -> bool {
        matches!(self, Self::Insert | Self::Update | Self::Delete | Self::Ddl)
    }

    pub fn is_select(&self) -> bool {
        matches!(self, Self::Select)
    }

    /// Deteksi jenis pernyataan SQL dari string SQL dengan mengabaikan komentar dan spasi
    pub fn from_sql(sql: &str) -> Self {
        let trimmed = sql.trim();
        let bytes = trimmed.as_bytes();
        let len = bytes.len();
        let mut i = 0;

        // Lewati komentar SQL dan spasi awal
        while i < len {
            // Lewati spasi
            while i < len
                && (bytes[i] == b' ' || bytes[i] == b'\t' || bytes[i] == b'\r' || bytes[i] == b'\n')
            {
                i += 1;
            }
            if i >= len {
                break;
            }

            // Lewati komentar satu baris -- atau #
            if (i + 1 < len && bytes[i] == b'-' && bytes[i + 1] == b'-') || bytes[i] == b'#' {
                i += 2;
                while i < len && bytes[i] != b'\n' {
                    i += 1;
                }
                continue;
            }

            // Lewati komentar blok /* ... */
            if i + 1 < len && bytes[i] == b'/' && bytes[i + 1] == b'*' {
                i += 2;
                while i + 1 < len && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                    i += 1;
                }
                if i + 1 < len {
                    i += 2;
                }
                continue;
            }

            break;
        }

        if i >= len {
            return Self::Other;
        }

        // Ambil kata kunci pertama (alfanumerik)
        let word_start = i;
        while i < len && (bytes[i].is_ascii_alphabetic() || bytes[i] == b'_') {
            i += 1;
        }
        let word = &trimmed[word_start..i];

        if word.eq_ignore_ascii_case("select") || word.eq_ignore_ascii_case("with") {
            Self::Select
        } else if word.eq_ignore_ascii_case("insert")
            || word.eq_ignore_ascii_case("upsert")
            || word.eq_ignore_ascii_case("replace")
        {
            Self::Insert
        } else if word.eq_ignore_ascii_case("update") {
            Self::Update
        } else if word.eq_ignore_ascii_case("delete") {
            Self::Delete
        } else if word.eq_ignore_ascii_case("create")
            || word.eq_ignore_ascii_case("alter")
            || word.eq_ignore_ascii_case("drop")
            || word.eq_ignore_ascii_case("truncate")
            || word.eq_ignore_ascii_case("rename")
        {
            Self::Ddl
        } else if word.eq_ignore_ascii_case("begin")
            || word.eq_ignore_ascii_case("commit")
            || word.eq_ignore_ascii_case("rollback")
            || word.eq_ignore_ascii_case("start")
            || word.eq_ignore_ascii_case("savepoint")
        {
            Self::Transaction
        } else if word.eq_ignore_ascii_case("show")
            || word.eq_ignore_ascii_case("describe")
            || word.eq_ignore_ascii_case("desc")
            || word.eq_ignore_ascii_case("explain")
        {
            Self::Show
        } else {
            Self::Other
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct QueryResult {
    pub headers: Vec<String>,
    pub rows: Vec<Vec<String>>,
    pub all_rows: Vec<Vec<String>>,
    pub table_name: String,
    pub column_metadata: Option<Vec<ColumnMetadata>>, // Metadata for columns (table source, etc.)
    pub current_page: usize,
    pub page_size: usize,
    pub total_rows: usize,
    pub query_message: String,
    pub query_message_is_error: bool,
    pub execution_time_ms: u128,
    pub explain_plan_json: Option<String>,
    #[serde(default)]
    pub pinned_columns: HashSet<String>,
    #[serde(default)]
    pub executed_sql: String,
    #[serde(default)]
    pub statement_type: StatementType,
    #[serde(default)]
    pub affected_rows: Option<usize>,
}

#[derive(Clone, Debug)]
pub struct QueryTab {
    /// Identitas tab yang stabil. Berbeda dengan index di `query_tabs`, id ini
    /// tidak berubah saat tab diurutkan ulang atau tab lain ditutup, sehingga
    /// hasil query async bisa dikembalikan ke tab yang menjalankannya.
    pub id: usize,
    pub title: String,
    pub content: String,
    pub file_path: Option<String>,
    pub is_saved: bool,
    pub is_modified: bool,
    pub connection_id: Option<i64>, // Each tab can have its own database connection
    pub database_name: Option<String>, // Each tab can have its own database selection
    pub schema_name: Option<String>, // Active schema / search_path
    pub has_executed_query: bool,   // Track if this tab has ever executed a query
    // NEW: per-tab result state so switching tabs restores its own data
    pub result_headers: Vec<String>,
    pub result_rows: Vec<Vec<String>>, // current page (or all rows if client side)
    pub result_all_rows: Vec<Vec<String>>, // full dataset for client pagination
    pub result_table_name: String,     // caption/status e.g. Table: ... or Query Results
    pub result_column_metadata: Option<Vec<ColumnMetadata>>, // Metadata for result columns

    // MULTI-RESULT SUPPORT
    pub results: Vec<QueryResult>,
    pub active_result_index: usize,

    pub is_table_browse_mode: bool, // was this produced by table browse
    pub current_page: usize,
    pub page_size: usize,
    pub total_rows: usize,
    pub base_query: String, // Store the base query (without LIMIT/OFFSET) for pagination
    // DBA quick view special post-processing mode (Replication Status, Master Status, etc.)
    pub dba_special_mode: Option<models::enums::DBASpecialMode>,
    pub object_ddl: Option<String>, // Optional DDL (e.g., ALTER VIEW) for browsed objects
    pub explain_plan_json: Option<String>, // Parsed/raw EXPLAIN plan output JSON
    // Query execution message (similar to TablePlus message tab)
    pub query_message: String,        // Message text (success/error)
    pub query_message_is_error: bool, // Whether the message is an error or success

    // Diagram state for "Diagrams" tab
    pub diagram_state: Option<DiagramState>,
    pub should_run_on_open: bool,

    // HTTP client state (Some(_) means this tab is an HTTP client)
    pub http_client_state: Option<HttpClientState>,
    pub redis_browser_state: Option<RedisBrowserState>,
    // DBA Process & Lock monitor state
    pub dba_monitor_state: Option<DbaMonitorState>,
    // User & Privileges Manager state
    pub user_manager_state: Option<crate::user_manager::UserManagerState>,
    /// Tab Git (diff file, detail commit, merge request).
    pub git_state: Option<crate::window_egui::git_jobs::GitTabState>,
    /// Tab Multi-source Comparison.
    pub compare_state: Option<crate::window_egui::multi_compare_ui::MultiCompareTabState>,
    /// Tab Schema Compare (dua database, skrip maju dan rollback).
    pub schema_compare_state: Option<crate::window_egui::schema_compare_ui::SchemaCompareTabState>,
    /// Tab Integration Testing (suite langkah HTTP berurutan).
    pub integration_test_state:
        Option<crate::window_egui::integration_test_ui::IntegrationTestTabState>,
    /// Tab File Viewer (gambar, SVG, Markdown, CSV/XLSX, PDF, source code).
    pub file_viewer_state: Option<crate::window_egui::file_viewer_ui::FileViewerTabState>,
    /// Tab Security Audit satu project.
    pub security_audit_state: Option<crate::window_egui::security_audit_ui::SecurityAuditTabState>,
    /// Tab Project Home satu project.
    pub project_home_state: Option<crate::window_egui::project_home_ui::ProjectHomeTabState>,
    /// Tab Migrations satu project.
    pub migrations_state: Option<crate::window_egui::migrations_ui::MigrationsTabState>,
    /// Tab Dev Toolbox (alat offline; input tidak pernah disimpan ke sesi).
    pub dev_toolbox_state: Option<crate::window_egui::dev_toolbox_ui::DevToolboxTabState>,
    /// Tab Mock Server satu collection HTTP (server tidak pernah ke sesi).
    pub mock_server_state: Option<crate::window_egui::mock_server_ui::MockServerTabState>,
    /// Tab log viewer (tail file / stream; berhenti saat tab ditutup).
    pub log_viewer_state: Option<crate::window_egui::log_viewer_ui::LogViewerTabState>,
    /// Tab Environments Matrix satu project (nilai secret tidak pernah ke sesi).
    pub env_matrix_state: Option<crate::window_egui::env_matrix_ui::EnvMatrixTabState>,
    /// Tab Redis Pub/Sub Monitor (koneksi langganan di `Tabular::redis_pubsub`,
    /// tidak pernah ke sesi).
    pub redis_pubsub_state: Option<crate::window_egui::redis_pubsub_ui::RedisPubSubState>,
    /// Lipatan editor tab ini. Untuk tab aktif, salinan yang dipakai ada di
    /// `Tabular::editor_folds` (ditukar saat pindah tab).
    pub folds: crate::editor_folding::FoldState,
    /// Bookmark baris (0-based). Untuk tab aktif ada di `Tabular::editor_bookmarks`.
    pub bookmarks: std::collections::BTreeSet<usize>,
    /// Tab Welcome (tidak pernah disimpan ke sesi).
    pub welcome_state: Option<crate::window_egui::welcome_ui::WelcomeTabState>,

    // Manual-commit (transaction) mode — see connection/session.rs
    pub tx_mode: bool,
    pub tx_active: bool,
    pub session: Option<crate::connection::session::SessionHandle>,
    pub pinned_columns: HashSet<String>,
    pub is_pinned: bool,
    pub last_executed_sql: String,
    pub last_statement_type: StatementType,
    pub last_affected_rows: Option<usize>,
    /// Filter WHERE milik tab ini; di-swap dengan state global saat pindah tab
    /// agar filter tabel lain tidak ikut terbawa.
    pub sql_filter_text: String,
    pub visual_filter: VisualFilterState,
    /// Sumber hasil find MongoDB yang tampil (database, koleksi, teks find,
    /// `_id` tiap baris), dari job yang sama; dipakai editor dokumen. `None`
    /// untuk hasil lain, dan dikosongkan saat query baru dimulai atau gagal.
    pub mongo_find: Option<crate::data_transfer::mongo_source::MongoFindSource>,
}

// ─── AI Assistant chat ──────────────────────────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum AiChatRole {
    #[default]
    User,
    Assistant,
}

pub use crate::agent::harness::{ProgressStatus, ProgressStep};

/// Satu gelembung di transkrip panel AI.
#[derive(Clone, Debug, Default)]
pub struct AiChatMessage {
    pub role: AiChatRole,
    /// Markdown mentah dari model (blok live edit ikut tampil di sini).
    pub text: String,
    /// Masih menerima delta dari backend.
    pub streaming: bool,
    /// Nama tool yang dipanggil agent, untuk indikator aktivitas.
    pub tool_activity: Vec<String>,
    /// Edit editor yang dihasilkan pesan ini (Apply / Revert).
    pub edits: Vec<crate::agent::live_edit::LiveEditRecord>,
    pub error: Option<String>,
    /// Ringkasan token/biaya dari backend, bila ada.
    pub usage: Option<String>,
    /// Tahapan kemajuan / aktivitas yang dijalankan agent pada giliran ini.
    pub progress_steps: Vec<crate::agent::harness::ProgressStep>,
    /// Nama backend/agent yang menjawab; hanya diisi untuk role Assistant.
    pub agent_label: Option<String>,
    /// Pemanggilan tool MCP luar pada giliran ini (chat HTTP API, K5).
    pub tool_calls: Vec<crate::ai_tool_calling::ToolCallRecord>,
    /// Ringkasan konteks yang dikirim bersama giliran ini, mis.
    /// "2 tables · 5 endpoints · 1 repo · 10 commits" (hanya role Assistant).
    pub context_summary: Option<String>,
}

/// Sesi CLI aktif untuk melanjutkan percakapan (agy --conversation / claude --resume).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentSession {
    pub kind: crate::config::CliAgentKind,
    pub id: String,
}

#[derive(Default)]
pub struct McpStatus {
    /// None = belum diperiksa; Some(true) = MCP Tabular terdaftar di CLI global.
    pub registered: Option<bool>,
    pub message: Option<String>,
    pub receiver: Option<std::sync::mpsc::Receiver<Result<bool, String>>>,
}

/// Daftar model yang diambil dari CLI (`agy models`) untuk combobox Settings.
#[derive(Default)]
pub struct CliModelsStatus {
    /// None = belum diambil; Some(Err) = gagal (pesan ditampilkan di Settings).
    pub models: Option<Result<Vec<crate::agent::harness::CliModel>, String>>,
    pub receiver:
        Option<std::sync::mpsc::Receiver<Result<Vec<crate::agent::harness::CliModel>, String>>>,
}

/// Cache badge skema di header panel AI. Sumbernya query SQLite yang blocking,
/// jadi hanya dihitung ulang saat koneksi/database berubah atau cache kedaluwarsa.
#[derive(Clone, Debug)]
pub struct AiSchemaBadge {
    /// (connection id, nama database tab aktif)
    pub key: (Option<i64>, String),
    pub table_count: usize,
    /// Potongan konteks skema untuk tooltip.
    pub preview: String,
    pub computed_at: std::time::Instant,
}

/// Blok live edit yang sedang di-stream ke sebuah tab.
#[derive(Clone, Debug)]
pub struct ActiveLiveEdit {
    pub tab_id: usize,
    pub tab_title: String,
    pub mode: crate::agent::live_edit::LiveEditMode,
    /// Isi tab saat blok dimulai (untuk Revert dan mode selection/append).
    pub original: String,
    /// Seleksi (byte) saat blok dimulai; hanya berarti untuk tab aktif.
    pub selection: (usize, usize),
    /// Isi terakhir yang kami tulis; bila tab berubah di luar itu, edit dibatalkan.
    pub last_applied: String,
    /// Edit tidak lagi ditulis ke tab (auto-apply mati, tab hilang, atau diubah user).
    pub aborted: bool,
    pub note: Option<String>,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct ProcessInfo {
    pub pid: i64,
    pub user: String,
    pub db: String,
    pub host: String,
    pub state: String,
    pub duration_secs: f64,
    pub wait_event: Option<String>,
    pub query: String,
    pub is_blocking: bool,
    pub blocked_by: Option<i64>,
}

#[derive(Clone, Debug)]
pub struct DbaMonitorState {
    pub processes: Vec<ProcessInfo>,
    pub is_loading: bool,
    pub auto_refresh: bool,
    pub refresh_interval_secs: u64,
    pub last_refreshed: Option<std::time::Instant>,
    pub selected_tab: models::enums::DbaMonitorTab,
    pub filter_state: models::enums::ProcessStateFilter,
    pub search_text: String,
    pub selected_pid: Option<i64>,
    pub confirm_action: Option<(i64, bool)>, // (pid, is_cancel_only)
    pub status_message: Option<(String, bool)>, // (message, is_error)
    /// Metrik server untuk tab Dashboard.
    pub dashboard: crate::server_metrics::DashboardState,
    /// Sesi Tabular sendiri (SQL Server `@@SPID`); KILL ditolak untuknya.
    pub own_pid: Option<i64>,
    /// Lock milik sesi yang dipilih di Lock Tree: (pid, hasil).
    pub lock_details: Option<(i64, Result<Vec<crate::dba_monitor::LockDetail>, String>)>,
    /// Lock details sedang dimuat.
    pub lock_details_loading: bool,
}

impl Default for DbaMonitorState {
    fn default() -> Self {
        Self {
            processes: Vec::new(),
            is_loading: false,
            auto_refresh: true,
            refresh_interval_secs: 3,
            last_refreshed: None,
            selected_tab: models::enums::DbaMonitorTab::Processlist,
            filter_state: models::enums::ProcessStateFilter::All,
            search_text: String::new(),
            selected_pid: None,
            confirm_action: None,
            status_message: None,
            dashboard: Default::default(),
            own_pid: None,
            lock_details: None,
            lock_details_loading: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditorColorTheme {
    GithubDark,
    GithubLight,
    Gruvbox,
}

#[derive(Clone)]
pub struct AdvancedEditor {
    pub show_line_numbers: bool,
    pub theme: EditorColorTheme,
    pub font_size: f32,
    /// Path file font kode (lihat `code_font`); kosong = Hack bawaan.
    pub font_path: String,
    #[allow(dead_code)]
    pub tab_size: usize,
    #[allow(dead_code)]
    pub auto_indent: bool,
    #[allow(dead_code)]
    pub show_whitespace: bool,
    pub word_wrap: bool,
    // Number of visible rows the editor should aim to display; set dynamically to fill height
    pub desired_rows: usize,
    pub find_text: String,
    pub replace_text: String,
    pub show_find_replace: bool,
    pub show_replace_row: bool,
    pub case_sensitive: bool,
    pub whole_word: bool,
    pub use_regex: bool,
    pub in_selection: bool,
    pub selection_range: Option<(usize, usize)>,
    pub current_match_index: usize,
    pub match_count: usize,
    pub regex_error: Option<String>,
    pub focus_find_input: bool,
    pub keyword_casing: crate::models::enums::KeywordCasing,
    pub highlight_active_line: bool,
    /// Popup "Go to line" (Cmd+L).
    pub show_goto_line: bool,
    pub goto_line_text: String,
    pub focus_goto_line: bool,
}

impl Default for AdvancedEditor {
    fn default() -> Self {
        Self {
            show_line_numbers: true,
            theme: EditorColorTheme::GithubDark,
            font_size: 14.0,
            font_path: String::new(),
            tab_size: 4,
            auto_indent: true,
            show_whitespace: false,
            word_wrap: false,
            desired_rows: 25,
            find_text: String::new(),
            replace_text: String::new(),
            show_find_replace: false,
            show_replace_row: false,
            case_sensitive: false,
            whole_word: false,
            use_regex: false,
            in_selection: false,
            selection_range: None,
            current_match_index: 0,
            match_count: 0,
            regex_error: None,
            focus_find_input: false,
            keyword_casing: crate::models::enums::KeywordCasing::default(),
            highlight_active_line: true,
            show_goto_line: false,
            goto_line_text: String::new(),
            focus_goto_line: false,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HistoryItem {
    pub id: Option<i64>,
    pub query: String,
    pub connection_id: i64,
    pub connection_name: String,
    pub executed_at: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ConnectionConfig {
    pub id: Option<i64>,
    pub name: String,
    pub host: String,
    pub port: String,
    pub username: String,
    pub password: String,
    pub database: String,
    pub connection_type: models::enums::DatabaseType,
    pub folder: Option<String>, // Custom folder name
    pub ssh_enabled: bool,
    pub ssh_host: String,
    pub ssh_port: String,
    pub ssh_username: String,
    pub ssh_auth_method: models::enums::SshAuthMethod,
    pub ssh_private_key: String,
    pub ssh_password: String,
    pub ssh_accept_unknown_host_keys: bool,
    #[serde(default)]
    pub ssh_jump_host: String,
    #[serde(default)]
    pub ssl_enabled: bool,
    #[serde(default)]
    pub ssl_ca_cert: String,
    #[serde(default)]
    pub ssl_client_cert: String,
    #[serde(default)]
    pub ssl_client_key: String,
    #[serde(default)]
    pub ssl_key_passphrase: String,
    #[serde(default = "default_true")]
    pub ssl_verify_server: bool,
    #[serde(default)]
    pub custom_views: Vec<CustomView>,
    #[serde(default)]
    pub replication_master_id: Option<i64>,
    /// Opsi khusus engine plugin (`EngineDescriptor::options`). Nilai bertipe
    /// secret disimpan di secret store, bukan di sini saat persist.
    #[serde(default)]
    pub plugin_options: std::collections::BTreeMap<String, String>,
    /// Profil SSH yang dipakai (`connection_profiles`); nilainya disalin ke
    /// field `ssh_*` saat koneksi dimuat.
    #[serde(default)]
    pub ssh_profile_id: Option<i64>,
    /// Profil kredensial (username + password) yang dipakai.
    #[serde(default)]
    pub credential_profile_id: Option<i64>,
}

/// Nilai bawaan tidak ditulis, supaya file diagram tanpa flow card tetap
/// sama seperti sebelum field baru ada.
fn is_default<T: Default + PartialEq>(v: &T) -> bool {
    *v == T::default()
}

fn default_true() -> bool {
    true
}

impl Default for ConnectionConfig {
    fn default() -> Self {
        Self {
            id: None,
            name: String::new(),
            host: "localhost".to_string(),
            port: "3306".to_string(),
            username: String::new(),
            password: String::new(),
            database: String::new(),
            connection_type: models::enums::DatabaseType::MySQL,
            folder: None, // No custom folder by default
            ssh_enabled: false,
            ssh_host: String::new(),
            ssh_port: "22".to_string(),
            ssh_username: String::new(),
            ssh_auth_method: models::enums::SshAuthMethod::Key,
            ssh_private_key: String::new(),
            ssh_password: String::new(),
            ssh_accept_unknown_host_keys: false,
            ssh_jump_host: String::new(),
            ssl_enabled: false,
            ssl_ca_cert: String::new(),
            ssl_client_cert: String::new(),
            ssl_client_key: String::new(),
            ssl_key_passphrase: String::new(),
            ssl_verify_server: true,
            custom_views: Vec::new(),
            replication_master_id: None,
            plugin_options: std::collections::BTreeMap::new(),
            ssh_profile_id: None,
            credential_profile_id: None,
        }
    }
}

impl ConnectionConfig {
    pub fn display_name(&self) -> String {
        match &self.folder {
            Some(folder) if !folder.trim().is_empty() => {
                format!("{}/{}", folder.trim(), self.name)
            }
            _ => self.name.clone(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ExpansionRequest {
    pub node_type: models::enums::NodeType,
    pub connection_id: i64,
    pub database_name: Option<String>,
    /// When true, the relevant table_cache entries are deleted before reloading,
    /// forcing a live fetch from the database server (used by "Refresh Tables").
    pub force_clear_cache: bool,
}

// UI state for Create/Edit Index modal
#[derive(Clone, Debug, PartialEq)]
pub enum IndexDialogMode {
    Create,
    Edit,
}

#[derive(Clone, Debug)]
pub struct IndexDialogState {
    pub mode: IndexDialogMode,
    pub connection_id: i64,
    pub database_name: Option<String>, // For PG schema or MsSQL db context
    pub table_name: String,
    pub existing_index_name: Option<String>,
    pub index_name: String,
    pub columns: String, // comma-separated list the user can edit
    pub unique: bool,
    pub method: Option<String>, // e.g., btree/hash for PG, BTREE/HASH for MySQL
    pub db_type: crate::models::enums::DatabaseType,
}

// Bottom panel view mode for a selected table
#[derive(Clone, Debug, PartialEq, Default)]
pub enum TableBottomView {
    #[default]
    Data,
    Structure,
    Query,
    Messages,
    Explain,
    /// Chart dari hasil query (egui_plot).
    Chart,
    /// Peta untuk kolom geometry.
    Map,
}

// Simplified column info for Structure tab (can be extended later per RDBMS)
#[derive(Clone, Debug, Default)]
pub struct ColumnStructInfo {
    pub name: String,
    pub data_type: String,
    pub nullable: Option<bool>,
    pub default_value: Option<String>,
    pub extra: Option<String>,
    pub comment: Option<String>,
}

// Simplified index info shown in Structure -> Indexes
#[derive(Clone, Debug, Default)]
pub struct IndexStructInfo {
    pub name: String,
    pub method: Option<String>, // algorithm / type (btree, hash, etc.)
    pub unique: bool,
    pub columns: Vec<String>,
}

// Simplified partition info shown in Structure -> Partitions
#[derive(Clone, Debug, Default)]
pub struct PartitionStructInfo {
    pub name: String,
    pub partition_type: Option<String>, // RANGE, LIST, HASH, etc.
    pub partition_expression: Option<String>, // PARTITION BY expression
    pub subpartition_type: Option<String>, // For composite partitioning
}

// Sub view inside Structure (so kita tidak render dua tabel sekaligus)
#[derive(Clone, Debug, PartialEq, Default)]
pub enum StructureSubView {
    #[default]
    Columns,
    Indexes,
}

// Spreadsheet editing structures
#[derive(Clone, Debug, PartialEq)]
pub enum SpreadsheetOperationType {
    Update,
    Insert,
    Delete,
}

#[derive(Clone, Debug, PartialEq)]
pub enum CellEditOperation {
    Update {
        row_index: usize,
        col_index: usize,
        old_value: String,
        new_value: String,
        /// Salinan seluruh baris saat edit dicatat (nilai sebelum perubahan
        /// sel ini). WHERE dibangun dari sini, bukan dari posisi baris di
        /// grid, supaya sort/paging/filter setelah edit tidak membuat UPDATE
        /// mengenai baris lain. Kosong = pakai baris di grid (data lama).
        row_values: Vec<String>,
    },
    InsertRow {
        row_index: usize,
        values: Vec<String>,
    },
    DeleteRow {
        row_index: usize,
        values: Vec<String>, // Store original values for undo
    },
}

#[derive(Clone, Debug)]
pub struct SpreadsheetOperation {
    pub operation_type: SpreadsheetOperationType,
    pub table_name: String,
    pub row_index: usize,
    pub column_name: String,
    pub old_value: String,
    pub new_value: String,
    pub primary_key_values: std::collections::HashMap<String, String>,
}

#[derive(Clone, Debug, Default)]
pub struct SpreadsheetState {
    pub editing_cell: Option<(usize, usize)>, // (row, col) being edited
    pub cell_edit_text: String,               // Text being edited in the cell
    pub pending_operations: Vec<CellEditOperation>, // Unsaved changes
    pub is_dirty: bool,                       // Whether there are unsaved changes
    pub primary_key_columns: Vec<String>,     // Primary key column names for generating SQL
    pub enum_options: Option<Vec<String>>,    // If editing an ENUM, available options
}

#[derive(Clone, Debug)]
pub struct TableColumnDefinition {
    pub name: String,
    pub data_type: String,
    pub allow_null: bool,
    pub default_value: String,
    pub is_primary_key: bool,
}

impl TableColumnDefinition {
    pub fn blank(index: usize) -> Self {
        let base_name = if index == 0 {
            "id".to_string()
        } else {
            format!("column_{}", index + 1)
        };
        Self {
            name: base_name,
            data_type: String::new(),
            allow_null: true,
            default_value: String::new(),
            is_primary_key: index == 0,
        }
    }
}

#[derive(Clone, Debug)]
pub struct TableIndexDefinition {
    pub name: String,
    pub columns: String,
    pub unique: bool,
}

impl TableIndexDefinition {
    pub fn blank(index: usize) -> Self {
        Self {
            name: format!("idx_{}", index + 1),
            columns: String::new(),
            unique: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CreateTableWizardStep {
    Basics,
    Columns,
    Indexes,
    Review,
}

impl CreateTableWizardStep {
    pub fn all_steps() -> [Self; 4] {
        [Self::Basics, Self::Columns, Self::Indexes, Self::Review]
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Basics => "Basics",
            Self::Columns => "Columns",
            Self::Indexes => "Indexes",
            Self::Review => "Review",
        }
    }

    pub fn next(self) -> Option<Self> {
        match self {
            Self::Basics => Some(Self::Columns),
            Self::Columns => Some(Self::Indexes),
            Self::Indexes => Some(Self::Review),
            Self::Review => None,
        }
    }

    pub fn previous(self) -> Option<Self> {
        match self {
            Self::Basics => None,
            Self::Columns => Some(Self::Basics),
            Self::Indexes => Some(Self::Columns),
            Self::Review => Some(Self::Indexes),
        }
    }
}

#[derive(Clone, Debug)]
pub struct CreateTableWizardState {
    pub connection_id: i64,
    pub db_type: models::enums::DatabaseType,
    pub database_name: Option<String>,
    pub table_name: String,
    pub columns: Vec<TableColumnDefinition>,
    pub indexes: Vec<TableIndexDefinition>,
    pub current_step: CreateTableWizardStep,
}

impl CreateTableWizardState {
    pub fn new(
        connection_id: i64,
        db_type: models::enums::DatabaseType,
        database_name: Option<String>,
    ) -> Self {
        let mut first_column = TableColumnDefinition::blank(0);
        first_column.data_type = match db_type {
            models::enums::DatabaseType::PostgreSQL => "SERIAL".to_string(),
            models::enums::DatabaseType::SQLite => "INTEGER".to_string(),
            models::enums::DatabaseType::MySQL => "INT".to_string(),
            models::enums::DatabaseType::MsSQL => "INT".to_string(),
            _ => String::new(),
        };
        first_column.allow_null = false;
        first_column.is_primary_key = true;

        Self {
            connection_id,
            db_type,
            database_name,
            table_name: String::new(),
            columns: vec![first_column],
            indexes: Vec::new(),
            current_step: CreateTableWizardStep::Basics,
        }
    }
}

#[derive(Clone, Debug)]
pub struct ReplicationDialogState {
    pub target_connection_id: i64,
    pub source_connection_id: Option<i64>,
    pub error: Option<String>,
    pub is_executing: bool,
    // Manual credentials override
    pub replication_user: String,
    pub replication_password: String,
}

impl ReplicationDialogState {
    pub fn new(target_connection_id: i64) -> Self {
        Self {
            target_connection_id,
            source_connection_id: None,
            error: None,
            is_executing: false,
            replication_user: String::new(),
            replication_password: String::new(),
        }
    }
}

/// Type alias for the complex tuple returned by render_tree_node_with_table_expansion
pub type RenderTreeNodeResult = (
    Option<models::structs::ExpansionRequest>,
    Option<(usize, i64, String)>,
    Option<i64>,
    Option<(i64, String, models::enums::NodeType, Option<String>)>,
    Option<i64>,
    Option<(String, String, String)>,
    Option<String>,
    Option<String>,
    Option<(i64, String)>,
    Option<(i64, models::enums::NodeType)>,
    Option<(i64, String, Option<String>, Option<String>)>,
    Option<(i64, Option<String>, Option<String>)>,
    // New: request to open Structure view for Alter Table (connection_id, database, table_name)
    Option<(i64, Option<String>, String)>,
    // Request to open Add Replication dialog (connection_id)
    Option<i64>,
    // New: request to drop a MongoDB collection (connection_id, database_name, collection_name)
    Option<(i64, String, String)>,
    // New: request to drop a table (connection_id, database_name, table_name, stmt)
    Option<(i64, String, String, String)>,
    // New: request to open Create Table wizard (connection_id, optional database/schema)
    Option<(i64, Option<String>)>,
    // New: request to open ALTER script for stored procedure (connection_id, database, procedure_name)
    Option<(i64, Option<String>, String)>,
    // New: request to generate CREATE TABLE script (connection_id, database, table_name)
    Option<(i64, Option<String>, String)>,
    Option<(i64, String)>,
    // New: request to open "Add Custom View" dialog (connection_id)
    Option<i64>,
    // New: request to execute Custom View (connection_id, view_name, query)
    Option<(i64, String, String)>,
    // New: request to delete Custom View (connection_id, view_name)
    Option<(i64, String)>,
    // New: request to edit Custom View (connection_id, view_name, query)
    Option<(i64, String, String)>,
    // New: request to open Import CSV wizard (connection_id, database_name, table_name)
    Option<(i64, Option<String>, String)>,
    // New: request to copy table DDL to clipboard (connection_id, database_name, table_name)
    Option<(i64, Option<String>, String)>,
    // New: request to open the Schema Compare tab with (connection_id, database_name) as source
    Option<(i64, String)>,
    // New: request to open Backup dialog prefilled with (connection_id, database_name)
    Option<(i64, String)>,
    // New: request to open Restore dialog prefilled with (connection_id, database_name)
    Option<(i64, String)>,
    // New: request to open Copy Database dialog prefilled with (connection_id, database_name)
    Option<(i64, String)>,
    // New: request to drop a database (connection_id, database_name)
    Option<(i64, String)>,
);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingDropDatabase {
    pub connection_id: i64,
    pub database_name: String,
    pub database_type: models::enums::DatabaseType,
    pub drop_statement: String,
}

impl PendingDropDatabase {
    pub fn new(
        connection_id: i64,
        database_name: String,
        database_type: models::enums::DatabaseType,
    ) -> Self {
        let drop_statement = match database_type {
            models::enums::DatabaseType::MySQL => {
                format!(
                    "DROP DATABASE IF EXISTS `{}`;",
                    database_name.replace('`', "``")
                )
            }
            models::enums::DatabaseType::PostgreSQL => {
                format!(
                    "DROP DATABASE IF EXISTS \"{}\" WITH (FORCE);",
                    database_name.replace('"', "\"\"")
                )
            }
            models::enums::DatabaseType::MsSQL => {
                format!(
                    "USE master;\nALTER DATABASE [{0}] SET SINGLE_USER WITH ROLLBACK IMMEDIATE;\nDROP DATABASE [{0}];",
                    database_name.replace(']', "]]")
                )
            }
            models::enums::DatabaseType::MongoDB => {
                format!("use {};\ndb.dropDatabase();", database_name)
            }
            _ => format!("DROP DATABASE \"{}\";", database_name),
        };
        Self {
            connection_id,
            database_name,
            database_type,
            drop_statement,
        }
    }
}

// ── CSV Import Wizard ─────────────────────────────────────────────────────────

#[derive(Clone, Debug, Default, PartialEq)]
pub enum CsvImportStatus {
    #[default]
    Idle,
    Importing,
    Done(usize),
    Failed(String),
}

#[derive(Clone, Debug)]
pub struct CsvColumnMapping {
    pub csv_header: String,
    pub target_column: String, // "__skip__" = skip this column
}

/// Opsi baca file wizard impor di luar CSV polos: format lain, encoding,
/// sheet spreadsheet, dan passphrase file terenkripsi.
#[derive(Clone, Debug, Default)]
pub struct ImportSourceOptions {
    /// `None` = deteksi otomatis.
    pub encoding: Option<crate::data_transfer::encoding::TextEncoding>,
    pub detected_encoding: Option<crate::data_transfer::encoding::TextEncoding>,
    pub sheets: Vec<String>,
    pub sheet: Option<String>,
    pub passphrase: String,
    /// File terenkripsi dan passphrase belum benar.
    pub needs_passphrase: bool,
    /// Ringkasan format terdeteksi, mis. "JSON, gzip".
    pub kind_label: String,
    /// Format teks berpemisah: pilihan delimiter berlaku.
    pub is_delimited: bool,
    /// Format teks: pilihan encoding berlaku.
    pub is_text: bool,
    /// Nama kolom selalu berasal dari file (JSON, Parquet).
    pub named_columns: bool,
}

#[derive(Clone, Debug)]
pub struct CsvImportState {
    pub source: ImportSourceOptions,
    pub connection_id: i64,
    pub database_name: Option<String>,
    pub table_name: String,
    pub db_type: crate::models::enums::DatabaseType,
    pub file_path: Option<std::path::PathBuf>,
    pub delimiter: char,
    pub has_header_row: bool,
    pub null_value: String,
    pub preview_headers: Vec<String>,
    pub preview_rows: Vec<Vec<String>>,
    pub table_columns: Vec<String>,
    pub column_mappings: Vec<CsvColumnMapping>,
    pub status: CsvImportStatus,
    pub progress_message: String,
}

mod serde_color {
    use eframe::egui::Color32;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S>(color: &Color32, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let array = [color.r(), color.g(), color.b(), color.a()];
        use serde::ser::SerializeTuple;
        let mut tup = serializer.serialize_tuple(4)?;
        tup.serialize_element(&array[0])?;
        tup.serialize_element(&array[1])?;
        tup.serialize_element(&array[2])?;
        tup.serialize_element(&array[3])?;
        tup.end()
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<Color32, D::Error>
    where
        D: Deserializer<'de>,
    {
        let opt: [u8; 4] = Deserialize::deserialize(deserializer)?;
        Ok(Color32::from_rgba_premultiplied(
            opt[0], opt[1], opt[2], opt[3],
        ))
    }
}

mod serde_pos2 {
    use eframe::egui::Pos2;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S>(pos: &Pos2, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        use serde::ser::SerializeTuple;
        let mut tup = serializer.serialize_tuple(2)?;
        tup.serialize_element(&pos.x)?;
        tup.serialize_element(&pos.y)?;
        tup.end()
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<Pos2, D::Error>
    where
        D: Deserializer<'de>,
    {
        let opt: [f32; 2] = Deserialize::deserialize(deserializer)?;
        Ok(Pos2::new(opt[0], opt[1]))
    }
}

mod serde_vec2 {
    use eframe::egui::Vec2;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S>(vec: &Vec2, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        use serde::ser::SerializeTuple;
        let mut tup = serializer.serialize_tuple(2)?;
        tup.serialize_element(&vec.x)?;
        tup.serialize_element(&vec.y)?;
        tup.end()
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<Vec2, D::Error>
    where
        D: Deserializer<'de>,
    {
        let opt: [f32; 2] = Deserialize::deserialize(deserializer)?;
        Ok(Vec2::new(opt[0], opt[1]))
    }
}

mod serde_option_pos2 {
    use eframe::egui::Pos2;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S>(pos: &Option<Pos2>, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        if let Some(p) = pos {
            use serde::ser::SerializeTuple;
            let mut tup = serializer.serialize_tuple(2)?;
            tup.serialize_element(&p.x)?;
            tup.serialize_element(&p.y)?;
            tup.end()
        } else {
            serializer.serialize_none()
        }
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<Option<Pos2>, D::Error>
    where
        D: Deserializer<'de>,
    {
        let opt: Option<[f32; 2]> = Deserialize::deserialize(deserializer)?;
        Ok(opt.map(|arr| Pos2::new(arr[0], arr[1])))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum FilterOperator {
    #[default]
    Equal,
    NotEqual,
    Equals,
    NotEquals,
    Like,
    ILike,
    In,
    IsNull,
    IsNotNull,
    Between,
    GreaterThan,
    LessThan,
    GreaterThanOrEqual,
    LessThanOrEqual,
    Contains,
    StartsWith,
    EndsWith,
}

impl FilterOperator {
    pub fn label(&self) -> &'static str {
        match self {
            FilterOperator::Equal | FilterOperator::Equals => "= (equals)",
            FilterOperator::NotEqual | FilterOperator::NotEquals => "!= (not equals)",
            FilterOperator::Like => "LIKE (pattern)",
            FilterOperator::ILike => "ILIKE (case insensitive)",
            FilterOperator::In => "IN (...)",
            FilterOperator::IsNull => "IS NULL",
            FilterOperator::IsNotNull => "IS NOT NULL",
            FilterOperator::Between => "BETWEEN (val1 AND val2)",
            FilterOperator::GreaterThan => "> (greater than)",
            FilterOperator::LessThan => "< (less than)",
            FilterOperator::GreaterThanOrEqual => ">= (greater or equal)",
            FilterOperator::LessThanOrEqual => "<= (less or equal)",
            FilterOperator::Contains => "contains (LIKE %...%)",
            FilterOperator::StartsWith => "starts with (LIKE ...%)",
            FilterOperator::EndsWith => "ends with (LIKE %...)",
        }
    }

    pub fn all() -> &'static [FilterOperator] {
        &[
            FilterOperator::Equal,
            FilterOperator::NotEqual,
            FilterOperator::Like,
            FilterOperator::ILike,
            FilterOperator::In,
            FilterOperator::IsNull,
            FilterOperator::IsNotNull,
            FilterOperator::Between,
            FilterOperator::GreaterThan,
            FilterOperator::LessThan,
            FilterOperator::GreaterThanOrEqual,
            FilterOperator::LessThanOrEqual,
            FilterOperator::Contains,
            FilterOperator::StartsWith,
            FilterOperator::EndsWith,
        ]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum FilterGroup {
    #[default]
    #[serde(alias = "AND", alias = "and")]
    And,
    #[serde(alias = "OR", alias = "or")]
    Or,
}

impl FilterGroup {
    pub const AND: Self = Self::And;
    pub const OR: Self = Self::Or;

    pub fn as_sql(&self) -> &'static str {
        match self {
            FilterGroup::And => "AND",
            FilterGroup::Or => "OR",
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            FilterGroup::And => "AND",
            FilterGroup::Or => "OR",
        }
    }

    pub fn all() -> &'static [FilterGroup] {
        &[FilterGroup::And, FilterGroup::Or]
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, Default, PartialEq)]
pub struct FilterCondition {
    pub column: String,
    pub operator: FilterOperator,
    pub value: String,
    #[serde(default)]
    pub value2: Option<String>,
}

impl FilterCondition {
    pub fn new(
        column: impl Into<String>,
        operator: FilterOperator,
        value: impl Into<String>,
    ) -> Self {
        Self {
            column: column.into(),
            operator,
            value: value.into(),
            value2: None,
        }
    }

    pub fn between(
        column: impl Into<String>,
        val1: impl Into<String>,
        val2: impl Into<String>,
    ) -> Self {
        Self {
            column: column.into(),
            operator: FilterOperator::Between,
            value: val1.into(),
            value2: Some(val2.into()),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct VisualFilterState {
    pub conditions: Vec<FilterCondition>,
    pub match_all: bool, // true = AND, false = OR
    pub is_open: bool,
    #[serde(default)]
    pub group: FilterGroup,
    #[serde(default)]
    pub pinned_columns: HashSet<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn visibility_node() -> DiagramNode {
        let meta = |n: &str, pk: bool| DiagramColumn {
            name: n.into(),
            type_name: "int".into(),
            is_pk: pk,
            nullable: Some(!pk),
        };
        DiagramNode {
            id: "orders".into(),
            columns: vec!["id".into(), "note".into(), "user_id".into(), "total".into()],
            column_meta: vec![
                meta("id", true),
                meta("note", false),
                meta("user_id", false),
                meta("total", false),
            ],
            foreign_keys: vec![ForeignKey {
                constraint_name: "fk".into(),
                table_name: "orders".into(),
                column_name: "user_id".into(),
                referenced_table_name: "users".into(),
                referenced_column_name: "id".into(),
            }],
            ..Default::default()
        }
    }

    #[test]
    fn visible_columns_respects_hidden_and_keys_only() {
        let mut n = visibility_node();
        assert_eq!(n.visible_columns().len(), 4);
        assert_eq!(n.hidden_count(), 0);
        n.hidden_columns = vec!["note".into()];
        assert_eq!(
            n.visible_columns(),
            vec![(0, "id"), (2, "user_id"), (3, "total")]
        );
        assert_eq!(n.hidden_count(), 1);
        n.hidden_columns.clear();
        n.keys_only = true;
        assert_eq!(n.visible_columns(), vec![(0, "id"), (2, "user_id")]);
        assert_eq!(n.hidden_count(), 2);
        // Semua tersembunyi: tidak ada kolom tampil.
        n.hidden_columns = vec!["id".into(), "user_id".into()];
        assert!(n.visible_columns().is_empty());
        assert_eq!(n.hidden_count(), 4);
    }

    #[test]
    fn keys_only_without_column_meta_hides_nothing() {
        let mut n = visibility_node();
        n.column_meta.clear();
        n.keys_only = true;
        assert_eq!(n.hidden_count(), 0);
        assert_eq!(n.visible_columns().len(), 4);
    }

    #[test]
    fn old_file_without_fields_parses() {
        let json = r#"{"id":"t","title":"t","pos":[1.0,2.0],"size":[10.0,20.0],"columns":["a"],"foreign_keys":[]}"#;
        let n: DiagramNode = serde_json::from_str(json).expect("old node parses");
        assert!(n.hidden_columns.is_empty());
        assert!(!n.keys_only);
        // Field kosong tidak ditulis, jadi file lama tidak berubah.
        let out = serde_json::to_string(&n).unwrap();
        assert!(!out.contains("hidden_columns") && !out.contains("keys_only"));
    }

    #[test]
    fn test_connection_display_name_with_folder() {
        let conn = ConnectionConfig {
            name: "58".to_string(),
            folder: Some("FOX".to_string()),
            ..Default::default()
        };
        assert_eq!(conn.display_name(), "FOX/58");
    }

    #[test]
    fn test_connection_display_name_without_folder() {
        let conn = ConnectionConfig {
            name: "My Database".to_string(),
            folder: None,
            ..Default::default()
        };
        assert_eq!(conn.display_name(), "My Database");
    }

    #[test]
    fn test_connection_display_name_with_empty_folder() {
        let conn = ConnectionConfig {
            name: "Staging".to_string(),
            folder: Some("   ".to_string()),
            ..Default::default()
        };
        assert_eq!(conn.display_name(), "Staging");
    }

    #[test]
    fn test_filter_operator_labels_and_all() {
        let ops = FilterOperator::all();
        assert!(ops.contains(&FilterOperator::Equal));
        assert!(ops.contains(&FilterOperator::NotEqual));
        assert!(ops.contains(&FilterOperator::Like));
        assert!(ops.contains(&FilterOperator::ILike));
        assert!(ops.contains(&FilterOperator::In));
        assert!(ops.contains(&FilterOperator::IsNull));
        assert!(ops.contains(&FilterOperator::IsNotNull));
        assert!(ops.contains(&FilterOperator::Between));
        assert!(ops.contains(&FilterOperator::GreaterThan));
        assert!(ops.contains(&FilterOperator::LessThan));

        assert_eq!(FilterOperator::Equal.label(), "= (equals)");
        assert_eq!(FilterOperator::Between.label(), "BETWEEN (val1 AND val2)");
    }

    #[test]
    fn test_filter_group() {
        assert_eq!(FilterGroup::And.as_sql(), "AND");
        assert_eq!(FilterGroup::Or.as_sql(), "OR");
        assert_eq!(FilterGroup::AND, FilterGroup::And);
        assert_eq!(FilterGroup::OR, FilterGroup::Or);
        assert_eq!(FilterGroup::all(), &[FilterGroup::And, FilterGroup::Or]);
    }

    #[test]
    fn test_filter_condition_constructors() {
        let cond1 = FilterCondition::new("age", FilterOperator::GreaterThan, "25");
        assert_eq!(cond1.column, "age");
        assert_eq!(cond1.operator, FilterOperator::GreaterThan);
        assert_eq!(cond1.value, "25");
        assert_eq!(cond1.value2, None);

        let cond2 = FilterCondition::between("created_at", "2026-01-01", "2026-12-31");
        assert_eq!(cond2.column, "created_at");
        assert_eq!(cond2.operator, FilterOperator::Between);
        assert_eq!(cond2.value, "2026-01-01");
        assert_eq!(cond2.value2, Some("2026-12-31".to_string()));
    }

    #[test]
    fn test_foreign_key_relation() {
        let fk = ForeignKeyRelation::new("user_id", "users", "id", Some("public".to_string()));
        assert_eq!(fk.source_col, "user_id");
        assert_eq!(fk.target_table, "users");
        assert_eq!(fk.target_col, "id");
        assert_eq!(fk.target_schema, Some("public".to_string()));
    }

    #[test]
    fn test_cell_value_enum_and_conversions() {
        let val_null = CellValue::Null;
        assert!(val_null.is_null());
        assert_eq!(val_null.to_display_string(), "NULL");
        assert_eq!(format!("{}", val_null), "NULL");

        let val_text: CellValue = "hello world".into();
        assert!(!val_text.is_null());
        assert_eq!(val_text.as_str(), Some("hello world"));
        assert_eq!(val_text.to_display_string(), "hello world");

        let val_int: CellValue = 42i64.into();
        assert_eq!(val_int.to_display_string(), "42");

        let val_num: CellValue = 123.45.into();
        assert_eq!(val_num.to_display_string(), "123.45");

        let val_bool: CellValue = true.into();
        assert_eq!(val_bool.to_display_string(), "true");

        let bytes_vec = vec![0xDE, 0xAD, 0xBE, 0xEF];
        let val_bytes: CellValue = bytes_vec.into();
        assert_eq!(val_bytes.as_bytes(), Some(&[0xDE, 0xAD, 0xBE, 0xEF][..]));
        assert_eq!(val_bytes.to_display_string(), "<BLOB 4 bytes>");

        let val_opt: CellValue = Some("dynamic".to_string()).into();
        assert_eq!(val_opt.as_str(), Some("dynamic"));

        let val_none: CellValue = None.into();
        assert!(val_none.is_null());

        let from_lossy = CellValue::from_str_lossy("null");
        assert!(from_lossy.is_null());
        let from_lossy_str = CellValue::from_str_lossy("active");
        assert_eq!(from_lossy_str.as_str(), Some("active"));
    }

    #[test]
    fn test_pinned_columns() {
        let mut pinned = HashSet::new();
        pinned.insert("id".to_string());
        pinned.insert("name".to_string());

        let state = VisualFilterState {
            conditions: Vec::new(),
            match_all: true,
            is_open: false,
            group: FilterGroup::And,
            pinned_columns: pinned.clone(),
        };

        assert!(state.pinned_columns.contains("id"));
        assert!(state.pinned_columns.contains("name"));
    }

    #[test]
    fn test_query_tab_pinning() {
        let mut tab = QueryTab {
            mongo_find: None,
            id: 1,
            title: "Test Tab".to_string(),
            content: "SELECT 1;".to_string(),
            file_path: None,
            is_saved: false,
            is_modified: false,
            connection_id: None,
            database_name: None,
            schema_name: None,
            has_executed_query: false,
            result_headers: Vec::new(),
            result_rows: Vec::new(),
            result_all_rows: Vec::new(),
            result_table_name: String::new(),
            result_column_metadata: None,
            results: Vec::new(),
            active_result_index: 0,
            is_table_browse_mode: false,
            current_page: 0,
            page_size: 100,
            total_rows: 0,
            base_query: String::new(),
            dba_special_mode: None,
            object_ddl: None,
            explain_plan_json: None,
            query_message: String::new(),
            query_message_is_error: false,
            diagram_state: None,
            should_run_on_open: false,
            http_client_state: None,
            redis_browser_state: None,
            dba_monitor_state: None,
            user_manager_state: None,
            git_state: None,
            compare_state: None,
            schema_compare_state: None,
            integration_test_state: None,
            file_viewer_state: None,
            security_audit_state: None,
            project_home_state: None,
            migrations_state: None,
            dev_toolbox_state: None,
            mock_server_state: None,
            log_viewer_state: None,
            env_matrix_state: None,
            redis_pubsub_state: None,
            folds: Default::default(),
            bookmarks: Default::default(),
            welcome_state: None,
            tx_mode: false,
            tx_active: false,
            session: None,
            pinned_columns: HashSet::new(),
            is_pinned: false,
            last_executed_sql: String::new(),
            last_statement_type: StatementType::Select,
            last_affected_rows: None,
            sql_filter_text: String::new(),
            visual_filter: VisualFilterState::default(),
        };

        assert!(!tab.is_pinned);
        tab.is_pinned = true;
        assert!(tab.is_pinned);
    }

    #[test]
    fn test_statement_type_from_sql() {
        assert_eq!(
            StatementType::from_sql("SELECT * FROM users"),
            StatementType::Select
        );
        assert_eq!(
            StatementType::from_sql("  -- comment\nSELECT 1"),
            StatementType::Select
        );
        assert_eq!(
            StatementType::from_sql("/* block */ WITH cte AS (...) SELECT 1"),
            StatementType::Select
        );
        assert_eq!(
            StatementType::from_sql("INSERT INTO t VALUES (1)"),
            StatementType::Insert
        );
        assert_eq!(
            StatementType::from_sql("UPDATE t SET a = 1"),
            StatementType::Update
        );
        assert_eq!(
            StatementType::from_sql("DELETE FROM t WHERE a = 1"),
            StatementType::Delete
        );
        assert_eq!(
            StatementType::from_sql("CREATE TABLE foo (id INT)"),
            StatementType::Ddl
        );
        assert_eq!(
            StatementType::from_sql("ALTER TABLE foo ADD COLUMN bar TEXT"),
            StatementType::Ddl
        );
        assert_eq!(
            StatementType::from_sql("DROP TABLE foo"),
            StatementType::Ddl
        );
        assert_eq!(StatementType::from_sql("TRUNCATE foo"), StatementType::Ddl);
        assert_eq!(
            StatementType::from_sql("BEGIN;"),
            StatementType::Transaction
        );
        assert_eq!(
            StatementType::from_sql("COMMIT;"),
            StatementType::Transaction
        );
        assert_eq!(StatementType::from_sql("SHOW TABLES;"), StatementType::Show);
        assert_eq!(
            StatementType::from_sql("EXPLAIN SELECT 1;"),
            StatementType::Show
        );
    }

    #[test]
    fn test_pending_drop_database_statements() {
        let p_mysql =
            PendingDropDatabase::new(1, "my_db".to_string(), models::enums::DatabaseType::MySQL);
        assert_eq!(p_mysql.drop_statement, "DROP DATABASE IF EXISTS `my_db`;");

        let p_pg = PendingDropDatabase::new(
            2,
            "pg_db".to_string(),
            models::enums::DatabaseType::PostgreSQL,
        );
        assert_eq!(
            p_pg.drop_statement,
            "DROP DATABASE IF EXISTS \"pg_db\" WITH (FORCE);"
        );

        let p_mssql =
            PendingDropDatabase::new(3, "ms_db".to_string(), models::enums::DatabaseType::MsSQL);
        assert!(
            p_mssql
                .drop_statement
                .contains("ALTER DATABASE [ms_db] SET SINGLE_USER WITH ROLLBACK IMMEDIATE;")
        );
        assert!(p_mssql.drop_statement.contains("DROP DATABASE [ms_db];"));

        let p_mongo = PendingDropDatabase::new(
            4,
            "mongo_db".to_string(),
            models::enums::DatabaseType::MongoDB,
        );
        assert_eq!(p_mongo.drop_statement, "use mongo_db;\ndb.dropDatabase();");
    }
}
