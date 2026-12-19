# Tabular All-in-One: Analisa Gap dan Roadmap Implementasi

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Menjadikan Tabular alat kerja tunggal programmer (SQL client, REST client, Git client, Blueprint ERD, integration test, security test) yang lengkap secara fungsi dan konsisten secara UI/UX.

**Architecture:** Dokumen ini adalah rencana induk. Gelombang 0 (perbaikan yang rusak) ditulis sampai tingkat task dan bisa langsung dikerjakan. Gelombang 1 sampai 7 adalah sub-proyek mandiri; masing-masing mendapat plan sendiri (lewat `superpowers:writing-plans`) saat gilirannya, karena tiap gelombang menghasilkan software yang bisa diuji sendiri.

**Tech Stack:** Rust 2024, `eframe`/`egui`, `sqlx`, `reqwest` 0.13, `tokio` (satu runtime: `crate::runtime`), `git` CLI, `wasmi` plugin.

**Spec:** Permintaan pemilik 2026-12-18 (analisa kekurangan, susun perbaikan fungsi dan UI/UX, usul fitur). Rujukan: `AGENTS.md`, `docs/TRUST_AUDIT_2026-10.md`, `docs/TABLEPRO_GAP_CHECKLIST.md`.

## Global Constraints

- Komentar dan doc-comment kode Bahasa Indonesia; string UI dan dokumentasi pengguna English (`tests/ui_english_strings.rs`).
- Ikon memakai `egui_icons::icons::ICON_*`, bukan emoji atau glyph Unicode (`tests/ui_glyph_coverage.rs`).
- `cargo clippy --all-targets -- -D warnings` dan `cargo fmt --all --check` harus bersih; format per file dengan `rustfmt <file>`.
- Kode headless tidak boleh bergantung pada `window_egui` dan tidak menerima `&mut Tabular`.
- Tidak ada panggilan jaringan atau database dari jalur render: jalankan job latar, render placeholder.
- Simpan yang gagal tidak boleh dilaporkan sukses; tidak ada fallback in-memory atau data karangan.
- Jalur eksekusi SQL baru wajib melewati `connection_safety::assess`; pemecahan statement lewat `connection::sql::split_sql_segments`; quoting lewat `schema_objects::sql::{quote_ident, quote_qualified}`.
- `ConnectionConfig`, password, dan token tidak pernah dikirim ke AI, agent, atau peer jaringan.
- Engine database baru masuk sebagai plugin (ADR 0002); enam engine lama tetap builtin.
- Fitur baru yang terlihat pengguna mendapat entri menu bar (otomatis menjadi perintah palette).
- Jangan `git stash` di repo ini (agent lain bekerja paralel); pakai worktree.

## Review Focus

1. Request dengan auth "Inherit from Parent" di folder bersarang tiga tingkat, hanya workspace yang punya auth: request harus memakai auth workspace, bukan terkirim tanpa auth. (Task 1)
2. Rantai inherit tanpa leluhur ber-auth: request terkirim tanpa header auth dan UI menampilkan "No auth inherited", bukan error. (Task 1)
3. File upload yang dihapus atau tidak terbaca saat Send: pesan error menyebut path, request tidak terkirim dengan body kosong. (Task 2)
4. File upload besar (ratusan MB): dikirim sebagai stream, UI tidak beku dan memori tidak melonjak sebesar file. (Task 2)
5. Cache skema gagal dibaca: pohon sidebar kosong dengan pesan error, tidak pernah menampilkan nama tabel yang tidak ada di database. (Task 3)

---

## 1. Posisi sekarang

Diperiksa dari kode pada `main@411f9d4` (v1.18.0) oleh empat jalur penelusuran paralel; temuan Gelombang 0 saya verifikasi ulang dengan membaca kodenya. Temuan gelombang lain berasal dari penelusuran dan **wajib diverifikasi ulang** saat plan gelombangnya ditulis: satu klaim penelusur (monitor proses SQL Server tidak ada) terbukti salah saat dicek (`src/dba_monitor.rs:242`).

**Yang sudah kuat dan menjadi pembeda (dipertahankan):**

- Grid data: edit inline, review SQL sebelum simpan, undo, FK peek, agregat seleksi, chart, peta.
- Autocomplete sadar konteks, diagnostik live dengan quick fix, profiler EXPLAIN.
- Mode Safety per koneksi, antrean approval agent, server MCP.
- Integration test: fase setup/test/cleanup, langkah database read-only, laporan ISTQB, JUnit, CLI, deteksi flaky.
- Merge Review dengan cek skema, SQL, dan dampak API; Git Graph.
- Blueprint: alur proses bisnis per endpoint dengan animasi, tautan diagram ke endpoint.
- Security Audit: aturan menentukan verdict, AI hanya meninjau; PDF/MD/HTML/JSON; baseline.

**Kesimpulan utama:** tiap alat sudah ada, tetapi tiga hal menahan Tabular dari "all-in-one" yang meyakinkan:

1. **Kohesi shell.** Enam alat belum terasa satu aplikasi: navigasi terpecah (empat tab sidebar + menu Project), tab non-SQL hilang saat restart, palette dan keymap hampir tidak menyentuh Git dan API, tidak ada status bar.
2. **Kedalaman tidak merata.** SQL dan integration test dalam; REST client, MongoDB, Redis, dan sebagian Git masih di bawah alat pembanding.
3. **Beberapa hal rusak atau menyesatkan** yang merusak kepercayaan lebih besar daripada fitur yang belum ada (Gelombang 0).

## 2. Analisa gap per subsistem

Status: **R** rusak, **K** kurang (ada tapi dangkal), **T** tidak ada.

### 2.1 SQL client

| Gap | Status | Bukti |
|---|---|---|
| MongoDB: editor menolak query; tidak ada find/aggregate, shell, editor dokumen | T | `src/connection/execute.rs:2757` |
| Redis: browser baca-saja; tidak ada edit key/TTL, pub/sub, preview stream | K | `src/redis_browser.rs`, `src/driver_redis.rs:725` |
| Schema compare hanya kolom + PK; indeks, FK, view, routine tidak; README mengklaim skrip rollback | K | `src/data_transfer/compare_structure.rs`, `README.md:92,439,505` |
| Hasil besar tidak di-stream (cap baris + OFFSET) | K | `src/window_egui/pagination.rs` |
| Parameter query disubstitusi teks, bukan bind native; tidak ada variabel per environment di editor | K | `src/query_params.rs` |
| Mode manual-commit: edit grid berjalan di koneksi lain, di luar transaksi | K | `src/connection/session.rs`, ADR 0001 |
| Editor: code folding, bookmark, split pane | T | checklist D5, E3 |
| Impor koneksi hanya DBeaver; tidak ada profil SSH/kredensial pakai-ulang | K | `src/connection_import.rs` |
| Users & Privileges tanpa SQL Server; analisa lock hanya PostgreSQL | K | `src/user_manager.rs:297`, `src/dba_monitor.rs` |
| Editor routine (procedure/function) khusus | K | `src/window_egui/schema_actions.rs` |
| Engine populer belum ada: Oracle, Snowflake, BigQuery, Cassandra, Elasticsearch | T | `plugins/examples/` hanya ClickHouse, DuckDB |

