//! Diff unified dari git dan konversinya ke baris side-by-side (port
//! `parsePatch` dari ekstensi GitMerge Review).

use std::path::Path;

use super::patch::{FilePatch, LineKind};
use super::{GitError, cli};

/// File untracked lebih besar dari ini tidak ditampilkan isinya.
pub const MAX_UNTRACKED_BYTES: u64 = 2 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowKind {
    /// Header hunk `@@ -a,b +c,d @@`.
    Hunk,
    /// Pasangan baris dihapus/ditambah (salah satu sisi boleh kosong).
    Change,
    Context,
}

/// Satu baris tampilan side-by-side.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffRow {
    pub kind: RowKind,
    /// Untuk [`RowKind::Hunk`]: teks header.
    pub hunk_header: String,
    pub left_num: Option<u32>,
    pub left: Option<String>,
    pub right_num: Option<u32>,
    pub right: Option<String>,
    /// Indeks hunk di [`FilePatch::hunks`]; `None` pada baris header hunk.
    pub hunk: Option<usize>,
    /// Indeks baris kiri/kanan di `Hunk::lines`; `None` bila sisi itu kosong.
    pub left_line: Option<usize>,
    pub right_line: Option<usize>,
}

/// Ringkasan jumlah baris di patch.
pub fn count_lines(patch: &str) -> (usize, usize) {
    let mut added = 0;
    let mut removed = 0;
    for line in patch.lines() {
        if line.starts_with('+') && !line.starts_with("+++") {
            added += 1;
        } else if line.starts_with('-') && !line.starts_with("---") {
            removed += 1;
        }
    }
    (added, removed)
}

/// Patch berisi penanda file biner, bukan baris teks.
pub fn is_binary_patch(patch: &str) -> bool {
    patch
        .lines()
        .take(8)
        .any(|l| l.starts_with("Binary files ") || l == "GIT binary patch")
}

/// Baris side-by-side satu file patch. Blok hapus/tambah yang berurutan
/// dipasangkan baris demi baris.
pub fn rows_of(p: &FilePatch) -> Vec<DiffRow> {
    let mut out = Vec::new();
    for (h, hunk) in p.hunks.iter().enumerate() {
        out.push(DiffRow {
            kind: RowKind::Hunk,
            hunk_header: hunk.raw_header.clone(),
            left_num: None,
            left: None,
            right_num: None,
            right: None,
            hunk: None,
            left_line: None,
            right_line: None,
        });
        let mut old_num = hunk.old_start.saturating_sub(1);
        let mut new_num = hunk.new_start.saturating_sub(1);
        let lines = &hunk.lines;
        let mut i = 0;
        while i < lines.len() {
            if lines[i].kind == LineKind::Context {
                old_num += 1;
                new_num += 1;
                out.push(DiffRow {
                    kind: RowKind::Context,
                    hunk_header: String::new(),
                    left_num: Some(old_num),
                    left: Some(lines[i].text.clone()),
                    right_num: Some(new_num),
                    right: Some(lines[i].text.clone()),
                    hunk: Some(h),
                    left_line: Some(i),
                    right_line: Some(i),
                });
                i += 1;
                continue;
            }
            let mut removes: Vec<(u32, usize)> = Vec::new();
            let mut adds: Vec<(u32, usize)> = Vec::new();
            while i < lines.len() && lines[i].kind != LineKind::Context {
                if lines[i].kind == LineKind::Removed {
                    old_num += 1;
                    removes.push((old_num, i));
                } else {
                    new_num += 1;
                    adds.push((new_num, i));
                }
                i += 1;
            }
            for j in 0..removes.len().max(adds.len()) {
                let rem = removes.get(j);
                let add = adds.get(j);
                out.push(DiffRow {
                    kind: RowKind::Change,
                    hunk_header: String::new(),
                    left_num: rem.map(|r| r.0),
                    left: rem.map(|r| lines[r.1].text.clone()),
                    right_num: add.map(|a| a.0),
                    right: add.map(|a| lines[a.1].text.clone()),
                    hunk: Some(h),
                    left_line: rem.map(|r| r.1),
                    right_line: add.map(|a| a.1),
                });
            }
        }
    }
    out
}

