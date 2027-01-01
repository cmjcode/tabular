# Rencana Peningkatan Tabular untuk iPad

Dokumen kerja untuk agent/programmer yang mengerjakan perbaikan iPad. Ditulis 2027-01-01 dari
audit baca-kode pada `main` (v2.1.5). Tidak ada yang diuji di perangkat: mesin audit tidak punya
Xcode. Setiap temuan diberi tanda:

- **[V]** terverifikasi dengan membaca kode (ada `path:baris`).
- **[D]** dugaan dari kode, belum dijalankan. Wajib dibuktikan di perangkat sebelum diperbaiki.

Nomor baris bisa bergeser; cari ulang dengan simbol yang disebut sebelum mengedit.

## Status (2027-01-01)

Kode semua tugas di bawah sudah ada di branch `build/ipad-release-script`, **kecuali yang disebut
di sini**. Semuanya baru diperiksa dengan kompilasi, clippy target iOS, dan tes di desktop; belum
ada yang dijalankan di iPad.

| Tugas | Status |
|---|---|
| IN-1 … IN-7, TC-1 … TC-5, LY-1, FS-1 … FS-3, LC-1, LC-2, PX-1, BR-3, BR-4 | kode selesai, uji perangkat belum |
| F0-1 … F0-6 | **belum**: butuh iPad fisik. Dugaan [D] diperbaiki tanpa pembuktian lebih dulu |
| LY-2 | hanya label: eframe menanam jendela tambahan di dalam aplikasi pada iOS |
| PF-1 | selesai, kecuali polling 50 ms saat menyambung yang dibiarkan karena hanya aktif sebentar |
| PX-2 | selesai: `crates/tabular-core/src/ssh_native.rs` (ADR 0075 diterima); teruji terhadap OpenSSH di desktop, uji perangkat belum |
| BR-1 | skrip ada, belum pernah dijalankan dengan Xcode sungguhan |
| BR-2 | `Tabular.xcodeproj` dipilih; `ios/Xcode` dan `build_runner_ipad.sh` (identitas `id.tabular.database.ios`) sudah dihapus atas persetujuan pemilik repo |
| BR-5 | workflow ditulis di branch lokal `ci/ipad-build`; push butuh kredensial dengan scope `workflow` |

### iPhone (ditambahkan sesudah rencana ini)

`TARGETED_DEVICE_FAMILY` kini `"1,2"`. Aturan tata letaknya di `src/window_egui/device_profile.rs`
(`phone`, `single_pane`, `bottom_bar`, `wide_body`, `scroll_row`) dan `style::WindowFit::show_fit`.
Diperiksa dengan simulator layar di desktop, belum di iPhone fisik:

```bash
TABULAR_SIM_DEVICE=393x852 TABULAR_DATA_DIR=/tmp/sim \
TABULAR_DEV_COMMANDS="Query: New Tab;Dev: Wait;Dev: Screenshot /tmp/a.png;Dev: Quit" cargo run
```

Setelah versi dengan iPhone terbit di App Store, Apple tidak mengizinkan dukungan iPhone dicabut
dari aplikasi yang sama. App Store Connect juga meminta tangkapan layar iPhone sebelum review.

## 0. Aturan kerja

Ikuti `AGENTS.md`. Yang paling sering dilanggar di pekerjaan ini:

1. Komentar kode Bahasa Indonesia, string UI Bahasa Inggris, ikon dari `egui_icons::icons::ICON_*`.
2. Ukuran dan jarak dari `style::tokens` dan `DeviceProfile`, bukan angka literal.
3. Tidak ada I/O, jaringan, atau pemanggilan UIKit yang memblokir di jalur render.
4. Perubahan di `patches/winit/` wajib dicatat di `patches/winit/TABULAR_PATCHES.md` (butir baru,
   file yang disentuh, alasan), karena patch itu harus dibawa ulang saat winit naik versi.
5. Kode iOS diberi `#[cfg(target_os = "ios")]`; jangan mengubah perilaku desktop kecuali tugasnya
   memang menyebut "semua mode sentuh".
6. Gerbang tiap PR:
   ```bash
   cargo fmt --all --check
   cargo clippy --workspace --all-targets -- -D warnings
   cargo clippy -p tabular --target aarch64-apple-ios -- -D warnings   # sama dengan CI (rust.yml:85)
   cargo test --workspace
   ./build_ipad.sh build                                               # kompilasi iPad tanpa signing
   ```
7. Satu tugas = satu PR kecil. Tiap PR menyebut ID tugas (mis. `IN-1`) dan melampirkan bukti uji
   perangkat (video pendek atau tangkapan layar) untuk tugas yang menyentuh input atau layout.
8. Fitur yang terlihat pengguna: tambah entri `docs/WHATS_NEW.md` dan perbarui bagian iPad di
   `docs/PLATFORM_INTEGRATION.md` (baris 272-286).

## 1. Keadaan sekarang

### Yang sudah ada [V]

- Profil sentuh: `src/window_egui/device_profile.rs:62-115`. Mode Auto selalu memilih
  `touch_tablet` di iOS dan mengisi style global (`style.rs:404-450`).
- Safe area: egui-winit mengisi inset; layout memakai `ctx.content_rect()`.
- Tekan lama (0,8 d) = klik kanan, jadi 80 pemanggilan `context_menu(` tetap bisa dibuka.
- Pinch zoom di diagram skema, diagram query, dan File Viewer.
- Patch winit: proxy `UITextInput` penuh (autocorrect, dikte, CJK).
- Tombol Run/Stop mengambang 44×40 di editor (`render_dialogs.rs:1042`).
- Dialog berkas iOS: `crates/tabular-base/src/platform_ios_dialogs.rs`, diekspor sebagai
  `crate::rfd` (`src/lib.rs:83`). Buka berkas dan pilih folder lewat document picker.
