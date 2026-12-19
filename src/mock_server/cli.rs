//! `tabular mock <workspace|project>`: jalankan mock server dari terminal
//! sampai Ctrl+C. Default hanya 127.0.0.1; `--host 0.0.0.0` harus diketik
//! eksplisit dan diberi peringatan.

use std::net::{IpAddr, Ipv4Addr};
use std::time::Duration;

use super::{MockOptions, compile, start};

const USAGE: &str = "\
USAGE:
  tabular mock <workspace|project> [--port 4010] [--host 127.0.0.1] [--no-cors]

Serves an API collection from its saved response examples until Ctrl+C.
<workspace|project> is a collection id or name, or a project id or name.
Pick an example per request with the X-Mock-Example header or ?__example=<name>;
X-Mock-Status: <code> picks the first example with that status.
";

/// Argumen `tabular mock`.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct MockCliArgs {
    pub target: String,
    pub port: u16,
    pub host: IpAddr,
    pub cors: bool,
}

pub(crate) fn parse_args(args: &[String]) -> Result<MockCliArgs, String> {
    let mut target = None;
    let mut port = super::DEFAULT_PORT;
    let mut host = IpAddr::V4(Ipv4Addr::LOCALHOST);
    let mut cors = true;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--port" => {
                let v = it.next().ok_or("--port needs a value")?;
                port = v
                    .parse()
                    .map_err(|_| format!("--port must be a number from 0 to 65535, got '{v}'"))?;
            }
            "--host" => {
                let v = it.next().ok_or("--host needs a value")?;
                host = v
                    .parse()
                    .map_err(|_| format!("--host must be an IP address, got '{v}'"))?;
            }
            "--no-cors" => cors = false,
            s if s.starts_with('-') => return Err(format!("unknown option {s}\n\n{USAGE}")),
            s if target.is_none() => target = Some(s.to_string()),
            s => return Err(format!("unexpected argument '{s}'\n\n{USAGE}")),
        }
    }
    let target =
        target.ok_or_else(|| format!("`tabular mock` needs a collection or project\n\n{USAGE}"))?;
    Ok(MockCliArgs {
        target,
        port,
        host,
        cors,
    })
}

/// Collection untuk `key`: id/nama collection, lalu id/nama project.
fn resolve_workspace(
    workspaces: &[crate::http_collection::HttpWorkspace],
    projects: &[crate::project::Project],
    key: &str,
) -> Option<usize> {
    let by_ws = workspaces.iter().position(|w| w.id == key).or_else(|| {
        workspaces
            .iter()
            .position(|w| w.name.eq_ignore_ascii_case(key))
    });
    by_ws.or_else(|| {
        let project = crate::project::find_project(projects, key)?;
        let id = project.http_workspace_id.as_deref()?;
        workspaces.iter().position(|w| w.id == id)
    })
}

pub fn run(args: &[String]) -> Result<(), String> {
    if matches!(args.first().map(String::as_str), Some("--help" | "-h")) {
        print!("{USAGE}");
        return Ok(());
    }
    let args = parse_args(args)?;
    let workspaces = crate::http_collection::load_workspaces();
    let projects = crate::project::projects();
    let idx = resolve_workspace(&workspaces, &projects, &args.target)
        .ok_or_else(|| format!("No workspace or project named '{}'", args.target))?;
    let ws = &workspaces[idx];
    let routes = compile(ws);
    let total = routes.routes.len();
    let without = routes
        .routes
        .iter()
        .filter(|r| r.examples.is_empty())
        .count();
    if !args.host.is_loopback() {
        eprintln!(
            "Warning: listening on {}. Anyone on your network can read these responses.",
            args.host
        );
    }
    let handle = start(
        args.host,
        args.port,
        routes,
        MockOptions {
            cors: args.cors,
            delay_ms: 0,
            // `--host` non-loopback = mode LAN eksplisit.
            allow_remote: !args.host.is_loopback(),
        },
    )
    .map_err(|e| e.to_string())?;
    let shown_host = if args.host.is_unspecified() {
        "127.0.0.1".to_string()
    } else {
        args.host.to_string()
    };
    println!(
        "Mock server for \"{}\" on http://{}:{} ({} routes, {} without examples)",
        ws.name,
        shown_host,
        handle.addr.port(),
        total,
        without
    );
    println!("Press Ctrl+C to stop.");
    crate::runtime::block_on(async {
        let mut printed = 0usize;
        let mut last_seen = None;
        let ctrl_c = tokio::signal::ctrl_c();
        tokio::pin!(ctrl_c);
        loop {
            tokio::select! {
                _ = &mut ctrl_c => break,
                _ = tokio::time::sleep(Duration::from_millis(200)) => {
                    // Cetak hit baru; log dibatasi LOG_CAPACITY, jadi
                    // bandingkan dengan entri terakhir yang sudah dicetak.
                    let log = handle.log_snapshot();
                    let start_at = match &last_seen {
                        Some(last) => log
                            .iter()
                            .rposition(|h| h == last)
                            .map_or(0, |i| i + 1),
                        None => 0,
                    };
                    for hit in &log[start_at..] {
                        let example = hit
                            .example
                            .as_deref()
                            .map(|e| format!(" ({e})"))
                            .unwrap_or_default();
                        println!("{} {} -> {}{}", hit.method, hit.path, hit.status, example);
                        printed += 1;
                    }
                    if let Some(last) = log.last() {
                        last_seen = Some(last.clone());
                    }
                }
            }
        }
        println!("Stopped after {printed} request(s).");
    })
    .ok_or("The background runtime is not available")?;
    drop(handle);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn parse_args_defaults_and_errors() {
        let a = parse_args(&s(&["shop"])).expect("defaults");
        assert_eq!(
            a,
            MockCliArgs {
                target: "shop".into(),
                port: 4010,
                host: IpAddr::V4(Ipv4Addr::LOCALHOST),
                cors: true,
            }
        );
        let a = parse_args(&s(&[
            "shop",
            "--port",
            "0",
            "--host",
            "0.0.0.0",
            "--no-cors",
        ]))
        .expect("options");
        assert_eq!((a.port, a.host.is_unspecified(), a.cors), (0, true, false));
        assert!(parse_args(&s(&["shop", "--port", "x"])).is_err());
        assert!(parse_args(&s(&["shop", "--host", "localhost"])).is_err());
        assert!(parse_args(&s(&["shop", "--bogus"])).is_err());
        let err = parse_args(&[]).expect_err("no target");
        assert!(err.contains("USAGE"), "{err}");
    }

    #[test]
    fn resolves_workspace_then_project() {
        use crate::http_collection::HttpWorkspace;
        let ws = vec![
            HttpWorkspace {
                id: "ws_a".into(),
                name: "Shop API".into(),
                ..Default::default()
            },
            HttpWorkspace {
                id: "ws_b".into(),
                name: "Other".into(),
                ..Default::default()
            },
        ];
        let mut p = crate::project::Project::new("Billing");
        p.http_workspace_id = Some("ws_b".into());
        let projects = vec![p];
        assert_eq!(resolve_workspace(&ws, &projects, "ws_a"), Some(0));
        assert_eq!(resolve_workspace(&ws, &projects, "shop api"), Some(0));
        assert_eq!(resolve_workspace(&ws, &projects, "Billing"), Some(1));
        assert_eq!(resolve_workspace(&ws, &projects, "nope"), None);
    }
}
