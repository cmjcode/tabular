//! Penjadwal Security Audit harian selama Tabular terbuka.
//!
//! Aturan jatuh tempo sama dengan Data Health (`data_checks::schedule_due`
//! lewat `model::audit_due`). Run terjadwal hanya memakai aturan: tanpa AI,
//! tanpa probe Production, scope Database/Api/Code saja. Semua baca disk dan
//! audit berjalan di thread latar; `tick` di render path hanya mengambil
//! hasil yang sudah ada.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::NaiveDateTime;
use eframe::egui;

use super::Tabular;
use crate::security_audit::model::{
    AuditRun, AuditSettings, RunDiff, Scope, Severity, audit_due, diff, scheduled_request_setup,
};
use crate::security_audit::run::AuditRequest;
use crate::security_audit::{code, run, store};

type Slot<T> = Arc<Mutex<Option<T>>>;

/// Jeda antar pemuatan ulang jadwal dari disk.
const RELOAD_EVERY: Duration = Duration::from_secs(60);

/// Masukan keputusan per project, dimuat job latar.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ScheduleInputs {
    pub project_id: String,
    pub settings: AuditSettings,
    /// Mulainya run terbaru (manual atau terjadwal), waktu lokal.
    pub last_started: Option<NaiveDateTime>,
}

/// Hasil satu run terjadwal: run baru, run sebelumnya, pengaturan terbaru.
struct Outcome {
    run: AuditRun,
    previous: Option<AuditRun>,
    settings: AuditSettings,
}

#[derive(Clone, Default)]
struct Scheduler {
    last_load: Option<Instant>,
    load_job: Option<Slot<Vec<ScheduleInputs>>>,
    inputs: Vec<ScheduleInputs>,
    /// Project yang sudah dimulai penjadwal ini (waktu lokal mulai), agar
    /// masukan lama dari disk tidak memicu run kedua di hari yang sama.
    started: HashMap<String, NaiveDateTime>,
    jobs: Vec<(String, Slot<Result<Outcome, String>>)>,
}

fn scheduler_id() -> egui::Id {
    egui::Id::new("security_audit_scheduler")
}

fn spawn<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Slot<T> {
    let slot: Slot<T> = Arc::new(Mutex::new(None));
    let out = slot.clone();
    std::thread::spawn(move || {
        let v = f();
        if let Ok(mut g) = out.lock() {
            *g = Some(v);
        }
    });
    slot
}

fn take<T>(slot: &Slot<T>) -> Option<T> {
    slot.lock().ok().and_then(|mut g| g.take())
}

/// RFC 3339 -> waktu lokal naive (format `started_at` di `AuditRun`).
fn local_naive(rfc: &str) -> Option<NaiveDateTime> {
    chrono::DateTime::parse_from_rfc3339(rfc)
        .ok()
        .map(|d| d.with_timezone(&chrono::Local).naive_local())
}

// ─── Helper murni (dites) ───────────────────────────────────────────────────

/// Project yang jatuh tempo sekarang dan tidak sedang diaudit.
pub(crate) fn due_projects(
    inputs: &[ScheduleInputs],
    now: NaiveDateTime,
    running: &dyn Fn(&str) -> bool,
) -> Vec<String> {
    inputs
        .iter()
        .filter(|i| !running(&i.project_id))
        .filter(|i| audit_due(&i.settings, now, i.last_started))
        .map(|i| i.project_id.clone())
        .collect()
}

/// Gabungkan waktu mulai yang diketahui penjadwal ke masukan dari disk:
/// yang terbaru dipakai.
fn with_started(
    inputs: &[ScheduleInputs],
    started: &HashMap<String, NaiveDateTime>,
) -> Vec<ScheduleInputs> {
    inputs
        .iter()
        .map(|i| {
            let mut i = i.clone();
            if let Some(s) = started.get(&i.project_id) {
                i.last_started = Some(i.last_started.map_or(*s, |l| l.max(*s)));
            }
            i
        })
        .collect()
}

