//! Impor data source DataGrip (`dataSources.xml`, opsional
//! `dataSources.local.xml` dan `options/sshConfigs.xml`).
//!
//! Password tidak pernah dibaca: DataGrip menyimpannya di keychain OS.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use super::{ImportReport, ImportedConnection, SshTunnel, default_port};
use crate::deeplink::{ParsedDsn, parse_dsn};
use crate::models::enums::DatabaseType;

/// Driver DataGrip → tipe database Tabular.
fn driver_type(driver_ref: &str) -> Option<DatabaseType> {
    let d = driver_ref.trim().to_ascii_lowercase();
    Some(match d.as_str() {
        "postgresql" | "redshift" | "cockroach" | "greenplum" => DatabaseType::PostgreSQL,
        "mysql" | "mysql.8" | "mysql.5" | "mariadb" => DatabaseType::MySQL,
        "sqlite.xerial" | "sqlite" => DatabaseType::SQLite,
        "sqlserver.ms" | "sqlserver.jb" | "sqlserver" | "azure.ms" => DatabaseType::MsSQL,
        "mongo" | "mongodb" => DatabaseType::MongoDB,
        "redis" => DatabaseType::Redis,
        _ => return None,
    })
}

/// JDBC URL DataGrip → DSN. Password di URL (jarang) selalu dibuang.
fn jdbc_to_dsn(driver_ref: &str, url: &str) -> Result<ParsedDsn, String> {
    let db_type = driver_type(driver_ref)
        .ok_or_else(|| format!("Unsupported driver {}", driver_ref.trim()))?;
    let raw = url.trim();
    let body = raw.strip_prefix("jdbc:").unwrap_or(raw);
    // Normalisasi skema yang tidak dikenal parse_dsn.
    let normalized = if let Some(rest) = body.strip_prefix("jtds:sqlserver://") {
        // jtds:sqlserver://host:port/db;prop=… → sqlserver://host:port;databaseName=db;…
        let (authority_db, props) = rest.split_once(';').unwrap_or((rest, ""));
        let (authority, db) = authority_db.split_once('/').unwrap_or((authority_db, ""));
        let mut s = format!("sqlserver://{authority}");
        if !db.is_empty() {
            s.push_str(&format!(";databaseName={db}"));
        }
        if !props.is_empty() {
            s.push(';');
            s.push_str(props);
        }
        if !s.contains(';') {
            s.push(';');
        }
        s
    } else if let Some(rest) = body.strip_prefix("redshift://") {
        format!("postgresql://{rest}")
    } else if let Some(rest) = body.strip_prefix("sqlserver://") {
        // Selalu lewat jalur properti `;` agar port default 1433 dipakai.
        if rest.contains(';') {
            body.to_string()
        } else {
            format!("sqlserver://{rest};")
        }
    } else {
        body.to_string()
    };
    let mut dsn = parse_dsn(&normalized).map_err(|e| format!("could not read URL: {e}"))?;
    dsn.db_type = db_type.clone();
    dsn.password.clear();
    if dsn.port.is_empty() && db_type != DatabaseType::SQLite {
        dsn.port = default_port(&db_type).to_string();
    }
    Ok(dsn)
}

fn child_text(node: roxmltree::Node, name: &str) -> String {
    node.children()
        .find(|c| c.has_tag_name(name))
        .and_then(|c| c.text())
        .map(|t| t.trim().to_string())
        .unwrap_or_default()
}

fn parse_doc<'a>(xml: &'a str, what: &str) -> Result<roxmltree::Document<'a>, String> {
    roxmltree::Document::parse(xml).map_err(|e| format!("not a DataGrip {what} file: {e}"))
}

/// Info per uuid dari `dataSources.local.xml`.
#[derive(Default)]
struct LocalInfo {
    user: String,
    ssh_id: Option<String>,
}

/// `ssh-config-id` bila tunnel SSH aktif di node data source ini.
fn ssh_config_id(ds: roxmltree::Node) -> Option<String> {
    let props = ds.children().find(|c| c.has_tag_name("ssh-properties"))?;
    let enabled = child_text(props, "enabled");
    if !enabled.eq_ignore_ascii_case("true") {
        return None;
    }
    Some(child_text(props, "ssh-config-id")).filter(|s| !s.is_empty())
}

/// Konfigurasi SSH per id dari `sshConfigs.xml`.
fn parse_ssh_configs(xml: &str) -> Result<HashMap<String, SshTunnel>, String> {
    let doc = parse_doc(xml, "sshConfigs")?;
    let mut out = HashMap::new();
    for n in doc.descendants().filter(|n| n.has_tag_name("sshConfig")) {
        let (Some(id), Some(host)) = (n.attribute("id"), n.attribute("host")) else {
            continue;
        };
        if host.trim().is_empty() {
            continue;
        }
        out.insert(
            id.to_string(),
            SshTunnel {
                host: host.trim().to_string(),
                port: n
                    .attribute("port")
                    .map(str::trim)
                    .filter(|p| !p.is_empty())
                    .unwrap_or("22")
                    .to_string(),
                username: n
                    .attribute("username")
                    .unwrap_or_default()
                    .trim()
                    .to_string(),
                key_path: n
                    .attribute("keyPath")
                    .unwrap_or_default()
                    .trim()
                    .to_string(),
            },
        );
    }
    Ok(out)
}