### 2.2 REST API client

| Gap | Status | Bukti |
|---|---|---|
| Auth "Inherit from Parent" tidak melakukan apa pun; folder tidak punya auth | R | `src/http_collection.rs:164`, `src/http_auth/mod.rs:223` |
| Body Binary tampil di UI tapi tidak dikirim; multipart hanya field teks | R | `src/http_send.rs:188-195`, `src/http_client.rs:2208` |
| Klien tanpa timeout, proxy, kebijakan redirect, sertifikat klien, TLS-skip | T | `src/http_send.rs:233` |
| Cookie jar | T | `Cargo.toml:129` (fitur `cookies` mati) |
| Impor/ekspor OpenAPI/Swagger, Insomnia, HAR; ekspor koleksi | T | `src/http_collection.rs` |
| OAuth 2.0 authorization code + PKCE, refresh token; JWT RS/ES | K | `src/http_auth/oauth2.rs` |
| Variabel dinamis (`{{$uuid}}`, `{{$timestamp}}`); ekstraksi variabel di klien ad-hoc | T | hanya ada di suite |
| Skrip pre-request / post-response | T | tidak ada engine skrip |
| Response: riwayat, diff, preview HTML/gambar, folding, rincian waktu, tab cookie | T | `src/http_client.rs:2965` |
| WebSocket, SSE, gRPC, GraphQL introspeksi | T | — |
| Mock server, monitor terjadwal | T | — |
| Code export menolak Digest/OAuth/AWS/NTLM/binary | K | `src/http_code_export.rs:87-188` |

### 2.3 Git client

| Gap | Status | Bukti |
|---|---|---|
| Stage per hunk dan per baris | T | `src/git/diff.rs` (hunk hanya untuk tampil) |
| Editor konflik 3-way (ours/theirs/result) | T | `src/git/history_ops.rs:89-96` |
| Interactive rebase (reorder, squash, fixup, reword) | T | `docs/GIT_CLIENT.md` "Not included yet" |
| Blame dan riwayat satu file | T | — |
| Diff: word-level, syntax highlight, diff gambar | K | `src/window_egui/git_diff_view.rs` |
| PR/MR: buat lewat API, komentar per baris, status CI, Bitbucket | K | `src/git/review/`, `git_graph_jobs.rs:767` |
| Stash parsial, browser reflog, worktree, submodule, LFS | T | `src/git/stash.rs` |
| Prompt kredensial dalam aplikasi; progres fetch/push | K | `src/git/cli.rs:56` |

### 2.4 Blueprint ERD

| Gap | Status | Bukti |
|---|---|---|
| Undo/redo di kanvas | T | — |
| Forward engineering: rancang tabel di diagram, hasilkan DDL/migrasi | T | — |
| Notasi crow's-foot / kardinalitas di kanvas | T | `src/diagram_view.rs:5546` |
| Multi-select, align, distribute; layout hierarkis/force-directed | T/K | `src/diagram_view.rs:7589` |
| Ekspor PNG/PDF/DBML/PlantUML; impor DBML dan SQL DDL | K | `src/diagram_svg.rs`, `src/diagram_mermaid.rs` |
| Minimap; sembunyikan kolom per tabel | T | — |
| Data dictionary (dokumen skema otomatis) | T | — |

### 2.5 Integration test

| Gap | Status | Bukti |
|---|---|---|
| Iterasi berbasis data (CSV/JSON) | T | `src/http_tests.rs` |
| Langkah kondisional (skip-when) | T | — |
| Retry bisa diatur (jumlah, jeda, kondisi) | K | `src/http_tests.rs:2455` |
| JSONPath penuh (wildcard, filter); validasi JSON Schema | K/T | `src/http_tests.rs:750` |
| Contract test terhadap OpenAPI | T | — |
| Load test: durasi, ramp-up, RPS, persentil | K | `src/http_tests.rs:223` (burst untuk race, maks 50) |
| Suite portabel untuk CI (file suite sebagai argumen) | K | `src/http_test_cli.rs` |
| Eksekusi suite paralel | T | — |

### 2.6 Security test

| Gap | Status | Bukti |
|---|---|---|
| Pemindaian dependensi (OSV: Cargo, npm, pip, go, composer) | T | hanya CODE-GOV-001 |
| Uji API aktif: BOLA dua pengguna, mass assignment, rate limit, probe injeksi | T | `src/security_audit/api.rs` (GET/HEAD pasif) |
| Secret di riwayat git; deteksi entropi; aturan lebih luas | K | `src/security_audit/code.rs:170` |
| Keluaran SARIF | T | — |
| Header CSP, X-Frame-Options, Referrer-Policy; versi/cipher TLS | K | `src/security_audit/api.rs` |
| Dockerfile / compose / IaC | T | — |
| Audit terjadwal dan tren lintas banyak run | K | `security_audit_ui.rs:401` |

### 2.7 Shell, UI/UX, kohesi

| Gap | Status | Bukti |
|---|---|---|
| `block_on` di thread UI (77 di `window_egui/`, 40 di `sidebar_database.rs`) | R | `tree_loader.rs:2702-2910`, `app_menu.rs:266` |
| Pohon sidebar menampilkan tabel karangan saat cache gagal | R | `src/window_egui/tree_loader.rs:1966-1991` |
| Toast crash menunjuk menu yang salah | R | `src/window_egui/init.rs:870` |
| Session restore hanya tab SQL dan file viewer | K | `src/session_restore.rs:66-80` |
| Navigasi: Diagram, Tests, Audit, Data Health tidak punya tempat tetap | K | `app_impl.rs:1127-1150` |
| Palette/keymap: nyaris tanpa perintah Git, API, diagram | K | `src/quick_open.rs`, `src/keymap.rs` |
| Pencarian global tanpa git, file, settings, suite, catatan | K | `quick_open.rs:14-27` |
| Split view dan detach tab ke window | T | — |
| Status bar; riwayat notifikasi; dock tugas tanpa Git/Audit/Transfer/Backup | T/K | `background_tasks.rs` |
| Dashboard project; navigasi tabel → endpoint → kode → test dari UI | T | hanya lewat AI/MCP |
| Settings tersebar di ~7 window tanpa pencarian | K | `preferences.rs:21-58` |
| Design system terpecah: 111 window ad hoc, 1265 warna hard-coded, tiga kit widget, emoji | K | `style.rs`, `http_client_widgets.rs` |
| Tema ikut sistem, skala UI, kontras tinggi | T | `config.rs:12` |
| Onboarding: welcome tab, What's New; dokumentasi hanya tautan README | K | `app_menu.rs:256` |
| Integrasi i18n setengah jalan (21 pemanggilan `tr()`) | K | `src/i18n/` |
| Sinkronisasi tidak mencakup suite test, data check, audit, settings | K | `src/sync/` |