/// Ubah patch unified menjadi baris side-by-side. Header file (`diff --git`,
/// `index`, `---`, `+++`) dilewati.
pub fn parse_patch(patch: &str) -> Vec<DiffRow> {
    if is_combined(patch) {
        return parse_combined(patch);
    }
    FilePatch::parse(patch).iter().flat_map(rows_of).collect()
}

/// Diff gabungan (file konflik): `diff --cc` atau header hunk `@@@`.
pub fn is_combined(patch: &str) -> bool {
    patch
        .split('\n')
        .any(|l| l.starts_with("diff --cc ") || l.starts_with("@@@ "))
}

fn parse_hunk_header(line: &str) -> Option<(u32, u32)> {
    // @@ -12,5 +12,7 @@ fn x
    let rest = line.strip_prefix("@@ -")?;
    let (old, rest) = rest.split_once(' ')?;
    let new = rest.strip_prefix('+')?.split(' ').next()?;
    let start = |s: &str| s.split(',').next().and_then(|n| n.parse::<u32>().ok());
    Some((start(old)?, start(new)?))
}

/// Parser lama berbasis baris untuk diff gabungan (`diff --cc`, header
/// `@@@`) dari file konflik, yang tidak dimodelkan [`FilePatch`]. Satu kolom
/// prefiks dibuang seperti sebelumnya.
fn parse_combined(patch: &str) -> Vec<DiffRow> {
    let lines: Vec<&str> = patch.lines().collect();
    let mut out = Vec::new();
    let (mut old_num, mut new_num) = (0u32, 0u32);
    let mut in_hunk = false;
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        if line.starts_with("@@") {
            if let Some((o, n)) = parse_hunk_header(line) {
                old_num = o.saturating_sub(1);
                new_num = n.saturating_sub(1);
            }
            in_hunk = true;
            out.push(DiffRow {
                kind: RowKind::Hunk,
                hunk_header: line.to_string(),
                left_num: None,
                left: None,
                right_num: None,
                right: None,
                hunk: None,
                left_line: None,
                right_line: None,
            });
            i += 1;
            continue;
        }
        if !in_hunk {
            i += 1;
            continue;
        }
        if line.starts_with("diff --git") {
            in_hunk = false;
            i += 1;
            continue;
        }
        let mut removes: Vec<(u32, &str)> = Vec::new();
        let mut adds: Vec<(u32, &str)> = Vec::new();
        while i < lines.len() && (lines[i].starts_with('-') || lines[i].starts_with('+')) {
            let l = lines[i];
            if let Some(t) = l.strip_prefix('-') {
                old_num += 1;
                removes.push((old_num, t));
            } else if let Some(t) = l.strip_prefix('+') {
                new_num += 1;
                adds.push((new_num, t));
            }
            i += 1;
        }
        if !removes.is_empty() || !adds.is_empty() {
            for j in 0..removes.len().max(adds.len()) {
                let rem = removes.get(j);
                let add = adds.get(j);
                out.push(DiffRow {
                    kind: RowKind::Change,
                    hunk_header: String::new(),
                    left_num: rem.map(|r| r.0),
                    left: rem.map(|r| r.1.to_string()),
                    right_num: add.map(|a| a.0),
                    right: add.map(|a| a.1.to_string()),
                    hunk: None,
                    left_line: None,
                    right_line: None,
                });
            }
            continue;
        }
        if let Some(t) = line.strip_prefix(' ').or((line.is_empty()).then_some("")) {
            old_num += 1;
            new_num += 1;
            out.push(DiffRow {
                kind: RowKind::Context,
                hunk_header: String::new(),
                left_num: Some(old_num),
                left: Some(t.to_string()),
                right_num: Some(new_num),
                right: Some(t.to_string()),
                hunk: None,
                left_line: None,
                right_line: None,
            });
        }
        i += 1;
    }
    out
}

/// Opsi baca diff file lokal. Prefiks `a/`/`b/` dipaksa (konfigurasi
/// `diff.noprefix`/`diff.mnemonicPrefix` akan membuat `git apply` menambal
/// file yang salah) dan textconv dimatikan, karena patch parsial dibangun
/// dari teks ini. Teks yang dilihat pengguna dan teks yang dibaca ulang
/// sebelum apply wajib memakai opsi yang sama.
const LOCAL_DIFF_FLAGS: [&str; 6] = [
    "--no-color",
    "--no-ext-diff",
    "--no-textconv",
    "--src-prefix=a/",
    "--dst-prefix=b/",
    "-M",
];