/// Parse `dataSources.xml` (+ file pendamping bila ada).
pub fn parse_datagrip(
    main_xml: &str,
    local_xml: Option<&str>,
    ssh_configs_xml: Option<&str>,
) -> Result<ImportReport, String> {
    let doc = parse_doc(main_xml, "dataSources")?;
    let sources: Vec<roxmltree::Node> = doc
        .descendants()
        .filter(|n| n.has_tag_name("data-source"))
        .collect();
    if sources.is_empty()
        && !doc
            .descendants()
            .any(|n| n.attribute("name") == Some("DataSourceManagerImpl"))
    {
        return Err("no DataGrip data sources found".to_string());
    }

    let mut local: HashMap<String, LocalInfo> = HashMap::new();
    if let Some(xml) = local_xml {
        let ldoc = parse_doc(xml, "dataSources.local")?;
        for ds in ldoc.descendants().filter(|n| n.has_tag_name("data-source")) {
            if let Some(uuid) = ds.attribute("uuid") {
                local.insert(
                    uuid.to_string(),
                    LocalInfo {
                        user: child_text(ds, "user-name"),
                        ssh_id: ssh_config_id(ds),
                    },
                );
            }
        }
    }
    let ssh_configs = match ssh_configs_xml {
        Some(xml) => parse_ssh_configs(xml)?,
        None => HashMap::new(),
    };

    let mut report = ImportReport::default();
    for ds in sources {
        let name = ds
            .attribute("name")
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .unwrap_or("DataGrip connection")
            .to_string();
        let driver = child_text(ds, "driver-ref");
        let url = child_text(ds, "jdbc-url");
        if url.is_empty() {
            report.skipped.push((name, "no JDBC URL".to_string()));
            continue;
        }
        let mut dsn = match jdbc_to_dsn(&driver, &url) {
            Ok(d) => d,
            Err(e) => {
                report.skipped.push((name, e));
                continue;
            }
        };
        let info = ds.attribute("uuid").and_then(|u| local.get(u));
        let user = child_text(ds, "user-name");
        if !user.is_empty() {
            dsn.username = user;
        } else if let Some(i) = info.filter(|i| !i.user.is_empty()) {
            dsn.username = i.user.clone();
        }
        let ssh_id = ssh_config_id(ds).or_else(|| info.and_then(|i| i.ssh_id.clone()));
        let ssh = ssh_id.and_then(|id| ssh_configs.get(&id).cloned());
        let folder = ds
            .attribute("group")
            .map(str::to_string)
            .or_else(|| Some(child_text(ds, "folder")))
            .map(|f| f.trim().to_string())
            .filter(|f| !f.is_empty());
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

/// File pendamping: `dataSources.local.xml` di folder yang sama dan
/// `../options/sshConfigs.xml` (folder opsi IDE), bila ada.
pub fn datagrip_files_near(path: &Path) -> (Option<PathBuf>, Option<PathBuf>) {
    let dir = path.parent();
    let local = dir
        .map(|d| d.join("dataSources.local.xml"))
        .filter(|p| p.is_file());
    let ssh = dir.and_then(|d| {
        [
            d.join("sshConfigs.xml"),
            d.join("options/sshConfigs.xml"),
            d.parent()
                .map(|p| p.join("options/sshConfigs.xml"))
                .unwrap_or_default(),
        ]
        .into_iter()
        .find(|p| p.is_file())
    });
    (local, ssh)
}

/// Baca file DataGrip beserta pendampingnya (dipanggil dari job latar).
pub fn load_datagrip_file(path: &Path) -> Result<ImportReport, String> {
    let read = |p: &Path| {
        std::fs::read_to_string(p).map_err(|e| format!("Could not read {}: {e}", p.display()))
    };
    let main = read(path)?;
    let (local, ssh) = datagrip_files_near(path);
    let local = local.map(|p| read(&p)).transpose()?;
    let ssh = ssh.map(|p| read(&p)).transpose()?;
    parse_datagrip(&main, local.as_deref(), ssh.as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAIN: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<project version="4">
  <component name="DataSourceManagerImpl" format="xml" multifile-model="true">
    <data-source source="LOCAL" name="shop@localhost" uuid="u-pg" group="Work">
      <driver-ref>postgresql</driver-ref>
      <jdbc-url>jdbc:postgresql://localhost:5433/shop</jdbc-url>
      <user-name>app</user-name>
    </data-source>
    <data-source source="LOCAL" name="crm" uuid="u-my">
      <driver-ref>mysql.8</driver-ref>
      <jdbc-url>jdbc:mysql://db.internal/crm</jdbc-url>
      <ssh-properties><enabled>true</enabled><ssh-config-id>ssh-1</ssh-config-id></ssh-properties>
    </data-source>
    <data-source source="LOCAL" name="notes" uuid="u-lite">
      <driver-ref>sqlite.xerial</driver-ref>
      <jdbc-url>jdbc:sqlite:/tmp/notes.db</jdbc-url>
    </data-source>
    <data-source source="LOCAL" name="erp" uuid="u-ms">
      <driver-ref>sqlserver.ms</driver-ref>
      <jdbc-url>jdbc:sqlserver://sql.internal;databaseName=erp;encrypt=true</jdbc-url>
    </data-source>
    <data-source source="LOCAL" name="legacy" uuid="u-ora">
      <driver-ref>oracle</driver-ref>
      <jdbc-url>jdbc:oracle:thin:@ora:1521:XE</jdbc-url>
    </data-source>
  </component>
</project>"#;

    const LOCAL: &str = r#"<project version="4">
  <component name="dataSourceStorageLocal">
    <data-source name="crm" uuid="u-my"><user-name>crm_user</user-name></data-source>
  </component>
</project>"#;

    const SSH: &str = r#"<application>
  <component name="SshConfigs"><configs>
    <sshConfig authType="OPEN_SSH" host="bastion.example" id="ssh-1" port="2222" username="deploy" keyPath="~/.ssh/id_ed25519"/>
  </configs></component>
</application>"#;

    fn by<'a>(r: &'a ImportReport, name: &str) -> &'a ImportedConnection {
        r.connections.iter().find(|c| c.name == name).expect(name)
    }

    #[test]
    fn parses_pg_mysql_sqlite_mssql_sources() {
        let r = parse_datagrip(MAIN, None, None).expect("parse");
        assert_eq!(r.connections.len(), 4);
        let pg = by(&r, "shop@localhost");
        assert_eq!(pg.dsn.db_type, DatabaseType::PostgreSQL);
        assert_eq!(
            (pg.dsn.host.as_str(), pg.dsn.port.as_str()),
            ("localhost", "5433")
        );
        assert_eq!(pg.dsn.database, "shop");
        assert_eq!(pg.dsn.username, "app");
        assert_eq!(pg.folder.as_deref(), Some("Work"));
        let my = by(&r, "crm");
        assert_eq!(my.dsn.db_type, DatabaseType::MySQL);
        assert_eq!(my.dsn.port, "3306");
        let lite = by(&r, "notes");
        assert_eq!(lite.dsn.db_type, DatabaseType::SQLite);
        assert_eq!(lite.dsn.database, "/tmp/notes.db");
        assert_eq!(by(&r, "erp").dsn.db_type, DatabaseType::MsSQL);
        assert!(r.connections.iter().all(|c| c.dsn.password.is_empty()));
    }

    #[test]
    fn jdbc_sqlserver_properties_parse() {
        let d = jdbc_to_dsn(
            "sqlserver.ms",
            "jdbc:sqlserver://sql.internal;databaseName=erp",
        )
        .expect("dsn");
        assert_eq!(d.host, "sql.internal");
        assert_eq!(d.port, "1433");
        assert_eq!(d.database, "erp");
        let d = jdbc_to_dsn("sqlserver.jb", "jdbc:jtds:sqlserver://sql2:1500/hr").expect("jtds");
        assert_eq!((d.host.as_str(), d.port.as_str()), ("sql2", "1500"));
        assert_eq!(d.database, "hr");
        let d = jdbc_to_dsn("sqlserver.ms", "jdbc:sqlserver://sql3:1444").expect("bare");
        assert_eq!((d.host.as_str(), d.port.as_str()), ("sql3", "1444"));
    }

    #[test]
    fn local_xml_supplies_user_name() {
        let r = parse_datagrip(MAIN, Some(LOCAL), None).expect("parse");
        assert_eq!(by(&r, "crm").dsn.username, "crm_user");
        assert_eq!(by(&r, "shop@localhost").dsn.username, "app");
    }

    #[test]
    fn ssh_config_is_attached_by_id() {
        let r = parse_datagrip(MAIN, Some(LOCAL), Some(SSH)).expect("parse");
        assert_eq!(
            by(&r, "crm").ssh,
            Some(SshTunnel {
                host: "bastion.example".into(),
                port: "2222".into(),
                username: "deploy".into(),
                key_path: "~/.ssh/id_ed25519".into(),
            })
        );
        assert_eq!(by(&r, "shop@localhost").ssh, None);
        // Tanpa sshConfigs.xml: id tidak bisa di-resolve, koneksi tetap diimpor.
        let r = parse_datagrip(MAIN, None, None).expect("parse");
        assert_eq!(by(&r, "crm").ssh, None);
    }

    #[test]
    fn unsupported_driver_is_skipped_with_reason() {
        let r = parse_datagrip(MAIN, None, None).expect("parse");
        assert_eq!(
            r.skipped,
            vec![(
                "legacy".to_string(),
                "Unsupported driver oracle".to_string()
            )]
        );
    }

    #[test]
    fn malformed_xml_is_error() {
        assert!(parse_datagrip("<project><data-source", None, None).is_err());
        assert!(parse_datagrip("<project/>", None, None).is_err());
        assert!(parse_datagrip(MAIN, Some("<nope"), None).is_err());
    }
}