- Keychain aktif; data di `Documents/.tabular` (`crates/tabular-core/src/config.rs:1645-1651`).
- Fitur yang memang dimatikan di iOS dengan pesan jelas: terminal, SFTP, mock server, MCP,
  self update, plugin dari disk, `tunnel_command`, `password_command`, OAuth lewat browser.

### Dua jalur build iOS [V]

| | `Tabular.xcodeproj` (root) | `ios/Xcode/TabulariOS` |
|---|---|---|
| Rust | `--bin tabular` lewat `apple/scripts/build_cargo.sh` | staticlib + XCFramework, `main.m` memanggil `tabular_run()` |
| Bundle ID | `id.tabular.database` | `id.tabular.database.ios` |
| Team | `YD4J5Z6A4G` | `8WP2HU7M3Z` |
| Perangkat | iPad saja | iPhone + iPad |
| Info.plist | `apple/ios/Info.plist` (URL scheme, berbagi berkas, Handoff) | dibuat otomatis, tanpa kunci itu |

`build_ipad.sh` memakai project root secara default. Lihat tugas BR-2.

## 2. Fase 0: buktikan dulu di perangkat

Tiga dugaan di bawah menentukan apakah editor dan grid bisa dipakai sama sekali. Kerjakan sebelum
tugas lain, di iPad fisik (bukan hanya Simulator), dengan dan tanpa keyboard fisik.

| ID | Yang diuji | Cara | Bila gagal, kerjakan |
|---|---|---|---|
| F0-1 | Tombol Return dan Tab di keyboard layar | Ketik di editor SQL, tekan Return; di dialog koneksi tekan Return | IN-1 |
| F0-2 | Geser satu jari di grid hasil | Jalankan `SELECT` 500 baris, geser vertikal dan horizontal | TC-2 |
| F0-3 | Keyboard layar menutupi konten | Fokus ke kolom di bawah layar (chat AI, find bar, dialog koneksi) | IN-4 |
| F0-4 | Pintasan keyboard fisik | Cmd+Enter, Cmd+S, Cmd+F, panah, Esc, Cmd+C/V ke aplikasi lain | IN-2, IN-3 |
| F0-5 | Jendela tambahan | View > Open Result in New Window; Move Tab to New Window | LY-4 |
| F0-6 | Masuk latar belakang | Edit query, langsung tekan Home, matikan app dari App Switcher, buka lagi | LC-1 |

Keluaran: tabel hasil di `docs/app-review-qa.md` (bagian iPad, baris 123-126 sudah ada) berisi
lulus/gagal per butir dan versi iPadOS. Hapus dari rencana ini tugas yang dugaan dasarnya salah.

## 3. Fase 1: input (prioritas tertinggi)

### IN-1 Return dan Tab dari keyboard layar [D]

- **Masalah:** `handle_insert_text` mengirim tiap karakter sebagai `Key::Character`, termasuk
  `\n` dan `\t` (`patches/winit/src/platform_impl/ios/view.rs:959-995`). egui-winit membuang
  karakter kontrol dari teks dan `egui::Key::from_name` tidak mengenal `"\n"`, jadi kemungkinan
  tidak ada event Enter/Tab yang sampai.
- **Teknis:** di `handle_insert_text`, petakan `'\n'` dan `'\r'` ke
  `Key::Named(NamedKey::Enter)` dengan `physical_key: PhysicalKey::Code(KeyCode::Enter)`, dan
  `'\t'` ke `NamedKey::Tab`/`KeyCode::Tab`, keduanya dengan `text: None`. Karakter lain tetap
  seperti sekarang. Backspace sudah benar (`view.rs:1081`).
- **Terima:** Return menambah baris di editor, menjalankan tombol default di dialog, memilih butir
  autocomplete; Tab memilih butir autocomplete dan mengindentasi.
- **Uji:** `src/editor/render_tests.rs` sudah mensimulasikan tombol; tambah kasus Enter/Tab bila
  belum ada. Bagian winit hanya bisa diuji di perangkat.

### IN-2 Keyboard fisik: pintasan, panah, Esc [V tidak ada]

- **Masalah:** backend iOS winit tidak punya `pressesBegan`, `UIKeyCommand`, atau
  `ModifiersChanged`. Cmd/Ctrl/Alt, panah, Esc, F-key tidak pernah sampai ke egui, sehingga semua
  pintasan di `keymap` mati dan Vim tidak bisa keluar dari insert mode.
- **Teknis:**
  1. Di `WinitView` (`view.rs`), override `pressesBegan:withEvent:`, `pressesEnded:withEvent:`,
     `pressesCancelled:withEvent:`. Aktifkan fitur `UIPress`, `UIKey`, `UIPressesEvent` di
     `objc2-ui-kit` pada `patches/winit/Cargo.toml`.
  2. Untuk tiap `UIPress` yang punya `key`: baca `keyCode` (HID usage) → `PhysicalKey`,
     `modifierFlags` → kirim `WindowEvent::ModifiersChanged` bila berubah,
     `charactersIgnoringModifiers` → `Key::Character`, tombol khusus → `Key::Named`.
  3. Aturan agar teks tidak dobel: tombol ditangani di `presses*` **hanya** bila (a) Cmd atau Ctrl
     ditekan, atau (b) tombolnya bukan penghasil teks (panah, Esc, Home/End, PageUp/Down, Delete
     maju, F1-F12). Selain itu teruskan ke `super`, supaya UIKit tetap mengirim `insertText:`
     (autocorrect dan IME tetap jalan). Enter dan Tab mengikuti IN-1.
  4. Kirim `ModifiersChanged` kosong saat app kehilangan fokus, agar modifier tidak "nyangkut".
  5. Tabel HID → `KeyCode` dibuat sebagai fungsi murni dengan unit test (`#[cfg(test)]` di patch).
