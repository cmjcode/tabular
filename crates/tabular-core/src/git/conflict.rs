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
    /// Panjang penanda pembuka (7, atau lebih untuk `conflict-marker-size`
    /// dan konflik bersarang). `|`, `=` dan `>` blok ini harus sama panjang.
    pub marker_len: usize,
    /// Akhir baris penanda pembuka (`"\r\n"` atau `"\n"`).
    pub eol: String,
    /// Blok adalah segmen terakhir file.
    pub at_eof: bool,
    /// Versi stage sisi ini tidak berakhir dengan newline (hanya berarti bila
    /// `at_eof`). Git selalu menambah newline sebelum penanda, jadi info ini
    /// diambil dari index saat [`load`].
    pub ours_no_eol: bool,
    pub base_no_eol: bool,
    pub theirs_no_eol: bool,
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

/// Penanda konflik di awal baris: 7 karakter sama atau lebih diikuti spasi,
/// `\r`, `\n` atau akhir teks. Mengembalikan karakter, panjang, dan label.
fn marker(line: &str) -> Option<(u8, usize, String)> {
    let b = line.as_bytes();
    let c = *b.first()?;
    if !matches!(c, b'<' | b'|' | b'=' | b'>') {
        return None;
    }
    let len = b.iter().take_while(|x| **x == c).count();
    if len < 7 {
        return None;
    }
    match b.get(len) {
        None | Some(b' ' | b'\r' | b'\n') => Some((c, len, line[len..].trim().to_string())),
        _ => None,
    }
}

