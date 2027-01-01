//! Uji ujung-ke-ujung: `tabular test run --file` di CI tanpa data dir Tabular.

use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;

use tabular::http_collection::SavedRequest;
use tabular::http_tests::{Assertion, HttpTestStep, HttpTestSuite};

fn temp_dir() -> PathBuf {
    // Jam macOS berpresisi mikrodetik: tanpa nomor urut, dua tes paralel
    // bisa mendapat folder yang sama lalu saling menghapus.
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "tabular-portable-cli-{}-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Server kecil yang menjawab 200 untuk setiap koneksi (preflight membuka
/// koneksi sendiri sebelum langkah pertama).
fn serve() -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming().take(16) {
            let Ok(stream) = stream else {
                continue;
            };
            std::thread::spawn(move || answer(stream));
        }
    });
    port
}

fn answer(stream: std::net::TcpStream) {
    let Ok(mut writer) = stream.try_clone() else {
        return;
    };
    let mut reader = BufReader::new(stream);
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
            break;
        }
    }
    let body = r#"{"ok":true}"#;
    let _ = write!(
        writer,
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
}

#[test]
fn portable_run_leaves_no_data_dir() {
    let dir = temp_dir();
    let port = serve();
    let suite = HttpTestSuite {
        id: "portable".into(),
        name: "Portable".into(),
        variables: vec![("base".into(), String::new())],
        steps: vec![HttpTestStep {
            id: "up".into(),
            name: "Up".into(),
            enabled: true,
            request: SavedRequest {
                url: "{{base}}/up".into(),
                ..Default::default()
            },
            assertions: vec![Assertion {
                target: "status".into(),
                value: "200".into(),
                ..Default::default()
            }],
            ..Default::default()
        }],
        ..Default::default()
    };
    let suite_path = dir.join("suite.json");
    std::fs::write(&suite_path, serde_json::to_string_pretty(&suite).unwrap()).unwrap();
    let env_path = dir.join("ci.env");
    std::fs::write(&env_path, format!("base=http://127.0.0.1:{port}\n")).unwrap();
    let home = dir.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let data = dir.join("data");
    let junit = dir.join("out.xml");

    let out = std::process::Command::new(env!("CARGO_BIN_EXE_tabular"))
        .args(["test", "run", "--file"])
        .arg(&suite_path)
        .arg("--env-file")
        .arg(&env_path)
        .arg("--junit")
        .arg(&junit)
        .current_dir(&dir)
        .env("HOME", &home)
        .env("USERPROFILE", &home)
        .env("XDG_DATA_HOME", home.join(".local/share"))
        .env("XDG_CONFIG_HOME", home.join(".config"))
        .env("TABULAR_DATA_DIR", &data)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "stdout:\n{stdout}\nstderr:\n{stderr}");
    assert!(junit.exists(), "no JUnit report\n{stdout}");
    assert!(!data.exists(), "the data directory was created\n{stdout}");
    let leftovers: Vec<_> = walk(&home);
    assert!(
        leftovers.is_empty(),
        "files written under HOME: {leftovers:?}\n{stdout}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

fn walk(dir: &std::path::Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                out.extend(walk(&p));
                if out.is_empty() {
                    out.push(p);
                }
            } else {
                out.push(p);
            }
        }
    }
    out
}