## 3. Roadmap

Urutan berdasarkan dampak ke kepercayaan dan pemakaian harian. Usaha: S (< 1 minggu), M (1-2 minggu), L (3-4 minggu), XL (> 1 bulan).

| Gelombang | Tema | Isi | Usaha |
|---|---|---|---|
| **0** | Benahi yang rusak | Task 1-4 di bagian 5 | S |
| **1** | Satu aplikasi, bukan enam | Shell dan kohesi | L |
| **2** | REST client setara Postman/Bruno | Lihat 3.2 | L |
| **3** | SQL: tutup lubang kedalaman | Lihat 3.3 | L |
| **4** | Git: alur harian lengkap | Lihat 3.4 | L |
| **5** | Blueprint: dari gambar ke rancangan | Lihat 3.5 | M |
| **6** | Test dan security kelas CI | Lihat 3.6 | L |
| **7** | Fitur baru | Lihat bagian 4 | per fitur |

Gelombang 2 sampai 6 saling bebas dan bisa dikerjakan paralel di worktree terpisah. Gelombang 1 sebaiknya lebih dulu karena mengubah `QueryTab`, palette, dan keymap yang dipakai semua alat.

### 3.1 Gelombang 1: shell dan kohesi

1. **Activity bar.** Rail ikon kiri: Database, API, Git, Blueprint, Tests, Security, Project. Menggantikan empat tab teks; tiap alat punya sidebar sendiri. Diagram, Tests, Audit, Data Health berhenti menjadi "tab yang dibuka dari menu". *Sebagian (Wave 1B): `activity_bar.rs`; panel Database/APIs/Git/Collaborations plus tombol perintah Diagram, Integration Tests, Security Audit, Data Health (masih membuka tab). Sisa: sidebar sendiri untuk Blueprint/Tests/Security, item Project ditambahkan di Wave 1C (Project Home).*
2. **Session restore semua jenis tab.** Tiap jenis tab menyimpan deskriptor kecil (jenis + id + state ringan); HTTP, Git, Diagram, Test, Audit, Compare pulih saat restart. *Selesai (Wave 1A): `session.json` v2; diff/commit/MR Git dan tab browse tabel sengaja tidak dipulihkan.*
3. **Nol `block_on` di render.** Pindahkan `tree_loader`, `grid_state`, `sidebar_database`, "Open Sample Database" ke job latar; lalu pasang lint CI yang dulu tertunda (TRUST_AUDIT §9). *Wave 1A: semua panggilan jaringan di thread UI sudah pindah ke latar kecuali lookup primary key saat Save grid; sisa panggilan cache lokal dijaga `tests/no_block_on_in_ui.rs` (ratchet).*
4. **Palette dan keymap menyeluruh.** Semua aksi Git (commit, pull, push, checkout), API (new request, send, switch environment), diagram, test (run suite) terdaftar di `keymap.rs`; `FIXED_EDITOR_SHORTCUTS` bisa diubah. *Wave 1B: Git Fetch/Pull/Push/Commit/Open Graph, HTTP New/Send Request, Tests: Run Suite masuk menu dan palette; perintah View tidak lagi membuka tab tabel. Shortcut editor yang bisa diubah menyusul.*
5. **Search Everywhere.** Quick Open ditambah sumber: file repo, branch, commit, settings, suite test, catatan. *Wave 1B: repository Git, suite test, dan comparison tersimpan (prefix `git:`, `test:`, `cmp:`); Wave 1D: settings (`set:`); branch, commit, catatan menyusul.*
6. **Status bar + pusat notifikasi.** Bawah: koneksi aktif, environment, branch git, posisi kursor, tugas latar, jumlah Problems. Toast tersimpan di riwayat dan bisa punya tombol aksi. Dock tugas mencakup Git, Audit, Transfer, Backup. *Sebagian (Wave 1B): `status_bar.rs` (koneksi, project, jumlah tugas, lonceng), `notification_center.rs` (riwayat 200 entri, tanda belum dibaca). Sisa: environment, branch git, posisi kursor, jumlah Problems, tombol aksi di toast, dock tugas untuk Git/Audit/Transfer/Backup.*
7. **Split view.** Dua grup tab berdampingan (request API di samping query, diff di samping editor). Detach ke window menyusul, bukan bagian gelombang ini. *Selesai (Wave 1, `2026-12-18-wave-1-split-view.md`): `split_view.rs`, panel kanan untuk tab HTTP, diagram, Git, Compare, Tests, Audit, File Viewer; View > Split Right / Close Split / Focus Other Pane / Swap Panes, "Open to the Side", split ikut sesi. Detach ke window dan SQL/browse tabel di panel kanan tidak termasuk.*
8. **Project Home.** Tab ringkasan project: koneksi, repo dan branch, suite dan hasil run terakhir, skor audit terakhir, data check gagal, endpoint tanpa test. *Selesai (Wave 1C): `project_home.rs`, `project_home_ui.rs`, `docs/PROJECT_HOME.md`.*
9. **Jejak lintas alat.** Menu konteks tabel: "Show endpoints using this table", "Show code", "Show tests"; dari endpoint ke tabel, test, dan file kode. Datanya sudah ada di `agent/knowledge.rs` dan `repo_links.rs`. *Selesai (Wave 1C): `agent/trail.rs`, `trail_ui.rs`; lompat ke baris di File Viewer menyusul.*
10. **Settings tunggal dengan pencarian**, tema ikut sistem, skala UI tersimpan. *Selesai (Wave 1D): `settings_index.rs` (indeks + tes cakupan label), toggle Match system appearance, `ui_scale.rs` + View > Zoom.*
11. **Design system.** Token warna dan spasi di `style.rs`; satu kit widget (lebur `http_client_widgets.rs`); semua konfirmasi lewat `style::confirm_dialog`; emoji tersisa diganti `ICON_*`. Dikerjakan bertahap per file, bukan satu refactor besar. *Sebagian (Wave 1E): token, satu kit widget, satu dialog konfirmasi, toast/tab/sidebar/DBA/grid tanpa emoji; sisa emoji dijaga ratchet `tests/emoji_icon_baseline.txt`.*
12. **Welcome tab dan What's New**; dokumentasi dalam aplikasi lewat File Viewer Markdown yang sudah ada. *Selesai (Wave 1D): `welcome_ui.rs`, `in_app_docs.rs`, `docs/WHATS_NEW.md`, `docs/USER_GUIDE.md`.*

