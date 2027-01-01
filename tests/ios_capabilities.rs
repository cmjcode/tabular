//! Penjaga: jumlah `Command::new(` per file tidak boleh bertambah tanpa sengaja.
//!
//! Sandbox iPad tidak mengizinkan proses anak. Kode baru yang menjalankan program harus
//! bertanya dulu ke `platform_caps` (`require(Capability::…)`) supaya pengguna iPad
//! mendapat pesan yang jelas, lalu menaikkan angka di `tests/spawn_baseline.txt`.

mod common;

use std::collections::BTreeMap;

/// Hitung pemanggilan di kode produksi; modul `#[cfg(test)] mod …` dan file tes
/// (`#![cfg(test)]`) tidak dihitung.
fn count_text(text: &str) -> usize {
    let mut n = 0;
    let mut lines = text.lines().peekable();
    while let Some(line) = lines.next() {
        let t = line.trim_start();
        if t.starts_with("#![cfg(test)]") {
            break;
        }
        if t.starts_with("#[cfg(test)]")
            && lines
                .peek()
                .is_some_and(|next| next.trim_start().starts_with("mod "))
        {
            break;
        }
        if !t.starts_with("//") {
            n += line.matches("Command::new(").count();
        }
    }
    n
}

fn baseline() -> BTreeMap<String, usize> {
    std::fs::read_to_string(common::repo_root().join("tests/spawn_baseline.txt"))
        .expect("tests/spawn_baseline.txt is missing")
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(|l| {
            let (path, count) = l.rsplit_once(' ')?;
            Some((path.trim().to_string(), count.parse().ok()?))
        })
        .collect()
}

#[test]
fn process_spawns_do_not_grow() {
    let found: BTreeMap<String, usize> = common::rust_files()
        .into_iter()
        .filter_map(|f| {
            let n = count_text(&std::fs::read_to_string(&f.path).ok()?);
            (n > 0).then_some((f.rel, n))
        })
        .collect();
    let base = baseline();
    let mut problems = Vec::new();
    for (path, n) in &found {
        let b = base.get(path).copied().unwrap_or(0);
        if *n > b {
            problems.push(format!(
                "{path}: {n} Command::new calls (baseline {b}). Processes cannot start on iPad: check platform_caps first, then raise the baseline."
            ));
        }
    }
    for (path, b) in &base {
        let n = found.get(path).copied().unwrap_or(0);
        if n < *b {
            problems.push(format!(
                "{path}: baseline is {b} but only {n} remain; lower the baseline."
            ));
        }
    }
    assert!(problems.is_empty(), "\n{}", problems.join("\n"));
}

#[test]
fn test_modules_and_comments_are_not_counted() {
    let text = "// Command::new(\"a\")\nfn a() { Command::new(\"x\"); }\n\
                #[cfg(test)]\nmod tests {\n    fn t() { Command::new(\"y\"); }\n}\n";
    assert_eq!(count_text(text), 1);
}
