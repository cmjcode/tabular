//! Model patch unified satu file (hunk dan baris) dan pembangun patch
//! parsial dari pilihan hunk/baris, mengikuti aturan git-gui.

use std::collections::BTreeSet;

/// Penanda baris tanpa newline di akhir file.
const NO_NEWLINE: &str = "\\ No newline at end of file";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineKind {
    Context,
    Removed,
    Added,
}

/// Satu baris di dalam hunk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HunkLine {
    pub kind: LineKind,
    /// Teks tanpa prefiks ` `/`-`/`+`; `\r` dipertahankan.
    pub text: String,
    /// Diikuti penanda `\ No newline at end of file`.
    pub no_newline: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hunk {
    pub old_start: u32,
    pub old_len: u32,
    pub new_start: u32,
    pub new_len: u32,
    /// Teks setelah `@@` kedua (mis. `" fn z"`), boleh kosong.
    pub section: String,
    /// Baris header `@@ ... @@` asli, untuk tampilan.
    pub raw_header: String,
    pub lines: Vec<HunkLine>,
}

/// Patch satu file: baris header (`diff --git`, `index`, `---`, `+++`,
/// mode, rename) dan hunk-hunknya.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilePatch {
    pub header: Vec<String>,
    pub hunks: Vec<Hunk>,
    pub binary: bool,
}

/// Posisi satu baris: indeks hunk dan indeks di `Hunk::lines`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LineSel {
    pub hunk: usize,
    pub line: usize,
}

/// Bagian patch yang dipilih pengguna.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pick {
    /// Semua baris +/- di satu hunk.
    Hunk(usize),
    Lines(BTreeSet<LineSel>),
}

/// Forward = stage (diterapkan ke sisi lama dengan `--cached`); Reverse =
/// unstage/discard (diterapkan dengan `-R` ke sisi baru).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Forward,
    Reverse,
}

/// Alasan sebuah diff tidak mendukung stage per baris.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PartialBlock {
    Binary,
    Rename,
    Untracked,
    NotUtf8,
    /// Diff berisi lebih dari satu entri file (mis. file diganti symlink).
    MultiFile,
}

impl PartialBlock {
    pub fn reason(self) -> &'static str {
        match self {
            Self::Binary => "Binary files can only be staged as a whole.",
            Self::Rename => "Renamed files can only be unstaged as a whole.",
            Self::Untracked => "Stage the new file first, then pick lines in Staged Changes.",
            Self::NotUtf8 => "This file is not UTF-8 text; stage it as a whole.",
            Self::MultiFile => {
                "This change (for example a file replaced by a symlink) can only be staged as a whole."
            }
        }
    }
}

/// Parse `@@ -a[,b] +c[,d] @@ section`.
fn parse_hunk_header(line: &str) -> Option<Hunk> {
    let rest = line.strip_prefix("@@ -")?;
    let (old, rest) = rest.split_once(' ')?;
    let rest = rest.strip_prefix('+')?;
    let (new, rest) = rest.split_once(' ')?;
    let section = rest.strip_prefix("@@")?.to_string();
    let range = |s: &str| -> Option<(u32, u32)> {
        match s.split_once(',') {
            Some((a, b)) => Some((a.parse().ok()?, b.parse().ok()?)),
            None => Some((s.parse().ok()?, 1)),
        }
    };
    let (old_start, old_len) = range(old)?;
    let (new_start, new_len) = range(new)?;
    Some(Hunk {
        old_start,
        old_len,
        new_start,
        new_len,
        section,
        raw_header: line.to_string(),
        lines: Vec::new(),
    })
}

/// Start sisi lain sebuah hunk dari start sisi dasar; aturan git: start menunjuk baris sebelum sisipan
/// bila panjangnya nol.
fn mirror_start(base_start: u32, base_len: u32, other_len: u32, shift: i64) -> u32 {
    let adjust: i64 = match (base_len == 0, other_len == 0) {
        (true, false) => 1,
        (false, true) => -1,
        _ => 0,
    };
    (i64::from(base_start) + shift + adjust).max(0) as u32
}

