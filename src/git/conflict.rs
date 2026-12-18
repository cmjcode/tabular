//! Konflik merge di working tree: parse penanda `<<<<<<<`/`|||||||`/
//! `=======`/`>>>>>>>` menjadi teks biasa dan blok konflik, render hasil
//! dari pilihan per blok, lalu simpan dan tandai selesai lewat `git add`.

use std::hash::{Hash, Hasher};
use std::path::Path;

use super::history_ops::RepoState;
use super::{GitError, cli};

/// Satu blok konflik. Teks tiap sisi menyimpan akhir barisnya.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConflictBlock {
    pub ours: String,
    /// Bagian `|||||||` (gaya diff3/zdiff3).
    pub base: Option<String>,
    pub theirs: String,
    pub ours_label: String,
    pub theirs_label: String,
    /// Baris `<<<<<<<` (mulai dari 1).
    pub start_line: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Segment {
    Text(String),
    Conflict(ConflictBlock),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConflictDoc {
    pub segments: Vec<Segment>,
}

/// Pilihan pengguna untuk satu blok.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resolution {
    Unresolved,
    Ours,
    Theirs,
    OursThenTheirs,
    TheirsThenOurs,
    Base,
    Custom(String),
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ConflictParseError {
    #[error("Conflict at line {0} has no end marker")]
    Unterminated(usize),
    #[error("Unexpected conflict marker at line {0}")]
    Unexpected(usize),
}

/// Penanda konflik di awal baris: 7 karakter sama diikuti spasi, `\r`,
/// `\n` atau akhir teks. Mengembalikan karakter penanda dan labelnya.
fn marker(line: &str) -> Option<(u8, String)> {
    let b = line.as_bytes();
    let c = *b.first()?;
    if !matches!(c, b'<' | b'|' | b'=' | b'>') || b.len() < 7 || !b[..7].iter().all(|x| *x == c) {
        return None;
    }
    match b.get(7) {
        None | Some(b' ' | b'\r' | b'\n') => Some((c, line[7..].trim().to_string())),
        _ => None,
    }
}

/// Bagian blok yang sedang dibaca.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Part {
    Ours,
    Base,
    Theirs,
}

impl ConflictDoc {
    pub fn parse(text: &str) -> Result<ConflictDoc, ConflictParseError> {
        let mut segments = Vec::new();
        let mut plain = String::new();
        let mut open: Option<(ConflictBlock, Part)> = None;
        for (idx, line) in text.split_inclusive('\n').enumerate() {
            let n = idx + 1;
            let mark = marker(line);
            let Some((block, part)) = open.as_mut() else {
                match mark {
                    Some((b'<', label)) => {
                        if !plain.is_empty() {
                            segments.push(Segment::Text(std::mem::take(&mut plain)));
                        }
                        open = Some((
                            ConflictBlock {
                                ours: String::new(),
                                base: None,
                                theirs: String::new(),
                                ours_label: label,
                                theirs_label: String::new(),
                                start_line: n,
                            },
                            Part::Ours,
                        ));
                    }
                    Some((b'>', _)) => return Err(ConflictParseError::Unexpected(n)),
                    // `=======`/`|||||||` di luar blok hanyalah teks biasa.
                    _ => plain.push_str(line),
                }
                continue;
            };
            match (mark, *part) {
                (Some((b'<', _)), _) => return Err(ConflictParseError::Unexpected(n)),
                (Some((b'|', _)), Part::Ours) => {
                    block.base = Some(String::new());
                    *part = Part::Base;
                }
                (Some((b'=', _)), Part::Ours | Part::Base) => *part = Part::Theirs,
                (Some((b'>', _)), Part::Ours | Part::Base) => {
                    return Err(ConflictParseError::Unexpected(n));
                }
                (Some((b'>', label)), Part::Theirs) => {
                    block.theirs_label = label;
                    if let Some((b, _)) = open.take() {
                        segments.push(Segment::Conflict(b));
                    }
                }
                (_, Part::Ours) => block.ours.push_str(line),
                (_, Part::Base) => {
                    if let Some(b) = block.base.as_mut() {
                        b.push_str(line);
                    }
                }
                (_, Part::Theirs) => block.theirs.push_str(line),
            }
        }
        if let Some((b, _)) = open {
            return Err(ConflictParseError::Unterminated(b.start_line));
        }
        if !plain.is_empty() {
            segments.push(Segment::Text(plain));
        }
        Ok(ConflictDoc { segments })
    }

