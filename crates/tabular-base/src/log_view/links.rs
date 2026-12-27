//! Lokasi file di baris stack trace (`src/x.rs:120`, `at a.B(B.java:42)`,
//! `File "app.py", line 7`, `/var/www/X.php(42)`) dan resolusinya ke file
//! di repository project lewat pencocokan sufiks terpanjang.

use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;

/// Satu lokasi yang ditemukan di baris log.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Location {
    /// Rentang byte di baris (tanpa ANSI) yang dijadikan tautan.
    pub span: Range<usize>,
    /// Path seperti tertulis (Java: dibangun dari nama paket + file).
    pub path: String,
    pub line: u32,
    pub column: Option<u32>,
}

/// Python: `File "app/x.py", line 7`.
static PYTHON: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#"File "([^"]+)", line (\d+)"#).ok());
/// Java/Kotlin/Scala: `at com.shop.Order.place(Order.java:42)`.
static JAVA: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"at ([\w$.<>/]+)\(([\w$-]+\.(?:java|kt|kts|scala|groovy)):(\d+)\)").ok()
});
/// PHP: `/var/www/app/X.php(42)` atau `X.php on line 42`.
static PHP: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"((?:[A-Za-z]:)?[\w./\\@+-]+\.php)(?:\((\d+)\)| on line (\d+))").ok()
});
/// Umum: `path/to/file.ext:line[:col]` (Rust, Go, Node, Ruby, TS, ...).
static GENERIC: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(
        r"((?:file://)?(?:[A-Za-z]:[\\/])?[\w./\\@+~-]*[\w@+~-]\.[A-Za-z][A-Za-z0-9]{0,5}):(\d+)(?::(\d+))?",
    )
    .ok()
});

/// Ekstensi yang diterima untuk nama file tanpa folder (`main.rs:3`), agar
/// `host.com:8080` bukan tautan.
const BARE_EXTS: &[&str] = &[
    "rs", "go", "js", "mjs", "cjs", "jsx", "ts", "tsx", "py", "rb", "php", "java", "kt", "kts",
    "scala", "groovy", "cs", "fs", "c", "h", "cc", "cpp", "hpp", "m", "mm", "swift", "dart", "ex",
    "exs", "erl", "clj", "lua", "pl", "sh", "sql", "vue", "svelte", "erb", "html", "yml", "yaml",
    "toml", "json", "xml", "gradle", "cshtml", "razor",
];

fn num(s: Option<regex::Match<'_>>) -> Option<u32> {
    s.and_then(|m| m.as_str().parse().ok())
}

fn overlaps(found: &[Location], r: &Range<usize>) -> bool {
    found
        .iter()
        .any(|l| l.span.start < r.end && r.start < l.span.end)
}

/// Path Java dari nama frame + nama file: `com.shop.Order.place` +
/// `Order.java` → `com/shop/Order.java`. Segmen paket = segmen huruf kecil
/// sebelum nama kelas pertama.
fn java_path(frame: &str, file: &str) -> String {
    // Modul JPMS (`java.base/java.lang.Thread.run`) dibuang.
    let frame = frame.rsplit('/').next().unwrap_or(frame);
    let package: Vec<&str> = frame
        .split('.')
        .take_while(|s| s.chars().next().is_some_and(|c| c.is_lowercase()))
        .collect();
    // Seluruh frame huruf kecil (tidak ada kelas) → hanya nama file.
    if package.len() == frame.split('.').count() {
        return file.to_string();
    }
    if package.is_empty() {
        file.to_string()
    } else {
        format!("{}/{file}", package.join("/"))
    }
}

/// Semua lokasi di satu baris (teks tanpa ANSI), urut posisi.
pub fn locations(line: &str) -> Vec<Location> {
    let mut found: Vec<Location> = Vec::new();
    if let Some(re) = PYTHON.as_ref() {
        for c in re.captures_iter(line) {
            let (Some(all), Some(p)) = (c.get(0), c.get(1)) else {
                continue;
            };
            if let Some(n) = num(c.get(2)) {
                found.push(Location {
                    span: all.range(),
                    path: p.as_str().to_string(),
                    line: n,
                    column: None,
                });
            }
        }
    }
    if let Some(re) = JAVA.as_ref() {
        for c in re.captures_iter(line) {
            let (Some(frame), Some(file)) = (c.get(1), c.get(2)) else {
                continue;
            };
            let Some(n) = num(c.get(3)) else { continue };
            let span = file.start()..c.get(3).map_or(file.end(), |m| m.end());
            if !overlaps(&found, &span) {
                found.push(Location {
                    span,
                    path: java_path(frame.as_str(), file.as_str()),
                    line: n,
                    column: None,
                });
            }
        }
    }
    if let Some(re) = PHP.as_ref() {
        for c in re.captures_iter(line) {
            let (Some(all), Some(p)) = (c.get(0), c.get(1)) else {
                continue;
            };
            let Some(n) = num(c.get(2)).or_else(|| num(c.get(3))) else {
                continue;
            };
            if !overlaps(&found, &all.range()) {
                found.push(Location {
                    span: all.range(),
                    path: p.as_str().to_string(),
                    line: n,
                    column: None,
                });
            }
        }
    }
    if let Some(re) = GENERIC.as_ref() {
        for c in re.captures_iter(line) {
            let (Some(all), Some(p)) = (c.get(0), c.get(1)) else {
                continue;
            };
            let Some(n) = num(c.get(2)) else { continue };
            if n == 0 || overlaps(&found, &all.range()) {
                continue;
            }
            let path = p.as_str();
            // Bagian dari URL (`http://host/x.js:3` boleh, `https://a.com:443` tidak).
            let before = &line[..p.start()];
            if before.ends_with("://")
                || before.ends_with(':')
                || before.ends_with('@')
                || path.starts_with("//")
                // "s://host" dari "https://host": huruf drive palsu di tengah kata.
                || (path.as_bytes().get(1) == Some(&b':')
                    && before.chars().last().is_some_and(|ch| ch.is_alphanumeric()))
            {
                continue;
            }
            let path = path.strip_prefix("file://").unwrap_or(path);
            let has_dir = path.contains('/') || path.contains('\\');
            let ext = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
            if !has_dir && !BARE_EXTS.contains(&ext.as_str()) {
                continue;
            }
            found.push(Location {
                span: all.range(),
                path: path.to_string(),
                line: n,
                column: num(c.get(3)),
            });
        }
    }
    found.sort_by_key(|l| l.span.start);
    found
}

