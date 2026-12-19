//! `tabular docs <project> --out api.html|api.md|api.pdf|api.json`: tulis
//! dokumentasi API project dari terminal atau CI. Format mengikuti ekstensi
//! `--out`. Nilai rahasia environment tidak pernah dibaca (tanpa keychain).

use std::path::PathBuf;

use super::OwnedDocInputs;
use crate::business_flows::BusinessFlowSet;
use crate::http_collection::HttpWorkspace;
use crate::project::Project;

const USAGE: &str = "\
USAGE:
  tabular docs <project> [--workspace <w>] [--env <e>] --out api.html|api.md|api.pdf|api.json
               [--no-flows] [--no-examples]

Writes API documentation for a project from its API collection, saved example
responses and business flows. The format follows the extension of --out
(.html, .md, .pdf or .json). --workspace picks another collection by id or name;
--env fills {{variables}} from that project environment. Tokens, passwords,
cookies and secret variables are never included.
";

/// Argumen `tabular docs`.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct DocsCliArgs {
    pub project: String,
    pub workspace: Option<String>,
    pub env: Option<String>,
    pub out: PathBuf,
    pub include_flows: bool,
    pub include_examples: bool,
}

pub(crate) fn parse_args(args: &[String]) -> Result<DocsCliArgs, String> {
    let mut project = None;
    let mut workspace = None;
    let mut env = None;
    let mut out = None;
    let mut include_flows = true;
    let mut include_examples = true;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--workspace" => {
                workspace = Some(it.next().ok_or("--workspace needs a value")?.clone());
            }
            "--env" => env = Some(it.next().ok_or("--env needs a value")?.clone()),
            "--out" | "-o" => {
                out = Some(PathBuf::from(it.next().ok_or("--out needs a file path")?));
            }
            "--no-flows" => include_flows = false,
            "--no-examples" => include_examples = false,
            s if s.starts_with('-') => return Err(format!("unknown option {s}\n\n{USAGE}")),
            s if project.is_none() => project = Some(s.to_string()),
            s => return Err(format!("unexpected argument '{s}'\n\n{USAGE}")),
        }
    }
    let project = project.ok_or_else(|| format!("`tabular docs` needs a project\n\n{USAGE}"))?;
    let out = out.ok_or_else(|| format!("`tabular docs` needs --out <file>\n\n{USAGE}"))?;
    Ok(DocsCliArgs {
        project,
        workspace,
        env,
        out,
        include_flows,
        include_examples,
    })
}

/// Susun bahan dari data yang sudah dimuat. Terpisah dari [`run`] supaya
/// bisa dites tanpa direktori data global.
pub(crate) fn inputs_for(
    args: &DocsCliArgs,
    projects: &[Project],
    workspaces: &[HttpWorkspace],
) -> Result<OwnedDocInputs, String> {
    let project = crate::project::find_project(projects, &args.project)
        .ok_or_else(|| format!("No project named '{}'", args.project))?;
    let workspace = match &args.workspace {
        Some(key) => Some(
            workspaces
                .iter()
                .find(|w| w.id == *key)
                .or_else(|| workspaces.iter().find(|w| w.name.eq_ignore_ascii_case(key)))
                .ok_or_else(|| format!("No API collection named '{key}'"))?
                .clone(),
        ),
        None => project
            .http_workspace_id
            .as_deref()
            .and_then(|id| workspaces.iter().find(|w| w.id == id))
            .cloned(),
    };
    let env = match &args.env {
        Some(name) => {
            let mut env = project
                .environments
                .iter()
                .find(|e| e.name.eq_ignore_ascii_case(name))
                .ok_or_else(|| {
                    format!(
                        "Project '{}' has no environment named '{name}'",
                        project.name
                    )
                })?
                .clone();
            OwnedDocInputs::scrub_env(&mut env);
            Some(env)
        }
        None => None,
    };
    Ok(OwnedDocInputs {
        project_name: project.name.clone(),
        project_id: Some(project.id.clone()),
        workspace,
        env,
        include_flows: args.include_flows,
        include_examples: args.include_examples,
    })
}