/// Baris yang diawali 7+ `<` atau `>` (penanda yang tidak terbaca).
fn looks_like_marker(line: &str) -> bool {
    let b = line.as_bytes();
    match b.first() {
        Some(&c @ (b'<' | b'>')) => b.iter().take_while(|x| **x == c).count() >= 7,
        _ => false,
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
                    Some((b'<', len, label)) => {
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
                                marker_len: len,
                                eol: if line.ends_with("\r\n") { "\r\n" } else { "\n" }.to_string(),
                                at_eof: false,
                                ours_no_eol: false,
                                base_no_eol: false,
                                theirs_no_eol: false,
                            },
                            Part::Ours,
                        ));
                    }
                    Some((b'>', _, _)) => return Err(ConflictParseError::Unexpected(n)),
                    // `=======`/`|||||||` di luar blok hanyalah teks biasa.
                    _ => plain.push_str(line),
                }
                continue;
            };
            // Di dalam blok hanya penanda sepanjang penanda pembuka yang
            // berlaku; panjang lain (konflik bersarang) adalah isi.
            let mark = mark.filter(|(_, len, _)| *len == block.marker_len);
            match (mark, *part) {
                (Some((b'<', _, _)), _) => return Err(ConflictParseError::Unexpected(n)),
                (Some((b'|', _, _)), Part::Ours) => {
                    block.base = Some(String::new());
                    *part = Part::Base;
                }
                (Some((b'=', _, _)), Part::Ours | Part::Base) => *part = Part::Theirs,
                (Some((b'>', _, _)), Part::Ours | Part::Base) => {
                    return Err(ConflictParseError::Unexpected(n));
                }
                (Some((b'>', _, label)), Part::Theirs) => {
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
        if let Some(Segment::Conflict(b)) = segments.last_mut() {
            b.at_eof = true;
        }
        Ok(ConflictDoc { segments })
    }

    /// Ada baris teks biasa yang mirip penanda (`<<<<<<<`/`>>>>>>>` yang
    /// tidak terbaca). File seperti ini tidak boleh ditandai selesai apa adanya.
    pub fn has_stray_markers(&self) -> bool {
        self.segments.iter().any(|s| match s {
            Segment::Text(t) => t.split_inclusive('\n').any(looks_like_marker),
            Segment::Conflict(_) => false,
        })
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

/// Samakan akhir baris teks ketikan dengan akhir baris blok (file CRLF tetap
/// CRLF walau editor memberi `\n`).
fn normalize_eol(text: &str, eol: &str) -> String {
    if eol == "\r\n" {
        text.replace("\r\n", "\n").replace('\n', "\r\n")
    } else {
        text.to_string()
    }
}

/// Teks hasil satu blok; `None` untuk `Unresolved`. Hasil yang tidak kosong
/// selalu diakhiri akhir baris blok, supaya baris sesudah blok tidak
/// tersambung, kecuali blok di akhir file yang sisinya memang tanpa newline
/// akhir.
pub fn resolve_block(b: &ConflictBlock, choice: &Resolution) -> Option<String> {
    let base = b.base.as_deref().unwrap_or("");
    let (parts, no_eol): (Vec<&str>, bool) = match choice {
        Resolution::Unresolved => return None,
        Resolution::Ours => (vec![&b.ours], b.ours_no_eol),
        Resolution::Theirs => (vec![&b.theirs], b.theirs_no_eol),
        Resolution::OursThenTheirs => (vec![&b.ours, &b.theirs], b.theirs_no_eol),
        Resolution::TheirsThenOurs => (vec![&b.theirs, &b.ours], b.ours_no_eol),
        Resolution::Base => (vec![base], b.base_no_eol),
        Resolution::Custom(s) => {
            let mut out = normalize_eol(s, &b.eol);
            let keep_as_typed = b.at_eof && b.ours_no_eol && b.theirs_no_eol;
            if !out.is_empty() && !out.ends_with('\n') && !keep_as_typed {
                out.push_str(&b.eol);
            }
            return Some(out);
        }
    };
    let mut out = String::new();
    for p in parts.into_iter().filter(|p| !p.is_empty()) {
        if !out.is_empty() && !out.ends_with('\n') {
            out.push_str(&b.eol);
        }
        out.push_str(p);
    }
    if out.is_empty() {
        return Some(out);
    }
    if b.at_eof && no_eol {
        let trimmed = out
            .strip_suffix('\n')
            .map(|t| t.strip_suffix('\r').unwrap_or(t));
        if let Some(t) = trimmed {
            out.truncate(t.len());
        }
    } else if !out.ends_with('\n') {
        out.push_str(&b.eol);
    }
    Some(out)
}

/// Sisi-sisi yang diparse tidak cocok dengan versi di index.
pub const AMBIGUOUS: &str = "Tabular cannot tell the sides of this conflict apart (a side contains a line that looks like a conflict marker). Open it in the diff view.";

fn without_cr(s: &str) -> String {
    s.replace('\r', "")
}

/// `side` (teks satu sisi blok) memang ada di versi stage-nya.
fn side_in_stage(stage: &str, side: &str, at_eof: bool) -> bool {
    let (stage, side) = (without_cr(stage), without_cr(side));
    stage.contains(&side) || (at_eof && stage.ends_with(side.strip_suffix('\n').unwrap_or(&side)))
}

/// Ada baris di `text` yang persis penanda `|`/`=` sepanjang `len`.
fn has_separator_line(text: &str, len: usize) -> bool {
    text.split_inclusive('\n')
        .any(|l| matches!(marker(l), Some((b'=' | b'|', n, _)) if n == len))
}

/// Cocokkan blok hasil parse dengan versi stage 1/2/3 (`None` bila stage itu
/// tidak ada). Sisi "theirs" yang tidak ada di stage 3 berarti baris
/// `=======` di dalam isi sisi terbaca sebagai pemisah: tolak dengan
/// [`AMBIGUOUS`]. Tanpa stage 3, baris mirip pemisah di sisi itu juga ditolak.
/// Sekaligus mengisi info "tanpa newline akhir" untuk blok di akhir file.
pub fn check_against_stages(
    doc: &mut ConflictDoc,
    base: Option<&str>,
    ours: Option<&str>,
    theirs: Option<&str>,
) -> Result<(), GitError> {
    let no_eol = |stage: Option<&str>| stage.is_some_and(|s| !s.is_empty() && !s.ends_with('\n'));
    for seg in &mut doc.segments {
        let Segment::Conflict(b) = seg else {
            continue;
        };
        let ours_ok = ours.is_none_or(|o| side_in_stage(o, &b.ours, b.at_eof));
        let theirs_ok = match theirs {
            Some(t) => side_in_stage(t, &b.theirs, b.at_eof),
            None => !has_separator_line(&b.theirs, b.marker_len),
        };
        if !ours_ok || !theirs_ok {
            return Err(GitError::Parse(AMBIGUOUS.into()));
        }
        if b.at_eof {
            b.ours_no_eol = no_eol(ours);
            b.base_no_eol = no_eol(base);
            b.theirs_no_eol = no_eol(theirs);
        }
    }
    Ok(())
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
    let mut doc = ConflictDoc::parse(&text).map_err(|e| GitError::Parse(e.to_string()))?;
    if doc.block_count() > 0 {
        let stage = |n: u8| cli::run_text(repo, &["show", &format!(":{n}:{path}")]).ok();
        let (base, ours, theirs) = (stage(1), stage(2), stage(3));
        check_against_stages(
            &mut doc,
            base.as_deref(),
            ours.as_deref(),
            theirs.as_deref(),
        )?;
    }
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
    run(repo, &["add", "--", path]).map_err(|e| GitError::Command {
        action: STAGE_ACTION.into(),
        detail: e.to_string(),
    })
}

/// `action` error bila file sudah ditulis tetapi `git add` gagal.
pub const STAGE_ACTION: &str = "add (file saved)";

/// Pesan bila file sudah tidak konflik lagi (tab basi).
pub const NOT_CONFLICTED: &str =
    "This file is no longer in conflict. The conflict view was reloaded.";

/// Tolak aksi seluruh file bila `path` sudah tidak punya entri unmerged di
/// index (mis. sudah diselesaikan di tempat lain); jika tidak, `checkout
/// --ours` dkk. bisa menimpa isi working tree yang sudah diedit.
fn ensure_conflicted(repo: &Path, path: &str) -> Result<(), GitError> {
    let spec = format!(":(literal){path}");
    let out = cli::run_text(repo, &["ls-files", "-u", "--", &spec])?;
    if out.trim().is_empty() {
        return Err(GitError::Command {
            action: "resolve".into(),
            detail: NOT_CONFLICTED.into(),
        });
    }
    Ok(())
}

/// Ambil seluruh isi satu sisi (`checkout --ours|--theirs`), lalu `git add`.
pub fn take_side(repo: &Path, path: &str, side: Side) -> Result<(), GitError> {
    ensure_conflicted(repo, path)?;
    let flag = match side {
        Side::Ours => "--ours",
        Side::Theirs => "--theirs",
    };
    run(repo, &["checkout", flag, "--", path])?;
    run(repo, &["add", "--", path])
}

/// Konflik modify/delete: pertahankan file di working tree.
pub fn keep_file(repo: &Path, path: &str) -> Result<(), GitError> {
    ensure_conflicted(repo, path)?;
    run(repo, &["add", "--", path])
}

/// Konflik modify/delete (atau file yang sudah hilang dari working tree):
/// hapus file dan tandai selesai.
pub fn delete_file(repo: &Path, path: &str) -> Result<(), GitError> {
    ensure_conflicted(repo, path)?;
    run(repo, &["rm", "--quiet", "--", path])
}

/// Nama sisi "ours"/"theirs" per operasi. Saat rebase keduanya tertukar:
/// "ours" adalah branch tujuan, "theirs" commit milik pengguna.
pub fn side_labels(state: RepoState) -> (&'static str, &'static str) {
    match state {
        RepoState::Merging => ("Current branch", "Incoming branch"),
        RepoState::Rebasing => ("Upstream (rebasing onto)", "Your commit"),
        RepoState::CherryPicking => ("Current branch", "Picked commit"),
        // Revert menerapkan kebalikan commit: "theirs" adalah induk commit itu.
        RepoState::Reverting => ("Current branch", "Before the reverted commit"),
        RepoState::Clean => ("Current", "Incoming"),
    }
}

/// Huruf pertama kecil, untuk nama sisi di tengah kalimat.
pub fn lower_first(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_lowercase().chain(c).collect(),
        None => String::new(),
    }
}

/// Tombol pilihan per blok, dengan nama sisi sesuai operasi.
pub fn choice_labels((ours, theirs): (&str, &str)) -> Vec<(String, Resolution)> {
    let (o, t) = (lower_first(ours), lower_first(theirs));
    vec![
        (format!("Accept {o}"), Resolution::Ours),
        (format!("Accept {t}"), Resolution::Theirs),
        ("Accept both".to_string(), Resolution::OursThenTheirs),
        (format!("Both, {t} first"), Resolution::TheirsThenOurs),
    ]
}

/// Nama sisi untuk aksi seluruh file.
pub fn side_name<'a>(side: Side, (ours, theirs): (&'a str, &'a str)) -> &'a str {
    match side {
        Side::Ours => ours,
        Side::Theirs => theirs,
    }
}

/// Label jenis konflik dengan nama sisi sesuai operasi (bukan "us/them").
pub fn kind_label(kind: super::status::ConflictKind, (ours, theirs): (&str, &str)) -> String {
    use super::status::ConflictKind as K;
    let (o, t) = (lower_first(ours), lower_first(theirs));
    match kind {
        K::BothModified => "Changed on both sides".to_string(),
        K::BothAdded => "Added on both sides".to_string(),
        K::BothDeleted => "Deleted on both sides".to_string(),
        K::DeletedByUs => format!("Deleted in {o}"),
        K::DeletedByThem => format!("Deleted in {t}"),
        K::AddedByUs => format!("Added only in {o}"),
        K::AddedByThem => format!("Added only in {t}"),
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
        // Tanpa spasi sesudahnya bukan penanda.
        let doc = ConflictDoc::parse("<<<<<<<x\n").expect("parse");
        assert_eq!(doc.block_count(), 0);
    }

    #[test]
    fn long_markers_parse() {
        let doc =
            ConflictDoc::parse("a\n<<<<<<<<<<<< HEAD\nx\n============\ny\n>>>>>>>>>>>> feat\n")
                .expect("parse");
        let b = doc.blocks().next().expect("blok");
        assert_eq!((b.ours.as_str(), b.theirs.as_str()), ("x\n", "y\n"));
        assert_eq!(b.marker_len, 12);
        assert!(!doc.has_stray_markers());
    }

    #[test]
    fn other_marker_length_inside_block_is_content() {
        let doc = ConflictDoc::parse("<<<<<<<< HEAD\nx\n=======\ny\n========\nz\n>>>>>>>> t\n")
            .expect("parse");
        let b = doc.blocks().next().expect("blok");
        assert_eq!(b.ours, "x\n=======\ny\n");
        assert_eq!(b.theirs, "z\n");
    }

    #[test]
    fn stray_markers_detected() {
        let doc = ConflictDoc::parse("a\n<<<<<<<x\nb\n>>>>>>>>y\n").expect("parse");
        assert_eq!(doc.block_count(), 0);
        assert!(doc.has_stray_markers());
        assert!(
            !ConflictDoc::parse("a\n<<<b\n")
                .expect("parse")
                .has_stray_markers()
        );
    }

    #[test]
    fn custom_text_gets_line_ending() {
        let doc = ConflictDoc::parse(MERGE).expect("parse");
        assert_eq!(
            doc.render(&[Resolution::Custom("z".into())]).as_deref(),
            Some("a\nz\nb\n")
        );
        let crlf = ConflictDoc::parse("a\r\n<<<<<<< H\r\nx\r\n=======\r\ny\r\n>>>>>>> t\r\nb\r\n")
            .expect("parse");
        assert_eq!(
            crlf.render(&[Resolution::Custom("z\nw".into())]).as_deref(),
            Some("a\r\nz\r\nw\r\nb\r\n")
        );
    }

    #[test]
    fn eof_block_keeps_missing_final_newline() {
        let mut doc =
            ConflictDoc::parse("a\n<<<<<<< HEAD\nx\n=======\ny\n>>>>>>> t\n").expect("parse");
        check_against_stages(&mut doc, Some("a\nw"), Some("a\nx"), Some("a\ny\n")).expect("cek");
        assert_eq!(doc.render(&[Resolution::Ours]).as_deref(), Some("a\nx"));
        assert_eq!(doc.render(&[Resolution::Theirs]).as_deref(), Some("a\ny\n"));
        assert_eq!(
            doc.render(&[Resolution::TheirsThenOurs]).as_deref(),
            Some("a\ny\nx")
        );
        assert_eq!(
            doc.render(&[Resolution::OursThenTheirs]).as_deref(),
            Some("a\nx\ny\n")
        );
    }

    #[test]
    fn separator_inside_side_is_rejected() {
        // Sisi current berisi baris `=======` sendiri.
        let text = "<<<<<<< HEAD\nx\n=======\nq\n=======\ny\n>>>>>>> t\n";
        let mut doc = ConflictDoc::parse(text).expect("parse");
        let err = check_against_stages(&mut doc, None, Some("x\n=======\nq\n"), Some("y\n"))
            .expect_err("ambigu");
        assert!(err.to_string().contains(AMBIGUOUS), "{err}");
        let mut doc = ConflictDoc::parse(text).expect("parse");
        assert!(check_against_stages(&mut doc, None, None, None).is_err());
        // Baris `=======` yang memang ada di sisi incoming tidak ditolak.
        let mut doc = ConflictDoc::parse(text).expect("parse");
        check_against_stages(&mut doc, None, Some("x\n"), Some("q\n=======\ny\n")).expect("ok");
    }

    #[test]
    fn labels_name_the_sides() {
        let rebase = side_labels(RepoState::Rebasing);
        let labels: Vec<String> = choice_labels(rebase).into_iter().map(|(l, _)| l).collect();
        assert_eq!(
            labels,
            vec![
                "Accept upstream (rebasing onto)",
                "Accept your commit",
                "Accept both",
                "Both, your commit first"
            ]
        );
        let merge = side_labels(RepoState::Merging);
        assert_eq!(choice_labels(merge)[1].0, "Accept incoming branch");
        let pick = side_labels(RepoState::CherryPicking);
        assert_eq!(choice_labels(pick)[1].0, "Accept picked commit");
        let revert = side_labels(RepoState::Reverting);
        assert_eq!(
            choice_labels(revert)[1].0,
            "Accept before the reverted commit"
        );
        assert_eq!(side_name(Side::Ours, rebase), "Upstream (rebasing onto)");
        use crate::git::status::ConflictKind as K;
        assert_eq!(
            kind_label(K::DeletedByUs, rebase),
            "Deleted in upstream (rebasing onto)"
        );
        assert_eq!(
            kind_label(K::DeletedByThem, merge),
            "Deleted in incoming branch"
        );
        assert_eq!(
            kind_label(K::AddedByThem, pick),
            "Added only in picked commit"
        );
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

        #[test]
        fn marker_size_attribute_conflict_loads() {
            let Some(repo) = temp_repo("c-size") else {
                return;
            };
            let r = &repo.0;
            commit_file(r, ".gitattributes", "* conflict-marker-size=12\n", "attr");
            let path = make_conflict(r);
            let (doc, _) = loaded(r, &path);
            assert_eq!(doc.block_count(), 1);
            assert!(!doc.has_stray_markers());
        }

        /// rename/rename (1to2): f → h di branch awal, f → g di `feat`.
        fn make_rename_rename(r: &Path) {
            commit_file(r, "f", "l1\nl2\nl3\n", "base");
            let main = head_branch(r);
            git(r, &["checkout", "-q", "-b", "feat"]);
            git(r, &["mv", "f", "g"]);
            std::fs::write(r.join("g"), "l1\nX\nl3\n").expect("write");
            git(r, &["commit", "-q", "-am", "g"]);
            git(r, &["checkout", "-q", &main]);
            git(r, &["mv", "f", "h"]);
            std::fs::write(r.join("h"), "l1\nY\nl3\n").expect("write");
            git(r, &["commit", "-q", "-am", "h"]);
            let (_, code) = git_code(r, &["-c", "merge.conflictStyle=merge", "merge", "feat"]);
            assert_ne!(code, 0, "merge harus konflik");
        }

        #[test]
        fn rename_rename_files_have_blocks() {
            let Some(repo) = temp_repo("c-rr") else {
                return;
            };
            let r = &repo.0;
            make_rename_rename(r);
            let st = status::read(r).expect("status");
            assert!(st.conflict_kinds.get("g").is_some_and(|k| !k.has_markers()));
            let (doc, _) = loaded(r, "g");
            assert_eq!(doc.block_count(), 1, "{doc:?}");
            // f: dihapus di kedua sisi (DD) dan tidak ada di working tree.
            assert_eq!(
                st.conflict_kinds.get("f"),
                Some(&status::ConflictKind::BothDeleted)
            );
            assert!(matches!(
                load(r, "f").expect("load"),
                ConflictContent::Missing
            ));
            delete_file(r, "f").expect("delete DD");
            assert!(
                !status::read(r)
                    .expect("status")
                    .conflict_kinds
                    .contains_key("f")
            );
        }

        #[test]
        fn delete_file_removed_by_hand() {
            let Some(repo) = temp_repo("c-gone") else {
                return;
            };
            let r = &repo.0;
            make_modify_delete(r);
            std::fs::remove_file(r.join("f.txt")).expect("rm");
            delete_file(r, "f.txt").expect("delete");
            assert!(status::read(r).expect("status").conflicted.is_empty());
        }

        #[test]
        fn whole_actions_refuse_stale_file() {
            let Some(repo) = temp_repo("c-stale") else {
                return;
            };
            let r = &repo.0;
            let path = make_conflict(r);
            std::fs::write(r.join(&path), "mine\n").expect("write");
            git(r, &["add", "--", &path]);
            for res in [
                take_side(r, &path, Side::Ours),
                keep_file(r, &path),
                delete_file(r, &path),
            ] {
                let err = res.expect_err("basi");
                assert!(err.to_string().contains(NOT_CONFLICTED), "{err}");
            }
            assert_eq!(
                std::fs::read_to_string(r.join(&path)).expect("read"),
                "mine\n"
            );
        }

        #[test]
        fn save_reports_stage_failure() {
            let Some(repo) = temp_repo("c-lock") else {
                return;
            };
            let r = &repo.0;
            let path = make_conflict(r);
            let (doc, hash) = loaded(r, &path);
            let text = doc.render(&[Resolution::Theirs]).expect("render");
            let lock = r.join(".git").join("index.lock");
            std::fs::write(&lock, "").expect("lock");
            let err = save_resolved(r, &path, &text, hash).expect_err("add gagal");
            let _ = std::fs::remove_file(&lock);
            assert!(
                matches!(&err, GitError::Command { action, .. } if action == STAGE_ACTION),
                "{err:?}"
            );
            assert_eq!(std::fs::read_to_string(r.join(&path)).expect("read"), text);
        }

        #[test]
        fn eof_without_newline_survives_accept() {
            let Some(repo) = temp_repo("c-eof") else {
                return;
            };
            let r = &repo.0;
            commit_file(r, "f.txt", "a\nb", "base");
            let main = head_branch(r);
            git(r, &["checkout", "-q", "-b", "feat"]);
            commit_file(r, "f.txt", "a\nB1", "feat");
            git(r, &["checkout", "-q", &main]);
            commit_file(r, "f.txt", "a\nB2", "main");
            let (_, code) = git_code(r, &["-c", "merge.conflictStyle=merge", "merge", "feat"]);
            assert_ne!(code, 0);
            let (doc, _) = loaded(r, "f.txt");
            assert_eq!(doc.render(&[Resolution::Theirs]).as_deref(), Some("a\nB1"));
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
            ("Current branch", "Before the reverted commit")
        );
        assert_eq!(side_labels(RepoState::Clean), ("Current", "Incoming"));
    }
}