### 3.2 Gelombang 2: REST client

1. Pengaturan klien: timeout (bawaan 30 dtk), proxy, redirect, verifikasi TLS per host, sertifikat klien; cookie jar per workspace dengan tab Cookies. *Selesai (Wave 2A): `http_client_config.rs`, `http_cookies.rs`, `http_timing.rs`, Preferences › HTTP Client, tab Cookies, jendela Cookie Jar; rincian waktu dari butir 5 juga selesai.*
2. OpenAPI 3 / Swagger 2: impor menjadi koleksi, ekspor koleksi, sinkron ulang saat spec berubah. Impor Insomnia dan HAR; ekspor Postman v2.1. *Selesai (Wave 2D): `src/http_import/` (deteksi format, OpenAPI/Swagger, Insomnia v4/v5, HAR, re-sync, ekspor Postman v2.1 dan OpenAPI 3), `window_egui/http_import_ui.rs` (menu +, Tools › Import API Collection…, menu konteks Export / Re-sync from OpenAPI). Lapisan dokumen OpenAPI (baca JSON/YAML, `resolve_ref`, dialek, URL server) dipakai bersama dengan contract test di `src/openapi_spec.rs` (Wave 6B).*
3. OAuth 2.0 authorization code + PKCE dengan callback loopback, refresh otomatis; JWT RS256/ES256. *Selesai (Wave 2E): `http_auth/oauth2_code.rs` (PKCE, callback loopback, tukar code, refresh), refresh otomatis di `http_auth::execute`, `window_egui/http_oauth_jobs.rs` (Get New Access Token, tulis token ke tab/folder/collection), `sign::jwt_sign` RS*/ES* lewat `ring`.*
4. Variabel dinamis dan ekstraksi variabel dari response di klien ad-hoc (pakai ulang `Extract` milik suite). *Selesai (Wave 2B): `http_vars.rs` (variabel dinamis), tab Scripts › Save from response, variabel sesi per collection (`http_script::RuntimeVars`), popover Variables.*
5. Response: riwayat per request, diff dua response, preview HTML dan gambar, folding JSON, rincian waktu (DNS, connect, TLS, TTFB). *Selesai (Wave 2C): `http_history.rs` (riwayat 20 respons per request tersimpan, disamarkan), `http_response_diff.rs` + jendela Compare Responses, `data_table/json_tree.rs` (pohon JSON bersama inspector), `http_preview.rs` + `http_preview_ui.rs` (gambar, SVG, teks HTML, Open in Browser); rincian waktu dan tab Cookies dari Wave 2A.*
6. Editor GraphQL (query + variables, introspeksi skema, autocomplete). *Selesai (Wave 2F): `src/graphql/` (`GraphqlBody` dengan migrasi body lama, query introspeksi dan model skema, `complete.rs` completion berbasis kursor), `window_egui/graphql_ui.rs` (editor query + variables, Fetch Schema di latar, popup completion, Schema Explorer), Tools › Fetch GraphQL Schema; skema hanya di memori tab.*
7. WebSocket dan SSE sebagai jenis request; gRPC dengan reflection menyusul sebagai plan sendiri. *Selesai untuk WebSocket dan SSE (Wave 2G): `RequestKind` di tab dan collection, `src/http_stream/` (parser SSE WHATWG, sesi SSE lewat reqwest tanpa batas waktu total, sesi WebSocket lewat `tokio-tungstenite`, `StreamHandle` yang menutup koneksi saat di-drop, log 2.000 pesan di memori), `window_egui/http_stream_ui.rs` (Connect/Disconnect, log, tab Message, Reconnect SSE), Tools › New WebSocket Request / New Server-Sent Events Request / Disconnect Stream; ADR 0022. gRPC tetap ditunda ke plan sendiri.*
8. Skrip pre/post-request. Keputusan terbuka: engine JS tersemat (QuickJS via `rquickjs`) memberi kompatibilitas pola Postman; alternatifnya langkah deklaratif tanpa engine. Rekomendasi: deklaratif dulu (set variabel, ekstrak, assert), skrip JS hanya bila pemakai memintanya. *Selesai secara deklaratif (Wave 2B): `http_script.rs` (before send, extract, checks), tab Scripts dan tab respons Checks; tanpa engine JS, lihat ADR 0016.*
9. Code export untuk semua jenis auth. *Selesai (Wave 2E): `http_code_export.rs` (Digest/NTLM lewat library per bahasa, header AWS/OAuth 1.0 bertanda tangan dengan catatan kedaluwarsa, `ACCESS_TOKEN` dari environment, file upload di semua bahasa kecuali JavaScript browser, rahasia jadi placeholder kecuali "Include secrets").*

### 3.3 Gelombang 3: SQL

1. **MongoDB sungguhan:** eksekusi `find`/`aggregate`/`count`/`distinct` dari editor (JSON query, sama dengan format Multi-compare di `mongo_source.rs`), editor dokumen Extended JSON, tulis lewat `connection_safety::assess`.
2. **Redis:** edit nilai per tipe, TTL, hapus/rename key, pub/sub monitor, preview stream.
3. **Schema compare lengkap:** indeks, FK, constraint, view, routine, trigger; skrip maju dan rollback (menjadikan klaim README benar); satu fitur menggantikan dialog Schema Diff lama.
4. **Migrasi:** folder migrasi per project (bernomor, up/down), status terpasang per koneksi, dibuat dari schema compare.
5. Streaming hasil besar dengan stop dini; parameter sebagai bind native; variabel `{{var}}` per environment di editor.
6. Edit grid di dalam transaksi manual-commit.
7. Editor: code folding, bookmark.
8. Impor koneksi DataGrip dan TablePlus; profil SSH dan kredensial pakai-ulang.
9. Users & Privileges untuk SQL Server; analisa lock MySQL dan SQL Server.
10. Engine baru sebagai plugin, urut permintaan: Oracle, Elasticsearch, Cassandra, BigQuery, Snowflake.

### 3.4 Gelombang 4: Git