/// Tulis dokumen ke `args.out`; mengembalikan jumlah endpoint.
pub(crate) fn write(
    args: &DocsCliArgs,
    inputs: &OwnedDocInputs,
    flows: Option<&BusinessFlowSet>,
) -> Result<usize, String> {
    let doc = inputs.build_with(flows);
    let bytes = super::render_for_path(&args.out.to_string_lossy(), &doc);
    if let Some(dir) = args.out.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("Could not create {}: {e}", dir.display()))?;
    }
    std::fs::write(&args.out, bytes)
        .map_err(|e| format!("Could not write {}: {e}", args.out.display()))?;
    Ok(doc.endpoint_count)
}

pub fn run(args: &[String]) -> Result<(), String> {
    if matches!(args.first().map(String::as_str), Some("--help" | "-h")) {
        print!("{USAGE}");
        return Ok(());
    }
    let args = parse_args(args)?;
    let projects = crate::project::projects();
    let workspaces = crate::http_collection::load_workspaces();
    let inputs = inputs_for(&args, &projects, &workspaces)?;
    if inputs.workspace.is_none() {
        eprintln!(
            "Note: project '{}' has no API collection; the document only says so.",
            inputs.project_name
        );
    }
    let flows = match (&inputs.project_id, inputs.include_flows) {
        (Some(pid), true) => Some(crate::business_flows::load_set(pid)),
        _ => None,
    };
    let n = write(&args, &inputs, flows.as_ref())?;
    println!("Wrote {} ({n} endpoints)", args.out.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::structs::HttpMethod;

    fn strings(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn parse_args_requires_out() {
        let err = parse_args(&strings(&["Shop"])).err().unwrap_or_default();
        assert!(err.contains("--out"), "{err}");
        assert!(err.contains("USAGE"), "{err}");
        assert!(parse_args(&strings(&["--out", "a.md"])).is_err());
        let ok = parse_args(&strings(&[
            "Shop",
            "--env",
            "Staging",
            "--out",
            "api.pdf",
            "--no-examples",
        ]));
        assert_eq!(
            ok,
            Ok(DocsCliArgs {
                project: "Shop".into(),
                workspace: None,
                env: Some("Staging".into()),
                out: PathBuf::from("api.pdf"),
                include_flows: true,
                include_examples: false,
            })
        );
        assert!(parse_args(&strings(&["Shop", "--out", "a.md", "--bogus"])).is_err());
    }

    #[test]
    fn cli_writes_markdown() {
        let mut project = Project::new("Shop");
        project.http_workspace_id = Some("ws-shop".into());
        let ws = HttpWorkspace {
            id: "ws-shop".into(),
            name: "Shop".into(),
            requests: vec![crate::http_collection::SavedRequest {
                id: "r1".into(),
                workspace_id: "ws-shop".into(),
                name: "List orders".into(),
                method: HttpMethod::GET,
                url: "https://api.shop.test/orders".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let projects = vec![project];
        let workspaces = vec![ws];
        let dir = std::env::temp_dir().join(format!(
            "tabular-docs-cli-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        let out = dir.join("api.md");
        let args = parse_args(&strings(&["shop", "--out", &out.to_string_lossy()]))
            .unwrap_or_else(|e| panic!("{e}"));
        let inputs =
            inputs_for(&args, &projects, &workspaces).unwrap_or_else(|e| panic!("{e}"));
        let n = write(&args, &inputs, None).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(n, 1);
        let text = std::fs::read_to_string(&out).unwrap_or_default();
        assert!(text.starts_with("# Shop API"), "{text}");
        assert!(text.contains("### GET /orders"));
        let _ = std::fs::remove_dir_all(&dir);

        let missing = parse_args(&strings(&["Nope", "--out", "x.md"]))
            .map_err(|e| e.to_string())
            .and_then(|a| inputs_for(&a, &projects, &workspaces).map(|_| ()));
        assert_eq!(missing, Err("No project named 'Nope'".to_string()));
    }
}