- **Terima:** Cmd+Enter menjalankan query, Cmd+S menyimpan, Cmd+F membuka find, Cmd+K palette,
  panah + Shift menyeleksi teks, Esc menutup popup, Vim `Esc`/`:` jalan. Mengetik biasa tidak dobel.
- **Lanjutan (opsional, PR terpisah):** `buildMenuWithBuilder:` / `UIKeyCommand` supaya overlay
  "tahan Cmd" iPadOS menampilkan pintasan dari `app_menu.rs`.

### IN-3 Clipboard sistem [V tidak ada]

- **Masalah:** `arboard` dikecualikan di iOS; egui-winit jatuh ke string di dalam proses. Salin di
  Tabular tidak sampai ke app lain, dan tempel dari app lain tidak masuk. Tidak ada `UIPasteboard`
  di repo.
- **Teknis:** modul baru `src/platform_ios_clipboard.rs` (UIKit, main thread):
  1. `fn set_text(&str)` dan `fn get_text() -> Option<String>` lewat
     `UIPasteboard::generalPasteboard()`.
  2. Salin: di akhir `App::ui`, baca `ctx.output(|o| ...)` untuk `OutputCommand::CopyText` dan
     teruskan ke `set_text`. Periksa nama API persisnya di sumber egui 0.36 sebelum menulis.
  3. Tempel: implementasikan `eframe::App::raw_input_hook` (belum dipakai di `app_impl.rs`). Bila
     frame memuat Cmd+V (setelah IN-2) atau perintah menu Paste, buang event tombolnya dan sisipkan
     `egui::Event::Paste(get_text())`. `get_text` hanya dipanggil saat pengguna menempel, karena
     iPadOS menampilkan banner izin tiap pembacaan.
  4. Tambah Cut / Copy / Paste / Select All ke menu konteks editor
     (`src/editor/context_menu.rs`, sekarang tidak ada), supaya bisa dipakai tanpa keyboard fisik.
  5. Sambungkan juga register Vim `"+` (`src/editor/vim_input.rs:235`, sekarang `None` di iOS).
- **Terima:** salin sel grid → tempel di Notes; salin dari Safari → tempel di editor dan di kolom
  kata sandi dialog koneksi.

### IN-4 Keyboard layar menutupi konten [D]

- **Masalah:** tidak ada penanganan notifikasi frame keyboard; view hanya melaporkan kotak caret
  (`view.rs:998`). `docs/PLATFORM_INTEGRATION.md:282` menyatakan sebaliknya.
- **Teknis:**
  1. Di `src/platform_ios.rs`, daftarkan observer `UIKeyboardWillChangeFrameNotification` dan
     `UIKeyboardWillHideNotification`. Hitung tinggi tumpang tindih frame keyboard dengan jendela
     (dalam point). Keyboard mengambang/terbelah dianggap 0 (frame tidak menempel tepi bawah).
  2. Simpan di `AtomicU32` (bit `f32`), lalu `ctx.request_repaint()`.
  3. Di awal `App::ui`, sebelum panel lain: bila tinggi > 0, pasang
     `egui::TopBottomPanel::bottom("ios_keyboard_inset").exact_height(h)` dengan frame kosong.
     Semua panel dan `CentralPanel` otomatis menyusut.
  4. `egui::Window`/dialog: batasi `max_height` ke `content_rect` sisa dan pastikan isi bisa
     digulir. Widget berfokus digulirkan ke tampilan dengan `response.scroll_to_me(None)` saat
     tinggi inset berubah.
- **Terima:** kolom input paling bawah (chat AI, find/replace, baris terakhir editor, dialog
  koneksi) tetap terlihat saat keyboard muncul, di potret dan lanskap, termasuk di Split View.

### IN-5 Autocorrect mengubah SQL [D]

- **Masalah:** blok `UITextInputTraits` kosong (`view.rs:474`), jadi iPadOS memakai default:
  kapital otomatis, tanda kutip pintar (`'` → `’`), tanda hubung pintar (`--` → `—`), koreksi ejaan.
- **Teknis:** implementasikan getter di patch: `autocorrectionType = No`,
  `autocapitalizationType = None`, `spellCheckingType = No`, `smartQuotesType = No`,
  `smartDashesType = No`, `smartInsertDeleteType = No`. Berlaku untuk semua kolom (nama koneksi
  tidak butuh autocorrect di klien SQL). Tahap 2: API `Window::set_ime_purpose` → `secureTextEntry`
  dan `keyboardType` untuk kolom kata sandi/URL.
- **Terima:** mengetik `select * from t where a = 'x' -- c` menghasilkan persis teks itu.

### IN-6 Baris tombol bantu di atas keyboard [V tidak ada]

