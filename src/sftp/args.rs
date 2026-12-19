//! Program, argumen, dan env untuk `sftp` dan `ssh` dari `ConnectionConfig`.
//!
//! Opsi OpenSSH diambil dari `ssh_tunnel::common_ssh_options`, jadi jump host,
//! port non-22, kunci, dan kebijakan host key sama persis dengan tunnel koneksi
//! yang sama. Autentikasi password memakai `sshpass -e`: password hanya ada di
//! env `SSHPASS` proses anak, tidak pernah di argumen.

use super::SftpError;
use crate::models::structs::ConnectionConfig;
use crate::ssh_tunnel;

/// Perintah siap dijalankan. `Debug` hanya mencetak nama variabel env,
/// tidak pernah nilainya (`SSHPASS`).
#[derive(Clone, PartialEq, Eq)]
pub struct SshProgram {
    pub program: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
}

impl std::fmt::Debug for SshProgram {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let keys: Vec<&str> = self.env.iter().map(|(k, _)| k.as_str()).collect();
        f.debug_struct("SshProgram")
            .field("program", &self.program)
            .field("args", &self.args)
            .field("env_keys", &keys)
            .finish()
    }
}

/// Pastikan koneksi punya cukup data SSH untuk `sftp`/`ssh`.
pub fn validate(conn: &ConnectionConfig) -> Result<(), SftpError> {
    if conn.ssh_host.trim().is_empty() || conn.ssh_username.trim().is_empty() {
        return Err(SftpError::NotConfigured);
    }
    if ssh_tunnel::uses_password(conn) && conn.ssh_password.trim().is_empty() {
        return Err(SftpError::MissingPassword);
    }
    Ok(())
}

/// `true` bila koneksi punya host dan user SSH (dipakai menu untuk
/// menampilkan "Browse Files over SSH").
pub fn has_ssh_settings(conn: &ConnectionConfig) -> bool {
    !conn.ssh_host.trim().is_empty() && !conn.ssh_username.trim().is_empty()
}

/// Bungkus `inner` (program OpenSSH) dengan `sshpass -e` bila perlu.
/// `c_locale`: hanya untuk `sftp` batch (bulan di `ls -l` dan pesan galat
/// dalam bahasa Inggris); terminal interaktif memakai locale user karena
/// `ssh` bisa meneruskan `LC_*` ke server.
fn wrap(
    conn: &ConnectionConfig,
    inner: &str,
    inner_args: Vec<String>,
    c_locale: bool,
) -> SshProgram {
    let mut env = Vec::new();
    if c_locale {
        env.push(("LC_ALL".to_string(), "C".to_string()));
    }
    if ssh_tunnel::uses_password(conn) {
        env.push(("SSHPASS".to_string(), conn.ssh_password.trim().to_string()));
        let mut args = vec!["-e".to_string(), inner.to_string()];
        args.extend(inner_args);
        SshProgram {
            program: "sshpass".to_string(),
            args,
            env,
        }
    } else {
        SshProgram {
            program: inner.to_string(),
            args: inner_args,
            env,
        }
    }
}

/// `sftp` dalam mode batch yang membaca perintah dari stdin (`-b -`).
///
/// Urutan penting: `sftp -b` menambahkan `-oBatchMode=yes` ke `ssh`, dan
/// OpenSSH memakai nilai PERTAMA sebuah opsi. Opsi koneksi (termasuk
/// `BatchMode=no` untuk password) karena itu diletakkan sebelum `-b`.
pub fn sftp_program(conn: &ConnectionConfig) -> Result<SshProgram, SftpError> {
    validate(conn)?;
    let mut args = ssh_tunnel::common_ssh_options(conn);
    args.push("-P".to_string());
    args.push(ssh_tunnel::ssh_port(conn));
    args.push("-b".to_string());
    args.push("-".to_string());
    args.push(ssh_tunnel::ssh_destination(conn));
    Ok(wrap(conn, "sftp", args, true))
}