    pub fn block_count(&self) -> usize {
        self.blocks().count()
    }

    /// Blok konflik berurutan.
    pub fn blocks(&self) -> impl Iterator<Item = &ConflictBlock> {
        self.segments.iter().filter_map(|s| match s {
            Segment::Conflict(b) => Some(b),
            Segment::Text(_) => None,
        })
    }

    /// `None` selama masih ada blok `Unresolved`. `choices.len()` harus sama
    /// dengan `block_count()`.
    pub fn render(&self, choices: &[Resolution]) -> Option<String> {
        if choices.len() != self.block_count() {
            return None;
        }
        let mut out = String::new();
        let mut i = 0;
        for seg in &self.segments {
            match seg {
                Segment::Text(t) => out.push_str(t),
                Segment::Conflict(b) => {
                    out.push_str(&resolve_block(b, &choices[i])?);
                    i += 1;
                }
            }
        }
        Some(out)
    }
}

/// Teks hasil satu blok; `None` untuk `Unresolved`.
pub fn resolve_block(b: &ConflictBlock, choice: &Resolution) -> Option<String> {
    Some(match choice {
        Resolution::Unresolved => return None,
        Resolution::Ours => b.ours.clone(),
        Resolution::Theirs => b.theirs.clone(),
        Resolution::OursThenTheirs => format!("{}{}", b.ours, b.theirs),
        Resolution::TheirsThenOurs => format!("{}{}", b.theirs, b.ours),
        Resolution::Base => b.base.clone().unwrap_or_default(),
        Resolution::Custom(s) => s.clone(),
    })
}

// ─── Muat dan simpan ────────────────────────────────────────────────────────

/// Isi file konflik saat dimuat. `hash` dipakai untuk menolak simpan bila
/// file berubah di disk sejak dimuat.
#[derive(Debug, Clone)]
pub enum ConflictContent {
    Text {
        doc: ConflictDoc,
        hash: u64,
    },
    Binary {
        hash: u64,
    },
    /// File tidak ada di working tree (mis. dihapus di salah satu sisi).
    Missing,
}

/// Sisi untuk pilihan seluruh file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Ours,
    Theirs,
}

pub const FILE_CHANGED: &str = "The file changed on disk. Reload it before saving.";

/// Hash isi untuk cek perubahan (bukan keamanan).
fn content_hash(bytes: &[u8]) -> u64 {
    let mut h = std::hash::DefaultHasher::new();
    bytes.hash(&mut h);
    h.finish()
}

fn run(repo: &Path, args: &[&str]) -> Result<(), GitError> {
    cli::run_text(repo, args).map(|_| ())
}

/// Baca file konflik. NUL atau UTF-8 tidak valid → `Binary`; tidak ada →
/// `Missing`. Penanda yang rusak menjadi [`GitError::Parse`].
pub fn load(repo: &Path, path: &str) -> Result<ConflictContent, GitError> {
    let bytes = match std::fs::read(repo.join(path)) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(ConflictContent::Missing),
        Err(e) => return Err(e.into()),
    };
    let hash = content_hash(&bytes);
    if bytes.contains(&0) {
        return Ok(ConflictContent::Binary { hash });
    }
    let Ok(text) = String::from_utf8(bytes) else {
        return Ok(ConflictContent::Binary { hash });
    };
    let doc = ConflictDoc::parse(&text).map_err(|e| GitError::Parse(e.to_string()))?;
    Ok(ConflictContent::Text { doc, hash })
}