- **Masalah:** Tab, Esc, panah, dan simbol SQL butuh pindah layout keyboard berulang kali.
- **Teknis:** murni egui, bergantung pada IN-4. File baru `src/editor/touch_keys.rs`. Bila editor
  SQL berfokus dan inset keyboard > 0, gambar satu baris tepat di atas inset (tinggi
  `DeviceProfile::min_touch_size.y`, bisa digulir horizontal):
  `Tab  Esc  ←  ↑  ↓  →  (  )  '  "  ;  *  ,  .  =  _  Undo  Redo  Run`.
  Tiap tombol mengantre event (`egui::Event::Text` / `Event::Key`) ke `Vec` di `Tabular`, yang
  disisipkan pada `raw_input_hook` frame berikutnya, sehingga jalurnya sama dengan keyboard asli
  (autocomplete, multi-cursor, Vim ikut jalan). Tombol tidak boleh mengambil fokus dari editor.
  Preferensi baru "Show key row above keyboard" (default aktif di mode sentuh).
- **Terima:** seluruh query bisa diketik dan dijalankan tanpa berganti layout keyboard; fokus dan
  posisi caret tidak berubah saat tombol ditekan. Tambah kasus di `render_tests.rs`.

### IN-7 Trackpad dan mouse [V tidak ada]

- **Masalah:** backend iOS tidak mengirim `CursorMoved` tanpa sentuhan maupun `MouseWheel`. Hover
  (735 `on_hover_text`) dan gulir dua jari tidak ada. `apple/ios/Info.plist` tidak punya
  `UIApplicationSupportsIndirectInputEvents` (project TabulariOS punya).
- **Teknis:**
  1. Tambah `UIApplicationSupportsIndirectInputEvents = true` di `apple/ios/Info.plist`.
  2. Patch winit: `UIHoverGestureRecognizer` → `CursorMoved`/`CursorLeft`;
     `UIPanGestureRecognizer` kedua dengan `allowedScrollTypesMask = .all` dan
     `allowedTouchTypes = []` → `MouseWheel { delta: PixelDelta }`;
     klik sekunder (`UITouch` dengan `buttonMask` sekunder) → `MouseInput { button: Right }`.
  3. Catat sebagai butir baru di `TABULAR_PATCHES.md`.
- **Terima:** dengan Magic Keyboard: tooltip muncul saat hover, gulir dua jari di grid/editor,
  klik kanan membuka menu konteks, menu bar auto-hide bisa dipicu.

## 4. Fase 2: sentuhan dan layout

### TC-1 Menu bar tidak terjangkau [V]

- **Masalah:** `auto_hide_menu_bar` default `true` (`config.rs:845`). Menu hanya muncul saat
  pointer hover di `y ≤ 6` atau Alt/F10 (`app_menu.rs:889-910`); jari yang diangkat mengirim
  `PointerGone` dan menyembunyikannya lagi. Overlay digambar di `(0,0)`, mengabaikan safe area
  (`app_menu.rs:915`). Padahal aturan repo: semua fitur dicapai lewat menu bar.
- **Teknis:**
  1. Nilai efektif: `auto_hide = prefs.auto_hide_menu_bar && !device_profile.is_touch`. Sembunyikan
     sakelar preferensinya di mode sentuh.
  2. Posisi overlay memakai `ctx.content_rect().min`, bukan `(0,0)`.
  3. Lebar < 700 pt: ganti deretan menu dengan satu tombol `ICON_MENU` di bilah tab yang membuka
     menu bertingkat yang sama (isi menu tetap satu sumber di `app_menu.rs`).
- **Terima:** setiap entri menu bisa dibuka dengan jari di potret, lanskap, dan Split View 1/3.

### TC-2 Geser di grid menyeleksi, bukan menggulir [D]

- **Masalah:** sel memakai `Sense::click_and_drag` (`src/data_table/render_data.rs:1131`) dan drag
  memulai seleksi (`:1215`), sehingga `ScrollArea` tidak menerima geseran.
- **Teknis:** di mode sentuh sel memakai `Sense::click()`. Seleksi rentang pindah ke "Select
  mode": tombol sakelar di toolbar grid; saat aktif, ketuk menambah/mengurangi baris atau sel dan
  drag memperluas rentang (menggantikan Cmd/Shift di `selection.rs:22-41, 66-74`). Ketuk dua kali
  tetap mengedit sel; tekan lama tetap menu konteks. Logika seleksi baru ditulis sebagai fungsi
  murni di `selection.rs` dengan unit test.
- **Terima:** geser satu jari menggulir dua arah dengan inersia; Select mode bisa memilih 3 baris
  tak berurutan lalu menyalinnya.

### TC-3 Target sentuh di bawah 44 pt [V]

Ukuran sekarang di mode sentuh:

| Elemen | Sekarang | Target | Lokasi |
|---|---|---|---|
| `interact_size` global | 36×32 | 44×40 | `device_profile.rs:68` |
| Tombol tutup tab | 22×24 | area ketuk 36×36 (ikon tetap 16) | `app_impl.rs` ~3270-3298 |
| Tombol paginasi | tinggi 20 | 36 | `pagination.rs:338` |
| Sort / pin kolom | lebar 34 / 28 | 40 | `render_data.rs:427-428` |
| Baris autocomplete | 32 | 40 | `editor_autocomplete_new.rs:1586` |
| Header split pane | 24 | 36 | `split_view.rs:270` |
| Tombol toolbar diagram | 26 | 40 | `diagram_view.rs:5110` |
| Status bar | 24 | 28, tombol di dalamnya area ketuk 36 | `status_bar.rs:29` |
| Baris pohon sidebar | tinggi label (teks 13) | `sidebar_item_height` (36) | `sidebar_tree.rs` |

