# ADR 0074: Workspace multi-crate (tabular-base, tabular-core, tabular)

Tanggal: 2026-12-27 · Status: Diterima

## Konteks

Tabular tumbuh menjadi satu crate sekitar 520 ribu baris. Satu crate adalah satu unit
kompilasi bagi rustc: mengubah satu file headless (driver, `agent/`, `data_transfer/`,
runner test) membuat seluruh crate dikompilasi ulang secara incremental, termasuk ratusan
ribu baris GUI egui yang tidak berubah. Agent MCP (`tabular mcp`), CLI (`tabular query`,
`tabular test`, `tabular audit`, ...) dan tes headless juga tidak bisa dibangun tanpa
eframe/egui/wgpu/winit, padahal tidak satu pun memakai jendela.

Batas "headless" sudah ada sebagai konvensi (`AGENTS.md`: kode headless menerima data
biasa, tidak pernah `&mut Tabular`; `agent/` tidak boleh bergantung pada `window_egui`),
tetapi hanya dijaga review dan beberapa tes pemindai sumber, bukan oleh compiler.

## Keputusan

1. **Tiga crate dalam satu workspace.** Root `Cargo.toml` punya `[workspace]` dengan
   anggota `crates/tabular-base` dan `crates/tabular-core`; paket root `tabular` tetap di
   akar repo.
   - `tabular-base`: modul daun yang tidak memakai modul Tabular lain (`runtime`,
     `dev_tools`, `log_view`, `terminal`, `file_viewer`, `http_test_jsonpath`, `http_vars`,
     `managed_policy`, `os_notify`, `persist_notice`, `table_group`, `url_opener`,
     `platform_ios_dialogs`). Fitur: `pdf` (hayro), `test-support`.
   - `tabular-core`: sekitar 150 modul headless (`agent/`, `connection/`, `driver_*`,
     `cache_store`, `secrets`, `data_transfer/`, `schema_compare/`, `migrations/`, bagian
     headless `http_*`, `git/`, `security_audit/`, model diagram, `pdf_writer`, dll.).
     Bergantung pada base dan me-re-export-nya (`pub use tabular_base::*;`). Fitur:
     `query_ast`, `sqlparser`, `pdf`, `linux-keyring`, `test-support`.
   - `tabular` (root): GUI eframe/egui, binary, dan bundel aplikasi. `sync/` serta fitur
     `collab` dan `tree_sitter_sequel` tetap di sini; dalam perintah multi-paket ditulis
     `--features tabular/collab`.
2. **Re-export menjaga path.** `src/lib.rs` melakukan `pub use tabular_core::*;`, sehingga
   `crate::X` di GUI dan `tabular::X` di tes integrasi tidak berubah. Modul GUI yang
   namanya dipertahankan me-re-export modul core bila sebagian besar pemanggilnya GUI
   (`sidebar_database` → `connections_db`, `cache_data` → `cache_store`, `dba_monitor` →
   `dba_queries`, `diagram_view` → `diagram_arrange`).
3. **Lem GUI keluar dari modul headless.** Kode egui yang dulu ada di modul headless pindah
   ke `src/gui_glue/` (connection, drivers, ai, icons, fonts) atau ke modul sisi GUI
   (`src/query_diagram_view.rs`, `src/query_profiler_view/`,
   `src/window_egui/connection_selector.rs`; `QueryTab` di `src/ui_models.rs`). Bagian
   headless diekstrak menjadi modul core sendiri (`cache_store`, `dba_queries`,
   `connections_db`, `diagram_arrange`, `json_tree_state`, `http_upload`,
   `http_auth/oauth_job`, `vault_crypto`). `DatabaseType::icon` menjadi trait
   `gui_glue::icons::DatabaseTypeIcon`, karena crate GUI tidak boleh menambah `impl`
   inheren ke tipe core.
4. **Core tidak pernah bergantung pada egui/eframe/wgpu/winit.** Tipe geometri dan warna
   diambil dari `emath`/`ecolor`/`epaint` 0.36, crate yang sama yang di-re-export egui,
   jadi tidak ada konversi di perbatasan. `epaint` dipakai tanpa fitur default (data
   gambar/tekstur, tanpa runtime GUI).