/// Komponen path yang dinormalisasi (`\` → `/`, tanpa `.`/kosong/huruf drive).
fn components(path: &str) -> Vec<&str> {
    path.split(['/', '\\'])
        .filter(|c| !c.is_empty() && *c != "." && !(c.len() == 2 && c.ends_with(':')))
        .collect()
}

/// Folder yang dilewati saat mengindeks repository.
const SKIP_DIRS: &[&str] = &[".git", "target", ".hg", ".svn", ".idea", ".gradle"];
/// Batas file per indeks agar repo raksasa tidak menghabiskan memori.
pub const MAX_INDEXED_FILES: usize = 300_000;

/// Indeks nama file → path relatif di bawah root repository.
#[derive(Debug, Default, Clone)]
pub struct RepoIndex {
    roots: Vec<PathBuf>,
    /// Nama file (huruf kecil) → (index root, komponen relatif).
    by_name: HashMap<String, Vec<(usize, Vec<String>)>>,
    pub files: usize,
    pub truncated: bool,
}

impl RepoIndex {
    /// Bangun indeks dengan menelusuri `roots` (I/O; jalankan di thread latar).
    pub fn build(roots: &[PathBuf]) -> Self {
        let mut idx = RepoIndex {
            roots: roots.to_vec(),
            ..Default::default()
        };
        for (ri, root) in roots.iter().enumerate() {
            let mut stack: Vec<(PathBuf, Vec<String>)> = vec![(root.clone(), Vec::new())];
            while let Some((dir, rel)) = stack.pop() {
                let Ok(entries) = std::fs::read_dir(&dir) else {
                    continue;
                };
                for entry in entries.flatten() {
                    let name = entry.file_name().to_string_lossy().to_string();
                    let Ok(ft) = entry.file_type() else { continue };
                    let mut child = rel.clone();
                    child.push(name.clone());
                    if ft.is_dir() {
                        if !SKIP_DIRS.contains(&name.as_str()) {
                            stack.push((entry.path(), child));
                        }
                    } else if ft.is_file() {
                        if idx.files >= MAX_INDEXED_FILES {
                            idx.truncated = true;
                            return idx;
                        }
                        idx.files += 1;
                        idx.by_name
                            .entry(name.to_lowercase())
                            .or_default()
                            .push((ri, child));
                    }
                }
            }
        }
        idx
    }

    pub fn is_empty(&self) -> bool {
        self.files == 0
    }

    /// File di repository untuk `path` dari log. Kandidat bernama sama dengan
    /// sufiks komponen terpanjang yang cocok menang; seri → path terpendek.
    /// Tanpa I/O, aman dipanggil saat render.
    pub fn resolve(&self, path: &str) -> Option<PathBuf> {
        let wanted = components(path);
        let name = wanted.last()?.to_lowercase();
        let candidates = self.by_name.get(&name)?;
        let mut best: Option<(usize, usize, &(usize, Vec<String>))> = None;
        for cand in candidates {
            let score = wanted
                .iter()
                .rev()
                .zip(cand.1.iter().rev())
                .take_while(|(a, b)| a.eq_ignore_ascii_case(b))
                .count();
            if score == 0 {
                continue;
            }
            let better = match best {
                None => true,
                Some((s, len, _)) => score > s || (score == s && cand.1.len() < len),
            };
            if better {
                best = Some((score, cand.1.len(), cand));
            }
        }
        let (_, _, (ri, rel)) = best?;
        let mut out = self.roots.get(*ri)?.clone();
        for c in rel {
            out.push(c);
        }
        Some(out)
    }
}