- **Teknis:** tambah helper `style::touch_hit(ui, rect) -> Rect` yang memperluas area interaksi
  tanpa memperbesar gambar, dan pakai di elemen kecil. `DeviceProfile::sidebar_item_height` sudah
  didefinisikan tapi tidak pernah dibaca; pakai di baris pohon. Baris grid tetap 36 (kepadatan data
  lebih penting), tapi area ketuknya tidak boleh tumpang tindih.
- **Terima:** `tests/ui_design_system.rs` diperluas: di file yang disentuh tidak ada ukuran
  interaktif literal di bawah 36 tanpa lewat helper.

### TC-4 Pegangan resize terlalu tipis [V]

- **Masalah:** pemisah editor/hasil 6 pt (`render_dialogs.rs:1544`), pembagi split 6 pt
  (`split_view.rs:269`), pegangan kolom 8 pt (`render_data.rs:702-705`), tepi panel egui radius 3 pt
  (tidak ada override `resize_grab_radius` di repo).
- **Teknis:** di tempat `DeviceProfile` mengisi style (`style.rs:404-450`), set
  `style.interaction.resize_grab_radius_side = 14.0` dan `..._corner = 18.0` untuk mode sentuh.
  Tiga pemisah buatan sendiri: gambar tetap 6 pt, area `interact` 28 pt di mode sentuh.
- **Terima:** tiap pemisah bisa digeser dengan jari pada percobaan pertama.

### TC-5 Aksi yang hanya ada lewat hover atau modifier [V]

| Aksi | Sekarang | Perbaikan |
|---|---|---|
| Ikon pin tab | digambar hanya saat hover (`app_impl.rs` ~3450) | selalu tampil pada tab aktif di mode sentuh |
| Lompat foreign key | Cmd+klik (`render_data.rs:1142`) | ikon panah kecil di sel FK pada baris terpilih |
| Seleksi marquee diagram | Shift+drag (`diagram_view.rs:1078-1083`) | sakelar "Select" di toolbar diagram |
| Tautan manual diagram | Ctrl+klik (`diagram_view.rs:3796`) | tombol "Link" di toolbar, lalu ketuk dua kolom |
| Caret tambahan | Alt+klik (`editor.rs:2692`) | biarkan; cukup keyboard fisik (IN-2) |
| Drag koneksi di sidebar | `Sense::drag` (`sidebar_tree.rs:2528`) | di mode sentuh drag baru mulai setelah tekan lama |

Tooltip penting (735 `on_hover_text`) tidak diubah massal. Cukup pastikan tombol ikon-saja di
toolbar utama punya label di menu konteks tekan-lama.

### LY-1 Jendela sempit (Split View, Slide Over, Stage Manager) [V]

- **Masalah:** pada 320 pt rel aktivitas 56 pt tetap ada dan dialog koneksi terkunci 460 pt
  (`sidebar_database.rs:84,168-170`). Grup kanan bilah tab memesan ≥ 340 pt di mode sentuh
  (`app_impl.rs:3085`). `DeviceProfile::is_compact_screen` tidak pernah dibaca.
- **Teknis:**
  1. Semua `egui::Window` berlebar tetap: `min(lebar, content_rect.width() - 2 * SPACE_*)`.
     Buat helper `style::fit_window_width(ctx, desired)` dan pakai di dialog koneksi dulu, lalu
     sapu dialog lain dengan `grep -n "fixed_size\|default_width\|min_width" src/window_egui`.
  2. `is_compact_screen` (< 960 pt): grup kanan bilah tab dilipat ke satu tombol overflow; sidebar
     jadi overlay yang menutup setelah memilih butir (sudah auto-hide < 700 pt di
     `platform_ui.rs:65, 360-379`, satukan ambangnya).
  3. < 500 pt: rel aktivitas pindah ke bilah bawah setinggi 48 pt.
- **Terima:** tidak ada konten terpotong atau gulir horizontal halaman pada lebar 320, 507, 678,
  dan 1024 pt. Uji dengan Stage Manager yang diubah ukurannya terus-menerus.

### LY-2 Jendela tambahan [V + D]

- **Masalah:** `show_viewport_immediate` dipakai tanpa gerbang iOS (`result_windows.rs:182`,
  `tab_windows.rs:91`). eframe kemungkinan menanamnya sebagai jendela dalam app, tapi teks menunya
  tetap "New Window".
- **Teknis:** setelah F0-5: bila tertanam dan berfungsi, ganti label di iOS jadi "Open Result in
  Floating Panel" / sembunyikan "Move Tab to New Window" dan arahkan ke split view. Bila rusak,
  gerbang keduanya dengan `cfg(not(target_os = "ios"))`. Multi-scene iPadOS asli di luar cakupan.

## 5. Fase 3: berkas dan sandbox

### FS-1 Simpan/ekspor tanpa pilihan lokasi [V]

- **Masalah:** `save_file` tidak menampilkan picker; ia mengembalikan path unik di `Documents/`
  (`platform_ios_dialogs.rs:306`). Tidak ada share sheet (`UIActivityViewController`), export
  picker (`initForExporting`), atau bookmark. Enam ekspor masih dimatikan di iOS padahal
  `save_file` sudah bisa: laporan uji (`integration_test_ui.rs:6041`), API docs
  (`api_docs_ui.rs:207`), Security Audit (`security_audit_ui.rs:2030`), sumber skema
  (`schema_actions.rs:1076`), skrip Schema Compare (`schema_compare_ui.rs:886`), body respons HTTP
  (`src/http_client.rs:3937`). Picker data set uji dan OpenAPI juga dikompilasi keluar
  (`integration_test_ui.rs:5700,5735`).