1. Stage/unstage/discard per hunk dan per baris (`git apply --cached` dengan patch yang dibangun dari hunk).
2. Editor konflik 3-way dengan terima ours/theirs/both per blok.
3. Interactive rebase visual (reorder, squash, fixup, reword, drop).
4. Blame di File Viewer dan riwayat satu file (`log --follow`).
5. Diff word-level dengan syntax highlight (`syntax_code.rs` sudah ada); diff gambar.
6. PR/MR: buat lewat API, komentar per baris, status CI/pipeline; Bitbucket. *Sebagian (Wave 4H, `2026-12-18-wave-4h-pr-create-comments-ci.md`): GitHub/GitLab buat PR/MR (draft, "Push and create"), komentar baris dan balasan di diff Merge Review, badge CI (check run + commit status GitHub, pipeline + job GitLab) dengan refresh 30 detik selama tab terlihat; `git/review/{types,github,gitlab,mod}.rs`, `window_egui/git_review_create.rs`; ADR 0035. Bitbucket di Wave 4I; suggestion block, komentar multi-baris, CI di daftar, re-run job belum.*
7. Stash parsial, browser reflog, manajemen worktree, submodule.
8. Prompt kredensial dalam aplikasi (askpass) dan progres operasi jaringan.

### 3.5 Gelombang 5: Blueprint

*Selesai seluruhnya (Wave 5A sampai 5F).*

1. Undo/redo kanvas (prasyarat fitur lain). *Selesai (Wave 5A, `2026-12-18-wave-5a-diagram-undo-redo.md`): `diagram_history.rs` (snapshot dokumen, 100 langkah / 64 MiB), `diagram_commands.rs` (antrean perintah untuk 5B-5F), Cmd+Z / Cmd+Shift+Z, tombol toolbar, menu Diagram > Undo / Redo; reload skema, impor JSON, link/relink/unlink database dan merge dari database memulai riwayat baru.*
2. Multi-select, align, distribute; layout hierarkis mengikuti arah FK. *Selesai (Wave 5B, `2026-12-18-wave-5b-diagram-selection-and-layout.md`): `diagram_selection.rs` (seleksi, align, distribute), `diagram_layout.rs` (layout berlapis Sugiyama-lite mengikuti FK dan relasi virtual), klik / Cmd+klik / Shift+drag marquee / Cmd+A, geser seleksi bersama, bilah seleksi di kanvas, menu Diagram > Select All Tables / Align / Distribute / Arrange by Relations / Auto Arrange; tabel link database tidak pernah ikut bergeser dan tidak bisa dipilih.*
3. Crow's-foot dan kardinalitas; sembunyikan kolom per tabel; minimap. *Selesai (Wave 5C, `2026-12-18-wave-5c-diagram-notation-columns-minimap.md`): `diagram_notation.rs` (kardinalitas dari metadata kolom, geometri simbol bersama kanvas dan ekspor SVG), `DiagramNode::hidden_columns` / `keys_only` (hanya tampilan; relasi ke kolom tersembunyi berlabuh di header), `diagram_minimap.rs` (minimap pojok kanan bawah, tombol M); notasi dan minimap preferensi lokal (tidak disinkronkan); menu Diagram > Crow's Foot Notation / Show Keys Only / Show All Columns / Minimap.*
4. Forward engineering: tabel rancangan di diagram → DDL, memakai mesin schema compare Gelombang 3. *Selesai (Wave 5D, `2026-12-18-wave-5d-diagram-forward-engineering.md`): `diagram_design.rs` (overlay `DiagramNode::design`, validasi, reconcile setelah reload skema), `diagram_forward.rs` (model source/target dari tabel yang dirancang, `schema_compare::script_pair` untuk skrip maju dan rollback), `diagram_design_view.rs` (editor tabel), badge New/Design di header, menu Diagram > New Table… / Generate DDL from Design… / Discard All Designs; skrip dibuka di dua tab SQL dan tidak pernah dijalankan dari diagram; ADR 0040. Index, check, dan view belum dirancang dari diagram.*
5. Ekspor PNG, PDF, DBML; impor DBML dan SQL DDL. *Selesai (Wave 5E, `2026-12-18-wave-5e-diagram-export-import.md`): penulis PDF bersama `src/pdf_writer.rs` (Wave 7D) diperluas dengan image XObject dan ukuran halaman per halaman, `diagram_export.rs` (PNG/PDF dari SVG yang sama, raster resvg dibatasi 8192 px), `diagram_dbml.rs` (ekspor dan impor DBML), `diagram_ddl_import.rs` (CREATE TABLE / ALTER TABLE ADD CONSTRAINT lewat sqlparser, tidak pernah dijalankan); ekspor dan impor berjalan di latar (`window_egui/diagram_file_jobs.rs`), impor dibatasi 20 MB; menu Diagram > Export as PNG/PDF/DBML, Import DBML / SQL DDL. PlantUML belum.*
6. Data dictionary: dokumen skema (tabel, kolom, relasi, catatan, proses bisnis) ke Markdown/HTML/PDF lewat `ReportDoc` milik security audit. Penulis PDF bersama sudah ada di `src/pdf_writer.rs` (Wave 7D; dipakai Security Audit, dokumentasi API dan ekspor diagram). *Selesai (Wave 5F, `2026-12-18-wave-5f-data-dictionary.md`): `data_dictionary.rs` (model `DictionaryDoc` dari diagram, Markdown, HTML mandiri, PDF lewat `pdf_writer`), job latar di `window_egui/diagram_file_jobs.rs` lalu dibuka di File Viewer; gambar diagram di HTML/PDF; tabel link database tidak ikut, tab subset diberi label; peringatan WinAnsi di PDF; menu Diagram / Project > Data Dictionary….*

### 3.6 Gelombang 6: test dan security

