//! Impor koneksi TablePlus (`Connections.plist`, opsional
//! `ConnectionGroups.plist` di folder yang sama).
//!
//! Password tidak pernah dibaca: TablePlus menyimpannya di keychain OS.
//! Plist biner hanya bisa dibaca di macOS (lewat `/usr/bin/plutil`).

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use super::{ImportReport, ImportedConnection, SshTunnel, default_port};
use crate::deeplink::ParsedDsn;
use crate::models::enums::DatabaseType;

/// Pesan untuk plist biner di luar macOS.
pub const BINARY_PLIST_OFF_MACOS: &str =
    "This file is a binary plist; export TablePlus connections as XML or import on macOS";

/// Lokasi default `Connections.plist` (hanya macOS).
pub fn tableplus_default_path() -> Option<PathBuf> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    Some(
        dirs::home_dir()?
            .join("Library/Application Support/com.tinyapp.TablePlus/Data/Connections.plist"),
    )
}

/// Plist biner diawali magic `bplist00`.
pub fn is_binary_plist(bytes: &[u8]) -> bool {
    bytes.starts_with(b"bplist00")
}

fn plist_value(node: roxmltree::Node) -> Result<Value, String> {
    let text = || node.text().unwrap_or_default().trim().to_string();
    Ok(match node.tag_name().name() {
        "dict" => {
            let mut map = Map::new();
            let mut key: Option<String> = None;
            for c in node.children().filter(|c| c.is_element()) {
                if c.has_tag_name("key") {
                    key = Some(c.text().unwrap_or_default().to_string());
                } else {
                    let k = key.take().ok_or("plist dict value without a key")?;
                    map.insert(k, plist_value(c)?);
                }
            }
            Value::Object(map)
        }
        "array" => Value::Array(
            node.children()
                .filter(|c| c.is_element())
                .map(plist_value)
                .collect::<Result<_, _>>()?,
        ),
        "string" | "date" => Value::String(node.text().unwrap_or_default().to_string()),
        // Base64 tetap string; spasi/baris baru di dalamnya dibuang.
        "data" => Value::String(text().split_whitespace().collect()),
        "integer" => text()
            .parse::<i64>()
            .map(Value::from)
            .map_err(|e| format!("bad plist integer: {e}"))?,
        "real" => text()
            .parse::<f64>()
            .ok()
            .and_then(serde_json::Number::from_f64)
            .map(Value::Number)
            .ok_or("bad plist real")?,
        "true" => Value::Bool(true),
        "false" => Value::Bool(false),
        other => return Err(format!("unknown plist element <{other}>")),
    })
}

/// XML plist → JSON.
pub fn xml_plist_to_json(xml: &str) -> Result<Value, String> {
    // Plist Apple selalu membawa DOCTYPE; DTD diizinkan (entitas tidak dipakai).
    let opts = roxmltree::ParsingOptions {
        allow_dtd: true,
        ..Default::default()
    };
    let doc = roxmltree::Document::parse_with_options(xml, opts)
        .map_err(|e| format!("not a plist file: {e}"))?;
    let root = doc.root_element();
    if !root.has_tag_name("plist") {
        return Err("not a plist file".to_string());
    }
    let first = root
        .children()
        .find(|c| c.is_element())
        .ok_or("empty plist")?;
    plist_value(first)
}

/// Baca plist XML atau biner (macOS) menjadi JSON.
pub fn load_tableplus_file(path: &Path) -> Result<Value, String> {
    let bytes =
        std::fs::read(path).map_err(|e| format!("Could not read {}: {e}", path.display()))?;
    if is_binary_plist(&bytes) {
        if !cfg!(target_os = "macos") {
            return Err(BINARY_PLIST_OFF_MACOS.to_string());
        }
        let xml = crate::managed_policy::plist_to_xml(path)?;
        return xml_plist_to_json(&xml);
    }
    let xml = String::from_utf8(bytes).map_err(|_| "not a plist file".to_string())?;
    xml_plist_to_json(&xml)
}

/// `Connections.plist` beserta `ConnectionGroups.plist` di sebelahnya.
pub fn load_tableplus(path: &Path) -> Result<ImportReport, String> {
    let main = load_tableplus_file(path)?;
    let groups_path = path.with_file_name("ConnectionGroups.plist");
    // File grup hanya pelengkap: bila rusak, koneksi tetap diimpor tanpa sub-folder.
    let groups = groups_path
        .is_file()
        .then(|| load_tableplus_file(&groups_path))
        .and_then(|r| {
            r.map_err(|e| log::warn!("[IMPORT] TablePlus groups ignored: {e}"))
                .ok()
        });
    parse_tableplus(&main, groups.as_ref())
}

fn text(v: &Value, key: &str) -> String {
    match v.get(key) {
        Some(Value::String(s)) => s.trim().to_string(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(b)) => b.to_string(),
        _ => String::new(),
    }
}