impl FilePatch {
    fn empty() -> Self {
        Self {
            header: Vec::new(),
            hunks: Vec::new(),
            binary: false,
        }
    }

    /// Satu entri per `diff --git`; teks tanpa header (patch sintetis file
    /// untracked) menjadi satu entri. Baris dipisah pada `\n` saja.
    pub fn parse(raw: &str) -> Vec<FilePatch> {
        let mut out: Vec<FilePatch> = Vec::new();
        let mut cur: Option<FilePatch> = None;
        // Sisa baris lama/baru di hunk yang sedang dibaca.
        let (mut rem_old, mut rem_new) = (0u32, 0u32);
        let body = raw.strip_suffix('\n').unwrap_or(raw);
        if body.is_empty() {
            return out;
        }
        for line in body.split('\n') {
            let in_hunk = rem_old > 0 || rem_new > 0;
            if !in_hunk && line.starts_with("diff --git") {
                out.extend(cur.take());
                let mut p = FilePatch::empty();
                p.header.push(line.to_string());
                cur = Some(p);
                continue;
            }
            let p = cur.get_or_insert_with(FilePatch::empty);
            if in_hunk {
                let (kind, text) = match line.as_bytes().first() {
                    Some(b'+') => (LineKind::Added, &line[1..]),
                    Some(b'-') => (LineKind::Removed, &line[1..]),
                    Some(b' ') => (LineKind::Context, &line[1..]),
                    Some(b'\\') => {
                        if let Some(l) = p.hunks.last_mut().and_then(|h| h.lines.last_mut()) {
                            l.no_newline = true;
                        }
                        continue;
                    }
                    // Baris konteks kosong yang spasinya terpotong.
                    None => (LineKind::Context, ""),
                    _ => {
                        // Hunk rusak: hentikan pembacaan hunk.
                        rem_old = 0;
                        rem_new = 0;
                        continue;
                    }
                };
                match kind {
                    LineKind::Added => rem_new = rem_new.saturating_sub(1),
                    LineKind::Removed => rem_old = rem_old.saturating_sub(1),
                    LineKind::Context => {
                        rem_old = rem_old.saturating_sub(1);
                        rem_new = rem_new.saturating_sub(1);
                    }
                }
                if let Some(h) = p.hunks.last_mut() {
                    h.lines.push(HunkLine {
                        kind,
                        text: text.to_string(),
                        no_newline: false,
                    });
                }
                continue;
            }
            if line.starts_with("@@") {
                if let Some(h) = parse_hunk_header(line) {
                    rem_old = h.old_len;
                    rem_new = h.new_len;
                    p.hunks.push(h);
                }
                continue;
            }
            if line.starts_with('\\') {
                if let Some(l) = p.hunks.last_mut().and_then(|h| h.lines.last_mut()) {
                    l.no_newline = true;
                }
                continue;
            }
            if line.starts_with("Binary files ") || line == "GIT binary patch" {
                p.binary = true;
            }
            if p.hunks.is_empty() {
                p.header.push(line.to_string());
            }
        }
        out.extend(cur);
        out
    }

    /// Header punya `rename from`/`copy from`.
    pub fn is_rename(&self) -> bool {
        self.header
            .iter()
            .any(|l| l.starts_with("rename from ") || l.starts_with("copy from "))
    }