1. Suite: iterasi data CSV/JSON, `skip_if`, retry terkonfigurasi, JSONPath penuh, assertion JSON Schema. *Selesai (Wave 6A, `2026-12-18-wave-6a-suite-engine.md`): `http_test_jsonpath.rs`, `json_schema_check.rs` (dipakai juga contract test 6B), `http_test_control.rs` (skip_if, retry), `http_test_data.rs` (data set, iterasi, cleanup per iterasi), `integration_test_extras.rs` (UI); menu Project > Test Data Set…. Fungsi JSONPath (`length()`, `match()`) dan eksekusi paralel beberapa suite belum.*
2. Contract test: response dicek terhadap skema OpenAPI (butuh Gelombang 2 butir 2). *Selesai (Wave 6B, `2026-12-18-wave-6b-contract-and-portable-suites.md`): `openapi_spec.rs` (loader OpenAPI 3.0/3.1 dan Swagger 2, YAML lewat `repo_setup::yaml`), `http_test_contract.rs` (cek per respons, cakupan), kartu Contract coverage dan menu Project > OpenAPI Contract…; tidak menunggu importer Gelombang 2. Validasi request dan kontrak pada langkah concurrent belum.*
3. Load test: profil durasi/ramp-up/RPS, persentil p50/p95/p99, grafik throughput dan error. *Selesai (Wave 6C, `2026-12-18-wave-6c-load-testing.md`): `http_test_load.rs` (profil, `load_allowed`, mesin ramp-up/pacing, ringkasan per detik, target `load:*`), `RunScope::include_load`, `TestEvent::LoadTick`, `tabular test run --load`, bagian Load di laporan, editor profil dan grafik live di `integration_test_extras.rs`, menu Project > Run Load Test; ADR 0052. Load pada request tulis, skenario multi-langkah per VU dan load terdistribusi belum.*
4. Suite portabel: `tabular test run --file suite.json --env-file .env` tanpa data dir aplikasi. *Selesai (Wave 6B): `http_test_portable.rs`, `tabular test export`, `run --file/--env-file/--var/--with-saved-connections`, uji ujung-ke-ujung `tests/portable_suite_cli.rs`. Pengaman Production untuk run portabel belum (file tidak punya jenis environment).*
5. Security: pemindaian dependensi lewat OSV; secret di riwayat git; SARIF; header dan TLS tambahan; aturan Dockerfile/compose. *Selesai (Wave 6D, `2026-12-18-wave-6d-security-scanning.md`): `security_audit/{deps,osv,history,iac,tls,sarif}.rs`, CODE-DEP-001 (OSV online opt-in dengan cache 7 hari, `--osv-db` offline, kategori privasi `osv`), CODE-SEC-003/004 dan bentuk token baru, CODE-IAC-001..006, API-HDR-004..006, API-TLS-001..003, laporan `.sarif`, opsi setup "Check dependencies online" dan "Scan git history"; pembaruan ADR 0015. Skor CVSS, Kubernetes/Terraform/Helm dan enumerasi cipher belum.*
6. Uji API aktif, **opt-in per environment dan tidak pernah di Production**: BOLA dengan dua akun, mass assignment, rate limit, probe injeksi. Ini mengubah sifat "read-only" audit (ADR 0015), jadi butuh ADR baru. *Selesai (Wave 6E, `2026-12-18-wave-6e-active-api-testing.md`): ADR 0053, `security_audit/active.rs` (izin per environment 90 hari, tidak pernah Production, dua akun, `Pacer` 300 request/10 per detik, API-ACT-001..005: BOLA, rate limit login dan API, probe injeksi query GET, mass assignment lewat suite dengan cleanup), `Scope::ActiveApi`, `tabular audit --active`, MCP menolak scope ini, bagian Active API di `security_audit_active_ui.rs`, menu Project > Active API Tests…. Cek privilege vertikal dan injeksi di path/header/body belum.*
7. Audit terjadwal dan tren lintas run; sinkronisasi suite, data check, dan hasil audit ke tim. *Selesai (Wave 6F, `2026-12-18-wave-6f-scheduled-audits-trend-sync.md`): `AuditSettings::schedule` (aturan `data_checks::schedule_due`), penjadwal latar `window_egui/security_audit_schedule.rs` (aturan saja, tanpa AI/uji aktif/probe Production), `security_audit/trend.rs` dan bagian Trend (egui_plot), `sync/sync_suites.rs` (suite tanpa nilai rahasia, suite dengan rahasia literal ditolak; data check tanpa jadwal), `sync/sync_audit.rs` (penerimaan + jejak Reopen, run terbaru), `sync_projects::apply_pulled_extras`; menu Project > Audit Schedule…; ADR 0056. Audit terjadwal saat aplikasi tertutup tetap lewat cron + `tabular audit`.*

## 4. Usulan fitur tambahan

Diurutkan menurut seberapa kuat fitur itu memperkuat posisi "satu alat untuk programmer backend".

| # | Fitur | Mengapa | Usaha |
|---|---|---|---|
| 1 | **Terminal tersemat** (panel bawah, per project, cwd = repo) | Alasan terbesar orang tetap pindah aplikasi; juga tempat menjalankan `tabular test`, migrasi, skrip. *Selesai (Wave 7B).* | L |
| 2 | **Mock server** dari koleksi atau OpenAPI | Frontend bisa jalan sebelum backend jadi; melengkapi REST client. *Selesai (Wave 7C), OpenAPI lewat importer Gelombang 2.* | M |
| 3 | **Dokumentasi API otomatis** (koleksi + contoh response + proses bisnis → HTML/Markdown) | Bahan sudah ada; tinggal renderer. *Selesai (Wave 7D), juga PDF dan JSON; `tabular docs`.* | M |
| 4 | **Panel Docker / Compose** (container, log, start/stop, buka koneksi ke DB di container) | `repo_setup` sudah membaca compose; langkah alami berikutnya | M |
| 5 | **Log viewer** (tail file dan log container, filter level, lompat dari stack trace ke file) | Debugging harian | M |
| 6 | **Kotak alat dev** (JWT decode, Base64, hash, UUID, timestamp, regex tester, JSON↔YAML, cron) | Murah, dipakai tiap hari, semua lokal. *Selesai (Wave 7A).* | S |
| 7 | **Generator data uji** (isi tabel dengan data palsu sadar FK dan tipe) | Melengkapi integration test dan Blueprint | M |
| 8 | **Env/secret manager per project** (bandingkan `.env` antar environment, deteksi key hilang) | Menyatukan variabel SQL, API, test | M |
| 9 | **Browser antrean/stream** (Kafka, RabbitMQ) sebagai plugin | Sistem backend modern jarang hanya DB + REST | L |
| 10 | **Browser SSH/SFTP** memakai tunnel yang sudah ada | Infrastruktur SSH sudah tersedia | M |
| 11 | **Notebook SQL** (`docs/NOTEBOOK_PLAN.md`) | Sudah direncanakan; sel SQL + chart + Markdown dulu, kernel Python belakangan | XL |
| 12 | **Rekam trafik menjadi test** (proxy lokal merekam request → koleksi dan suite) | Membuat suite dari pemakaian nyata tanpa AI | L |

Rekomendasi: 1, 6, 2, 3 lebih dulu. Terminal dan kotak alat menutup alasan paling sering berpindah aplikasi; mock server dan dokumentasi API memanfaatkan data yang sudah dimiliki Tabular. Pembeda sejati Tabular tetap jejak lintas alat (tabel ↔ endpoint ↔ kode ↔ test ↔ audit, Gelombang 1 butir 8-9): alat pembanding tidak punya ini karena mereka hanya satu alat.

## 5. Gelombang 0: task

### Task 1: Auth "Inherit from Parent" benar-benar mewarisi