fn flag(v: &Value, key: &str) -> bool {
    match v.get(key) {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_i64().unwrap_or(0) != 0,
        Some(Value::String(s)) => {
            matches!(s.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes")
        }
        _ => false,
    }
}

fn driver_type(driver: &str) -> Option<DatabaseType> {
    Some(match driver.trim().to_ascii_lowercase().as_str() {
        "postgresql" | "postgres" | "cockroachdb" | "redshift" | "greenplum" => {
            DatabaseType::PostgreSQL
        }
        "mysql" | "mariadb" => DatabaseType::MySQL,
        "sqlite" => DatabaseType::SQLite,
        "sqlserver" | "mssql" => DatabaseType::MsSQL,
        "redis" => DatabaseType::Redis,
        "mongodb" | "mongo" => DatabaseType::MongoDB,
        _ => return None,
    })
}

/// id grup → nama dari `ConnectionGroups.plist`.
fn group_names(groups: Option<&Value>) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for g in groups.and_then(Value::as_array).into_iter().flatten() {
        let id = ["ID", "Id", "GroupID"]
            .iter()
            .map(|k| text(g, k))
            .find(|s| !s.is_empty());
        let name = ["Name", "GroupName"]
            .iter()
            .map(|k| text(g, k))
            .find(|s| !s.is_empty());
        if let (Some(id), Some(name)) = (id, name) {
            out.insert(id, name);
        }
    }
    out
}

/// Parse isi `Connections.plist` (sudah dalam bentuk JSON).
pub fn parse_tableplus(json: &Value, groups: Option<&Value>) -> Result<ImportReport, String> {
    let list = json
        .as_array()
        .ok_or("not a TablePlus connections file (expected a list)")?;
    let groups = group_names(groups);
    let mut report = ImportReport::default();
    for c in list {
        let name = Some(text(c, "ConnectionName"))
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| "TablePlus connection".to_string());
        let driver = text(c, "Driver");
        let Some(db_type) = driver_type(&driver) else {
            report
                .skipped
                .push((name, format!("Unsupported driver {driver}")));
            continue;
        };
        let dsn = if db_type == DatabaseType::SQLite {
            let path = Some(text(c, "DatabasePath"))
                .filter(|p| !p.is_empty())
                .unwrap_or_else(|| text(c, "DatabaseName"));
            if path.is_empty() {
                report.skipped.push((name, "no database file".to_string()));
                continue;
            }
            ParsedDsn {
                db_type,
                host: String::new(),
                port: String::new(),
                username: String::new(),
                password: String::new(),
                database: path,
                ssl: false,
            }
        } else {
            let host = text(c, "DatabaseHost");
            if host.is_empty() {
                report.skipped.push((name, "no host".to_string()));
                continue;
            }
            ParsedDsn {
                db_type: db_type.clone(),
                host,
                port: Some(text(c, "DatabasePort"))
                    .filter(|p| !p.is_empty())
                    .unwrap_or_else(|| default_port(&db_type).to_string()),
                username: text(c, "DatabaseUser"),
                password: String::new(),
                database: text(c, "DatabaseName"),
                ssl: false,
            }
        };
        let ssh = (flag(c, "isOverSSH") && !text(c, "ServerAddress").is_empty()).then(|| {
            let key_path = if flag(c, "isUsePrivateKey") {
                ["PrivateKeyPath", "ServerPrivateKeyName"]
                    .iter()
                    .map(|k| text(c, k))
                    .find(|s| !s.is_empty())
                    .unwrap_or_default()
            } else {
                String::new()
            };
            SshTunnel {
                host: text(c, "ServerAddress"),
                port: Some(text(c, "ServerPort"))
                    .filter(|p| !p.is_empty())
                    .unwrap_or_else(|| "22".to_string()),
                username: text(c, "ServerUser"),
                key_path,
            }
        });
        let folder = groups.get(&text(c, "GroupID")).cloned();
        report.connections.push(ImportedConnection {
            name,
            folder,
            dsn,
            ssh,
        });
    }
    report.connections.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLIST: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<array>
  <dict>
    <key>ConnectionName</key><string>Shop PG</string>
    <key>Driver</key><string>PostgreSQL</string>
    <key>DatabaseHost</key><string>db.internal</string>
    <key>DatabasePort</key><string>6432</string>
    <key>DatabaseUser</key><string>app</string>
    <key>DatabaseName</key><string>shop</string>
    <key>isOverSSH</key><true/>
    <key>ServerAddress</key><string>bastion.example</string>
    <key>ServerPort</key><string>2222</string>
    <key>ServerUser</key><string>deploy</string>
    <key>isUsePrivateKey</key><true/>
    <key>PrivateKeyPath</key><string>/Users/me/.ssh/id_ed25519</string>
    <key>GroupID</key><string>G1</string>
  </dict>
  <dict>
    <key>ConnectionName</key><string>Notes</string>
    <key>Driver</key><string>SQLite</string>
    <key>DatabasePath</key><string>/tmp/notes.db</string>
  </dict>
  <dict>
    <key>ConnectionName</key><string>Old</string>
    <key>Driver</key><string>Oracle</string>
  </dict>
