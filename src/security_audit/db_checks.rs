//! Cek keamanan dan tata kelola database: fungsi murni dari `DbFacts`.

use super::db_facts::{DbFacts, TableFact, UserFact};
use super::model::{Category, Finding, FindingSource, Scope, Severity, Skipped, fingerprint};

/// Metadata satu cek; dipakai juga oleh cek API dan kode.
#[derive(Debug, Clone, Copy)]
pub struct CheckInfo {
    pub id: &'static str,
    pub title: &'static str,
    pub category: Category,
    pub reference: &'static str,
    pub advice: &'static str,
}

const fn c(
    id: &'static str,
    title: &'static str,
    category: Category,
    reference: &'static str,
    advice: &'static str,
) -> CheckInfo {
    CheckInfo {
        id,
        title,
        category,
        reference,
        advice,
    }
}

pub const DB_CHECKS: &[CheckInfo] = &[
    c(
        "DB-TRN-001",
        "Remote connection without encryption",
        Category::Transport,
        "Encryption in transit",
        "Turn on TLS for this connection, or reach the server through an SSH tunnel, so credentials and data do not cross the network in clear text.",
    ),
    c(
        "DB-TRN-002",
        "TLS without server certificate verification",
        Category::Transport,
        "Encryption in transit",
        "Turn on server certificate verification and give the CA certificate, otherwise anyone on the path can impersonate the server.",
    ),
    c(
        "DB-TRN-003",
        "SSH tunnel accepts unknown host keys",
        Category::Transport,
        "Host authenticity",
        "Add the SSH server's host key to known_hosts and stop accepting unknown keys for this connection.",
    ),
    c(
        "DB-ACC-001",
        "Connection uses a superuser account",
        Category::Access,
        "Least privilege",
        "Create a role with only the privileges this work needs (for example SELECT on the application schema) and connect with it instead of a superuser.",
    ),
    c(
        "DB-ACC-002",
        "Many superuser accounts can log in",
        Category::Access,
        "Least privilege",
        "Keep at most one or two break-glass superusers; remove the superuser attribute from the others (PostgreSQL: ALTER ROLE <name> NOSUPERUSER;).",
    ),
    c(
        "DB-ACC-003",
        "Account can log in from any host",
        Category::Access,
        "Network exposure",
        "Restrict the account to the hosts that need it (CREATE USER 'app'@'10.0.0.%' ...; then DROP USER 'app'@'%';).",
    ),
    c(
        "DB-ACC-004",
        "Account with an empty password",
        Category::Authentication,
        "Authentication",
        "Set a strong password now (ALTER USER '<user>'@'<host>' IDENTIFIED BY '<new password>';) or lock the account (ALTER USER ... ACCOUNT LOCK;).",
    ),
    c(
        "DB-ACC-005",
        "Tables granted to PUBLIC",
        Category::Access,
        "Least privilege",
        "Revoke the grants from PUBLIC and grant them to the roles that need them (REVOKE ALL ON <schema>.<table> FROM PUBLIC;).",
    ),
    c(
        "DB-ACC-006",
        "Default sa login is enabled",
        Category::Access,
        "Default accounts",
        "Disable the sa login (ALTER LOGIN sa DISABLE;) and use named logins with the roles they need.",
    ),
    c(
        "DB-ACC-007",
        "Remote server without a password",
        Category::Authentication,
        "Authentication",
        "Require authentication on the server (Redis: requirepass or ACL users; MongoDB: security.authorization: enabled) and save the credentials in this connection.",
    ),
    c(
        "DB-CFG-001",
        "Server accepts unencrypted connections",
        Category::Configuration,
        "Encryption in transit",
        "Require encrypted connections on the server (PostgreSQL: ssl = on and hostssl rules in pg_hba.conf; MySQL: SET PERSIST require_secure_transport = ON;).",
    ),
    c(
        "DB-CFG-002",
        "Weak password hashing on the server",
        Category::Configuration,
        "Credential storage",
        "Switch to SCRAM or caching_sha2 (PostgreSQL: password_encryption = scram-sha-256; MySQL: default_authentication_plugin = caching_sha2_password) and reset passwords so they are stored again.",
    ),
    c(
        "DB-CFG-003",
        "Dangerous server feature is enabled",
        Category::Configuration,
        "Attack surface",
        "Turn the feature off unless it is needed (MySQL: SET PERSIST local_infile = OFF; SQL Server: EXEC sp_configure 'xp_cmdshell', 0; RECONFIGURE;).",
    ),
    c(
        "DB-CFG-004",
        "Connections are not logged on Production",
        Category::Governance,
        "Audit logging",
        "Turn on connection logging (PostgreSQL: ALTER SYSTEM SET log_connections = on; SELECT pg_reload_conf();) so access can be traced.",
    ),
    c(
        "DB-SEN-001",
        "Column looks like it stores a secret in plain text",
        Category::SensitiveData,
        "Credential storage",
        "Store a slow salted hash (bcrypt, scrypt, Argon2) for passwords, and keep tokens and keys in a secret manager or encrypted, never as plain text.",
    ),
    c(
        "DB-SEN-002",
        "Table holds personal data",
        Category::SensitiveData,
        "Data classification",
        "Record these columns as personal data, restrict who can read them, and consider masking or encryption for exports and non-production copies.",
    ),
    c(
        "DB-GOV-001",
        "Tables without a primary key",
        Category::Governance,
        "Data integrity",
        "Add a primary key to each table so rows can be identified, replicated and audited reliably.",
    ),
    c(
        "DB-GOV-002",
        "Tenant table without row-level security",
        Category::Access,
        "Tenant isolation",
        "Enable row-level security and add a tenant policy (ALTER TABLE <table> ENABLE ROW LEVEL SECURITY; CREATE POLICY ...), or confirm the application always filters by tenant.",
    ),
    c(
        "DB-GOV-003",
        "Tables without change timestamps",
        Category::Governance,
        "Change traceability",
        "Add created_at and updated_at columns (or an audit trigger) so changes to these tables can be traced.",
    ),
];