**Files:**
- Modify: `src/http_collection.rs` (`HttpFolder`, `HttpWorkspace`, penyimpanan)
- Modify: `src/http_send.rs` (`RequestSpec`)
- Modify: `src/http_client.rs` (panel Auth, editor auth folder/workspace), `src/http_tests.rs` (runner), `src/http_code_export.rs`
- Test: inline `#[cfg(test)]` di `src/http_collection.rs` dan `src/http_send.rs`

**Interfaces:**
- Produces:
  - `pub struct ParentAuth { pub auth_type: HttpAuthType, pub bearer_token: String, pub basic_user: String, pub basic_pass: String, pub api_key_name: String, pub api_key_value: String, pub api_key_in_header: bool, pub auth: crate::http_auth::HttpAuthExtra }` di `src/http_collection.rs`, `Clone + Debug + Default + Serialize + Deserialize`.
  - Field `pub auth: Option<ParentAuth>` (`#[serde(default, skip_serializing_if = "Option::is_none")]`) pada `HttpFolder` dan `HttpWorkspace`.
  - `pub fn resolve_parent_auth<'a>(ws: &'a HttpWorkspace, folder_id: Option<&str>) -> Option<&'a ParentAuth>`: leluhur terdekat yang `auth_type`-nya bukan `InheritParent` dan bukan `None`; folder dulu, naik lewat `parent_folder_id`, terakhir workspace. `NoAuth` di leluhur menghentikan pencarian dan mengembalikan `None`.
  - `pub fn with_parent_auth(self, parent: Option<&ParentAuth>) -> RequestSpec` pada `RequestSpec`: bila `self.auth_type == InheritParent`, salin field auth dari `parent`; bila `parent` `None`, jadikan `NoAuth`.

- [ ] **Step 1: Tulis tes gagal di `src/http_collection.rs`**

```rust
#[test]
fn inherit_walks_to_nearest_ancestor_with_auth() {
    // ws(auth=Bearer "W") > a(auth=None) > b(auth=Basic u/p) > c(auth=None)
    let ws = sample_workspace_with_auth();
    assert_eq!(resolve_parent_auth(&ws, Some("c")).unwrap().auth_type, HttpAuthType::BasicAuth);
    assert_eq!(resolve_parent_auth(&ws, Some("a")).unwrap().bearer_token, "W");
    assert_eq!(resolve_parent_auth(&ws, None).unwrap().bearer_token, "W");
}

#[test]
fn inherit_stops_at_explicit_no_auth_and_survives_missing_chain() {
    let mut ws = sample_workspace_with_auth();
    set_folder_auth(&mut ws, "b", ParentAuth { auth_type: HttpAuthType::NoAuth, ..Default::default() });
    assert!(resolve_parent_auth(&ws, Some("c")).is_none());
    ws.auth = None;
    assert!(resolve_parent_auth(&ws, Some("a")).is_none());
    assert!(resolve_parent_auth(&ws, Some("does-not-exist")).is_none());
}

#[test]
fn old_folder_json_without_auth_still_parses() {
    let f: HttpFolder = serde_json::from_str(r#"{"id":"f","name":"x"}"#).unwrap();
    assert!(f.auth.is_none());
}
```

- [ ] **Step 2: Tulis tes gagal di `src/http_send.rs`**

```rust
#[test]
fn inherit_spec_takes_parent_auth_and_falls_back_to_no_auth() {
    let parent = ParentAuth { auth_type: HttpAuthType::BearerToken, bearer_token: "T".into(), ..Default::default() };
    // `spec(auth_type)`: helper tes yang sama bentuknya dengan `spec` di tes `src/http_auth/mod.rs`.
    let inherited = spec(HttpAuthType::InheritParent).with_parent_auth(Some(&parent));
    let headers = crate::http_auth::static_headers(&inherited).unwrap();
    assert!(headers.iter().any(|(k, v)| k == "Authorization" && v == "Bearer T"));

    let none = spec(HttpAuthType::InheritParent).with_parent_auth(None);
    assert_eq!(none.auth_type, HttpAuthType::NoAuth);

    let own = spec(HttpAuthType::BasicAuth).with_parent_auth(Some(&parent));
    assert_eq!(own.auth_type, HttpAuthType::BasicAuth);
}
```

- [ ] **Step 3: Jalankan, pastikan gagal**

Run: `cargo test --lib inherit`
Expected: gagal kompilasi, `resolve_parent_auth` / `with_parent_auth` tidak ditemukan.

- [ ] **Step 4: Implementasi model dan resolver** sesuai blok Interfaces. Penyimpanan: kolom JSON baru `auth_json TEXT` pada tabel folder dan workspace di penyimpanan koleksi, ditambahkan dengan `ALTER TABLE ... ADD COLUMN` idempoten saat buka. Field rahasia mengikuti jalur yang sama dengan `SavedRequest` (`HttpAuthExtra::secret_fields_mut`, keychain), tidak pernah plaintext di sync.

- [ ] **Step 5: Sambungkan ke semua jalur kirim.** Setiap pembuatan `RequestSpec` (`from_state`, `from_saved`, runner suite di `http_tests.rs`, `http_code_export.rs`) memanggil `.with_parent_auth(resolve_parent_auth(ws, folder_id))` sebelum variabel disubstitusi.

- [ ] **Step 6: UI.** Menu konteks folder dan workspace mendapat "Edit Auth…" yang memakai ulang panel auth request. Di tab Auth request, saat "Inherit from Parent" dipilih tampilkan sumbernya: `Inherits Bearer Token from "<nama folder>"` atau `No auth inherited`.

- [ ] **Step 7: Jalankan tes dan gate**

Run: `cargo test --lib http_ && cargo clippy --all-targets -- -D warnings`
Expected: PASS, tanpa warning.

- [ ] **Step 8: Commit** `fix(http): make "Inherit from Parent" auth resolve folder and workspace auth`

### Task 2: Upload file (body Binary dan bagian file multipart)

**Files:**
- Modify: `src/http_send.rs`, `src/http_client.rs`, `src/http_collection.rs` (`SavedRequest`), `src/http_code_export.rs`
- Test: inline di `src/http_send.rs`

**Interfaces:**
- Produces: pada `RequestSpec` dan `SavedRequest`: `pub body_file: Option<std::path::PathBuf>` dan `pub form_files: Vec<(String, std::path::PathBuf)>` (keduanya `#[serde(default)]`). `build_request` menjadi `async` atau membuka file sebelum membangun body; file dikirim sebagai stream (`reqwest::Body::wrap_stream` / `multipart::Part::stream_with_length`), tidak dibaca utuh ke memori.

- [ ] **Step 1: Tulis tes gagal** (pakai server loopback kecil seperti `serve` di tes `src/http_auth/mod.rs`)