</array>
</plist>"#;

    const GROUPS: &str = r#"<plist version="1.0"><array>
  <dict><key>ID</key><string>G1</string><key>Name</key><string>Production</string></dict>
</array></plist>"#;

    fn by<'a>(r: &'a ImportReport, name: &str) -> &'a ImportedConnection {
        r.connections.iter().find(|c| c.name == name).expect(name)
    }

    #[test]
    fn xml_plist_to_json_types() {
        let v = xml_plist_to_json(
            r#"<plist><dict>
              <key>s</key><string>x</string><key>i</key><integer>42</integer>
              <key>r</key><real>1.5</real><key>t</key><true/><key>f</key><false/>
              <key>d</key><date>2024-01-02T03:04:05Z</date>
              <key>b</key><data>
                aGVs
                bG8=
              </data>
              <key>a</key><array><integer>1</integer><string>two</string></array>
            </dict></plist>"#,
        )
        .expect("plist");
        assert_eq!(
            v,
            serde_json::json!({"s": "x", "i": 42, "r": 1.5, "t": true, "f": false,
                "d": "2024-01-02T03:04:05Z", "b": "aGVsbG8=", "a": [1, "two"]})
        );
        assert!(xml_plist_to_json("<html/>").is_err());
        assert!(xml_plist_to_json("<plist><dict><string>x</string></dict></plist>").is_err());
    }

    #[test]
    fn parses_tableplus_connections_with_ssh() {
        let r = parse_tableplus(&xml_plist_to_json(PLIST).expect("plist"), None).expect("parse");
        let pg = by(&r, "Shop PG");
        assert_eq!(pg.dsn.db_type, DatabaseType::PostgreSQL);
        assert_eq!(
            (pg.dsn.host.as_str(), pg.dsn.port.as_str()),
            ("db.internal", "6432")
        );
        assert_eq!(pg.dsn.username, "app");
        assert_eq!(pg.dsn.database, "shop");
        assert!(pg.dsn.password.is_empty());
        assert_eq!(
            pg.ssh,
            Some(SshTunnel {
                host: "bastion.example".into(),
                port: "2222".into(),
                username: "deploy".into(),
                key_path: "/Users/me/.ssh/id_ed25519".into(),
            })
        );
        assert_eq!(pg.folder, None);
        assert_eq!(
            r.skipped,
            vec![("Old".to_string(), "Unsupported driver Oracle".to_string())]
        );
    }

    #[test]
    fn sqlite_uses_database_path() {
        let r = parse_tableplus(&xml_plist_to_json(PLIST).expect("plist"), None).expect("parse");
        let lite = by(&r, "Notes");
        assert_eq!(lite.dsn.db_type, DatabaseType::SQLite);
        assert_eq!(lite.dsn.database, "/tmp/notes.db");
        assert!(lite.ssh.is_none());
    }

    #[test]
    fn group_names_become_subfolders() {
        let groups = xml_plist_to_json(GROUPS).expect("groups");
        let r = parse_tableplus(&xml_plist_to_json(PLIST).expect("plist"), Some(&groups))
            .expect("parse");
        assert_eq!(by(&r, "Shop PG").folder.as_deref(), Some("Production"));
        assert_eq!(by(&r, "Notes").folder, None);
    }

    #[test]
    fn private_key_key_names_both_accepted() {
        let v = serde_json::json!([{
            "ConnectionName": "K", "Driver": "MySQL", "DatabaseHost": "h",
            "isOverSSH": 1, "ServerAddress": "b", "ServerUser": "u",
            "isUsePrivateKey": "1", "ServerPrivateKeyName": "/k/id_rsa"
        }]);
        let r = parse_tableplus(&v, None).expect("parse");
        let ssh = r.connections[0].ssh.clone().expect("ssh");
        assert_eq!(ssh.key_path, "/k/id_rsa");
        assert_eq!(ssh.port, "22");
        assert_eq!(r.connections[0].dsn.port, "3306");
    }

    #[test]
    fn binary_plist_magic_detected() {
        assert!(is_binary_plist(b"bplist00\x01\x02"));
        assert!(!is_binary_plist(PLIST.as_bytes()));
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn binary_plist_off_macos_is_rejected() {
        let dir = std::env::temp_dir().join(format!("tabular-tp-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("mkdir");
        let f = dir.join("Connections.plist");
        std::fs::write(&f, b"bplist00\x00\x01garbage").expect("write");
        let e = load_tableplus(&f).expect_err("binary");
        assert_eq!(e, BINARY_PLIST_OFF_MACOS);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn not_a_list_is_error() {
        assert!(parse_tableplus(&serde_json::json!({"a": 1}), None).is_err());
    }
}