    /// Bangun patch parsial dari `pick`. `None` bila tidak ada baris +/-
    /// yang terpilih.
    ///
    /// Bila pilihan menaruh baris "tanpa newline di akhir file" di tengah
    /// salah satu sisi (mis. menambah baris setelah baris terakhir yang belum
    /// punya newline), blok perubahan terakhir hunk itu ikut dipilih seluruhnya
    /// supaya hasilnya isi file yang memang ada di salah satu sisi.
    pub fn build(&self, pick: &Pick, dir: Direction) -> Option<String> {
        if self.binary {
            return None;
        }
        let mut hunks_out: Vec<String> = Vec::new();
        // Semua baris +/- di semua hunk terpilih = patch utuh.
        let mut full = true;
        // Selisih (sisi hasil - sisi dasar) dari hunk yang sudah ditulis.
        let mut shift: i64 = 0;
        for (h, hunk) in self.hunks.iter().enumerate() {
            let picked = |i: usize| match pick {
                Pick::Hunk(x) => *x == h,
                Pick::Lines(set) => set.contains(&LineSel { hunk: h, line: i }),
            };
            let mut b = hunk_body(hunk, dir, &picked);
            if b.any && !eof_markers_ok(&b.lines) {
                let tail = hunk
                    .lines
                    .iter()
                    .rposition(|l| l.kind == LineKind::Context)
                    .map_or(0, |p| p + 1);
                b = hunk_body(hunk, dir, &|i| i >= tail || picked(i));
                if !eof_markers_ok(&b.lines) {
                    b = hunk_body(hunk, dir, &|_| true);
                }
            }
            full &= b.all;
            if !b.any {
                continue;
            }
            let old_len = b.lines.iter().filter(|(c, _)| *c != '+').count() as u32;
            let new_len = b.lines.iter().filter(|(c, _)| *c != '-').count() as u32;
            let (old_start, new_start) = match dir {
                Direction::Forward => (
                    hunk.old_start,
                    mirror_start(hunk.old_start, old_len, new_len, shift),
                ),
                Direction::Reverse => (
                    mirror_start(hunk.new_start, new_len, old_len, shift),
                    hunk.new_start,
                ),
            };
            shift += match dir {
                Direction::Forward => i64::from(new_len) - i64::from(old_len),
                Direction::Reverse => i64::from(old_len) - i64::from(new_len),
            };
            hunks_out.push(format!(
                "@@ -{old_start},{old_len} +{new_start},{new_len} @@{}",
                hunk.section
            ));
            for (c, l) in b.lines {
                hunks_out.push(format!("{c}{}", l.text));
                if l.no_newline {
                    hunks_out.push(NO_NEWLINE.to_string());
                }
            }
        }
        if hunks_out.is_empty() {
            return None;
        }
        let mut out = if full {
            self.header.clone()
        } else {
            self.partial_header()
        };
        out.extend(hunks_out);
        let mut text = out.join("\n");
        text.push('\n');
        Some(text)
    }

    /// Header untuk patch yang tidak utuh: file baru/terhapus menjadi
    /// perubahan biasa (`/dev/null` diganti path file) dan perubahan mode
    /// dibuang, supaya stage satu baris tidak ikut men-stage chmod atau
    /// membuat/menghapus file.
    fn partial_header(&self) -> Vec<String> {
        // Token path apa adanya (boleh ber-kutip) dari sisi yang bukan /dev/null.
        let token = |prefix: &str| {
            self.header
                .iter()
                .find_map(|l| l.strip_prefix(prefix))
                .filter(|t| *t != "/dev/null")
                .map(str::to_string)
        };
        let swap = |t: &str, from: char, to: char| -> String {
            let (quote, rest) = match t.strip_prefix('"') {
                Some(r) => ("\"", r),
                None => ("", t),
            };
            match rest.strip_prefix(from).and_then(|r| r.strip_prefix('/')) {
                Some(r) => format!("{quote}{to}/{r}"),
                None => t.to_string(),
            }
        };
        let old_tok = token("--- ");
        let new_tok = token("+++ ");
        self.header
            .iter()
            .filter(|l| {
                !(l.starts_with("new file mode ")
                    || l.starts_with("deleted file mode ")
                    || l.starts_with("old mode ")
                    || l.starts_with("new mode "))
            })
            .map(|l| match l.as_str() {
                "--- /dev/null" => new_tok
                    .as_deref()
                    .map_or_else(|| l.clone(), |t| format!("--- {}", swap(t, 'b', 'a'))),
                "+++ /dev/null" => old_tok
                    .as_deref()
                    .map_or_else(|| l.clone(), |t| format!("+++ {}", swap(t, 'a', 'b'))),
                _ => l.clone(),
            })
            .collect()
    }
}

/// Isi satu hunk setelah pilihan diterapkan.
struct HunkBody<'a> {
    lines: Vec<(char, &'a HunkLine)>,
    /// Ada baris +/- terpilih.
    any: bool,
    /// Semua baris +/- terpilih.
    all: bool,
}