fn local_diff_args<'a>(cached: bool, path: &'a str, orig: Option<&'a str>) -> Vec<&'a str> {
    let mut args = vec!["diff"];
    if cached {
        args.push("--cached");
    }
    args.extend(LOCAL_DIFF_FLAGS);
    args.push("--");
    args.push(path);
    args.extend(orig);
    args
}

/// Diff working tree terhadap index untuk `path`.
pub fn worktree(repo: &Path, path: &str) -> Result<String, GitError> {
    cli::run_text(repo, &local_diff_args(false, path, None))
}

/// Seperti [`worktree`], tetapi byte mentah (tanpa konversi UTF-8 lossy),
/// untuk membangun patch parsial yang harus persis sama dengan isi file.
pub fn worktree_bytes(repo: &Path, path: &str) -> Result<Vec<u8>, GitError> {
    cli::run(
        Some(repo),
        &local_diff_args(false, path, None),
        &cli::NEVER,
        cli::DEFAULT_TIMEOUT,
    )
}

/// Seperti [`staged`] tanpa path lama, sebagai byte mentah.
pub fn staged_bytes(repo: &Path, path: &str) -> Result<Vec<u8>, GitError> {
    cli::run(
        Some(repo),
        &local_diff_args(true, path, None),
        &cli::NEVER,
        cli::DEFAULT_TIMEOUT,
    )
}

/// Diff index terhadap HEAD untuk `path` (termasuk path lama bila rename).
pub fn staged(repo: &Path, path: &str, orig: Option<&str>) -> Result<String, GitError> {
    cli::run_text(repo, &local_diff_args(true, path, orig))
}

/// Seluruh staged diff (untuk pesan commit buatan AI).
pub fn staged_all(repo: &Path) -> Result<String, GitError> {
    cli::run_text(
        repo,
        &["diff", "--cached", "--no-color", "--no-ext-diff", "-M"],
    )
}

/// Diff satu file di commit `hash` terhadap parent pertama (atau commit akar).
pub fn commit_file(
    repo: &Path,
    hash: &str,
    parent: Option<&str>,
    path: &str,
    orig: Option<&str>,
) -> Result<String, GitError> {
    let mut args: Vec<&str> = match parent {
        Some(p) => vec![
            "diff",
            "--no-color",
            "--no-ext-diff",
            "-M",
            p,
            hash,
            "--",
            path,
        ],
        None => vec![
            "show",
            "--no-color",
            "--no-ext-diff",
            "--format=",
            hash,
            "--",
            path,
        ],
    };
    if let Some(o) = orig {
        args.push(o);
    }
    cli::run_text(repo, &args)
}

/// Patch "semua baris baru" untuk file untracked, dibuat tanpa git supaya
/// portabel (tidak butuh `/dev/null`).
pub fn untracked(repo: &Path, path: &str) -> Result<String, GitError> {
    let full = repo.join(path);
    let meta = std::fs::metadata(&full)?;
    if meta.is_dir() {
        return Ok(String::new());
    }
    if meta.len() > MAX_UNTRACKED_BYTES {
        return Ok(format!(
            "Binary files /dev/null and b/{path} differ (file larger than {} MB)\n",
            MAX_UNTRACKED_BYTES / (1024 * 1024)
        ));
    }
    let bytes = std::fs::read(&full)?;
    if bytes.contains(&0) {
        return Ok(format!("Binary files /dev/null and b/{path} differ\n"));
    }
    let text = String::from_utf8_lossy(&bytes);
    let lines: Vec<&str> = text.lines().collect();
    let mut out = format!(
        "--- /dev/null\n+++ b/{path}\n@@ -0,0 +1,{} @@\n",
        lines.len()
    );
    for l in lines {
        out.push('+');
        out.push_str(l);
        out.push('\n');
    }
    Ok(out)
}

/// Batas ukuran gambar yang dibaca untuk diff gambar.
pub const MAX_IMAGE_BYTES: u64 = 20 * 1024 * 1024;