/// Tulis hasil resolusi lalu `git add`. Ditolak dengan [`FILE_CHANGED`] bila
/// isi file di disk tidak sama lagi dengan saat dimuat. Penulisan lewat file
/// sementara di folder yang sama lalu `rename`, jadi tidak pernah setengah.
pub fn save_resolved(
    repo: &Path,
    path: &str,
    text: &str,
    loaded_hash: u64,
) -> Result<(), GitError> {
    let full = repo.join(path);
    let changed = || GitError::Command {
        action: "save".into(),
        detail: FILE_CHANGED.into(),
    };
    let current = match std::fs::read(&full) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(changed()),
        Err(e) => return Err(e.into()),
    };
    if content_hash(&current) != loaded_hash {
        return Err(changed());
    }
    let name = full
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = full.with_file_name(format!(".{name}.tabular-resolve-{}", std::process::id()));
    let write = || -> std::io::Result<()> {
        std::fs::write(&tmp, text.as_bytes())?;
        // Pertahankan izin file asli (mis. bit eksekusi skrip).
        if let Ok(meta) = std::fs::metadata(&full) {
            std::fs::set_permissions(&tmp, meta.permissions())?;
        }
        std::fs::rename(&tmp, &full)
    };
    if let Err(e) = write() {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.into());
    }
    run(repo, &["add", "--", path])
}

/// Ambil seluruh isi satu sisi (`checkout --ours|--theirs`), lalu `git add`.
pub fn take_side(repo: &Path, path: &str, side: Side) -> Result<(), GitError> {
    let flag = match side {
        Side::Ours => "--ours",
        Side::Theirs => "--theirs",
    };
    run(repo, &["checkout", flag, "--", path])?;
    run(repo, &["add", "--", path])
}

/// Konflik modify/delete: pertahankan file di working tree.
pub fn keep_file(repo: &Path, path: &str) -> Result<(), GitError> {
    run(repo, &["add", "--", path])
}

/// Konflik modify/delete: hapus file.
pub fn delete_file(repo: &Path, path: &str) -> Result<(), GitError> {
    run(repo, &["rm", "--quiet", "--", path])
}

