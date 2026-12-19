# ADR 0036: Stash, reflog, worktree dan submodule di klien Git

Tanggal: 2026-12-19 · Status: Diterima, diterapkan 2026-12-19 (Wave 4G)

## Konteks

Sidebar Git sudah bisa stage, commit, branch, history, konflik dan operasi jaringan, tetapi
stash hanya ada sebagai fungsi headless (`src/git/stash.rs`) tanpa UI, dan reflog, worktree
serta submodule belum ada sama sekali. User harus kembali ke terminal untuk menyimpan
pekerjaan sementara, mencari commit yang hilang setelah reset/rebase, membuka branch kedua
di folder lain, atau memperbarui submodule. Pada saat yang sama lane 4D/4E/4F mengubah area
diff, blame dan rebase, sehingga perubahan di file bersama harus sekecil mungkin.

## Keputusan

- Lapisan headless baru di `src/git/`: `reflog.rs` (`git reflog` dengan format
  `%H %gd %gs %ct` dipisah `\x1f`, repo kosong = daftar kosong), `worktree.rs`
  (`worktree list --porcelain`, add/remove/prune), `submodule.rs`
  (`submodule status --recursive`, update/sync/deinit). `stash.rs` mendapat `push_paths`,
  `push_staged` (git 2.35+, error lama dipetakan ke pesan yang jelas), `files` dan `clear`.
  Semua memakai `cli::run_text`/`run_opts`; argumen yang diawali `-` ditolak atau dipisah
  dengan `--`.
- Semua UI dan state baru ada di satu modul, `window_egui/git_extras_ui.rs`. State per repo
  (`RepoExtras`) ada di `GitUiState::extras`, hasil job lewat satu varian
  `JobResult::Extras`. File bersama (`git_jobs.rs`, `git_sidebar.rs`, `git_view.rs`) hanya
  mendapat titik panggil.
- Operasi yang mengubah repo memakai `run_op` (refresh otomatis setelah selesai).
  `submodule update` bisa butuh kredensial, jadi memakai `run_net_op` dengan `NetCtx`
  (askpass ADR 0030, progres, cancel). `update_with_env` hanya untuk tes.
- Membuka stash membangun `CommitInfo` dari stash lalu memakai `open_commit` yang sudah
  ada; "Open commit" di reflog memakai `log::page`. Tidak ada tampilan commit kedua.
- Aksi destruktif (drop stash, drop semua stash, remove/force remove worktree, deinit
  submodule, reset hard ke entri reflog) memakai `style::confirm_dialog`. Reset soft/mixed
  memakai `confirm_dialog_with` non-danger karena perubahan tetap ada.
- Worktree baru: folder default bersebelahan dengan repo, `<repo>-<branch>` (`/` diganti
  `-`). Folder harus belum ada atau kosong; bila `git worktree add` gagal, hanya folder yang
  dibuat Tabular sendiri yang dihapus.
- Worktree dengan remote yang sama tidak menjadi entri sidebar terpisah, karena daftar repo
  digabung per URL git yang dinormalkan; user membukanya lewat "Open as repository".
- Tes hanya memakai repo sementara (`test_support::temp_repo`); tidak pernah menjalankan
  `git stash` di checkout Tabular sendiri. Tes submodule memakai remote file lokal dengan
  `protocol.file.allow=always`, tanpa jaringan.

## Konsekuensi

- Perintah baru di menu Tools dan palette: Git: Stash Changes…, Git: Stash Staged
  Changes…, Git: Show Reflog, Git: Add Worktree…, Git: Update Submodules.
- Stash sebagian staged membutuhkan git 2.35+; di versi lama user mendapat pesan yang
  menyebut versi minimum.
- Submodule bersarang tampil rata (path lengkap) dari `--recursive`; tidak ada pohon.
- Belum ada: stash per hunk, mengunci/membuka kunci worktree, dan menambah submodule baru
  dari UI.