/// Isi satu sisi diff gambar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BlobSide {
    /// File tidak ada di sisi ini (baru ditambah atau dihapus).
    Missing,
    /// Lebih besar dari [`MAX_IMAGE_BYTES`]; ukuran dalam byte.
    TooLarge(u64),
    Bytes(Vec<u8>),
}

/// Asal blob: revisi (`HEAD`, hash), index, atau working tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BlobRef {
    Rev(String),
    Index,
    WorkingTree,
}

/// Pesan git untuk objek/path yang tidak ada di revisi atau index.
fn is_missing_object(e: &GitError) -> bool {
    let detail = match e {
        GitError::Command { detail, .. } => detail.to_lowercase(),
        _ => return false,
    };
    [
        "does not exist",
        "exists on disk, but not in",
        "not a valid object name",
        "invalid object name",
        "bad revision",
    ]
    .iter()
    .any(|m| detail.contains(m))
}

/// Baca blob `path` dari `at` untuk diff gambar. Ukuran dicek dulu
/// (`cat-file -s`) supaya file raksasa tidak dibaca ke memori.
pub fn blob(repo: &Path, at: &BlobRef, path: &str) -> Result<BlobSide, GitError> {
    let spec = match at {
        BlobRef::WorkingTree => {
            let full = repo.join(path);
            let meta = match std::fs::metadata(&full) {
                Ok(m) => m,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    return Ok(BlobSide::Missing);
                }
                Err(e) => return Err(e.into()),
            };
            if meta.is_dir() {
                return Ok(BlobSide::Missing);
            }
            if meta.len() > MAX_IMAGE_BYTES {
                return Ok(BlobSide::TooLarge(meta.len()));
            }
            return Ok(BlobSide::Bytes(std::fs::read(&full)?));
        }
        BlobRef::Rev(r) => format!("{r}:{path}"),
        BlobRef::Index => format!(":{path}"),
    };
    let size = match cli::run(
        Some(repo),
        &["cat-file", "-s", &spec],
        &cli::NEVER,
        cli::DEFAULT_TIMEOUT,
    ) {
        Ok(out) => String::from_utf8_lossy(&out)
            .trim()
            .parse::<u64>()
            .map_err(|e| GitError::Parse(format!("blob size: {e}")))?,
        Err(e) if is_missing_object(&e) => return Ok(BlobSide::Missing),
        Err(e) => return Err(e),
    };
    if size > MAX_IMAGE_BYTES {
        return Ok(BlobSide::TooLarge(size));
    }
    // `cat-file blob` memberi byte mentah (tanpa textconv atau filter).
    let bytes = cli::run(
        Some(repo),
        &["cat-file", "blob", &spec],
        &cli::NEVER,
        cli::DEFAULT_TIMEOUT,
    )?;
    Ok(BlobSide::Bytes(bytes))
}

