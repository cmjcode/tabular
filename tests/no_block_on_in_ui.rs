//! Penjaga: jumlah panggilan `block_on(` (dan pembungkus `block_on_*(`) per
//! file tidak boleh bertambah.
//!
//! `block_on` di thread UI membekukan aplikasi selama server berpikir. Sisa
//! panggilan yang masih diterima tercatat di `tests/block_on_baseline.txt`
//! beserta alasannya. Kerja baru memakai `Tabular::spawn_then` atau job latar.
//! Bila sebuah file berkurang, turunkan baseline-nya (ratchet).

use std::collections::BTreeMap;
use std::path::Path;

fn count_file(path: &Path) -> usize {
    let Ok(text) = std::fs::read_to_string(path) else {
        return 0;
    };
    let mut n = 0;
    for line in text.lines() {
        let t = line.trim_start();
        if t.starts_with("#[cfg(test)]") {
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

fn scan(dir: &Path, root: &Path, out: &mut BTreeMap<String, usize>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            scan(&path, root, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            let n = count_file(&path);
            if n > 0 {
                let rel = path
                    .strip_prefix(root)
                    .unwrap_or(&path)
                    .to_string_lossy()
                    .replace('\\', "/");
                out.insert(rel, n);
            }
        }
    }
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
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut found = BTreeMap::new();
    scan(&root.join("src"), root, &mut found);
    let base = baseline(root);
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