/// `ssh -t` interaktif untuk terminal tersemat.
pub fn ssh_program(conn: &ConnectionConfig) -> Result<SshProgram, SftpError> {
    validate(conn)?;
    let mut args = ssh_tunnel::common_ssh_options(conn);
    args.push("-t".to_string());
    args.push("-p".to_string());
    args.push(ssh_tunnel::ssh_port(conn));
    args.push(ssh_tunnel::ssh_destination(conn));
    Ok(wrap(conn, "ssh", args, false))
}

#[cfg(test)]
#[allow(clippy::field_reassign_with_default)]
pub(crate) mod tests {
    use super::*;
    use crate::models::enums::SshAuthMethod;

    pub(crate) fn conn(password: bool) -> ConnectionConfig {
        let mut c = ConnectionConfig::default();
        c.id = Some(9);
        c.ssh_enabled = true;
        c.ssh_host = "app.example.com".into();
        c.ssh_port = "2222".into();
        c.ssh_username = "deploy".into();
        c.ssh_jump_host = "bastion:22".into();
        if password {
            c.ssh_auth_method = SshAuthMethod::Password;
            c.ssh_password = "s3cr3t-pass".into();
        } else {
            c.ssh_auth_method = SshAuthMethod::Key;
            c.ssh_private_key = "/keys/id_ed25519".into();
        }
        c
    }

    #[test]
    fn password_never_in_sftp_args() {
        let p = sftp_program(&conn(true)).unwrap();
        assert_eq!(p.program, "sshpass");
        assert_eq!(p.args[..2], ["-e".to_string(), "sftp".to_string()]);
        assert!(p.args.iter().all(|a| !a.contains("s3cr3t")));
        assert!(
            p.env
                .iter()
                .any(|(k, v)| k == "SSHPASS" && v == "s3cr3t-pass")
        );
        let dbg = format!("{p:?}");
        assert!(!dbg.contains("s3cr3t"), "{dbg}");
        assert!(dbg.contains("SSHPASS"));
        let ssh = ssh_program(&conn(true)).unwrap();
        assert!(ssh.args.iter().all(|a| !a.contains("s3cr3t")));
    }

    #[test]
    fn batch_mode_override_precedes_dash_b() {
        let p = sftp_program(&conn(true)).unwrap();
        let batch_no = p.args.iter().position(|a| a == "BatchMode=no").unwrap();
        let dash_b = p.args.iter().position(|a| a == "-b").unwrap();
        assert!(batch_no < dash_b);
        assert_eq!(p.args[dash_b + 1], "-");
        // `sftp` memakai `-P` untuk port, `ssh` memakai `-p`.
        let port = p.args.iter().position(|a| a == "-P").unwrap();
        assert_eq!(p.args[port + 1], "2222");
        assert!(!p.args.contains(&"-p".to_string()));
        assert_eq!(
            p.args.last().map(String::as_str),
            Some("deploy@app.example.com")
        );
        let k = sftp_program(&conn(false)).unwrap();
        assert_eq!(k.program, "sftp");
        assert!(k.args.contains(&"/keys/id_ed25519".to_string()));
        assert!(k.args.contains(&"-J".to_string()));
        assert!(k.env.iter().all(|(k, _)| k != "SSHPASS"));
    }

    #[test]
    fn ssh_program_matches_tunnel_options() {
        let c = conn(false);
        let p = ssh_program(&c).unwrap();
        let common = ssh_tunnel::common_ssh_options(&c);
        assert_eq!(p.args[..common.len()], common[..]);
        let port = p.args.iter().position(|a| a == "-p").unwrap();
        assert_eq!(p.args[port + 1], "2222");
        assert!(p.args.contains(&"-t".to_string()));
        assert!(p.env.iter().all(|(k, _)| k != "LC_ALL"));
    }

    #[test]
    fn validation_errors() {
        let mut c = conn(true);
        c.ssh_password.clear();
        assert!(matches!(sftp_program(&c), Err(SftpError::MissingPassword)));
        c.ssh_host.clear();
        assert!(matches!(sftp_program(&c), Err(SftpError::NotConfigured)));
        assert!(!has_ssh_settings(&c));
    }
}