/// Kabar untuk pengguna: hanya bila ada temuan aturan baru yang terbuka
/// dengan severity High atau Critical.
pub(crate) fn notice_text(
    project_name: &str,
    diff: &RunDiff,
    run: &AuditRun,
    settings: &AuditSettings,
) -> Option<String> {
    let new: HashSet<&str> = diff.new.iter().map(String::as_str).collect();
    let n = run
        .open_findings(settings)
        .iter()
        .filter(|f| f.severity >= Severity::High && new.contains(f.fingerprint.as_str()))
        .map(|f| f.fingerprint.as_str())
        .collect::<HashSet<_>>()
        .len();
    (n > 0).then(|| format!("Scheduled audit of {project_name}: {n} new High/Critical finding(s)"))
}

/// Scope run terjadwal: tidak pernah lebih dari Database, Api, Code.
fn scheduled_scopes(
    setup: &crate::security_audit::model::AuditSetup,
    has_repos: bool,
) -> Vec<Scope> {
    let mut scopes = Vec::new();
    if setup.databases {
        scopes.push(Scope::Database);
    }
    if setup.api {
        scopes.push(Scope::Api);
    }
    if setup.code && has_repos {
        scopes.push(Scope::Code);
    }
    scopes
}

// ─── Job latar ──────────────────────────────────────────────────────────────

/// Muat pengaturan dan run terbaru untuk project yang jadwalnya aktif.
fn spawn_load(project_ids: Vec<String>) -> Slot<Vec<ScheduleInputs>> {
    spawn(move || {
        let dir = store::audit_dir();
        let me = crate::http_tests::operator_and_host().0;
        project_ids
            .into_iter()
            .filter_map(|id| {
                let settings = store::load_settings_in(&dir, &id);
                if !settings.schedule.as_ref().is_some_and(|s| s.enabled) {
                    return None;
                }
                // Run teman setim hasil sync tidak menggantikan run jadwal sendiri.
                let last_started = store::load_runs_in(&dir, &id, 10)
                    .iter()
                    .find(|r| r.operator == me)
                    .and_then(|r| local_naive(&r.started_at));
                Some(ScheduleInputs {
                    project_id: id,
                    settings,
                    last_started,
                })
            })
            .collect()
    })
}

/// Satu audit terjadwal: aturan saja, tanpa AI, tanpa probe Production.
fn spawn_run(
    project: crate::project::Project,
    settings: AuditSettings,
) -> Slot<Result<Outcome, String>> {
    spawn(move || {
        let setup = scheduled_request_setup(&settings);
        // Membaca secret environment: hanya di thread latar.
        let (environment, vars, production) =
            crate::project::environment(Some(&project), setup.environment.as_deref())?;
        let dir = store::audit_dir();
        let previous = store::load_runs_in(&dir, &project.id, 1).into_iter().next();
        let (repos, repo_skips) = if setup.api || setup.code {
            let workspaces = crate::http_collection::load_workspaces();
            let setups = crate::repo_setup::store::RepoSetupStore::default().setups;
            code::project_repos(&project, &workspaces, &setups)
        } else {
            (Vec::new(), Vec::new())
        };
        let scopes = scheduled_scopes(&setup, !repos.is_empty());
        if scopes.is_empty() {
            return Err("no area is selected to audit".to_string());
        }
        let req = AuditRequest {
            project: project.clone(),
            environment,
            vars,
            production,
            scopes,
            allow_production_probes: false,
            repos,
            operator: crate::http_tests::operator_and_host().0,
            extra_skipped: repo_skips,
            previous: previous.clone(),
            changed_code_only: setup.changed_code_only,
            // OSV online hanya bila pengguna sudah memilihnya di setup.
            osv: if setup.code && setup.osv_online {
                crate::security_audit::osv::OsvChoice::Online
            } else {
                crate::security_audit::osv::OsvChoice::Off
            },
            scan_history: setup.scan_history,
            // Run terjadwal tidak pernah menjalankan uji Active API (ADR 0053).
            active: None,
            scheduled: true,
        };
        let cancel = AtomicBool::new(false);
        let run = run::run_and_save(&req, None, None, &mut |_| {}, &cancel)?;
        // Penerimaan risiko bisa berubah selama audit berjalan.
        let settings = store::load_settings_in(&dir, &project.id);
        Ok(Outcome {
            run,
            previous,
            settings,
        })
    })
}

fn project_name(t: &Tabular, project_id: &str) -> String {
    t.projects
        .list
        .iter()
        .find(|p| p.id == project_id)
        .map(|p| p.name.clone())
        .unwrap_or_else(|| project_id.to_string())
}