- **Teknis:**
  1. Tambah `platform_ios_dialogs::share_file(path: &Path)`: `UIActivityViewController` dengan
     `popoverPresentationController.sourceView/sourceRect` terisi (wajib di iPad, tanpa itu crash).
     Dipanggil dari main thread, tidak memblokir.
  2. Toast sukses ekspor di iOS mendapat aksi "Share…" yang memanggilnya. Buat satu helper
     `Tabular::notify_saved(path)` supaya semua jalur ekspor seragam.
  3. Hapus gerbang `cfg` pada enam ekspor dan dua picker di atas; uji satu per satu.
  4. Perbaiki komentar basi di `crates/tabular-core/src/sample_data.rs:3`.
- **Terima:** tiap ekspor menghasilkan berkas yang terlihat di app Files (On My iPad > Tabular) dan
  bisa dibagikan ke Mail/AirDrop.

### FS-2 Akses folder hilang setelah app ditutup [D]

- **Masalah:** folder yang dipilih memakai akses security-scoped yang tidak pernah dilepas dan
  tidak disimpan sebagai bookmark (`platform_ios_dialogs.rs:73,178`).
- **Teknis:** simpan `bookmarkData` per folder di `<data dir>/ios_bookmarks.json` (path → base64).
  Saat start (thread latar), resolve tiap bookmark, `startAccessingSecurityScopedResource`, dan
  perbarui bookmark yang basi. Bookmark yang gagal di-resolve dilaporkan lewat
  `persist_notice::report`, tidak diam-diam dibuang.
- **Terima:** pilih folder query di iCloud Drive, matikan app, buka lagi: folder masih terbaca.

### FS-3 Path yang gagal di sandbox [V + D]

- "Reset to Default" data dir memakai `home_dir()/.tabular` (`preferences.rs:1665`), bukan default
  iOS. Ganti dengan fungsi default yang sama dengan `config.rs:1645-1651`.
- Backup/copy/export-all memakai `dirs::download_dir()` (`dialog_backup_restore.rs:67`,
  `dialog_copy_database.rs:60`, `dialog_export_import_all.rs:43`). Buat
  `config::default_export_dir()` yang mengembalikan `Documents/` di iOS.
- `openURL` dengan path polos: folder log (`app_menu.rs:1369`), Harness History
  (`history_harness_ui.rs:1075`), laporan uji (`integration_test_ui.rs:5932`). Di iOS ganti dengan
  `share_file` (FS-1) atau buka di File Viewer.
- Tombol "Open Folder" plugin/driver tidak melakukan apa-apa (`plugin_runtime/ui.rs:246`,
  `drivers_ui.rs:24`): sembunyikan di iOS.
- **Terima:** tidak ada tombol di iOS yang tidak bereaksi; tiap kegagalan menulis memunculkan toast.

## 6. Fase 4: fitur yang butuh proses eksternal [V]

iPadOS tidak mengizinkan `std::process::Command`. Titik yang belum digerbang dan terjangkau dari UI:

| Fitur | Titik spawn | Pintu masuk UI |
|---|---|---|
| SSH tunnel (`ssh`/`sshpass`) | `crates/tabular-core/src/ssh_tunnel.rs:360` | `src/sidebar_database.rs:513` |
| Git | `crates/tabular-core/src/git/cli.rs:170,304` | `activity_bar.rs:41`, `app_menu.rs:234-257` |
| Backup / restore / copy database | `crates/tabular-core/src/backup_restore.rs:1334-2537` | `app_menu.rs:143-145,1238` |
| Cek build perbaikan kode uji | `crates/tabular-core/src/http_test_codefix.rs:280` | `integration_test_jobs.rs:1222` |
| Agent AI CLI | `crates/tabular-core/src/agent/harness.rs:1782` | `src/gui_glue/ai.rs:215` |

### PX-1 Satu sumber kebenaran kemampuan platform

- **Teknis:** modul baru `crates/tabular-base/src/platform_caps.rs`:
  `pub enum Capability { SpawnProcess, Terminal, Sftp, Git, SshTunnel, BackupRestore, McpServer,
  LocalServer, MultiWindow, ExternalPlugins, BrowserSignIn }` dan
  `pub const fn has(cap: Capability) -> bool` (semua `false` di iOS/Android untuk yang di atas).
  `app_menu.rs` dan `activity_bar.rs` menyembunyikan entri yang kemampuannya tidak ada; jalur
  headless mengembalikan error domain `Unsupported` sebelum mencoba spawn. Gerbang `cfg` yang sudah
  tersebar (198 baris di 53 file) dipindahkan ke `has()` hanya bila file itu memang sedang disentuh.
- **Uji:** unit test bahwa daftar perintah palette hasil filter tidak memuat perintah yang
  kemampuannya tidak ada; uji integrasi baru `tests/ios_capabilities.rs` yang memindai `src/` dan
  `crates/*/src/` (pola `tests/common/mod.rs`) dan gagal bila ada `Command::new(` baru di luar
  baseline tanpa pemeriksaan kemampuan.
- **Terima:** di iPad tidak ada entri menu yang berakhir dengan error "No such file" atau diam.