fn hunk_body<'a>(hunk: &'a Hunk, dir: Direction, picked: &dyn Fn(usize) -> bool) -> HunkBody<'a> {
    let mut lines = Vec::new();
    let mut any = false;
    let mut all = true;
    for (i, l) in hunk.lines.iter().enumerate() {
        if l.kind == LineKind::Context {
            lines.push((' ', l));
            continue;
        }
        let mark = if l.kind == LineKind::Removed {
            '-'
        } else {
            '+'
        };
        if picked(i) {
            any = true;
            lines.push((mark, l));
            continue;
        }
        all = false;
        // Forward: `-` tak terpilih jadi konteks, `+` dibuang.
        // Reverse: `+` tak terpilih jadi konteks, `-` dibuang.
        let keep = matches!(
            (l.kind, dir),
            (LineKind::Removed, Direction::Forward) | (LineKind::Added, Direction::Reverse)
        );
        if keep {
            lines.push((' ', l));
        }
    }
    HunkBody { lines, any, all }
}

/// Baris bertanda "tanpa newline" harus menjadi baris terakhir di sisinya
/// (lama: ` ` dan `-`; baru: ` ` dan `+`).
fn eof_markers_ok(lines: &[(char, &HunkLine)]) -> bool {
    side_ok(lines, '+') && side_ok(lines, '-')
}

