//! Penjaga: jumlah panggilan `block_on(` (dan pembungkus `block_on_*(`) per
//! file tidak boleh bertambah.
//!
//! `block_on` di thread UI membekukan aplikasi selama server berpikir. Sisa
//! panggilan yang masih diterima tercatat di `tests/block_on_baseline.txt`
//! beserta alasannya. Kerja baru memakai `Tabular::spawn_then` atau job latar.
//! Bila sebuah file berkurang, turunkan baseline-nya (ratchet).

mod common;

use std::collections::BTreeMap;
use std::path::Path;

fn count_file(path: &Path) -> usize {
    std::fs::read_to_string(path)
        .map(|text| count_text(&text))
        .unwrap_or(0)
}

fn count_text(text: &str) -> usize {
    let mut n = 0;
    let mut lines = text.lines().peekable();
    while let Some(line) = lines.next() {
        let t = line.trim_start();
        // Berhenti hanya di modul test; `#[cfg(test)]` pada satu item
        // (fungsi bantu) tidak menutup kode produksi sesudahnya.
        if t.starts_with("#[cfg(test)]")
            && lines
                .peek()
                .is_some_and(|next| next.trim_start().starts_with("mod "))
        {
            break;
        }
        if t.starts_with("//") || t.starts_with('*') || t.starts_with("/*") {
            continue;
        }
        n += block_on_calls(line);
    }
    n
}

/// Jumlah `block_on(` atau pembungkusnya (`block_on_cache(`, dst.) di satu baris.
fn block_on_calls(line: &str) -> usize {
    let mut n = 0;
    let mut rest = line;
    while let Some(i) = rest.find("block_on") {
        let after = &rest[i + "block_on".len()..];
        let ident_len = after
            .find(|c: char| !(c.is_alphanumeric() || c == '_'))
            .unwrap_or(after.len());
        if after[ident_len..].starts_with('(') {
            n += 1;
        }
        rest = &after[ident_len..];
    }
    n
}

/// Jumlah per file di `src/` dan setiap `crates/*/src/`, path relatif root repo.
fn scan(root: &Path) -> BTreeMap<String, usize> {
    common::rust_files_in(root)
        .into_iter()
        .filter_map(|f| {
            let n = count_file(&f.path);
            (n > 0).then_some((f.rel, n))
        })
        .collect()
}

fn baseline(root: &Path) -> BTreeMap<String, usize> {
    let text = std::fs::read_to_string(root.join("tests/block_on_baseline.txt"))
        .expect("tests/block_on_baseline.txt is missing");
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(|l| {
            let (path, count) = l.rsplit_once(' ')?;
            Some((path.trim().to_string(), count.parse().ok()?))
        })
        .collect()
}

#[test]
fn block_on_calls_do_not_grow() {
    let root = common::repo_root();
    let found = scan(&root);
    let base = baseline(&root);
    let mut problems = Vec::new();
    for (path, n) in &found {
        match base.get(path) {
            None => problems.push(format!(
                "{path}: {n} block_on calls (baseline 0). Run the work with spawn_then / a background job instead."
            )),
            Some(b) if n > b => problems.push(format!(
                "{path}: {n} block_on calls (baseline {b}). Run the work with spawn_then / a background job instead."
            )),
            Some(b) if n < b => problems.push(format!(
                "{path}: baseline is {b} but only {n} remain; lower the baseline."
            )),
            _ => {}
        }
    }
    for (path, b) in &base {
        if !found.contains_key(path) {
            problems.push(format!(
                "{path}: baseline is {b} but only 0 remain; lower the baseline."
            ));
        }
    }
    assert!(problems.is_empty(), "\n{}", problems.join("\n"));
}

#[test]
fn scan_continues_past_single_cfg_test_items() {
    let text = "fn a() {}\n#[cfg(test)]\nfn helper() {}\nfn b() { rt.block_on(f); }\n\
                #[cfg(test)]\nmod tests {\n    fn t() { rt.block_on(g); }\n}\n";
    assert_eq!(count_text(text), 1);
}

#[test]
fn scan_covers_member_crates_with_repo_relative_paths() {
    let tmp = std::env::temp_dir().join(format!("tabular-src-roots-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let write = |rel: &str, text: &str| {
        let p = tmp.join(rel);
        std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
        std::fs::write(p, text).expect("write");
    };
    write("src/a.rs", "fn a() { rt.block_on(f); }\n");
    write(
        "crates/tabular-core/src/conn/b.rs",
        "fn b() { block_on(f); block_on_x(g); }\n",
    );
    // Bukan akar sumber: tidak dipindai.
    write(
        "crates/tabular-core/tests/t.rs",
        "fn t() { block_on(f); }\n",
    );
    write("crates/no-src/lib.rs", "fn c() { block_on(f); }\n");

    let roots = common::source_roots_in(&tmp);
    assert_eq!(
        roots,
        vec![tmp.join("src"), tmp.join("crates/tabular-core/src")]
    );
    let found = scan(&tmp);
    let got: Vec<(&str, usize)> = found.iter().map(|(k, v)| (k.as_str(), *v)).collect();
    assert_eq!(
        got,
        vec![("crates/tabular-core/src/conn/b.rs", 2), ("src/a.rs", 1)]
    );
    let files = common::rust_files_in(&tmp);
    assert!(files.iter().any(|f| f.in_crate == "conn/b.rs"));
    let _ = std::fs::remove_dir_all(&tmp);
}