### PX-2 SSH tunnel asli untuk iPad (butuh ADR, terpisah)

Tunnel SSH adalah fitur inti klien database dan sekarang mati di iPad. Usulan: tunnel in-process
dengan crate SSH murni Rust (kandidat: `russh`) di belakang trait yang sama dengan
`ssh_tunnel.rs`, dipakai hanya bila `!has(SpawnProcess)`. Tulis ADR dulu: lisensi dan
`cargo deny`, dampak ukuran biner, dukungan kunci (ed25519/RSA), known_hosts, jump host. Jangan
mulai koding sebelum ADR disetujui pemilik repo.

## 7. Fase 5: siklus hidup dan performa

### LC-1 Simpan sesi saat masuk latar belakang [D]

- **Masalah:** winit meneruskan suspend/resume/memory warning tapi app tidak menanganinya. Sesi
  disimpan paling cepat tiap 2 d dan hanya selagi frame berjalan (`session_restore.rs:24, 647`).
  iPadOS bisa mematikan app di latar belakang kapan saja.
- **Teknis:** di `src/platform_ios.rs` amati `UIApplicationWillResignActiveNotification`: set
  flag atomik `FLUSH_SESSION`, panggil `beginBackgroundTaskWithExpirationHandler`, lalu
  `ctx.request_repaint()`. Frame berikutnya melihat flag, menyimpan sesi tanpa menunggu throttle,
  lalu `endBackgroundTask`. Simpan juga di `on_exit_impl` (`app_impl.rs:6242`, sudah ada).
- **Terima:** F0-6 lulus: teks editor dan tab kembali persis setelah app dimatikan dari App
  Switcher 1 detik setelah mengetik.

### LC-2 Peringatan memori

- **Teknis:** amati `UIApplicationDidReceiveMemoryWarningNotification` → flag → di frame
  berikutnya buang cache yang bisa dibangun ulang: snapshot result window
  (`result_windows.rs:14`, sampai 100.000 baris), tekstur gambar File Viewer yang tidak tampil,
  pohon JSON tab yang tidak aktif. Log `[PERF] memory warning` dan toast sekali.
- Batas baris di iOS: default 10.000 (desktop 50.000, `config.rs:788`) dan "Run Without Row Limit"
  dibatasi 200.000 (desktop 1.000.000, `config.rs:791`). Hanya nilai default; pengguna tetap bisa
  mengubahnya.

### PF-1 Repaint dan baterai [V]

- Baris pohon yang di-hover me-repaint terus (`sidebar_tree.rs` ~2628); polling koneksi tiap
  50 ms (`app_impl.rs:4903`). Ganti dengan `request_repaint_after` yang sesuai dan hentikan saat
  tidak ada animasi.
- Ukur dengan View > Performance Overlay (`perf_overlay.rs`) dan Instruments (Time Profiler,
  Energy Log) di iPad.
- **Terima:** diam 60 d dengan satu tab terbuka: tidak ada frame yang digambar (penghitung frame
  overlay tidak naik), p95 frame saat menggulir grid 50.000 baris ≤ 16 ms di iPad Air M1.

## 8. Fase 6: build dan rilis

### BR-1 `build_ipad.sh` (sudah dibuat)

`./build_ipad.sh` = naikkan nomor build → archive → export `.ipa` → upload. Rincian:

- Konfigurasi hanya dari `.env` (contoh di `.env.example`); parser sendiri, `.env` tidak dieksekusi
  sebagai shell, environment pemanggil menang.
- Versi marketing dari `VERSION`; `--bump patch|minor|major` menaikkannya lewat
  `scripts/sync-version.sh`.
- Nomor build = maks(`apple/ios/BUILD_NUMBER`, `CURRENT_PROJECT_VERSION` di pbxproj, build terakhir
  di App Store Connect bila API key ada) + 1, dikirim ke `xcodebuild` sebagai override. pbxproj
  tidak diubah.
- Hasil build dipindah ke `~/Library/Caches/tabular-ipad-build` bila repo di volume non-APFS
  (exFAT membuat file `._*` yang ditolak App Store Connect); arsip dibersihkan dari `._*`,
  `.DS_Store`, dan xattr sebelum export.
- Upload: `xcrun altool --upload-app`, API key (disarankan) atau Apple ID + app-specific password
  lewat `@env:` (tidak tampil di `ps`).
- `doctor`, `--dry-run`, `next-version`, `--skip-upload`, `--build-number N`.

**Belum diuji terhadap Xcode dan App Store Connect sungguhan.** Yang sudah diuji: sintaks, parser
`.env`, perhitungan versi, alur `--dry-run`, tanda tangan JWT ES256 (60/60 lolos verifikasi
`openssl`), dan fallback saat App Store Connect tidak terjangkau. Orang pertama yang menjalankannya
di Mac ber-Xcode harus: `./build_ipad.sh doctor`, lalu `./build_ipad.sh --skip-upload`, periksa
`.ipa`, baru `./build_ipad.sh upload`. Perbaiki skrip bila nama opsi `altool` atau metode export
berbeda di versi Xcode itu.

### BR-2 Pilih satu project iOS (keputusan pemilik repo)

Dua project punya bundle ID dan Team ID berbeda (tabel di bagian 1). Pemilik repo menentukan mana
yang terdaftar di App Store Connect. Setelah itu: hapus yang lain beserta `build_runner_ipad.sh`,
`ios/Xcode/README.md` (masih menyebut "stub"), `ContentView.swift`/`TabulariOSApp.swift` (tidak
dikompilasi), dan perbarui `build_ipad.md` serta target `*-ipad` di `Makefile:351-366`.
`build_ipad.sh` ada di `.gitignore` (baris 10); keluarkan dari sana supaya skrip ini ikut di repo
(tidak memuat secret).