/// Cek satu sisi: `other` = prefiks milik sisi lain (dilewati).
fn side_ok(lines: &[(char, &HunkLine)], other: char) -> bool {
    let side: Vec<&HunkLine> = lines
        .iter()
        .filter(|(c, _)| *c != other)
        .map(|(_, l)| *l)
        .collect();
    side.iter()
        .position(|l| l.no_newline)
        .is_none_or(|p| p + 1 == side.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    const PATCH: &str = "diff --git a/x.rs b/x.rs\nindex 1..2 100644\n--- a/x.rs\n+++ b/x.rs\n@@ -1,4 +1,5 @@\n a\n-b\n-c\n+B\n+C\n+D\n d\n@@ -10,2 +11,1 @@ fn z\n x\n-y\n";
    const HEAD: &str = "diff --git a/f b/f\n--- a/f\n+++ b/f\n";

    fn one(raw: &str) -> FilePatch {
        let mut v = FilePatch::parse(raw);
        assert_eq!(v.len(), 1);
        v.remove(0)
    }

    fn lines(sel: &[(usize, usize)]) -> Pick {
        Pick::Lines(
            sel.iter()
                .map(|&(hunk, line)| LineSel { hunk, line })
                .collect::<BTreeSet<_>>(),
        )
    }

    /// Bagian patch setelah header file.
    fn body(out: &str) -> &str {
        &out[out.find("@@").expect("hunk")..]
    }

    #[test]
    fn parses_two_hunks_and_header() {
        let p = one(PATCH);
        assert_eq!(p.hunks.len(), 2);
        assert_eq!(p.header.len(), 4);
        assert_eq!(p.hunks[1].old_start, 10);
        assert_eq!(p.hunks[1].section, " fn z");
        assert!(!p.binary);
        assert!(!p.is_rename());
    }

    #[test]
    fn forward_single_added_line() {
        let p = one(&format!("{HEAD}@@ -1,3 +1,4 @@\n a\n-b\n+B\n+C\n d\n"));
        let out = p
            .build(&lines(&[(0, 3)]), Direction::Forward)
            .expect("patch");
        assert!(out.starts_with(HEAD));
        assert_eq!(body(&out), "@@ -1,3 +1,4 @@\n a\n b\n+C\n d\n");
    }

    #[test]
    fn reverse_single_removed_line() {
        let p = one(&format!("{HEAD}@@ -1,3 +1,4 @@\n a\n-b\n+B\n+C\n d\n"));
        let out = p
            .build(&lines(&[(0, 1)]), Direction::Reverse)
            .expect("patch");
        assert_eq!(body(&out), "@@ -1,5 +1,4 @@\n a\n-b\n B\n C\n d\n");
    }

    #[test]
    fn second_hunk_start_shifts() {
        let p = one(PATCH);
        let out = p.build(&Pick::Hunk(1), Direction::Forward).expect("patch");
        assert_eq!(body(&out), "@@ -10,2 +10,1 @@ fn z\n x\n-y\n");
        let both = p
            .build(&lines(&[(0, 1), (1, 1)]), Direction::Forward)
            .expect("patch");
        // Hunk 0 kini -1,4 +1,3 (hanya `-b`), jadi hunk 1 bergeser -1.
        assert!(both.contains("@@ -1,4 +1,3 @@\n a\n-b\n c\n d\n"), "{both}");
        assert!(both.contains("@@ -10,2 +9,1 @@ fn z"), "{both}");
    }

    #[test]
    fn empty_pick_is_none() {
        let p = one(PATCH);
        assert_eq!(p.build(&lines(&[]), Direction::Forward), None);
        // Baris konteks saja tidak memilih apa pun.
        assert_eq!(p.build(&lines(&[(0, 0)]), Direction::Forward), None);
        assert_eq!(p.build(&Pick::Hunk(9), Direction::Reverse), None);
    }

    #[test]
    fn crlf_text_kept() {
        let p = one("@@ -1 +1 @@\n-a\r\n+b\r\n");
        assert_eq!(p.hunks[0].lines[0].text, "a\r");
        assert_eq!(p.hunks[0].old_len, 1);
        let out = p.build(&Pick::Hunk(0), Direction::Forward).expect("patch");
        assert!(out.contains("-a\r\n+b\r\n"), "{out:?}");
    }

    #[test]
    fn no_newline_at_eof_line_stages() {
        let raw = format!(
            "{HEAD}@@ -1,2 +1,2 @@\n a\n-x\n\\ No newline at end of file\n+y\n\\ No newline at end of file\n"
        );
        let p = one(&raw);
        let l = &p.hunks[0].lines;
        assert_eq!(l.len(), 3);
        assert!(!l[0].no_newline);
        assert!(l[1].no_newline && l[2].no_newline);
        let out = p
            .build(&lines(&[(0, 1), (0, 2)]), Direction::Forward)
            .expect("patch");
        assert_eq!(
            body(&out),
            "@@ -1,2 +1,2 @@\n a\n-x\n\\ No newline at end of file\n+y\n\\ No newline at end of file\n"
        );
        // `+y` tidak dipilih: barisnya dan penandanya hilang, `-x` tetap.
        let out = p
            .build(&lines(&[(0, 1)]), Direction::Forward)
            .expect("patch");
        assert_eq!(
            body(&out),
            "@@ -1,2 +1,1 @@\n a\n-x\n\\ No newline at end of file\n"
        );
    }

    #[test]
    fn untracked_synthetic_patch_is_one_entry() {
        let p = one("--- /dev/null\n+++ b/n.txt\n@@ -0,0 +1,2 @@\n+one\n+two\n");
        assert_eq!(p.header.len(), 2);
        assert_eq!(p.hunks[0].lines.len(), 2);
        assert_eq!(p.hunks[0].new_len, 2);
    }

    #[test]
    fn binary_and_rename_detected() {
        let v = FilePatch::parse(
            "diff --git a/i.png b/i.png\nBinary files a/i.png and b/i.png differ\ndiff --git a/o b/n\nsimilarity index 90%\nrename from o\nrename to n\n",
        );
        assert_eq!(v.len(), 2);
        assert!(v[0].binary);
        assert!(v[1].is_rename());
        assert_eq!(v[0].build(&Pick::Hunk(0), Direction::Forward), None);
    }

    #[test]
    fn partial_unsupported_reasons() {
        let all = [
            PartialBlock::Binary,
            PartialBlock::Rename,
            PartialBlock::Untracked,
            PartialBlock::NotUtf8,
            PartialBlock::MultiFile,
        ];
        let reasons: BTreeSet<&str> = all.iter().map(|b| b.reason()).collect();
        assert_eq!(reasons.len(), 5);
        assert!(reasons.iter().all(|r| !r.is_empty()));
    }
}