fn finish(t: &mut Tabular, ctx: &egui::Context, project_id: &str, res: Result<Outcome, String>) {
    let name = project_name(t, project_id);
    match res {
        Ok(out) => {
            let changes = diff(out.previous.as_ref(), &out.run);
            let open = out.run.open_findings(&out.settings).len();
            let verdict = out.run.verdict(&out.settings);
            log::info!("[AUDIT] scheduled audit of {name}: {verdict}, {open} open");
            // Tanpa target temuan dan tanpa nilai: hanya ringkasan.
            crate::engram::record(
                crate::engram::ActivityKind::Test,
                Some(&name),
                format!("Scheduled security audit: {verdict}, {open} open findings"),
            );
            if let Some(text) = notice_text(&name, &changes, &out.run, &out.settings) {
                t.toasts.warning(text);
            }
            super::security_audit_ui::reload_if_idle(t, ctx, project_id);
        }
        Err(e) => {
            log::warn!("[AUDIT] scheduled audit of {name} failed: {e}");
            t.toasts
                .error(format!("Scheduled audit of {name} failed: {e}"));
        }
    }
}

/// Dipanggil tiap frame dari `app_impl`. Tidak memblok: hanya mengambil
/// hasil job dan memulai job baru.
pub(crate) fn tick(t: &mut Tabular, ctx: &egui::Context) {
    let mut sched: Scheduler = ctx.data_mut(|d| d.get_temp(scheduler_id()).unwrap_or_default());

    // 1. Run yang selesai.
    let mut finished = Vec::new();
    sched.jobs.retain(|(pid, slot)| match take(slot) {
        Some(r) => {
            finished.push((pid.clone(), r));
            false
        }
        None => true,
    });
    for (pid, res) in finished {
        finish(t, ctx, &pid, res);
    }

    // 2. Masukan dari disk.
    if let Some(inputs) = sched.load_job.as_ref().and_then(take) {
        sched.load_job = None;
        sched.inputs = inputs;
    }
    let reload = sched.load_job.is_none()
        && sched
            .last_load
            .is_none_or(|t0| t0.elapsed() >= RELOAD_EVERY);
    if reload && !t.projects.list.is_empty() {
        sched.last_load = Some(Instant::now());
        let ids = t.projects.list.iter().map(|p| p.id.clone()).collect();
        sched.load_job = Some(spawn_load(ids));
    }

    // 3. Mulai run yang jatuh tempo.
    if !sched.inputs.is_empty() {
        let now = chrono::Local::now().naive_local();
        let inputs = with_started(&sched.inputs, &sched.started);
        let busy: HashSet<String> = sched.jobs.iter().map(|(p, _)| p.clone()).collect();
        let running =
            |pid: &str| busy.contains(pid) || super::security_audit_ui::project_running(ctx, pid);
        for pid in due_projects(&inputs, now, &running) {
            let Some(project) = t.projects.list.iter().find(|p| p.id == pid).cloned() else {
                continue;
            };
            let Some(settings) = inputs
                .iter()
                .find(|i| i.project_id == pid)
                .map(|i| i.settings.clone())
            else {
                continue;
            };
            log::info!("[AUDIT] scheduled audit of {} started", project.name);
            sched.started.insert(pid.clone(), now);
            sched.jobs.push((pid, spawn_run(project, settings)));
        }
    }

    if !sched.jobs.is_empty() || sched.load_job.is_some() {
        ctx.request_repaint_after(Duration::from_secs(1));
    } else if !sched.inputs.is_empty() {
        ctx.request_repaint_after(RELOAD_EVERY);
    }
    ctx.data_mut(|d| d.insert_temp(scheduler_id(), sched));
}