fn info(id: &str) -> &'static CheckInfo {
    DB_CHECKS
        .iter()
        .find(|c| c.id == id)
        .expect("cek terdaftar di DB_CHECKS")
}

/// Bangun temuan dari cek terdaftar.
pub(crate) fn finding_from(
    info: &CheckInfo,
    scope: Scope,
    severity: Severity,
    target: String,
    evidence: String,
) -> Finding {
    Finding {
        check: info.id.to_string(),
        fingerprint: fingerprint(info.id, &target),
        scope,
        category: info.category,
        severity,
        title: info.title.to_string(),
        target,
        evidence,
        advice: info.advice.to_string(),
        reference: info.reference.to_string(),
        source: FindingSource::Rule,
        ai: None,
    }
}

/// Daftar maksimal `max` butir, sisanya "and N more".
pub(crate) fn list_some(items: &[String], max: usize) -> String {
    let shown = items
        .iter()
        .take(max)
        .cloned()
        .collect::<Vec<_>>()
        .join(", ");
    if items.len() > max {
        format!("{shown} and {} more", items.len() - max)
    } else {
        shown
    }
}

const SECRET_WORDS: &[&str] = &[
    "password",
    "passwd",
    "pwd",
    "secret",
    "token",
    "api_key",
    "apikey",
    "private_key",
];
const SECRET_NOT_SUFFIX: &[&str] = &["_hash", "_digest", "_at", "_id", "_expires"];
const PERSONAL_WORDS: &[&str] = &[
    "email",
    "phone",
    "mobile",
    "no_hp",
    "nik",
    "ktp",
    "npwp",
    "ssn",
    "passport",
    "birth",
    "dob",
    "tgl_lahir",
    "address",
    "alamat",
    "card_number",
    "iban",
    "salary",
    "gaji",
];
const TENANT_COLUMNS: &[&str] = &[
    "tenant_id",
    "company_id",
    "org_id",
    "organization_id",
    "account_id",
];
const TIMESTAMP_COLUMNS: &[&str] = &["created_at", "updated_at", "created_on", "modified_at"];