```rust
#[test]
fn binary_body_sends_file_bytes_with_content_length() {
    // file sementara 3 byte [0x00, 0xFF, 0x10]
    // assert: body yang diterima server == 3 byte itu; Content-Type default application/octet-stream
}

#[test]
fn multipart_sends_text_and_file_parts() {
    // form_data [("name","a")], form_files [("doc", <tmp "hello.txt" berisi "hi">)]
    // assert: body mengandung `name="doc"; filename="hello.txt"` dan "hi", serta `name="name"` dan "a"
}

#[test]
fn missing_upload_file_fails_before_sending() {
    // body_file = /nonexistent/x.bin
    // assert: Err yang memuat path; server tidak menerima request apa pun
}
```

- [ ] **Step 2: Jalankan, pastikan gagal.** Run: `cargo test --lib http_send::tests`. Expected: gagal kompilasi (field belum ada).

- [ ] **Step 3: Implementasi pengiriman** sesuai Interfaces. Header `Content-Type` buatan pengguna tidak ditimpa untuk body Binary.

- [ ] **Step 4: UI.** Ganti empty state "Binary upload is not supported yet" dengan pemilih file (nama, ukuran, tombol Clear). Baris multipart mendapat pilihan jenis Text/File. Gate `#[cfg(not(target_os = "ios"))]` untuk dialog file. Code export cURL memakai `--data-binary @path` dan `-F "k=@path"`.

- [ ] **Step 5: Jalankan tes dan gate.** Run: `cargo test --lib http_send:: && cargo clippy --all-targets -- -D warnings`. Expected: PASS.

- [ ] **Step 6: Commit** `feat(http): send binary bodies and multipart file parts`

### Task 3: Sidebar tidak pernah menampilkan tabel karangan

**Files:**
- Modify: `src/window_egui/tree_loader.rs:1965-2000`, `src/window_egui/init.rs:870`
- Test: inline di `src/window_egui/tree_loader.rs`

**Interfaces:**
- Produces: `fn nodes_from_fetch(items: Option<Vec<String>>, folder_type: &NodeType, connection_id: i64) -> Vec<TreeNode>`: `None` atau daftar kosong → `vec![]`.

- [ ] **Step 1: Tulis tes gagal**

```rust
#[test]
fn failed_fetch_yields_no_children() {
    assert!(nodes_from_fetch(None, &NodeType::TablesFolder, 1).is_empty());
    assert!(nodes_from_fetch(None, &NodeType::ViewsFolder, 1).is_empty());
}

#[test]
fn fetched_names_become_nodes_sorted_case_insensitively() {
    let n = nodes_from_fetch(Some(vec!["b".into(), "A".into()]), &NodeType::TablesFolder, 1);
    assert_eq!(n.iter().map(|x| x.name.as_str()).collect::<Vec<_>>(), ["A", "b"]);
}
```

- [ ] **Step 2: Jalankan, pastikan gagal.** Run: `cargo test --lib tree_loader::tests::failed_fetch`. Expected: `nodes_from_fetch` tidak ditemukan.

- [ ] **Step 3: Implementasi.** Hapus cabang `sample_items` ("users", "products", "orders", "categories", "user_summary", "order_details"). Saat fetch gagal: anak kosong, `is_loaded = false` supaya bisa dicoba lagi, dan `toasts.error_once` dengan teks `Could not load tables for "<connection>": <error>`.

- [ ] **Step 4: Perbaiki teks toast crash** di `init.rs:870`: `Settings menu → “Copy Diagnostics”` menjadi `Tools > Copy Diagnostics`.

- [ ] **Step 5: Jalankan.** Run: `cargo test --lib tree_loader:: && cargo test --test ui_english_strings --test ui_glyph_coverage`. Expected: PASS.

- [ ] **Step 6: Commit** `fix(sidebar): show an error instead of invented tables when the schema fetch fails`

### Task 4: Dokumentasi sama dengan kode

**Files:**
- Modify: `README.md:92,439,505`, `docs/DBA_MONITORING.md`, `docs/TABLEPRO_GAP_CHECKLIST.md`

- [ ] **Step 1:** Di README, ubah tiga klaim "rollback script generation" menjadi yang benar hari ini: schema compare menghasilkan `ADD/DROP/ALTER COLUMN` dan `CREATE TABLE` untuk kolom dan primary key. Klaim rollback kembali saat Gelombang 3 butir 3 selesai.
- [ ] **Step 2:** Di `docs/DBA_MONITORING.md`, cocokkan klaim per engine dengan `src/dba_monitor.rs`: daftar proses SQL Server ada (`:242`); klaim `performance_schema.data_locks` MySQL dan `sys.dm_tran_locks` dipertahankan hanya bila query-nya ada di file itu (`grep -n 'data_locks\|dm_tran_locks' src/dba_monitor.rs`), selain itu dipindah ke bagian "Not yet covered".
- [ ] **Step 3:** Di checklist TablePro, centang D4 (statement navigation dan run-and-advance sudah ada di `src/keymap.rs`).
- [ ] **Step 4: Commit** `docs: align README and DBA monitoring claims with the code`

## 6. Langkah berikutnya

Setelah Gelombang 0, tulis plan Gelombang 1 lebih dulu. Butir 3.1.2 (session restore) dan 3.1.3 (nol `block_on`) paling mendesak karena langsung terasa pengguna; butir 3.1.11 (design system) berjalan bertahap di sela pekerjaan lain.

## 7. Status pelaksanaan (2026-12-19)

Gelombang 2 sampai 7 selesai: 43 sub-plan masuk `main`, lalu satu gate akhir
(cargo check, clippy `-D warnings` dengan dan tanpa `collab`, `cargo fmt --check`,
`cargo test`) dan satu review akhir per area dengan satu putaran perbaikan
(2 Critical, 32 Important).

Ditunda atas keputusan pemilik project, belum dikerjakan:

| Sub-plan | Isi |
|---|---|
| 3I | Plugin Elasticsearch |
| 4I | Bitbucket (PR, komentar, CI) |
| 7E | Panel Docker Compose (log viewer sudah punya `log_viewer_ui::open_stream` untuk dipakai) |
| 7J | Perekaman traffic |
| 7K | Plugin queue browser |

Belum diverifikasi: pemeriksaan visual UI fitur baru (tidak ada screenshot yang
dijalankan) dan uji manual terhadap server sungguhan (Redis, SQL Server, SSH/SFTP,
GitHub/GitLab, OAuth). Sisa catatan review yang tidak diperbaiki: jam rekan tim yang
jauh di depan masih bisa memenangkan pull berikutnya (sync suite), dan nilai secret
environment Production tidak dibaca saat mengecek origin probe aktif.