/// Resolusi sekali pakai (membangun indeks; I/O). UI memakai [`RepoIndex`]
/// yang dibangun sekali di thread latar.
pub fn resolve(path: &str, roots: &[PathBuf]) -> Option<PathBuf> {
    let p = Path::new(path);
    if p.is_absolute() && p.is_file() {
        return Some(p.to_path_buf());
    }
    RepoIndex::build(roots).resolve(path)
}

/// Root git (folder berisi `.git`) yang memuat `path`, bila ada (I/O).
pub fn git_root_of(path: &Path) -> Option<PathBuf> {
    path.ancestors()
        .skip(1)
        .find(|dir| dir.join(".git").exists())
        .map(Path::to_path_buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(line: &str) -> (String, u32, Option<u32>, String) {
        let locs = locations(line);
        assert_eq!(locs.len(), 1, "{line}: {locs:?}");
        let l = &locs[0];
        (
            l.path.clone(),
            l.line,
            l.column,
            line[l.span.clone()].to_string(),
        )
    }

    #[test]
    fn rust_and_go_locations() {
        assert_eq!(
            one("thread 'main' panicked at src/orders/service.rs:120:5:"),
            (
                "src/orders/service.rs".into(),
                120,
                Some(5),
                "src/orders/service.rs:120:5".into()
            )
        );
        assert_eq!(
            one("\t/home/ci/go/src/shop/main.go:42 +0x1d").0,
            "/home/ci/go/src/shop/main.go"
        );
    }

    #[test]
    fn java_locations_use_the_package_path() {
        let (path, line, _, text) = one("\tat com.shop.Order.place(Order.java:42)");
        assert_eq!(
            (path.as_str(), line, text.as_str()),
            ("com/shop/Order.java", 42, "Order.java:42")
        );
        let (path, ..) = one("    at com.shop.Order$Line.total(Order.kt:9)");
        assert_eq!(path, "com/shop/Order.kt");
        let (path, ..) = one("\tat java.base/java.lang.Thread.run(Thread.java:833)");
        assert_eq!(path, "java/lang/Thread.java");
    }

    #[test]
    fn python_locations() {
        assert_eq!(
            one("  File \"app.py\", line 7, in <module>"),
            ("app.py".into(), 7, None, "File \"app.py\", line 7".into())
        );
        assert_eq!(
            one("  File \"/srv/app/shop/views.py\", line 120, in post").0,
            "/srv/app/shop/views.py"
        );
    }

    #[test]
    fn node_php_ruby_locations() {
        assert_eq!(
            one("    at Object.<anonymous> (/home/ci/build/src/index.js:10:15)"),
            (
                "/home/ci/build/src/index.js".into(),
                10,
                Some(15),
                "/home/ci/build/src/index.js:10:15".into()
            )
        );
        assert_eq!(
            one("#0 /var/www/app/Http/Controllers/OrderController.php(42): store()").1,
            42
        );
        assert_eq!(
            one("PHP Fatal error: oops in /var/www/x.php on line 7").0,
            "/var/www/x.php"
        );
        assert_eq!(
            one("app/models/user.rb:12:in `save'").0,
            "app/models/user.rb"
        );
        assert_eq!(
            one("at C:\\build\\src\\main.ts:3").0,
            "C:\\build\\src\\main.ts"
        );
    }

    #[test]
    fn not_links() {
        assert!(locations("connecting to db.example.com:5432").is_empty());
        assert!(locations("GET https://api.shop.com:443/orders").is_empty());
        assert!(locations("2024-01-01 10:00:00.123 INFO took 12.5:3").is_empty());
        assert!(locations("plain text").is_empty());
    }

    #[test]
    fn suffix_match_prefers_longest() {
        let dir = super::super::TestDir::new();
        let root = dir.path().to_path_buf();
        for rel in [
            "src/orders/service.rs",
            "other/src/service.rs",
            "service.rs",
            "node_modules/lib/index.js",
            "target/debug/build/x.rs",
        ] {
            let p = root.join(rel);
            std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
            std::fs::write(&p, "x").expect("write");
        }
        let idx = RepoIndex::build(std::slice::from_ref(&root));
        assert_eq!(idx.files, 4, "target/ is skipped");
        // Path absolut dari mesin CI.
        assert_eq!(
            idx.resolve("/home/ci/build/src/orders/service.rs"),
            Some(root.join("src/orders/service.rs"))
        );
        assert_eq!(
            idx.resolve("other/src/service.rs"),
            Some(root.join("other/src/service.rs"))
        );
        // Hanya nama file: kandidat terpendek.
        assert_eq!(idx.resolve("service.rs"), Some(root.join("service.rs")));
        assert_eq!(
            idx.resolve("/home/ci/app/node_modules/lib/index.js"),
            Some(root.join("node_modules/lib/index.js"))
        );
        assert_eq!(idx.resolve("src/missing.rs"), None);
        assert_eq!(
            resolve(
                "C:\\ci\\src\\orders\\service.rs",
                std::slice::from_ref(&root)
            ),
            Some(root.join("src/orders/service.rs"))
        );
    }
}