/// File gambar bitmap (PNG, JPEG, ...) menurut ekstensinya. SVG tidak:
/// SVG adalah teks dan tampil sebagai diff teks.
pub fn is_image_path(path: &str) -> bool {
    crate::file_viewer::classify(Path::new(path), &[]) == crate::file_viewer::FileKind::Image
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_pair_sides() {
        use crate::git::test_support::{git, temp_repo};
        let Some(r) = temp_repo("img-blob") else {
            return;
        };
        let pic = r.0.join("pic.png");
        image::RgbaImage::new(2, 2).save(&pic).expect("png 2x2");
        git(&r.0, &["add", "-A"]);
        git(&r.0, &["commit", "-q", "-m", "img"]);
        image::RgbaImage::new(3, 3).save(&pic).expect("png 3x3");

        let index = blob(&r.0, &BlobRef::Index, "pic.png").expect("index");
        let work = blob(&r.0, &BlobRef::WorkingTree, "pic.png").expect("worktree");
        let head = blob(&r.0, &BlobRef::Rev("HEAD".into()), "pic.png").expect("head");
        assert!(matches!(index, BlobSide::Bytes(_)));
        assert!(matches!(work, BlobSide::Bytes(_)));
        assert_ne!(index, work);
        assert_eq!(head, index);

        for at in [
            BlobRef::Rev("HEAD".into()),
            BlobRef::Index,
            BlobRef::WorkingTree,
        ] {
            assert_eq!(
                blob(&r.0, &at, "nope.png").expect("missing"),
                BlobSide::Missing
            );
        }
        assert!(is_image_path("a/b.PNG"));
        assert!(!is_image_path("x.svg"));
        assert!(!is_image_path("main.rs"));
    }

    const PATCH: &str = "diff --git a/x.rs b/x.rs\nindex 1..2 100644\n--- a/x.rs\n+++ b/x.rs\n@@ -1,4 +1,5 @@\n a\n-b\n-c\n+B\n+C\n+D\n d\n@@ -10,2 +11,1 @@ fn z\n x\n-y\n";

    #[test]
    fn pairs_removed_and_added() {
        let rows = parse_patch(PATCH);
        assert_eq!(rows[0].kind, RowKind::Hunk);
        assert_eq!(rows[1].left_num, Some(1));
        assert_eq!(rows[1].right_num, Some(1));
        assert_eq!(rows[2].left.as_deref(), Some("b"));
        assert_eq!(rows[2].right.as_deref(), Some("B"));
        assert_eq!(rows[4].left, None);
        assert_eq!(rows[4].right_num, Some(4));
        assert_eq!(rows[5].left_num, Some(4));
        assert_eq!(rows[5].right_num, Some(5));
        assert_eq!(rows[6].kind, RowKind::Hunk);
        assert_eq!(rows[7].left_num, Some(10));
        assert_eq!(rows[7].right_num, Some(11));
        assert_eq!(rows[8].left.as_deref(), Some("y"));
        assert_eq!(rows[8].right, None);
        // Header `---`/`+++` di luar hunk tidak dihitung sebagai baris.
        assert_eq!(rows.len(), 9);
    }

    #[test]
    fn rows_carry_hunk_and_line_indexes() {
        let rows = parse_patch(PATCH);
        assert_eq!(rows[0].hunk, None);
        assert_eq!(rows[2].left.as_deref(), Some("b"));
        assert_eq!(rows[2].hunk, Some(0));
        assert_eq!(rows[2].left_line, Some(1));
        assert_eq!(rows[2].right_line, Some(3));
        assert_eq!(rows[4].left_line, None);
        assert_eq!(rows[4].right_line, Some(5));
        assert_eq!(rows[6].kind, RowKind::Hunk);
        assert_eq!(rows[6].hunk, None);
        assert_eq!(rows[6].hunk_header, "@@ -10,2 +11,1 @@ fn z");
        assert_eq!(rows[8].hunk, Some(1));
        assert_eq!(rows[8].left_line, Some(1));
        assert_eq!(rows[8].right_line, None);
        // Header satu baris memakai format git (`-1` tanpa `,1`).
        let rows = parse_patch("@@ -1 +1 @@\n-a\n\\ No newline at end of file\n+b\n");
        assert_eq!(rows[0].hunk_header, "@@ -1 +1 @@");
        assert_eq!(rows.len(), 2);
    }

    #[test]
    fn combined_conflict_diff_still_renders() {
        let cc = "diff --cc f.txt\nindex 1,2..0\n--- a/f.txt\n+++ b/f.txt\n@@@ -1,1 -1,1 +1,5 @@@\n++<<<<<<< HEAD\n +ours\n++=======\n+ theirs\n++>>>>>>> b\n";
        assert!(is_combined(cc));
        let rows = parse_patch(cc);
        assert_eq!(rows[0].kind, RowKind::Hunk);
        assert!(rows.len() > 1);
        assert!(rows.iter().all(|r| r.hunk.is_none()));
    }

    #[test]
    fn counts_and_binary() {
        assert_eq!(count_lines(PATCH), (3, 3));
        assert!(is_binary_patch(
            "diff --git a/i.png b/i.png\nBinary files a/i.png and b/i.png differ\n"
        ));
        assert!(!is_binary_patch(PATCH));
    }

    #[test]
    fn untracked_file_becomes_all_added() {
        let dir = std::env::temp_dir().join(format!("tabular-git-diff-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("mkdir");
        std::fs::write(dir.join("n.txt"), "one\ntwo\n").expect("write");
        let p = untracked(&dir, "n.txt").expect("patch");
        let rows = parse_patch(&p);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[2].right.as_deref(), Some("two"));
        assert_eq!(rows[2].right_num, Some(2));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