/// Nama sisi "ours"/"theirs" per operasi. Saat rebase keduanya tertukar:
/// "ours" adalah branch tujuan, "theirs" commit milik pengguna.
pub fn side_labels(state: RepoState) -> (&'static str, &'static str) {
    match state {
        RepoState::Merging => ("Current branch", "Incoming branch"),
        RepoState::Rebasing => ("Upstream (rebasing onto)", "Your commit"),
        RepoState::CherryPicking => ("Current branch", "Picked commit"),
        RepoState::Reverting => ("Current branch", "Reverted commit"),
        RepoState::Clean => ("Current", "Incoming"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MERGE: &str = "a\n<<<<<<< HEAD\nx\n=======\ny\n>>>>>>> feat\nb\n";

    #[test]
    fn parses_merge_style_block() {
        let doc = ConflictDoc::parse(MERGE).expect("parse");
        assert_eq!(doc.segments.len(), 3);
        let Segment::Conflict(b) = &doc.segments[1] else {
            panic!("bukan blok: {:?}", doc.segments[1]);
        };
        assert_eq!(b.ours, "x\n");
        assert_eq!(b.theirs, "y\n");
        assert_eq!(b.ours_label, "HEAD");
        assert_eq!(b.theirs_label, "feat");
        assert_eq!(b.start_line, 2);
        assert_eq!(b.base, None);
    }

    #[test]
    fn parses_diff3_base() {
        let doc = ConflictDoc::parse(
            "a\n<<<<<<< HEAD\nx\n||||||| base\nw\n=======\ny\n>>>>>>> feat\nb\n",
        )
        .expect("parse");
        let b = doc.blocks().next().expect("blok");
        assert_eq!(b.base.as_deref(), Some("w\n"));
        assert_eq!(b.ours, "x\n");
        assert_eq!(b.theirs, "y\n");
    }

    #[test]
    fn render_choices() {
        let doc = ConflictDoc::parse(MERGE).expect("parse");
        let r = |c: Resolution| doc.render(&[c]);
        assert_eq!(r(Resolution::Ours).as_deref(), Some("a\nx\nb\n"));
        assert_eq!(
            r(Resolution::OursThenTheirs).as_deref(),
            Some("a\nx\ny\nb\n")
        );
        assert_eq!(
            r(Resolution::TheirsThenOurs).as_deref(),
            Some("a\ny\nx\nb\n")
        );
        assert_eq!(
            r(Resolution::Custom("z\n".into())).as_deref(),
            Some("a\nz\nb\n")
        );
        assert_eq!(r(Resolution::Base).as_deref(), Some("a\nb\n"));
        assert_eq!(r(Resolution::Unresolved), None);
        assert_eq!(doc.render(&[]), None);
    }

    #[test]
    fn render_keeps_crlf_and_eof() {
        let doc = ConflictDoc::parse("a\r\n<<<<<<< HEAD\r\nx\r\n=======\r\ny\r\n>>>>>>> t\r\nb")
            .expect("parse");
        assert_eq!(
            doc.render(&[Resolution::Theirs]).as_deref(),
            Some("a\r\ny\r\nb")
        );
        assert_eq!(
            doc.blocks().next().map(|b| b.theirs_label.as_str()),
            Some("t")
        );
    }

    #[test]
    fn separator_outside_block_is_text() {
        let doc = ConflictDoc::parse("| a |\n=======\n").expect("parse");
        assert_eq!(doc.segments, vec![Segment::Text("| a |\n=======\n".into())]);
        // Delapan karakter atau tanpa spasi bukan penanda.
        let doc = ConflictDoc::parse("<<<<<<<< x\n<<<<<<<x\n").expect("parse");
        assert_eq!(doc.block_count(), 0);
    }

    #[test]
    fn unterminated_block_errors() {
        assert_eq!(
            ConflictDoc::parse("<<<<<<< HEAD\nx\n"),
            Err(ConflictParseError::Unterminated(1))
        );
        assert_eq!(
            ConflictDoc::parse("a\n>>>>>>> x\n"),
            Err(ConflictParseError::Unexpected(2))
        );
    }

    #[test]
    fn two_blocks_counted() {
        let doc = ConflictDoc::parse(&format!("{MERGE}{MERGE}")).expect("parse");
        assert_eq!(doc.block_count(), 2);
        assert_eq!(
            doc.render(&[Resolution::Ours, Resolution::Theirs])
                .as_deref(),
            Some("a\nx\nb\na\ny\nb\n")
        );
    }

    mod repo {
        use super::super::*;
        use crate::git::status;
        use crate::git::test_support::{commit_file, git, git_code, temp_repo};

        /// Branch awal repo (nama default tergantung versi git).
        fn head_branch(r: &Path) -> String {
            git(r, &["rev-parse", "--abbrev-ref", "HEAD"])
                .trim()
                .to_string()
        }

        /// `feat` mengubah b → B1, branch awal b → B2, lalu merge gagal.
        fn make_conflict(r: &Path) -> String {
            commit_file(r, "f.txt", "a\nb\nc\n", "base");
            let main = head_branch(r);
            git(r, &["checkout", "-q", "-b", "feat"]);
            commit_file(r, "f.txt", "a\nB1\nc\n", "feat");
            git(r, &["checkout", "-q", &main]);
            commit_file(r, "f.txt", "a\nB2\nc\n", "main");
            let (_, code) = git_code(r, &["-c", "merge.conflictStyle=merge", "merge", "feat"]);
            assert_ne!(code, 0, "merge harus konflik");
            "f.txt".to_string()
        }

        fn loaded(r: &Path, path: &str) -> (ConflictDoc, u64) {
            match load(r, path).expect("load") {
                ConflictContent::Text { doc, hash } => (doc, hash),
                other => panic!("bukan teks: {other:?}"),
            }
        }

        #[test]
        fn load_finds_one_block() {
            let Some(repo) = temp_repo("c-load") else {
                return;
            };
            let path = make_conflict(&repo.0);
            let (doc, _) = loaded(&repo.0, &path);
            assert_eq!(doc.block_count(), 1);
            assert!(matches!(
                load(&repo.0, "nope.txt").expect("load"),
                ConflictContent::Missing
            ));
        }

        #[test]
        fn save_resolves_and_stages() {
            let Some(repo) = temp_repo("c-save") else {
                return;
            };
            let r = &repo.0;
            let path = make_conflict(r);
            let (doc, hash) = loaded(r, &path);
            let text = doc.render(&[Resolution::Theirs]).expect("render");
            save_resolved(r, &path, &text, hash).expect("save");
            assert!(status::read(r).expect("status").conflicted.is_empty());
            assert_eq!(git(r, &["show", ":f.txt"]), "a\nB1\nc\n");
        }

        #[test]
        fn save_refuses_changed_file() {
            let Some(repo) = temp_repo("c-changed") else {
                return;
            };
            let r = &repo.0;
            let path = make_conflict(r);
            let (doc, hash) = loaded(r, &path);
            std::fs::write(r.join(&path), "edited elsewhere\n").expect("write");
            let text = doc.render(&[Resolution::Ours]).expect("render");
            let err = save_resolved(r, &path, &text, hash).expect_err("changed");
            assert!(err.to_string().contains(FILE_CHANGED), "{err}");
            assert_eq!(
                std::fs::read_to_string(r.join(&path)).expect("read"),
                "edited elsewhere\n"
            );
        }

        #[test]
        fn take_side_ours() {
            let Some(repo) = temp_repo("c-ours") else {
                return;
            };
            let r = &repo.0;
            let path = make_conflict(r);
            take_side(r, &path, Side::Ours).expect("ours");
            assert_eq!(git(r, &["show", ":f.txt"]), "a\nB2\nc\n");
            assert!(status::read(r).expect("status").conflicted.is_empty());
        }

        /// `feat` menghapus f.txt, branch awal mengubahnya.
        fn make_modify_delete(r: &Path) {
            commit_file(r, "f.txt", "a\n", "base");
            let main = head_branch(r);
            git(r, &["checkout", "-q", "-b", "feat"]);
            git(r, &["rm", "-q", "f.txt"]);
            git(r, &["commit", "-q", "-m", "del"]);
            git(r, &["checkout", "-q", &main]);
            commit_file(r, "f.txt", "a2\n", "mod");
            let (_, code) = git_code(r, &["merge", "feat"]);
            assert_ne!(code, 0, "merge harus konflik");
        }

        #[test]
        fn keep_or_delete_resolves() {
            let Some(repo) = temp_repo("c-del") else {
                return;
            };
            let r = &repo.0;
            make_modify_delete(r);
            let st = status::read(r).expect("status");
            assert_eq!(
                st.conflict_kinds.get("f.txt"),
                Some(&status::ConflictKind::DeletedByThem)
            );
            delete_file(r, "f.txt").expect("delete");
            assert!(status::read(r).expect("status").conflicted.is_empty());
            assert!(!r.join("f.txt").exists());

            let Some(repo2) = temp_repo("c-keep") else {
                return;
            };
            let r2 = &repo2.0;
            make_modify_delete(r2);
            keep_file(r2, "f.txt").expect("keep");
            assert!(status::read(r2).expect("status").conflicted.is_empty());
            assert_eq!(git(r2, &["show", ":f.txt"]), "a2\n");
        }
    }

    #[test]
    fn side_labels_follow_operation() {
        assert_eq!(
            side_labels(RepoState::Merging),
            ("Current branch", "Incoming branch")
        );
        assert_eq!(
            side_labels(RepoState::Rebasing),
            ("Upstream (rebasing onto)", "Your commit")
        );
        assert_eq!(
            side_labels(RepoState::CherryPicking),
            ("Current branch", "Picked commit")
        );
        assert_eq!(
            side_labels(RepoState::Reverting),
            ("Current branch", "Reverted commit")
        );
        assert_eq!(side_labels(RepoState::Clean), ("Current", "Incoming"));
    }
}