/// Ada audit terjadwal yang sedang berjalan untuk project ini.
pub(crate) fn scheduled_running(ctx: &egui::Context, project_id: &str) -> bool {
    ctx.data_mut(|d| {
        d.get_temp::<Scheduler>(scheduler_id())
            .is_some_and(|s| s.jobs.iter().any(|(p, _)| p == project_id))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data_checks::CheckSchedule;
    use crate::security_audit::model::{AuditSetup, Category, Finding, FindingSource, fingerprint};

    fn at(h: u32, m: u32) -> NaiveDateTime {
        chrono::NaiveDate::from_ymd_opt(2026, 12, 18)
            .unwrap()
            .and_hms_opt(h, m, 0)
            .unwrap()
    }

    fn input(last: Option<NaiveDateTime>) -> ScheduleInputs {
        ScheduleInputs {
            project_id: "p".into(),
            settings: AuditSettings {
                project_id: "p".into(),
                schedule: Some(CheckSchedule {
                    enabled: true,
                    daily_at: "06:00".into(),
                    environment: None,
                }),
                ..Default::default()
            },
            last_started: last,
        }
    }

    fn finding(check: &str, severity: Severity) -> Finding {
        Finding {
            check: check.into(),
            fingerprint: fingerprint(check, "main / t"),
            scope: Scope::Database,
            category: Category::Access,
            severity,
            title: "t".into(),
            target: "main / t".into(),
            source: FindingSource::Rule,
            ..Default::default()
        }
    }

    #[test]
    fn due_once_per_day_and_never_while_running() {
        let idle = |_: &str| false;
        // Aplikasi baru dibuka 09:00 untuk jadwal 06:00: satu run.
        assert_eq!(due_projects(&[input(None)], at(9, 0), &idle), ["p"]);
        assert!(due_projects(&[input(None)], at(5, 59), &idle).is_empty());
        // Audit manual sedang berjalan: run terjadwal menunggu.
        assert!(due_projects(&[input(None)], at(9, 0), &|p: &str| p == "p").is_empty());
        // Sudah dimulai hari ini.
        assert!(due_projects(&[input(Some(at(6, 5)))], at(9, 0), &idle).is_empty());
        // Run kemarin tidak menghalangi run hari ini.
        let yesterday = at(6, 5) - chrono::Duration::days(1);
        assert_eq!(
            due_projects(&[input(Some(yesterday))], at(9, 0), &idle),
            ["p"]
        );
    }

    #[test]
    fn started_runs_beat_stale_inputs() {
        // Masukan dimuat sebelum run terjadwal tersimpan: waktu mulai dari
        // penjadwal tetap mencegah run kedua.
        let stale = [input(None)];
        let started = HashMap::from([("p".to_string(), at(6, 1))]);
        let merged = with_started(&stale, &started);
        assert_eq!(merged[0].last_started, Some(at(6, 1)));
        assert!(due_projects(&merged, at(9, 0), &|_: &str| false).is_empty());
        // Disk yang lebih baru tidak ditimpa waktu lama.
        let fresh = [input(Some(at(8, 0)))];
        assert_eq!(
            with_started(&fresh, &started)[0].last_started,
            Some(at(8, 0))
        );
    }

    #[test]
    fn notice_only_for_new_high_or_critical() {
        let medium = finding("DB-GOV-001", Severity::Medium);
        let high = finding("DB-ACC-001", Severity::High);
        let critical = finding("DB-ACC-004", Severity::Critical);
        let run_of = |fs: Vec<Finding>| AuditRun {
            run_id: "r".into(),
            findings: fs,
            ..Default::default()
        };
        let mut settings = AuditSettings::default();

        let run = run_of(vec![medium.clone()]);
        assert_eq!(
            notice_text("Shop", &diff(None, &run), &run, &settings),
            None
        );

        let run = run_of(vec![medium.clone(), high.clone()]);
        settings
            .accept(&high.fingerprint, "accepted on purpose", "t")
            .unwrap();
        assert_eq!(
            notice_text("Shop", &diff(None, &run), &run, &settings),
            None
        );

        let run = run_of(vec![medium, high, critical.clone()]);
        let text = notice_text("Shop", &diff(None, &run), &run, &settings).unwrap();
        assert_eq!(
            text,
            "Scheduled audit of Shop: 1 new High/Critical finding(s)"
        );

        // Temuan Critical yang sudah ada di run sebelumnya bukan kabar baru.
        let previous = run_of(vec![critical]);
        assert_eq!(
            notice_text("Shop", &diff(Some(&previous), &run), &run, &settings),
            None
        );
    }

    #[test]
    fn scheduled_scopes_never_exceed_rules_scopes() {
        let all = AuditSetup::default();
        assert_eq!(
            scheduled_scopes(&all, true),
            [Scope::Database, Scope::Api, Scope::Code]
        );
        assert_eq!(scheduled_scopes(&all, false), [Scope::Database, Scope::Api]);
        let none = AuditSetup {
            databases: false,
            api: false,
            code: false,
            ..Default::default()
        };
        assert!(scheduled_scopes(&none, true).is_empty());
    }
}