### BR-3 Nomor build yang bertabrakan [V]

- `scripts/sync-version.sh` menghitung `major*1000 + minor*10 + patch`: 2.1.10 dan 2.2.0 sama-sama
  2020, dan 2.1.5 → 2.1.6 hanya memberi satu nomor per versi (tidak bisa upload ulang).
- `apple/scripts/generate_project.py` menulis `CURRENT_PROJECT_VERSION = 1` (baris 395-476) dan
  dijalankan oleh tiap target `make xcode-*`, menimpa nomor sebelumnya.
- **Teknis:** kedua skrip membaca `apple/ios/BUILD_NUMBER` bila ada dan tidak pernah menurunkan
  nilainya. `apple/scripts/publish_xcode.sh ios` dialihkan ke `build_ipad.sh` supaya hanya ada
  satu jalur upload iOS.

### BR-4 Isi paket

- `apple/scripts/build_cargo.sh:104-107` menyalin `assets/` dengan `cp -r` dan hanya menghapus
  `.DS_Store`/`.afdesign`. Tambah penghapusan `._*`, dan salin hanya berkas yang dimuat saat
  runtime (periksa apa yang benar-benar dibaca dari bundle; sisanya memperbesar `.ipa`).
- Tidak ada `PrivacyInfo.xcprivacy` di repo. Apple mewajibkan manifes privasi untuk API
  "required reason" (stempel waktu berkas, ruang disk, `UserDefaults`) yang dipakai std Rust dan
  dependensi. Buat `apple/ios/PrivacyInfo.xcprivacy`, daftarkan di `generate_project.py` sebagai
  resource, isi kategori sesuai pemakaian nyata (`nm` pada biner untuk `stat`, `statfs`,
  `NSUserDefaults`).
- `ITSAppUsesNonExemptEncryption = false` di `apple/ios/Info.plist`: app memakai TLS dan vault
  terenkripsi E2E sendiri. Pemilik repo perlu memastikan jawaban kepatuhan ekspor ini benar;
  jangan diubah tanpa keputusan mereka.
- `profile.release` memakai `strip = "debuginfo"` (`Cargo.toml:450`), jadi dSYM dari `dsymutil`
  tidak berisi info baris. Bila crash log TestFlight perlu nomor baris, buat profil
  `[profile.ios-release]` dengan `debug = "line-tables-only"` dan `split-debuginfo = "packed"`,
  lalu strip biner di `build_cargo.sh` setelah dSYM dibuat.

### BR-5 CI

Tambah job macOS di `.github/workflows/rust.yml`: `./build_ipad.sh build` (kompilasi iPad tanpa
signing) pada PR yang menyentuh `src/`, `crates/`, `patches/winit/`, atau `apple/`. Job upload
tidak dibuat di CI sampai pemilik repo memutuskan di mana secret disimpan.

## 9. Urutan kerja

| Urutan | Tugas | Bergantung pada | Ukuran |
|---|---|---|---|
| 1 | Fase 0 (F0-1 … F0-6) | iPad fisik, BR-1 berjalan | 0,5 hari |
| 2 | IN-1, IN-5 | F0-1 | kecil |
| 3 | TC-1, TC-2 | F0-2 | sedang |
| 4 | IN-4, lalu IN-6 | F0-3 | sedang |
| 5 | IN-2, lalu IN-3 | IN-1 | besar |
| 6 | LC-1, FS-3, PX-1 | - | sedang |
| 7 | TC-3, TC-4, TC-5, LY-1, LY-2 | TC-1 | sedang |
| 8 | FS-1, FS-2 | - | sedang |
| 9 | IN-7, LC-2, PF-1 | IN-2 | sedang |
| 10 | BR-2 … BR-5 | keputusan pemilik repo | kecil |
| 11 | PX-2 | ADR disetujui | besar |

Tugas di baris yang sama tidak saling bergantung dan bisa dikerjakan paralel, kecuali yang
ditulis "lalu".

## 10. Definisi selesai dan matriks uji

Sebuah tugas selesai bila: gerbang di bagian 0 hijau, kriteria "Terima"-nya lulus di perangkat,
tidak ada perubahan perilaku di desktop (jalankan app macOS dan periksa area yang sama), dan
dokumen terkait diperbarui.

Matriks uji manual sebelum tiap unggahan TestFlight (catat di `docs/app-review-qa.md`):

| Sumbu | Nilai |
|---|---|
| Perangkat | iPad 11" (atau mini) dan iPad 13"; minimal satu non-ProMotion |
| iPadOS | versi minimum (16.0, `IPHONEOS_DEPLOYMENT_TARGET`) dan versi terbaru |
| Orientasi | potret, lanskap, putar saat dialog terbuka |
| Multitasking | layar penuh, Split View 1/2 dan 1/3, Slide Over, Stage Manager (ubah ukuran) |
| Input | jari, Apple Pencil, keyboard layar, keyboard mengambang, Magic Keyboard + trackpad |
| Alur | buat koneksi (SQLite contoh + PostgreSQL jarak jauh) → query → edit sel → ekspor CSV → bagikan → latar belakang → kembali |
| Tampilan | terang, gelap, Liquid Glass aktif/nonaktif, ukuran teks sistem terbesar |