pub fn looks_secret(column: &str) -> bool {
    let l = column.to_ascii_lowercase();
    SECRET_WORDS.iter().any(|w| l.contains(w)) && !SECRET_NOT_SUFFIX.iter().any(|s| l.ends_with(s))
}

pub fn looks_personal(column: &str) -> bool {
    let l = column.to_ascii_lowercase();
    PERSONAL_WORDS.iter().any(|w| l.contains(w))
}

fn is_text_type(t: &str) -> bool {
    let l = t.to_ascii_lowercase();
    ["char", "text", "clob", "string"]
        .iter()
        .any(|w| l.contains(w))
}

fn user_target(conn: &str, u: &UserFact) -> String {
    match &u.host {
        Some(h) => format!("{conn} / {}@{h}", u.name),
        None => format!("{conn} / {}", u.name),
    }
}

fn table_target(conn: &str, t: &TableFact) -> String {
    format!("{conn} / {}", t.qualified())
}

/// Cek yang bergantung pada fakta tertentu, per engine; dipakai bila query
/// fakta itu gagal.
fn dependent_checks(key: &str, engine: &str) -> (&'static [&'static str], &'static str) {
    match (key, engine) {
        ("current_user", _) => (
            &["DB-ACC-001"],
            "could not read the current user's privileges",
        ),
        ("users", "mysql") => (
            &["DB-ACC-002", "DB-ACC-003", "DB-ACC-004"],
            "could not read the user list",
        ),
        ("users", "mssql") => (
            &["DB-ACC-002", "DB-ACC-006"],
            "could not read the user list",
        ),
        ("users", _) => (&["DB-ACC-002"], "could not read the user list"),
        ("public_grants", _) => (&["DB-ACC-005"], "could not read the PUBLIC grants"),
        ("settings", _) => (
            &["DB-CFG-001", "DB-CFG-002", "DB-CFG-003", "DB-CFG-004"],
            "could not read the server settings",
        ),
        ("tables", _) => (
            &["DB-GOV-001", "DB-GOV-002"],
            "could not read the table list",
        ),
        ("columns", _) => (
            &["DB-SEN-001", "DB-SEN-002", "DB-GOV-003"],
            "could not read the column list",
        ),
        _ => (&[], ""),
    }
}

