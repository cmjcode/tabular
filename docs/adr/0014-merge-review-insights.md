# ADR 0014: Cek Tabular untuk Merge Review dan backend review yang bisa dipilih

Tanggal: 2026-12-10 · Status: Diterima, diterapkan 2026-12-11

## Konteks

Merge Review (port ekstensi VS Code "GitMerge Review") sudah bisa menampilkan
daftar PR/MR, diff, review AI, komentar, merge dan close. Review AI hanya melihat
diff: AI tidak tahu apakah request bentrok dengan target, apakah migrasi
menghapus kolom yang dibaca endpoint, apakah SQL di kode cocok dengan schema
database project, atau test mana yang mencakup route yang berubah. Padahal
Tabular sudah menyimpan semua itu: clone lokal, cache schema per koneksi,
koleksi HTTP API, suite integration test dan business flow per project.
Pengguna juga ingin memilih backend analisis per review (agy, Claude Code,
lainnya). Rencana: `docs/superpowers/plans/2026-12-10-merge-review-insights.md`.

## Keputusan

1. **Cek milik Tabular, bukan AI.** Konflik, behind/ahead, DDL, lint SQL,
   tabel tersentuh, delta route, request tersimpan dan cakupan test dihitung
   deterministik (`src/git/review/{local,sql_in_diff,api_impact,insights}.rs`,
   `src/agent/schema_snapshot.rs`) dan tampil di kartu "Review checks" walau AI
   belum dikonfigurasi. AI menerimanya sebagai blok "## Tabular checks"
   (Markdown disamarkan lewat `redact_code_secrets`, maksimal 20.000 karakter)
   dan diminta menilai dampak database, API dan test.
2. **Clone lokal opsional.** Tanpa folder lokal, baris Merge menulis "No local
   clone of this repository on this computer"; bagian lain tetap jalan dari
   diff dan data project. Fetch head MR ke `refs/tabular/review/<provider>/<n>`
   hanya bila *Fetch the request into the local clone* aktif.
3. **AI tidak pernah mendapat akses tulis.** Hanya agen yang dibatasi baca
   saja oleh Tabular sendiri yang membaca kode MR: Claude Code (`allowedTools`
   Read, Grep, Glob di print mode, tanpa MCP) dan Gemini CLI
   (`--approval-mode plan`). Antigravity selalu berjalan dengan
   `--dangerously-skip-permissions` dan Custom memakai template user, jadi
   keduanya (seperti backend API) hanya menerima diff dan hasil cek
   (`reads_code_read_only`). Kode MR ditulis orang lain, jadi file
   instruksi/konfigurasi agen (`CLAUDE.md`, `AGENTS.md`, `GEMINI.md`,
   `.claude/`, `.gemini/`, `.mcp.json`, …) dihapus dari checkout sebelum agen
   jalan. Checkout berupa `git worktree` detached di head MR, satu folder per
   run di `<temp>/tabular-review-worktrees/` (bukan folder data, yang berisi
   `connections.db` dan cadangan secret). Thread review yang membuatnya juga
   menghapusnya saat agen selesai, gagal, dibatalkan, atau tab ditutup (juga
   lewat Close Others/Close All); sisa dari crash dihapus saat start.
4. **Backend dipilih per review dan diingat** di
   `GitSettings::review_target` (combo di panel AI dan Preferences > Git);
   `None` = target default AI Assistant. Target yang tidak lagi enabled jatuh
   ke default (`pick_review_target`).
5. **Tidak ada panggilan jaringan, git atau database dari render path.** Cek
   berjalan sebagai satu job latar per tab MR (`start_insights`) setelah file
   berubah dimuat; hasil job lama diabaikan lewat flag pembatalan per job.
6. **Approve / Request changes** dikirim sebagai review GitHub (`APPROVE` /
   `REQUEST_CHANGES`) atau approval GitLab (`/approve`; request changes =
   `/unapprove` lalu note berawalan "**Changes requested**"). Keduanya lewat
   dialog konfirmasi; request changes wajib berisi komentar.

## Konsekuensi

- Field baru `GitSettings::{review_target, review_local_checks, review_worktree}`,
  semuanya `serde(default)`; file `git_repos.json` lama tetap terbaca.
- Folder baru `<temp>/tabular-review-worktrees/`, disapu saat aplikasi start.
  Catatan `.git/worktrees/<nama>` di repository user yang foldernya sudah hilang
  dibersihkan `git worktree prune` (dijalankan setiap worktree review dihapus).
- Review AI menunggu cek Tabular selesai; cek dibuang saat MR dimuat ulang.
- `git::review` kini bergantung pada `agent` (`schema_snapshot`,
  `HeadlessSession::table_context`); `agent` tetap tidak bergantung pada
  `git::review` atau `window_egui`.
- `dialect_for_type` pindah ke `query_diagnostics` dan dipakai bersama oleh
  autocomplete dan review.
- Menu bar: View > Merge Requests Assigned to Me membuka sidebar Git di daftar
  "Assigned to me".