5. **`pdf_writer` di core, bukan base.** Writer itu sendiri tidak memakai modul lain, tetapi
   `security_audit/pdf.rs` menambah method inheren ke `pdf_writer::Layout`; `impl` inheren
   harus berada di crate yang sama dengan tipenya.
6. **Fitur `test-support`.** Helper tes yang dipakai tes GUI dari core/base ada di balik
   `#[cfg(any(test, feature = "test-support"))]`; root punya dev-dependency ke
   `tabular-core` dengan `features = ["test-support"]`, jadi helper itu tidak masuk build
   rilis.
7. **Satu sumber versi.** Versi dan edisi di `[workspace.package]` (dibaca
   `scripts/cargo-version.sh`), versi dependensi di `[workspace.dependencies]`; anggota
   memakai `x = { workspace = true }`. CI dan Makefile memakai `--workspace`. Tes pemindai
   sumber memindai `src/` dan setiap `crates/*/src/` lewat `tests/common/mod.rs`; baseline
   memakai path relatif repo.

## Alternatif yang ditolak

- **Pemecahan lebih halus (crate per domain: driver, agent, http, audit, git, ...)**:
  ditunda. Banyak modul core saling memakai (`agent::context`, `connection`, `models`,
  `secrets`), sehingga pemecahan per domain butuh memutus siklus dulu. Tiga crate sudah
  memisahkan GUI dari headless, yang menjadi penyebab utama rebuild lambat; pemecahan
  core bisa dilakukan belakangan di atas batas ini.
- **Memindahkan GUI keluar (headless tetap di root, GUI di `crates/tabular-gui`)**: ditolak.
  Paket root adalah yang dibundel dan dipaketkan (`.app`, DMG, deb, AUR, iOS `staticlib`,
  Xcode, skrip versi), dan `tests/` serta `cargo run` mengarah ke sana. Memindahkan GUI
  berarti mengubah semua jalur pemaketan; memindahkan headless hanya mengubah path sumber.

## Konsekuensi

- Kode baru yang dipanggil agent, CLI, atau tes tanpa jendela ditaruh di
  `crates/tabular-core/src/` (atau base bila tidak memakai modul Tabular lain) dan tidak
  mengimpor egui/eframe; UI di `src/` root. Compiler sekarang menjaga batas ini.
- Item core/base yang dipakai GUI harus `pub`; `pub(crate)` kini berarti "hanya crate ini".
- GUI tidak bisa menambah `impl` inheren ke tipe core; pakai trait ekstensi.
- Path `include_str!` relatif terhadap file sumber: file core memakai
  `../../../docs/...` (tambah `../` per subfolder).
- `cargo test -p tabular-core` menjalankan tes headless tanpa mengompilasi GUI.
- Path di dokumentasi berubah (`src/agent/` → `crates/tabular-core/src/agent/`, dst.); path
  Rust (`crate::agent::...`, `tabular::agent::...`) tetap.

## Build times

Diukur di Mac Apple Silicon yang sama (debug, `target/` worktree sendiri), sebelum split
(satu crate, commit 997cb8c3) dan sesudahnya. "Edit" = menambah satu fungsi kosong; angka
incremental adalah nilai tipikal dari dua kali pengulangan.

| Langkah | Sebelum | Sesudah |
|---|---|---|
| `cargo check --all-targets`, dingin | 278 s | 236 s (`--workspace`) |
| check setelah edit file UI (`src/window_egui/`) | 14 s | 5,8 s |
| check setelah edit file headless, seluruh workspace | 13 s | 11 s |
| check setelah edit file headless, `-p tabular-core` | – | 5,5 s |
| `cargo test --lib --no-run`, dingin | 413 s | 240 s (`--workspace`) |
| build tes setelah edit file UI | 26 s | 7,4 s |
| build tes setelah edit file headless, seluruh workspace | 27 s | 22–25 s |
| build tes setelah edit file headless, `-p tabular-core` | – | 8,7 s |

Edit di core tetap memicu kompilasi ulang crate `tabular` (metadata core berubah), jadi
untuk kerja headless jalankan `cargo test -p tabular-core` dan biarkan `--workspace` untuk
sebelum commit. Pengukuran dingin peka beban mesin: dua percobaan saat mesin sibuk
(load average > 30, pemindaian XProtect) memakan lebih dari 3 jam; angka di atas dari
mesin tenang.