pub fn check_db(facts: &DbFacts) -> (Vec<Finding>, Vec<Skipped>) {
    let mut out = Vec::new();
    let mut skipped: Vec<Skipped> = facts.skipped.clone();
    let conn = &facts.conn;
    let name = conn.name.as_str();
    let production = conn.environment.as_deref() == Some("production");
    let remote = !conn.host_is_local;
    let db = Scope::Database;
    let prod_high = if production {
        Severity::High
    } else {
        Severity::Medium
    };

    // Fakta yang gagal dibaca: cek yang bergantung padanya dilewati.
    for s in &facts.skipped {
        let Some(key) = s.check.strip_prefix("facts:") else {
            continue;
        };
        let (checks, reason) = dependent_checks(key, &conn.engine);
        for id in checks {
            skipped.push(Skipped {
                check: id.to_string(),
                target: name.to_string(),
                reason: reason.to_string(),
            });
        }
    }

    // Transport.
    if remote && !conn.tls && !conn.ssh {
        out.push(finding_from(
            info("DB-TRN-001"),
            db,
            prod_high,
            name.to_string(),
            format!(
                "{} connection to a remote host with TLS off and no SSH tunnel",
                conn.engine
            ),
        ));
    }
    if conn.tls && !conn.tls_verify {
        out.push(finding_from(
            info("DB-TRN-002"),
            db,
            Severity::Medium,
            name.to_string(),
            "TLS is on but the server certificate is not verified".into(),
        ));
    }
    if conn.ssh && conn.ssh_accepts_unknown_hosts {
        out.push(finding_from(
            info("DB-TRN-003"),
            db,
            Severity::Medium,
            name.to_string(),
            "the SSH tunnel accepts any host key".into(),
        ));
    }

    // Akses.
    if let Some(u) = facts.current_user.as_ref().filter(|u| u.superuser) {
        out.push(finding_from(
            info("DB-ACC-001"),
            db,
            prod_high,
            name.to_string(),
            format!(
                "the audit connected as '{}', which has superuser privileges",
                u.name
            ),
        ));
    }
    if let Some(users) = &facts.users {
        let supers: Vec<String> = users
            .iter()
            .filter(|u| u.superuser && u.can_login)
            .map(|u| u.name.clone())
            .collect();
        if supers.len() > 2 {
            out.push(finding_from(
                info("DB-ACC-002"),
                db,
                Severity::Medium,
                name.to_string(),
                format!(
                    "{} superusers can log in: {}",
                    supers.len(),
                    list_some(&supers, 10)
                ),
            ));
        }
        for u in users {
            if conn.engine == "mysql" && u.can_login && u.host.as_deref() == Some("%") {
                out.push(finding_from(
                    info("DB-ACC-003"),
                    db,
                    Severity::Medium,
                    user_target(name, u),
                    format!("account '{}' is allowed from host '%'", u.name),
                ));
            }
            if u.can_login && u.empty_password == Some(true) {
                out.push(finding_from(
                    info("DB-ACC-004"),
                    db,
                    Severity::Critical,
                    user_target(name, u),
                    format!("account '{}' can log in and has no password", u.name),
                ));
            }
            if conn.engine == "mssql" && u.can_login && u.name.eq_ignore_ascii_case("sa") {
                out.push(finding_from(
                    info("DB-ACC-006"),
                    db,
                    Severity::Medium,
                    user_target(name, u),
                    "the built-in sa login is enabled".into(),
                ));
            }
        }
    }
    if let Some(grants) = facts.public_grants.as_ref().filter(|g| !g.is_empty()) {
        out.push(finding_from(
            info("DB-ACC-005"),
            db,
            Severity::Medium,
            name.to_string(),
            format!(
                "{} grant(s) to PUBLIC: {}",
                grants.len(),
                list_some(grants, 10)
            ),
        ));
    }
    if matches!(conn.engine.as_str(), "redis" | "mongodb") && remote && !conn.has_password {
        out.push(finding_from(
            info("DB-ACC-007"),
            db,
            Severity::High,
            name.to_string(),
            format!(
                "{} server on a remote host, connection has no password",
                conn.engine
            ),
        ));
    }

    // Konfigurasi server.
    let setting = |k: &str| facts.settings.get(k).map(String::as_str);
    if remote
        && (setting("ssl") == Some("off") || setting("require_secure_transport") == Some("off"))
    {
        let which = if setting("ssl") == Some("off") {
            "ssl = off"
        } else {
            "require_secure_transport = OFF"
        };
        out.push(finding_from(
            info("DB-CFG-001"),
            db,
            Severity::Medium,
            name.to_string(),
            format!("server setting {which}"),
        ));
    }
    if setting("password_encryption") == Some("md5")
        || setting("default_authentication_plugin") == Some("mysql_native_password")
    {
        let which = if setting("password_encryption") == Some("md5") {
            "password_encryption = md5"
        } else {
            "default_authentication_plugin = mysql_native_password"
        };
        out.push(finding_from(
            info("DB-CFG-002"),
            db,
            Severity::Medium,
            name.to_string(),
            format!("server setting {which}"),
        ));
    }
    if setting("local_infile") == Some("on") || setting("xp_cmdshell") == Some("1") {
        let which = if setting("local_infile") == Some("on") {
            "local_infile = ON"
        } else {
            "xp_cmdshell is enabled"
        };
        out.push(finding_from(
            info("DB-CFG-003"),
            db,
            Severity::High,
            name.to_string(),
            format!("server setting {which}"),
        ));
    }
    if production && setting("log_connections") == Some("off") {
        out.push(finding_from(
            info("DB-CFG-004"),
            db,
            Severity::Low,
            name.to_string(),
            "server setting log_connections = off".into(),
        ));
    }

    // Data sensitif dan tata kelola, per tabel.
    let mut no_pk = Vec::new();
    let mut no_ts = Vec::new();
    for t in &facts.tables {
        let qualified = t.qualified();
        for (col, ty) in &t.columns {
            if looks_secret(col) && is_text_type(ty) {
                out.push(finding_from(
                    info("DB-SEN-001"),
                    db,
                    Severity::Medium,
                    format!("{name} / {qualified}.{col}"),
                    format!("column '{col}' ({ty}) looks like a secret stored as text"),
                ));
            }
        }
        let personal: Vec<String> = t
            .columns
            .iter()
            .filter(|(c, _)| looks_personal(c))
            .map(|(c, _)| c.clone())
            .collect();
        if !personal.is_empty() {
            out.push(finding_from(
                info("DB-SEN-002"),
                db,
                Severity::Info,
                table_target(name, t),
                format!("personal data columns: {}", personal.join(", ")),
            ));
        }
        if !t.has_primary_key {
            no_pk.push(qualified.clone());
        }
        let has = |names: &[&str]| {
            t.columns
                .iter()
                .any(|(c, _)| names.iter().any(|n| c.eq_ignore_ascii_case(n)))
        };
        if t.rls_enabled == Some(false) && has(TENANT_COLUMNS) {
            out.push(finding_from(
                info("DB-GOV-002"),
                db,
                Severity::Low,
                table_target(name, t),
                format!("table {qualified} has a tenant column and row-level security is off"),
            ));
        }
        if t.columns.len() >= 3 && !has(TIMESTAMP_COLUMNS) {
            no_ts.push(qualified);
        }
    }
    if !no_pk.is_empty() {
        out.push(finding_from(
            info("DB-GOV-001"),
            db,
            Severity::Low,
            name.to_string(),
            format!(
                "{} table(s) without a primary key: {}",
                no_pk.len(),
                list_some(&no_pk, 20)
            ),
        ));
    }
    if !no_ts.is_empty() {
        out.push(finding_from(
            info("DB-GOV-003"),
            db,
            Severity::Info,
            name.to_string(),
            format!(
                "{} table(s) without created_at/updated_at: {}",
                no_ts.len(),
                list_some(&no_ts, 20)
            ),
        ));
    }
    (out, skipped)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::security_audit::db_facts::{ConnFacts, DbFacts, TableFact, UserFact};

    fn ids(f: &DbFacts) -> Vec<String> {
        check_db(f).0.iter().map(|x| x.check.clone()).collect()
    }

    fn table(schema: Option<&str>, name: &str, pk: bool, cols: &[&str]) -> TableFact {
        TableFact {
            schema: schema.map(str::to_string),
            name: name.into(),
            has_primary_key: pk,
            rls_enabled: None,
            columns: cols
                .iter()
                .map(|c| (c.to_string(), "text".to_string()))
                .collect(),
        }
    }

    fn local_pg() -> DbFacts {
        DbFacts {
            conn: ConnFacts {
                name: "main".into(),
                engine: "postgresql".into(),
                host_is_local: true,
                has_password: true,
                ..Default::default()
            },
            current_user: Some(UserFact {
                name: "app".into(),
                can_login: true,
                ..Default::default()
            }),
            users: Some(vec![]),
            public_grants: Some(vec![]),
            tables: vec![table(
                Some("public"),
                "orders",
                true,
                &["id", "total", "created_at"],
            )],
            ..Default::default()
        }
    }

    fn user(
        name: &str,
        host: Option<&str>,
        superuser: bool,
        login: bool,
        empty: Option<bool>,
    ) -> UserFact {
        UserFact {
            name: name.into(),
            host: host.map(str::to_string),
            superuser,
            can_login: login,
            empty_password: empty,
        }
    }

    #[test]
    fn clean_local_database_has_no_findings() {
        let (f, s) = check_db(&local_pg());
        assert!(f.is_empty(), "{f:?}");
        assert!(s.is_empty(), "{s:?}");
    }

    #[test]
    fn transport_checks() {
        let mut f = local_pg();
        f.conn.host_is_local = false;
        f.conn.environment = Some("production".into());
        let (found, _) = check_db(&f);
        let t = found
            .iter()
            .find(|x| x.check == "DB-TRN-001")
            .expect("DB-TRN-001");
        assert_eq!(t.severity, Severity::High);
        assert_eq!(t.target, "main");
        f.conn.environment = Some("staging".into());
        let (found, _) = check_db(&f);
        assert_eq!(
            found
                .iter()
                .find(|x| x.check == "DB-TRN-001")
                .unwrap()
                .severity,
            Severity::Medium
        );
        f.conn.ssh = true;
        assert!(!ids(&f).contains(&"DB-TRN-001".to_string()));
        f.conn.ssh = false;
        f.conn.host_is_local = true;
        assert!(!ids(&f).contains(&"DB-TRN-001".to_string()));
        f.conn.tls = true;
        f.conn.tls_verify = false;
        assert!(ids(&f).contains(&"DB-TRN-002".to_string()));
        f.conn.ssh = true;
        f.conn.ssh_accepts_unknown_hosts = true;
        assert!(ids(&f).contains(&"DB-TRN-003".to_string()));
    }

    #[test]
    fn access_checks() {
        let mut f = local_pg();
        f.conn.engine = "mysql".into();
        f.users = Some(vec![
            user("root", Some("%"), false, true, Some(false)),
            user("old", Some("localhost"), false, true, Some(true)),
            user("gone", Some("localhost"), false, false, Some(true)),
        ]);
        let (found, _) = check_db(&f);
        let acc3: Vec<&str> = found
            .iter()
            .filter(|x| x.check == "DB-ACC-003")
            .map(|x| x.target.as_str())
            .collect();
        assert_eq!(acc3, ["main / root@%"]);
        let acc4: Vec<&Finding> = found.iter().filter(|x| x.check == "DB-ACC-004").collect();
        assert_eq!(acc4.len(), 1, "locked account must not count");
        assert_eq!(acc4[0].target, "main / old@localhost");
        assert_eq!(acc4[0].severity, Severity::Critical);

        let mut f = local_pg();
        f.users = Some(vec![
            user("a", None, true, true, None),
            user("b", None, true, true, None),
            user("c", None, true, true, None),
        ]);
        assert_eq!(ids(&f).iter().filter(|i| *i == "DB-ACC-002").count(), 1);

        let mut f = local_pg();
        f.current_user.as_mut().unwrap().superuser = true;
        f.conn.environment = Some("production".into());
        let (found, _) = check_db(&f);
        assert_eq!(
            found
                .iter()
                .find(|x| x.check == "DB-ACC-001")
                .unwrap()
                .severity,
            Severity::High
        );

        let mut f = local_pg();
        f.public_grants = Some((0..12).map(|i| format!("public.t{i} (SELECT)")).collect());
        let (found, _) = check_db(&f);
        let g = found.iter().find(|x| x.check == "DB-ACC-005").unwrap();
        assert!(g.evidence.contains("and 2 more"), "{}", g.evidence);

        let mut f = local_pg();
        f.conn.engine = "mssql".into();
        f.users = Some(vec![user("sa", None, false, true, None)]);
        assert!(ids(&f).contains(&"DB-ACC-006".to_string()));

        let f = DbFacts {
            conn: ConnFacts {
                name: "cache".into(),
                engine: "redis".into(),
                host_is_local: false,
                tls: true,
                tls_verify: true,
                has_password: false,
                ..Default::default()
            },
            ..Default::default()
        };
        let (found, skipped) = check_db(&f);
        assert_eq!(
            found.iter().map(|x| x.check.as_str()).collect::<Vec<_>>(),
            ["DB-ACC-007"]
        );
        assert!(
            skipped.is_empty(),
            "Redis has no catalog checks: {skipped:?}"
        );
    }

    #[test]
    fn config_checks() {
        let mut f = local_pg();
        f.settings.insert("local_infile".into(), "on".into());
        let (found, _) = check_db(&f);
        assert_eq!(
            found
                .iter()
                .find(|x| x.check == "DB-CFG-003")
                .unwrap()
                .severity,
            Severity::High
        );
        let mut f = local_pg();
        f.settings
            .insert("password_encryption".into(), "md5".into());
        assert!(ids(&f).contains(&"DB-CFG-002".to_string()));
        let mut f = local_pg();
        f.settings.insert("ssl".into(), "off".into());
        assert!(
            !ids(&f).contains(&"DB-CFG-001".to_string()),
            "local: no finding"
        );
        f.conn.host_is_local = false;
        f.conn.tls = true;
        assert!(ids(&f).contains(&"DB-CFG-001".to_string()));
        let mut f = local_pg();
        f.settings.insert("log_connections".into(), "off".into());
        assert!(!ids(&f).contains(&"DB-CFG-004".to_string()));
        f.conn.environment = Some("production".into());
        assert!(ids(&f).contains(&"DB-CFG-004".to_string()));
    }

    #[test]
    fn column_name_heuristics() {
        for c in ["password", "user_pwd", "api_key", "refresh_token"] {
            assert!(looks_secret(c), "{c}");
        }
        for c in [
            "password_hash",
            "token_expires",
            "token_id",
            "password_changed_at",
        ] {
            assert!(!looks_secret(c), "{c}");
        }
        for c in ["Email", "no_hp", "nik", "alamat_rumah", "tgl_lahir"] {
            assert!(looks_personal(c), "{c}");
        }
        assert!(!looks_personal("unique_key"));
    }

    #[test]
    fn sensitive_column_checks() {
        let mut f = local_pg();
        f.tables = vec![TableFact {
            schema: Some("public".into()),
            name: "users".into(),
            has_primary_key: true,
            rls_enabled: None,
            columns: vec![
                ("id".into(), "integer".into()),
                ("password".into(), "text".into()),
                ("pin_token".into(), "integer".into()),
                ("email".into(), "varchar".into()),
                ("no_hp".into(), "varchar".into()),
                ("created_at".into(), "timestamp".into()),
            ],
        }];
        let (found, _) = check_db(&f);
        let sen1: Vec<&str> = found
            .iter()
            .filter(|x| x.check == "DB-SEN-001")
            .map(|x| x.target.as_str())
            .collect();
        assert_eq!(sen1, ["main / public.users.password"], "only text types");
        let sen2: Vec<&Finding> = found.iter().filter(|x| x.check == "DB-SEN-002").collect();
        assert_eq!(sen2.len(), 1);
        assert_eq!(sen2[0].target, "main / public.users");
        assert!(sen2[0].evidence.contains("email") && sen2[0].evidence.contains("no_hp"));
        assert_eq!(sen2[0].severity, Severity::Info);
    }

    #[test]
    fn governance_checks() {
        let mut f = local_pg();
        let mut t = table(
            Some("public"),
            "orders",
            true,
            &["id", "tenant_id", "created_at"],
        );
        t.rls_enabled = Some(false);
        f.tables = vec![t.clone()];
        assert!(ids(&f).contains(&"DB-GOV-002".to_string()));
        t.rls_enabled = Some(true);
        f.tables = vec![t.clone()];
        assert!(!ids(&f).contains(&"DB-GOV-002".to_string()));
        let mut m = local_pg();
        m.conn.engine = "mysql".into();
        t.rls_enabled = None;
        m.tables = vec![t];
        assert!(!ids(&m).contains(&"DB-GOV-002".to_string()));

        let mut f = local_pg();
        f.tables = (0..25)
            .map(|i| {
                table(
                    Some("public"),
                    &format!("t{i:02}"),
                    false,
                    &["id", "a", "created_at"],
                )
            })
            .collect();
        let (found, _) = check_db(&f);
        let g: Vec<&Finding> = found.iter().filter(|x| x.check == "DB-GOV-001").collect();
        assert_eq!(g.len(), 1);
        assert!(g[0].evidence.contains("and 5 more"), "{}", g[0].evidence);
        assert!(g[0].evidence.contains("public.t19") && !g[0].evidence.contains("public.t20"));

        let mut f = local_pg();
        f.tables = vec![
            table(Some("public"), "events", true, &["id", "kind", "payload"]),
            table(Some("public"), "kv", true, &["k", "v"]),
        ];
        let (found, _) = check_db(&f);
        let g3: Vec<&Finding> = found.iter().filter(|x| x.check == "DB-GOV-003").collect();
        assert_eq!(g3.len(), 1);
        assert!(g3[0].evidence.contains("public.events") && !g3[0].evidence.contains("public.kv"));
    }

    #[test]
    fn denied_fact_query_becomes_skipped() {
        let mut f = local_pg();
        f.conn.engine = "mysql".into();
        f.users = None;
        f.skipped.push(Skipped {
            check: "facts:users".into(),
            target: "main".into(),
            reason: "denied".into(),
        });
        let (found, skipped) = check_db(&f);
        assert!(
            !found
                .iter()
                .any(|x| x.check == "DB-ACC-003" || x.check == "DB-ACC-004")
        );
        for id in ["DB-ACC-003", "DB-ACC-004"] {
            let s = skipped.iter().find(|s| s.check == id).expect(id);
            assert_eq!(s.reason, "could not read the user list");
        }
        assert!(
            skipped.iter().any(|s| s.check == "facts:users"),
            "passed through"
        );
    }

    #[test]
    fn every_finding_uses_a_registered_check() {
        let mut f = local_pg();
        f.conn.host_is_local = false;
        f.conn.environment = Some("production".into());
        f.conn.tls = false;
        f.current_user.as_mut().unwrap().superuser = true;
        f.users = Some(vec![
            user("a", Some("%"), true, true, Some(true)),
            user("b", None, true, true, None),
            user("c", None, true, true, None),
        ]);
        f.public_grants = Some(vec!["public.t (SELECT)".into()]);
        for (k, v) in [
            ("ssl", "off"),
            ("password_encryption", "md5"),
            ("local_infile", "on"),
            ("log_connections", "off"),
        ] {
            f.settings.insert(k.into(), v.into());
        }
        let mut t = table(
            Some("public"),
            "u",
            false,
            &["tenant_id", "password", "email"],
        );
        t.rls_enabled = Some(false);
        f.tables = vec![t];
        let (found, _) = check_db(&f);
        assert!(found.len() >= 12, "{}", found.len());
        let mut seen = std::collections::HashSet::new();
        for c in DB_CHECKS {
            assert!(seen.insert(c.id), "duplicate {}", c.id);
        }
        assert_eq!(DB_CHECKS.len(), 19);
        for x in &found {
            assert!(DB_CHECKS.iter().any(|c| c.id == x.check), "{}", x.check);
            assert_eq!(x.fingerprint, fingerprint(&x.check, &x.target));
            assert_eq!(x.scope, Scope::Database);
            assert_eq!(x.source, FindingSource::Rule);
            assert!(!x.title.is_empty() && !x.advice.is_empty() && !x.reference.is_empty());
        }
    }
}
