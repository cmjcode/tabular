# ADR 0073: Tampilan Liquid Glass

Tanggal: 2026-12-19 · Status: Diterima

## Konteks

Pengguna meminta UI bergaya Apple Liquid Glass. egui menggambar seluruh isi
jendela sendiri dan tidak bisa mem-blur isi aplikasi di belakang popup atau
modal; blur sungguhan hanya tersedia dari macOS untuk apa yang ada di belakang
jendela. Tabular juga dipakai untuk data padat (editor, grid hasil, diagram)
yang harus tetap mudah dibaca.

## Keputusan

1. **Kaca asli hanya di chrome.** Di macOS sebuah `NSVisualEffectView`
   (material `Sidebar`, `BehindWindow`, `FollowsWindowActiveState`) dipasang
   sebagai saudara content view di frame view jendela, tepat di bawahnya
   (`window_chrome::appkit::install_glass`). Bukan subview view winit: layer
   Metal wgpu adalah sublayer view itu, jadi urutannya tidak terjamin.
   Sidebar, activity bar, menu bar, dan status bar memakai
   `style::chrome_fill`/`nav_surface` (tint tembus); editor, grid, diagram,
   panel AI, dan terminal tetap solid.
2. **Satu sakelar, aktif secara default.** `AppPreferences::liquid_glass`
   (Preferences > Appearance, View > Liquid Glass) berlaku di atas ketiga tema.
   Mati = tampilan lama, dijaga tes `glass_visuals_keep_text_and_accent_colours`
   dan `chrome_is_translucent_only_over_os_glass`.
3. **Tiga tingkat** (`style::Glass`): `Off`; `Styled` (bentuk kaca tanpa latar
   OS: Windows, Linux, iOS, Android, renderer glow cadangan, atau macOS dengan
   Reduce transparency); `Translucent` (macOS dengan latar OS). Statusnya satu
   atomik per proses karena hanya jendela root yang memakai latar OS, sehingga
   helper tanpa `ctx` (`btn_secondary`) ikut membaca bentuk kaca.
4. **Jendela selalu dibuat dengan alpha** (`apply_viewport` →
   `with_transparent(true)`) supaya sakelar bekerja tanpa restart.
   `window_chrome::sync_glass` mengirim `ViewportCommand::Transparent(on)`, jadi
   jendela kembali opak (sudut dan bayangan asli) saat kaca mati, dan
   `clear_color` hanya transparan saat `Translucent`.
5. **Tampilan material diset eksplisit** (`NSAppearanceNameAqua`/`DarkAqua`)
   dari tema aplikasi: tema Light di sistem gelap tanpa ini menghasilkan
   material gelap di bawah tint terang (abu-abu kusam).
6. **Popup dan modal: kaca tanpa blur.** `apply_glass_visuals` hanya mengubah
   bentuk, isi widget, jendela, dan bayangan (alpha jendela 242 supaya teks
   terbaca tanpa blur); warna teks, aksen, dan seleksi tidak berubah.
   `modal_window_frame`, `modal_card_frame`, `theme_card_frame`, dan backdrop
   modal punya varian kaca, jadi semua pemanggilnya ikut tanpa diubah.
7. **Reduce transparency** dibaca dari `NSWorkspace` paling sering tiap 2 detik,
   tidak tiap frame.

## Akibat

- Sekitar 1.300 literal warna di area konten tidak disentuh; kode chrome baru
  memakai `style::chrome_fill`, bukan literal.
- `NSGlassEffectView` (macOS 26) tidak dipakai: ia untuk kontrol mengambang
  dengan bentuknya sendiri, bukan latar seluruh jendela.
- Cek visual harus memakai `screencapture`; `ViewportCommand::Screenshot` hanya
  menangkap backbuffer egui, tanpa blur OS.
