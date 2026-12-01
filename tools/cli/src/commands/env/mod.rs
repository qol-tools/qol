use crate::commands::dev_bundle::{self, PreparedDevBundle};
use crate::commands::dev_env;
use crate::commands::dev_env::resources::{self as dev_resources, Admission};
use crate::commands::emu;
use crate::commands::flow;
use crate::host_facade;
use anyhow::{anyhow, bail, Context, Result};
use qol_dev_env::{CleanupState, ReportStatus, ResolutionState, ResolvedEnvironment, RunSummary};
use qol_dev_orchestrator::{ImageImportStart, ImageImportWorkerRequest, RunHandle, RunTicket};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

mod dev_session;

const READY_TIMEOUT: Duration = Duration::from_secs(5 * 60);
const READY_POLL_INTERVAL: Duration = Duration::from_millis(25);
const TEARDOWN_TIMEOUT: Duration = Duration::from_secs(15);
const TYPED_WORKER_TERMINATION_GRACE: Duration = Duration::from_secs(2);
const UP_USAGE: &str =
    "qol env up <environment> [--count N] [--memory-mb N] [--cpus N] [--windowed] [--dev-worktree PATH] [--usb-host PATH] [--force]";
const SWEEP_FIELD: &str = "stale_launch_sweep";
const IMAGE_IMPORT_USAGE: &str =
    "qol env image import <environment> <source> --worktree <absolute-path> [--run-id ID]";

#[derive(Clone, Debug, PartialEq, Eq)]
struct UpArgs {
    environment_id: String,
    run_id: Option<String>,
    count: usize,
    memory_mb: Option<u64>,
    cpus: Option<u16>,
    windowed: bool,
    dev_worktree: Option<PathBuf>,
    usb_host: Option<PathBuf>,
    force: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ImageImportArgs {
    environment_id: String,
    source: PathBuf,
    worktree: PathBuf,
    run_id: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct CleanupRepairSummary {
    pub(crate) repaired: usize,
    pub(crate) swept: usize,
    pub(crate) remaining: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct CleanupWarningSummary {
    total: usize,
    reasons: BTreeMap<String, usize>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum DoctorAction {
    Inspect,
    Repair,
    Clear(dev_resources::LeaseClearSelection),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LanePhase {
    Attempting,
    Launching,
    Spawned,
    Running,
}

impl LanePhase {
    fn as_str(self) -> &'static str {
        match self {
            Self::Attempting => "attempting",
            Self::Launching => "launching",
            Self::Spawned => "spawned",
            Self::Running => "running",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Lane {
    run_id: String,
    case_root: PathBuf,
    run_dir: PathBuf,
    report_path: PathBuf,
    phase: LanePhase,
    dev_session: Option<dev_session::DevSessionEvidence>,
}

impl Lane {
    fn attempted(run_id: String, runs_root: &Path) -> Self {
        let run_dir = runs_root.join(&run_id);
        let report_path = run_dir.join("report.json");
        Self {
            run_id,
            case_root: runs_root.to_path_buf(),
            run_dir,
            report_path,
            phase: LanePhase::Attempting,
            dev_session: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct TeardownResult {
    run_id: String,
    status: &'static str,
    verification: &'static str,
    report_status: Option<String>,
    stop_error: Option<String>,
}

impl TeardownResult {
    fn succeeded(&self) -> bool {
        self.status == "pass"
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum CleanupVerification {
    Pending,
    Complete,
    Incomplete(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ReportLifecycle {
    status: String,
    cleanup: CleanupVerification,
    finished_at_unix_ms: Option<u64>,
}

struct Batch<'a> {
    run_id: &'a str,
    run_dir: &'a Path,
    environment: &'a ResolvedEnvironment,
    count: usize,
    memory_mb: u64,
    cpus: u16,
    windowed: bool,
    dev_bundle: Option<&'a PreparedDevBundle>,
    admission: Admission,
    lanes: &'a [Lane],
    teardown: &'a [TeardownResult],
    status: &'a str,
    error: Option<&'a str>,
    started_at_unix_ms: u64,
    finished_at_unix_ms: Option<u64>,
}

enum BatchExecution {
    Running(Vec<Lane>),
    RolledBack {
        lanes: Vec<Lane>,
        error: String,
        teardown: Vec<TeardownResult>,
        cancelled: bool,
    },
}

trait CancellationSource {
    fn is_cancelled(&self) -> bool;

    fn escalation_requested(&self) -> bool {
        false
    }
}

impl CancellationSource for qol_process::CancellationToken {
    fn is_cancelled(&self) -> bool {
        self.is_cancelled()
    }

    fn escalation_requested(&self) -> bool {
        self.escalation_requested()
    }
}

struct EnvironmentCancellation<'a> {
    signals: &'a qol_process::CancellationToken,
    inbox: &'a qol_dev_env::CancellationInbox,
}

impl CancellationSource for EnvironmentCancellation<'_> {
    fn is_cancelled(&self) -> bool {
        self.signals.is_cancelled() || self.inbox.is_requested().unwrap_or(true)
    }

    fn escalation_requested(&self) -> bool {
        self.signals.escalation_requested()
    }
}

pub(crate) fn run(args: &[OsString], verbose: bool) -> Result<()> {
    let Some(command) = args.first().and_then(|arg| arg.to_str()) else {
        print_help();
        return Ok(());
    };
    let rest = &args[1..];
    if crate::cli::help_only(rest) {
        print_help();
        return Ok(());
    }
    match command {
        "list" => cmd_list(rest),
        "doctor" => cmd_doctor(rest),
        "up" => cmd_up(rest, verbose),
        "image" => cmd_image(rest, verbose),
        "cancel" => cmd_cancel(rest),
        "runs" => cmd_runs(rest),
        "down" => cmd_down(rest, verbose),
        "shot" => cmd_shot(rest, verbose),
        "exec" => cmd_exec(rest, verbose),
        "drag" => cmd_drag(rest, verbose),
        "help" | "-h" | "--help" => {
            print_help();
            Ok(())
        }
        other => bail!("unknown env command `{other}`\n\n{}", help_text()),
    }
}

fn cmd_image(args: &[OsString], verbose: bool) -> Result<()> {
    let Some(command) = args.first().and_then(|argument| argument.to_str()) else {
        bail!("usage: {IMAGE_IMPORT_USAGE}");
    };
    match command {
        "import" => cmd_image_import(&args[1..], verbose),
        "help" | "-h" | "--help" => {
            println!("{IMAGE_IMPORT_USAGE}");
            Ok(())
        }
        other => bail!("unknown env image command `{other}`\nusage: {IMAGE_IMPORT_USAGE}"),
    }
}

fn cmd_image_import(args: &[OsString], verbose: bool) -> Result<()> {
    let parsed = parse_image_import_args(args)?;
    let run_id = match parsed.run_id {
        Some(run_id) => run_id,
        None => emu::new_run_id("image-import")?,
    };
    let start = ImageImportStart {
        environment_id: parsed.environment_id,
        source: parsed.source,
        worktree: parsed.worktree,
        run_id,
    };
    let executable = std::env::current_exe().context("failed to resolve the qol executable")?;
    let cancellation = qol_process::CancellationToken::install()
        .context("failed to install image-import cancellation handlers")?;
    let mut handle = start_typed_image_import(&executable, start, verbose)?;
    println!("Image import run: {}", handle.ticket().run_id);
    println!(
        "Worker log: {}",
        handle.ticket().worker_log_path()?.display()
    );
    let receipt = wait_for_typed_image_import(&mut handle, &cancellation)?;
    println!("Verified image: {}", receipt.image_path.display());
    println!("Verification report: {}", receipt.report_path.display());
    Ok(())
}

pub(crate) fn run_image_import_worker(args: &[OsString]) -> Result<()> {
    if !args.is_empty() {
        bail!("internal image-import worker accepts typed standard input only");
    }
    qol_dev_env::require_host_session_cleared()
        .context("internal image-import worker refused host session access")?;
    let request = qol_dev_orchestrator::read_image_import_worker_request(std::io::stdin().lock())?;
    let plan = emu::image_import::plan_image_import(
        emu::image_import::ImageImportRequest {
            environment_id: request.start.environment_id.clone(),
            source: request.start.source.clone(),
            run_id: Some(request.start.run_id.clone()),
            worktree: request.start.worktree.clone(),
        },
        request.verbose,
    )?;
    let expected_ticket = request.start.ticket(&request.image_root)?;
    if plan.report_path != expected_ticket.report_path {
        bail!("image-import configuration changed after the worker ticket was issued");
    }
    if plan.fingerprint()? != request.plan_fingerprint {
        bail!("image-import plan changed before the typed worker started; retry the import");
    }
    emu::image_import::execute_image_import(plan, request.verbose)?;
    Ok(())
}

pub(crate) fn start_typed_image_import(
    executable: &Path,
    start: ImageImportStart,
    verbose: bool,
) -> Result<RunHandle> {
    start.validate()?;
    let plan = emu::image_import::plan_image_import(
        emu::image_import::ImageImportRequest {
            environment_id: start.environment_id.clone(),
            source: start.source.clone(),
            run_id: Some(start.run_id.clone()),
            worktree: start.worktree.clone(),
        },
        verbose,
    )?;
    let canonical_start = ImageImportStart {
        environment_id: start.environment_id,
        source: start.source.canonicalize().with_context(|| {
            format!("failed to resolve image source {}", start.source.display())
        })?,
        worktree: start.worktree.canonicalize().with_context(|| {
            format!(
                "failed to resolve image-import worktree {}",
                start.worktree.display()
            )
        })?,
        run_id: start.run_id,
    };
    let ticket = canonical_start.ticket(&plan.image_root)?;
    if ticket.report_path != plan.report_path {
        bail!("image-import plan produced a mismatched report path");
    }
    let plan_fingerprint = plan.fingerprint()?;
    let guardian = qol_process::process_tree_guardian_command(executable);
    qol_dev_orchestrator::start_image_import_worker(
        executable,
        guardian,
        ImageImportWorkerRequest {
            start: canonical_start,
            image_root: plan.image_root,
            plan_fingerprint,
            verbose,
        },
        ticket,
    )
}

fn wait_for_typed_image_import(
    handle: &mut RunHandle,
    cancellation: &qol_process::CancellationToken,
) -> Result<emu::image_import::ImageImportReceipt> {
    let worker_log = handle.ticket().worker_log_path()?;
    handle.wait_with_cancellation(
        cancellation,
        "image-import",
        TYPED_WORKER_TERMINATION_GRACE,
        Some(&worker_log),
        |_report| {},
        || {},
        || {},
        || {
            emu::image_import::reconcile_leased_imports().context(
                "image-import worker tree stopped, but its report could not be reconciled",
            )?;
            dev_env::reconcile_resources().context(
                "image-import worker tree stopped, but its resource lease could not be reconciled",
            )?;
            Ok(())
        },
        |handle, report, worker_success| {
            image_import_receipt(handle.ticket(), report, worker_success)
        },
    )
}

fn image_import_receipt(
    ticket: &RunTicket,
    summary: qol_dev_env::RunSummary,
    worker_success: bool,
) -> Result<emu::image_import::ImageImportReceipt> {
    if summary.status != ReportStatus::Pass {
        let error = summary
            .error
            .as_deref()
            .unwrap_or("image verification did not pass");
        bail!(
            "image import ended `{}`: {error}; report: {}; worker log: {}",
            summary.status.as_str(),
            summary.report_path.display(),
            ticket.worker_log_path()?.display()
        );
    }
    if !worker_success {
        bail!(
            "image-import worker exited unsuccessfully after publishing a passing report: {}; worker log: {}",
            summary.report_path.display(),
            ticket.worker_log_path()?.display()
        );
    }
    let report = ticket
        .read()?
        .context("passing image-import report disappeared")?;
    let promotion = report
        .document()
        .pointer("/workflow/promotion")
        .context("passing image-import report has no promotion receipt")?;
    if promotion.get("status").and_then(Value::as_str) != Some("published") {
        bail!("passing image-import report has no published image receipt");
    }
    let image_path = promotion
        .get("image_path")
        .and_then(Value::as_str)
        .map(PathBuf::from)
        .context("passing image-import report has no verified image path")?;
    if !image_path.is_absolute() {
        bail!("passing image-import report has a non-absolute image path");
    }
    Ok(emu::image_import::ImageImportReceipt {
        run_id: ticket.run_id.clone(),
        image_path,
        report_path: ticket.report_path.clone(),
    })
}

fn cmd_list(args: &[OsString]) -> Result<()> {
    require_no_args(args, "qol env list")?;
    let environments = dev_env::discover()?;
    if environments.is_empty() {
        println!("No development environments are defined in flows/envs.");
        return Ok(());
    }
    println!(
        "{:<30} {:<12} {:<8} IMAGE",
        "ENVIRONMENT", "STATE", "BACKEND"
    );
    for environment in environments {
        println!(
            "{:<30} {:<12} {:<8} {}",
            environment.definition.id,
            environment.state.as_str(),
            environment.definition.backend,
            display_optional_path(environment.image_path.as_deref())
        );
    }
    Ok(())
}

fn cmd_cancel(args: &[OsString]) -> Result<()> {
    let run_id = required_selector(args, "qol env cancel <batch-run-id>")?;
    let path = qol_dev_env::request_cancellation(&run_id)?;
    println!("Cancellation requested for {run_id}: {}", path.display());
    Ok(())
}

fn cmd_doctor(args: &[OsString]) -> Result<()> {
    let action = parse_doctor_action(args)?;
    let repair_requested = matches!(&action, DoctorAction::Repair);
    let environments = dev_env::discover()?;
    match action {
        DoctorAction::Inspect => {}
        DoctorAction::Repair => {
            let (cleanup, reserved) = reconcile_cleanup_reports(&environments)?;
            println!(
                "Repair complete: {} lane(s), {} MiB, {} CPU(s) remain reserved.",
                reserved.lanes, reserved.memory_mb, reserved.cpus
            );
            println!(
                "Cleanup reports: {} legacy proof record(s) upgraded, {} stale launch(es) \
                 swept, {} warning(s) remain.",
                cleanup.repaired, cleanup.swept, cleanup.remaining
            );
        }
        DoctorAction::Clear(selection) => {
            let outcome = dev_resources::clear_leases(selection)?;
            if outcome.removed.is_empty() {
                println!("No matching resource leases were recorded.");
            } else {
                println!("Cleared resource leases: {}", outcome.removed.join(", "));
            }
            if let Some(path) = outcome.backup_path {
                println!("Backup: {}", path.display());
            }
        }
    }
    let config = dev_env::config_path()
        .map(|path| path.display().to_string())
        .unwrap_or_else(|| "unavailable".to_string());
    println!("Config: {config}");
    println!(
        "Available memory: {}",
        display_optional_memory(host_facade::available_memory_mb())
    );
    let inspection = dev_resources::inspect().with_context(|| {
        "resource lease inspection failed; use `qol env doctor --lease-clear --all` only after verifying no sandbox processes are live"
    })?;
    println!(
        "Resource leases: {} record(s), {} lane(s), {} MiB, {} CPU(s)",
        inspection.leases.len(),
        inspection.reserved.lanes,
        inspection.reserved.memory_mb,
        inspection.reserved.cpus
    );
    for lease in inspection.leases {
        println!(
            "  {}: owner {}, {} lane(s), report {}",
            lease.lease_id,
            lease.owner_pid,
            lease.resources.lanes,
            lease.report_path.display()
        );
    }
    for diagnostic in inspection.diagnostics {
        println!("  warning: {diagnostic}");
    }
    let cleanup = cleanup_warning_summary(&environments);
    if !repair_requested && cleanup.total > 0 {
        println!(
            "Cleanup reports: {} warning(s); run `qol env doctor --repair`.",
            cleanup.total
        );
    }
    if !repair_requested && cleanup.total == 0 {
        println!("Cleanup reports: all verified.");
    }
    for (reason, count) in cleanup.reasons {
        println!("  {count}: {reason}");
    }
    if environments.is_empty() {
        println!("Definitions: none");
        return Ok(());
    }
    for environment in environments {
        println!(
            "{}: {} ({})",
            environment.definition.id,
            environment.state.as_str(),
            environment.definition.source.display()
        );
        println!(
            "  image: {}",
            display_optional_path(environment.image_path.as_deref())
        );
        println!(
            "  launch: {} MiB, {} CPU(s), {}",
            environment.definition.boot.memory_mb,
            environment.definition.boot.cpus,
            environment.definition.boot.display
        );
        for message in environment.messages {
            println!("  {message}");
        }
    }
    Ok(())
}

fn migrate_legacy_cleanup_reports(
    environments: &[ResolvedEnvironment],
) -> Result<CleanupRepairSummary> {
    let inventory = qol_dev_env::scan_inventory(environments);
    let mut report_paths = BTreeSet::new();
    for environment in &inventory.environments {
        report_paths.extend(environment.runs.iter().map(|run| run.report_path.clone()));
    }
    report_paths.extend(inventory.flows.iter().map(|run| run.report_path.clone()));
    report_paths.extend(
        inventory
            .unassigned_runs
            .iter()
            .map(|run| run.report_path.clone()),
    );
    let session_paths = report_paths.iter().cloned().collect::<Vec<_>>();
    let allowed_collections = environments
        .iter()
        .filter_map(|environment| environment.run_root.as_deref())
        .flat_map(|run_root| {
            [
                run_root.join("cases"),
                run_root.parent().unwrap_or(run_root).join("qol-emu"),
            ]
        })
        .collect::<BTreeSet<_>>();
    for session_path in session_paths {
        let Some(session) = qol_dev_env::read_report(&session_path)? else {
            continue;
        };
        let field = match session.kind {
            qol_dev_env::ReportKind::EnvironmentBatch => Some("runs"),
            qol_dev_env::ReportKind::FlowFanout => Some("lanes"),
            _ => None,
        };
        let Some(children) = field
            .and_then(|field| session.document().get(field))
            .and_then(Value::as_array)
        else {
            continue;
        };
        for child in children {
            let Some(path) = child
                .get("report")
                .and_then(Value::as_str)
                .map(PathBuf::from)
            else {
                continue;
            };
            let collection = path.parent().and_then(Path::parent);
            if path.file_name().and_then(|name| name.to_str()) == Some("report.json")
                && collection.is_some_and(|root| allowed_collections.contains(root))
            {
                report_paths.insert(path);
            }
        }
    }
    let mut repaired = 0;
    for path in report_paths {
        if matches!(
            qol_dev_env::migrate_legacy_cleanup_report(&path)?,
            qol_dev_env::LegacyCleanupRepair::Repaired { .. }
        ) {
            repaired += 1;
        }
    }
    Ok(CleanupRepairSummary {
        repaired,
        ..CleanupRepairSummary::default()
    })
}

pub(crate) fn reconcile_cleanup() -> Result<CleanupRepairSummary> {
    let environments = dev_env::discover()?;
    reconcile_cleanup_reports(&environments).map(|(cleanup, _)| cleanup)
}

fn reconcile_cleanup_reports(
    environments: &[ResolvedEnvironment],
) -> Result<(CleanupRepairSummary, dev_resources::ReservedResources)> {
    let swept = sweep_stale_launch_lanes(environments)?;
    let mut cleanup = migrate_legacy_cleanup_reports(environments)?;
    reconcile_for_admission()?;
    flow::reconcile_all()?;
    let reserved = dev_env::reconcile_resources()?;
    cleanup.swept = swept;
    cleanup.remaining = cleanup_warning_count(environments);
    Ok((cleanup, reserved))
}

fn sweep_stale_launch_lanes(environments: &[ResolvedEnvironment]) -> Result<usize> {
    let roots = environments
        .iter()
        .filter_map(|environment| environment.run_root.clone())
        .collect::<Vec<_>>();
    let live = emu::live_runs_in_roots(&roots)
        .into_iter()
        .map(|run| run.run_id)
        .collect::<BTreeSet<_>>();
    let swept_at_unix_ms = qol_dev_env::unix_millis()?;
    let mut swept = 0;
    for root in BTreeSet::from_iter(roots.iter().map(PathBuf::as_path)) {
        let entries = match fs::read_dir(root) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => {
                return Err(error).with_context(|| format!("failed to read {}", root.display()))
            }
        };
        for entry in entries.flatten() {
            if !entry.file_type().is_ok_and(|file_type| file_type.is_dir()) {
                continue;
            }
            let path = entry.path().join("report.json");
            swept += sweep_stale_launch_report(&path, root, &live, swept_at_unix_ms)
                .with_context(|| format!("failed to sweep {}", path.display()))?;
        }
    }
    Ok(swept)
}

fn sweep_stale_launch_report(
    path: &Path,
    run_root: &Path,
    live: &BTreeSet<String>,
    swept_at_unix_ms: u64,
) -> Result<usize> {
    let Some(run_dir) = path.parent() else {
        return Ok(0);
    };
    let _lock = lock_batch_run(run_dir)?;
    let content = match fs::read_to_string(path) {
        Ok(content) => content,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(error) => return Err(error).context("failed to read the environment batch report"),
    };
    let mut report: Value =
        serde_json::from_str(&content).context("failed to parse the environment batch report")?;
    if report.get("kind").and_then(Value::as_str) != Some("environment-batch")
        || batch_owner_active(&report)
    {
        return Ok(0);
    }
    let mut swept = 0;
    for run in report
        .get_mut("runs")
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
    {
        if !stale_launch_is_swept(run_root, run, live) {
            continue;
        }
        let Some(run_object) = run.as_object_mut() else {
            continue;
        };
        run_object.insert(
            SWEEP_FIELD.to_string(),
            json!({
                "swept_at_unix_ms": swept_at_unix_ms,
                "evidence": "the batch owner is gone, the lane run directory no longer exists, and no live run claims the lane",
            }),
        );
        swept += 1;
    }
    if swept > 0 {
        write_json(path, &report)?;
    }
    Ok(swept)
}

fn stale_launch_is_swept(run_root: &Path, run: &Value, live: &BTreeSet<String>) -> bool {
    if run.get(SWEEP_FIELD).is_some_and(|sweep| !sweep.is_null())
        || run.get("phase").and_then(Value::as_str) == Some(LanePhase::Attempting.as_str())
    {
        return false;
    }
    let Some(run_id) = run.get("run_id").and_then(Value::as_str) else {
        return false;
    };
    if live.contains(run_id) || !matches!(recorded_lane_lifecycle(run_root, run), Ok(None)) {
        return false;
    }
    let recorded_run_dir = run
        .get("run_dir")
        .and_then(Value::as_str)
        .map(PathBuf::from);
    !run_root.join("cases").join(run_id).exists()
        && recorded_run_dir.is_none_or(|run_dir| !run_dir.exists())
}

fn cleanup_warning_count(environments: &[ResolvedEnvironment]) -> usize {
    cleanup_warning_summary(environments).total
}

fn cleanup_warning_summary(environments: &[ResolvedEnvironment]) -> CleanupWarningSummary {
    let inventory = qol_dev_env::scan_inventory(environments);
    let mut summary = CleanupWarningSummary::default();
    for run in inventory
        .environments
        .iter()
        .flat_map(|environment| environment.attention_runs().map(|(run, _)| run))
        .chain(
            inventory
                .unassigned_runs
                .iter()
                .filter(|run| run.needs_attention()),
        )
    {
        record_cleanup_warning(&mut summary, run);
    }
    summary
}

fn record_cleanup_warning(summary: &mut CleanupWarningSummary, run: &RunSummary) {
    let reason = match &run.cleanup {
        CleanupState::Incomplete(reason) => reason.clone(),
        CleanupState::Pending => "terminal cleanup proof is pending".to_string(),
        CleanupState::Complete => return,
    };
    summary.total += 1;
    *summary.reasons.entry(reason).or_default() += 1;
}

fn parse_doctor_action(args: &[OsString]) -> Result<DoctorAction> {
    if args.is_empty() {
        return Ok(DoctorAction::Inspect);
    }
    if args.len() == 1
        && args[0]
            .to_str()
            .is_some_and(|value| matches!(value, "--repair" | "--fix"))
    {
        return Ok(DoctorAction::Repair);
    }
    if args.len() == 2 && args[0].to_str() == Some("--lease-clear") {
        let target = args[1].to_str().context("lease id must be valid UTF-8")?;
        let selection = if target == "--all" {
            dev_resources::LeaseClearSelection::All
        } else {
            dev_resources::LeaseClearSelection::One(target.to_string())
        };
        return Ok(DoctorAction::Clear(selection));
    }
    bail!("usage: qol env doctor [--repair|--fix|--lease-clear <run-id|--all>]")
}

fn cmd_up(args: &[OsString], verbose: bool) -> Result<()> {
    let parsed = parse_up_args(args)?;
    let signal_cancellation = qol_process::CancellationToken::install()
        .context("failed to install environment cancellation handlers")?;
    reconcile_for_admission()?;
    flow::reconcile_all()?;
    dev_env::reconcile_resources()?;
    let environment = dev_env::find(&parsed.environment_id)?
        .ok_or_else(|| unknown_environment(&parsed.environment_id))?;
    ensure_ready(&environment)?;
    if parsed.dev_worktree.is_some()
        && environment
            .definition
            .capabilities
            .get("flow_adapter")
            .map(String::as_str)
            != Some("mint-cinnamon")
    {
        bail!("artifact-backed qol dev currently requires the Mint Cinnamon guest adapter");
    }
    if parsed.dev_worktree.is_some()
        && !environment
            .definition
            .capabilities
            .contains_key("image_revision")
    {
        bail!("artifact-backed qol dev requires a verified guest image revision");
    }
    let image_path = environment
        .image_path
        .as_deref()
        .context("ready environment has no image path")?;
    let run_root = environment
        .run_root
        .as_deref()
        .context("development environment run root is not configured")?;
    let memory_mb = parsed
        .memory_mb
        .unwrap_or(environment.definition.boot.memory_mb);
    let cpus = parsed.cpus.unwrap_or(environment.definition.boot.cpus);
    let resources = dev_resources::profile(memory_mb, u64::from(cpus))?;
    let memory_mb = u64::from(resources.memory_mb);
    let cpus = resources.cpus;
    let concurrent_lanes = u64::try_from(parsed.count).context("lane count exceeds u64")?;
    let batch_id = match parsed.run_id {
        Some(run_id) => run_id,
        None => emu::new_run_id(&format!("{}-batch", environment.definition.id))?,
    };
    let cancellation_inbox = qol_dev_env::CancellationInbox::for_run(&batch_id)?;
    let cancellation = EnvironmentCancellation {
        signals: &signal_cancellation,
        inbox: &cancellation_inbox,
    };
    if cancellation.is_cancelled() {
        bail!("environment launch cancelled before admission");
    }
    let batch_dir = prepare_batch_dir(run_root, &batch_id)?;
    let case_root = run_root.join("cases");
    let setup = (|| -> Result<_> {
        let started_at_unix_ms = qol_dev_env::unix_millis()?;
        let mut planned_lanes = Vec::with_capacity(parsed.count);
        for _ in 0..parsed.count {
            planned_lanes.push(Lane::attempted(
                emu::new_run_id(&environment.definition.id)?,
                &case_root,
            ));
        }
        Ok((started_at_unix_ms, planned_lanes))
    })();
    let (started_at_unix_ms, planned_lanes) = match setup {
        Ok(setup) => setup,
        Err(error) => {
            let cleanup = remove_unpublished_batch_dir(&batch_dir).err();
            return Err(combine_unpublished_errors(error, cleanup, None));
        }
    };
    let dev_bundle = match parsed
        .dev_worktree
        .as_deref()
        .map(|worktree| dev_bundle::prepare(worktree, &batch_dir))
        .transpose()
    {
        Ok(bundle) => bundle,
        Err(error) => {
            let cleanup = remove_unpublished_batch_dir(&batch_dir).err();
            return Err(combine_unpublished_errors(error, cleanup, None));
        }
    };
    let batch_report_path = run_root.join(&batch_id).join("report.json");
    let (admission, resource_lease) = match dev_resources::reserve(
        &batch_id,
        &batch_report_path,
        dev_resources::AdmissionRequest {
            concurrent_lanes,
            profile: resources,
            recommended_size_gb: environment.definition.image.recommended_size_gb,
            capacity: dev_env::host_capacity(run_root),
            force: parsed.force,
        },
    ) {
        Ok(reservation) => reservation,
        Err(error) => {
            let cleanup = remove_unpublished_batch_dir(&batch_dir).err();
            return Err(combine_unpublished_errors(error, cleanup, None));
        }
    };
    let parent_lease = match resource_lease.child_claim() {
        Ok(parent_lease) => parent_lease,
        Err(error) => {
            return Err(rollback_unpublished_batch(
                resource_lease,
                &batch_dir,
                &batch_id,
                error,
            ))
        }
    };
    let initial_report = write_batch_files(&Batch {
        run_id: &batch_id,
        run_dir: &batch_dir,
        environment: &environment,
        count: parsed.count,
        memory_mb,
        cpus,
        windowed: parsed.windowed,
        dev_bundle: dev_bundle.as_ref(),
        admission,
        lanes: &planned_lanes,
        teardown: &[],
        status: "starting",
        error: None,
        started_at_unix_ms,
        finished_at_unix_ms: None,
    });
    if let Err(error) = initial_report {
        return Err(rollback_unpublished_batch(
            resource_lease,
            &batch_dir,
            &batch_id,
            error.context("failed to publish initial environment ownership"),
        ));
    }
    let execution = execute_owned_batch(
        planned_lanes,
        &cancellation,
        |lane| {
            if verbose {
                println!("Starting lane: {}", lane.run_id);
            }
            let child_args = emu_up_args(EmuUpRequest {
                image_path,
                environment: &environment,
                parent_lease: &parent_lease,
                run_id: &lane.run_id,
                memory_mb,
                cpus,
                windowed: parsed.windowed,
                case_root: &case_root,
                dev_bundle: dev_bundle.as_ref(),
                usb_host: parsed.usb_host.as_deref(),
            })?;
            if let Err(error) = spawn_lane(&child_args, parsed.windowed) {
                lane.phase = LanePhase::Attempting;
                return Err(error);
            }
            lane.phase = LanePhase::Spawned;
            wait_until_running(lane, &cancellation)?;
            if let Some(bundle) = dev_bundle.as_ref() {
                let revision = environment
                    .definition
                    .capabilities
                    .get("image_revision")
                    .context("development sandbox has no guest image revision")?;
                lane.dev_session = Some(dev_session::start(
                    &lane.report_path,
                    &lane.run_id,
                    &environment.definition.id,
                    revision,
                    &bundle.image.manifest_sha256,
                    &bundle.descriptor,
                    || cancellation.is_cancelled(),
                )?);
            }
            lane.phase = LanePhase::Running;
            Ok(())
        },
        |lanes, status| {
            write_batch_files(&Batch {
                run_id: &batch_id,
                run_dir: &batch_dir,
                environment: &environment,
                count: parsed.count,
                memory_mb,
                cpus,
                windowed: parsed.windowed,
                dev_bundle: dev_bundle.as_ref(),
                admission,
                lanes,
                teardown: &[],
                status,
                error: None,
                started_at_unix_ms,
                finished_at_unix_ms: None,
            })
        },
        |lanes| teardown_lanes_cancellable(lanes, verbose, &cancellation),
    );
    let lanes = match execution {
        BatchExecution::Running(lanes) => {
            resource_lease.retain();
            lanes
        }
        BatchExecution::RolledBack {
            lanes,
            error,
            teardown,
            cancelled,
        } => {
            let cleanup_complete = teardown.iter().all(TeardownResult::succeeded);
            let status = rollback_status(cancelled, cleanup_complete);
            let (finished_at_unix_ms, timestamp_error) =
                match cleanup_complete.then(qol_dev_env::unix_millis).transpose() {
                    Ok(timestamp) => (timestamp, None),
                    Err(error) => (None, Some(error)),
                };
            let report_result = write_batch_files(&Batch {
                run_id: &batch_id,
                run_dir: &batch_dir,
                environment: &environment,
                count: parsed.count,
                memory_mb,
                cpus,
                windowed: parsed.windowed,
                dev_bundle: dev_bundle.as_ref(),
                admission,
                lanes: &lanes,
                teardown: &teardown,
                status,
                error: Some(&error),
                started_at_unix_ms,
                finished_at_unix_ms,
            });
            let report_written = report_result.is_ok();
            let payload_cleanup_error = if cleanup_complete && report_written {
                let teardown_by_run = teardown
                    .iter()
                    .map(|result| (result.run_id.clone(), result.clone()))
                    .collect::<BTreeMap<_, _>>();
                reconcile_batch_report_file(&batch_dir.join("report.json"), &teardown_by_run, true)
                    .context("failed to clean the environment development payload")
                    .err()
            } else {
                None
            };
            let report_complete = report_written && payload_cleanup_error.is_none();
            let recording_error = combine_recording_errors(timestamp_error, report_result.err());
            let recording_error = combine_optional_errors(recording_error, payload_cleanup_error);
            let lease_error = if cleanup_complete && report_complete {
                resource_lease
                    .release()
                    .context("failed to release the environment resource lease")
                    .err()
            } else {
                resource_lease.retain();
                None
            };
            let recording_error = combine_optional_errors(recording_error, lease_error);
            return Err(batch_failure(error, &teardown, recording_error));
        }
    };
    println!(
        "Started {} lane(s) for {}.",
        lanes.len(),
        parsed.environment_id
    );
    for lane in &lanes {
        println!("  {}", lane.run_id);
    }
    println!("Report: {}", batch_dir.join("report.json").display());
    Ok(())
}

fn rollback_status(cancelled: bool, cleanup_complete: bool) -> &'static str {
    match (cancelled, cleanup_complete) {
        (true, true) => "cancelled",
        (true, false) => "cancellation-cleanup-incomplete",
        (false, true) => "failed",
        (false, false) => "rollback-incomplete",
    }
}

fn combine_recording_errors(
    timestamp_error: Option<anyhow::Error>,
    report_error: Option<anyhow::Error>,
) -> Option<anyhow::Error> {
    match (timestamp_error, report_error) {
        (Some(timestamp), Some(report)) => Some(anyhow!(
            "failed to timestamp rollback: {timestamp:#}; failed to record rollback: {report:#}"
        )),
        (Some(timestamp), None) => Some(anyhow!("failed to timestamp rollback: {timestamp:#}")),
        (None, Some(report)) => Some(report),
        (None, None) => None,
    }
}

fn combine_optional_errors(
    first: Option<anyhow::Error>,
    second: Option<anyhow::Error>,
) -> Option<anyhow::Error> {
    match (first, second) {
        (Some(first), Some(second)) => Some(anyhow!("{first:#}; {second:#}")),
        (Some(first), None) => Some(first),
        (None, Some(second)) => Some(second),
        (None, None) => None,
    }
}

fn execute_owned_batch(
    mut lanes: Vec<Lane>,
    cancellation: &impl CancellationSource,
    mut launch_lane: impl FnMut(&mut Lane) -> Result<()>,
    mut persist: impl FnMut(&[Lane], &str) -> Result<()>,
    mut rollback: impl FnMut(&[Lane]) -> Vec<TeardownResult>,
) -> BatchExecution {
    let count = lanes.len();
    for index in 0..count {
        if cancellation.is_cancelled() {
            return rolled_back(
                lanes,
                "environment launch cancelled".to_string(),
                true,
                &mut rollback,
            );
        }
        lanes[index].phase = LanePhase::Launching;
        if let Err(error) = persist(&lanes, "starting") {
            lanes[index].phase = LanePhase::Attempting;
            return rolled_back(
                lanes,
                format!(
                    "lane {}/{} ownership could not be recorded: {error:#}",
                    index + 1,
                    count
                ),
                cancellation.is_cancelled(),
                &mut rollback,
            );
        }
        if cancellation.is_cancelled() {
            lanes[index].phase = LanePhase::Attempting;
            return rolled_back(
                lanes,
                "environment launch cancelled".to_string(),
                true,
                &mut rollback,
            );
        }
        if let Err(error) = launch_lane(&mut lanes[index]) {
            return rolled_back(
                lanes,
                format!("lane {}/{} failed: {error:#}", index + 1, count),
                cancellation.is_cancelled(),
                &mut rollback,
            );
        }
        if cancellation.is_cancelled() {
            return rolled_back(
                lanes,
                "environment launch cancelled".to_string(),
                true,
                &mut rollback,
            );
        }
        if let Err(error) = persist(&lanes, "starting") {
            return rolled_back(
                lanes,
                format!(
                    "lane {}/{} running state could not be recorded: {error:#}",
                    index + 1,
                    count
                ),
                cancellation.is_cancelled(),
                &mut rollback,
            );
        }
    }
    if cancellation.is_cancelled() {
        return rolled_back(
            lanes,
            "environment launch cancelled".to_string(),
            true,
            &mut rollback,
        );
    }
    if let Err(error) = persist(&lanes, "running") {
        return rolled_back(
            lanes,
            format!("running batch ownership could not be committed: {error:#}"),
            cancellation.is_cancelled(),
            &mut rollback,
        );
    }
    if cancellation.is_cancelled() {
        return rolled_back(
            lanes,
            "environment launch cancelled".to_string(),
            true,
            &mut rollback,
        );
    }
    BatchExecution::Running(lanes)
}

fn rolled_back(
    lanes: Vec<Lane>,
    error: String,
    cancelled: bool,
    rollback: &mut impl FnMut(&[Lane]) -> Vec<TeardownResult>,
) -> BatchExecution {
    let teardown = rollback(&lanes);
    BatchExecution::RolledBack {
        lanes,
        error,
        teardown,
        cancelled,
    }
}

fn batch_failure(
    error: String,
    teardown: &[TeardownResult],
    report_error: Option<anyhow::Error>,
) -> anyhow::Error {
    let failures = teardown
        .iter()
        .filter(|result| !result.succeeded())
        .map(|result| {
            format!(
                "{}: {}",
                result.run_id,
                result
                    .stop_error
                    .as_deref()
                    .unwrap_or("verification failed")
            )
        })
        .collect::<Vec<_>>();
    let mut details = vec![error];
    if !failures.is_empty() {
        details.push(format!("rollback failures:\n{}", failures.join("\n")));
    }
    if let Some(report_error) = report_error {
        details.push(format!("failed to record rollback: {report_error:#}"));
    }
    anyhow!(details.join("\n"))
}

pub(crate) fn reconcile_for_admission() -> Result<()> {
    let roots = environment_case_roots()?;
    let _ = emu::live_runs_in_roots(&roots);
    reconcile_batch_reports(&[], false)
}

fn cmd_runs(args: &[OsString]) -> Result<()> {
    require_no_args(args, "qol env runs")?;
    let roots = environment_case_roots()?;
    let runs = emu::live_runs_in_roots(&roots);
    reconcile_batch_reports(&[], false)?;
    flow::reconcile_all()?;
    dev_env::reconcile_resources()?;
    if runs.is_empty() {
        println!("No development environments are running.");
        return Ok(());
    }
    println!("{:<58} {:<30} {:<6} REPORT", "RUN ID", "ENVIRONMENT", "QMP");
    for run in runs {
        println!(
            "{:<58} {:<30} {:<6} {}",
            run.run_id,
            run.environment_id,
            run.qmp_port,
            run.run_dir.join("report.json").display()
        );
    }
    Ok(())
}

fn cmd_down(args: &[OsString], verbose: bool) -> Result<()> {
    let selector = required_selector(args, "qol env down <run-id|environment|--all>")?;
    let roots = environment_case_roots()?;
    let live_runs = emu::live_runs_in_roots(&roots);
    let runs = match select_runs_to_stop(&live_runs, &selector) {
        Ok(runs) => runs,
        Err(selection_error) => {
            let reconciliation = reconcile_batch_reports(&[], false)
                .and_then(|()| dev_env::reconcile_resources().map(|_| ()));
            if let Err(reconciliation_error) = reconciliation {
                bail!("{selection_error:#}\nbatch reconciliation: {reconciliation_error:#}");
            }
            return Err(selection_error);
        }
    };
    if runs.is_empty() {
        reconcile_batch_reports(&[], false)?;
        dev_env::reconcile_resources()?;
        println!("No development environments are running.");
        return Ok(());
    }
    let lanes = runs
        .into_iter()
        .map(|run| {
            let case_root = run
                .run_dir
                .parent()
                .map(Path::to_path_buf)
                .context("verified environment run has no case root")?;
            Ok(Lane {
                run_id: run.run_id,
                case_root,
                run_dir: run.run_dir.clone(),
                report_path: run.run_dir.join("report.json"),
                phase: LanePhase::Running,
                dev_session: None,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let teardown = teardown_lanes(&lanes, verbose);
    let reconciliation = reconcile_batch_reports(&teardown, true)
        .and_then(|()| dev_env::reconcile_resources().map(|_| ()));
    let failures = teardown
        .iter()
        .filter(|result| !result.succeeded())
        .map(|result| {
            format!(
                "{}: {}",
                result.run_id,
                result
                    .stop_error
                    .as_deref()
                    .unwrap_or("verification failed")
            )
        })
        .collect::<Vec<_>>();
    if failures.is_empty() && reconciliation.is_ok() {
        return Ok(());
    }
    let mut details = failures;
    if let Err(error) = reconciliation {
        details.push(format!("batch reconciliation: {error:#}"));
    }
    bail!(
        "failed to stop development environments:\n{}",
        details.join("\n")
    )
}

fn select_runs_to_stop(runs: &[emu::LiveRun], selector: &str) -> Result<Vec<emu::LiveRun>> {
    if selector == "--all" {
        return Ok(runs.to_vec());
    }
    let exact = runs
        .iter()
        .filter(|run| run.run_id == selector)
        .cloned()
        .collect::<Vec<_>>();
    if exact.len() == 1 {
        return Ok(exact);
    }
    if exact.len() > 1 {
        let paths = exact
            .iter()
            .map(|run| run.run_dir.display().to_string())
            .collect::<Vec<_>>()
            .join(", ");
        bail!("duplicate running environment identity `{selector}` in: {paths}");
    }
    let matches = runs
        .iter()
        .filter(|run| run.environment_id == selector)
        .cloned()
        .collect::<Vec<_>>();
    if matches.len() == 1 {
        return Ok(matches);
    }
    if matches.is_empty() {
        bail!("no running environment matches `{selector}`");
    }
    let ids = matches
        .iter()
        .map(|run| run.run_id.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    bail!("multiple running environments match `{selector}`: {ids}")
}

fn cmd_shot(args: &[OsString], verbose: bool) -> Result<()> {
    let selector = required_selector(args, "qol env shot <run-id|environment>")?;
    if selector == "--all" {
        bail!("qol env shot requires one run ID or unambiguous environment ID");
    }
    forward_emu("shot", &selector, verbose, &environment_case_roots()?)
}

fn cmd_exec(args: &[OsString], verbose: bool) -> Result<()> {
    forward_emu_with_rest(
        "exec",
        args,
        "qol env exec <run-id|environment> <absolute-program> [args...]",
        verbose,
    )
}

fn cmd_drag(args: &[OsString], verbose: bool) -> Result<()> {
    forward_emu_with_rest(
        "drag",
        args,
        "qol env drag <run-id|environment> <x1,y1> <x2,y2>",
        verbose,
    )
}

fn forward_emu_with_rest(
    command: &str,
    args: &[OsString],
    usage: &str,
    verbose: bool,
) -> Result<()> {
    if args.len() < 2 {
        bail!("usage: {usage}");
    }
    let mut forwarded = vec![OsString::from(command)];
    for root in environment_case_roots()? {
        forwarded.extend([
            OsString::from("--run-root"),
            root.as_os_str().to_os_string(),
        ]);
    }
    forwarded.extend(args.iter().cloned());
    emu::run(&forwarded, verbose)
}

fn environment_case_roots() -> Result<Vec<PathBuf>> {
    Ok(dev_env::discover()?
        .into_iter()
        .filter_map(|environment| environment.run_root)
        .map(|run_root| run_root.join("cases"))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect())
}

fn parse_up_args(args: &[OsString]) -> Result<UpArgs> {
    let mut environment_id = None;
    let mut run_id = None;
    let mut count = None;
    let mut memory_mb = None;
    let mut cpus = None;
    let mut windowed = false;
    let mut dev_worktree = None;
    let mut usb_host = None;
    let mut force = false;
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        match arg.to_str() {
            Some("--count") => {
                set_once(
                    &mut count,
                    parse_usize(next_value(&mut iter, "--count")?, "--count")?,
                    "--count",
                )?;
            }
            Some("--memory-mb") => {
                set_once(
                    &mut memory_mb,
                    parse_u64(next_value(&mut iter, "--memory-mb")?, "--memory-mb")?,
                    "--memory-mb",
                )?;
            }
            Some("--cpus") => {
                set_once(
                    &mut cpus,
                    parse_u16(next_value(&mut iter, "--cpus")?, "--cpus")?,
                    "--cpus",
                )?;
            }
            Some("--run-id") => {
                let value = next_value(&mut iter, "--run-id")?;
                dev_resources::ParentLeaseClaim::parse(value)?;
                set_once(&mut run_id, value.to_string(), "--run-id")?;
            }
            Some("--dev-worktree") => {
                let value = PathBuf::from(next_value(&mut iter, "--dev-worktree")?);
                if !value.is_absolute() {
                    bail!("--dev-worktree requires an absolute path");
                }
                set_once(&mut dev_worktree, value, "--dev-worktree")?;
            }
            Some("--usb-host") => {
                let value = PathBuf::from(next_value(&mut iter, "--usb-host")?);
                if !value.is_absolute() {
                    bail!("--usb-host requires an absolute path");
                }
                set_once(&mut usb_host, value, "--usb-host")?;
            }
            Some("--windowed") => set_flag(&mut windowed, "--windowed")?,
            Some("--force") => set_flag(&mut force, "--force")?,
            Some(value) if value.starts_with('-') => {
                bail!("unknown option `{value}`\nusage: {UP_USAGE}")
            }
            Some(value) => set_once(&mut environment_id, value.to_string(), "environment")?,
            None => bail!("arguments must be valid UTF-8\nusage: {UP_USAGE}"),
        }
    }
    let environment_id = environment_id.ok_or_else(|| anyhow!("usage: {UP_USAGE}"))?;
    let count = count.unwrap_or(1);
    let maximum = usize::try_from(dev_resources::MAX_CONCURRENT_LANES).unwrap_or(usize::MAX);
    if count == 0 || count > maximum {
        bail!("--count must be between 1 and {maximum}");
    }
    if usb_host.is_some() && count != 1 {
        bail!("--usb-host requires exactly one environment lane");
    }
    if windowed && dev_worktree.is_some() {
        bail!("artifact-backed development sandboxes must remain headless");
    }
    Ok(UpArgs {
        environment_id,
        run_id,
        count,
        memory_mb,
        cpus,
        windowed,
        dev_worktree,
        usb_host,
        force,
    })
}

fn parse_image_import_args(args: &[OsString]) -> Result<ImageImportArgs> {
    let mut environment_id = None;
    let mut source = None;
    let mut worktree = None;
    let mut run_id = None;
    let mut index = 0;
    while index < args.len() {
        match args[index].to_str() {
            Some("--worktree") => {
                if worktree.is_some() {
                    bail!("--worktree was provided more than once");
                }
                let value = args
                    .get(index + 1)
                    .filter(|value| !value.to_string_lossy().starts_with('-'))
                    .context("--worktree needs a value")?;
                let path = PathBuf::from(value);
                if !path.is_absolute() {
                    bail!("--worktree requires an absolute path");
                }
                worktree = Some(path);
                index += 2;
            }
            Some("--run-id") => {
                if run_id.is_some() {
                    bail!("--run-id was provided more than once");
                }
                let value = args
                    .get(index + 1)
                    .and_then(|value| value.to_str())
                    .filter(|value| !value.starts_with('-'))
                    .context("--run-id needs a value")?;
                qol_dev_env::validate_run_id(value)?;
                run_id = Some(value.to_string());
                index += 2;
            }
            Some(option) if option.starts_with('-') => {
                bail!("unknown image-import option `{option}`\nusage: {IMAGE_IMPORT_USAGE}")
            }
            Some(value) if environment_id.is_none() => {
                if value.is_empty() {
                    bail!("usage: {IMAGE_IMPORT_USAGE}");
                }
                environment_id = Some(value.to_string());
                index += 1;
            }
            Some(_) | None if source.is_none() => {
                let path = PathBuf::from(&args[index]);
                if !path.is_absolute() {
                    bail!("image source requires an absolute path");
                }
                source = Some(path);
                index += 1;
            }
            Some(_) | None => bail!("usage: {IMAGE_IMPORT_USAGE}"),
        }
    }
    Ok(ImageImportArgs {
        environment_id: environment_id.ok_or_else(|| anyhow!("usage: {IMAGE_IMPORT_USAGE}"))?,
        source: source.ok_or_else(|| anyhow!("usage: {IMAGE_IMPORT_USAGE}"))?,
        worktree: worktree.ok_or_else(|| anyhow!("--worktree is required"))?,
        run_id,
    })
}

fn next_value<'a>(iter: &mut impl Iterator<Item = &'a OsString>, option: &str) -> Result<&'a str> {
    iter.next()
        .and_then(|value| value.to_str())
        .with_context(|| format!("{option} needs a value"))
}

fn parse_usize(value: &str, option: &str) -> Result<usize> {
    value
        .parse::<usize>()
        .with_context(|| format!("{option} must be a positive integer"))
}

fn parse_u64(value: &str, option: &str) -> Result<u64> {
    let value = value
        .parse::<u64>()
        .with_context(|| format!("{option} must be a positive integer"))?;
    if value > 0 {
        return Ok(value);
    }
    bail!("{option} must be a positive integer")
}

fn parse_u16(value: &str, option: &str) -> Result<u16> {
    let value = value
        .parse::<u16>()
        .with_context(|| format!("{option} must be a positive integer"))?;
    if value > 0 {
        return Ok(value);
    }
    bail!("{option} must be a positive integer")
}

fn set_once<T>(slot: &mut Option<T>, value: T, label: &str) -> Result<()> {
    if slot.is_none() {
        *slot = Some(value);
        return Ok(());
    }
    bail!("{label} was provided more than once")
}

fn set_flag(flag: &mut bool, label: &str) -> Result<()> {
    if !*flag {
        *flag = true;
        return Ok(());
    }
    bail!("{label} was provided more than once")
}

fn ensure_ready(environment: &ResolvedEnvironment) -> Result<()> {
    if environment.state == ResolutionState::Ready {
        return Ok(());
    }
    let detail = environment.messages.join("; ");
    bail!(
        "environment `{}` is {}: {detail}",
        environment.definition.id,
        environment.state.as_str()
    )
}

fn unknown_environment(id: &str) -> anyhow::Error {
    anyhow!("unknown development environment `{id}`; inspect available environments with `qol env list`")
}

fn prepare_batch_dir(run_root: &Path, run_id: &str) -> Result<PathBuf> {
    fs::create_dir_all(run_root)
        .with_context(|| format!("failed to create {}", run_root.display()))?;
    let run_dir = run_root.join(run_id);
    fs::create_dir(&run_dir).with_context(|| format!("failed to create {}", run_dir.display()))?;
    let prepared = (|| -> Result<()> {
        fs::create_dir(run_dir.join("artifacts"))
            .with_context(|| format!("failed to create artifacts for {run_id}"))?;
        fs::create_dir(run_dir.join("logs"))
            .with_context(|| format!("failed to create logs for {run_id}"))?;
        fs::create_dir(run_dir.join("steps"))
            .with_context(|| format!("failed to create steps for {run_id}"))
    })();
    match prepared {
        Ok(()) => Ok(run_dir),
        Err(error) => {
            let cleanup = remove_unpublished_batch_dir(&run_dir).err();
            Err(combine_unpublished_errors(error, cleanup, None))
        }
    }
}

fn rollback_unpublished_batch(
    resource_lease: dev_resources::ResourceLease,
    run_dir: &Path,
    batch_id: &str,
    error: anyhow::Error,
) -> anyhow::Error {
    let cleanup = remove_unpublished_batch_dir(run_dir).err();
    if let Some(cleanup) = cleanup {
        let mut failures = vec![
            format!("{error:#}"),
            format!("batch directory cleanup failed: {cleanup:#}"),
        ];
        if let Err(error) = write_unpublished_batch_failure(run_dir, batch_id, &failures.join("; "))
        {
            failures.push(format!(
                "failed to persist unresolved cleanup evidence: {error:#}"
            ));
        }
        resource_lease.retain();
        return anyhow!(failures.join("; "));
    }
    let rollback = resource_lease.rollback_unpublished().err();
    combine_unpublished_errors(error, None, rollback)
}

fn write_unpublished_batch_failure(run_dir: &Path, batch_id: &str, error: &str) -> Result<()> {
    let report_path = run_dir.join("report.json");
    let report = json!({
        "name": "qol-env-setup-failure",
        "kind": "environment",
        "run_id": batch_id,
        "status": "cleanup-incomplete",
        "owner": dev_env::run_owner("environment-setup", "released"),
        "teardown": {
            "status": "incomplete",
            "error": error,
        },
        "artifacts": {
            "run_dir": run_dir,
            "report": report_path,
        },
        "error": error,
        "next": [
            format!("Inspect retained setup artifacts under {}.", run_dir.display()),
            format!("After verifying no sandbox process is live, run qol env doctor --lease-clear {batch_id}."),
        ],
    });
    let content = serde_json::to_vec_pretty(&report).context("failed to serialize JSON")?;
    qol_fs::atomic_write_durable(&report_path, &content)
        .with_context(|| format!("failed to write {}", report_path.display()))
}

fn remove_unpublished_batch_dir(run_dir: &Path) -> Result<()> {
    qol_dev_env::remove_unpublished_run_dir(run_dir, "environment batch")
}

fn combine_unpublished_errors(
    error: anyhow::Error,
    cleanup: Option<anyhow::Error>,
    rollback: Option<anyhow::Error>,
) -> anyhow::Error {
    let mut failures = vec![format!("{error:#}")];
    if let Some(cleanup) = cleanup {
        failures.push(format!("batch directory cleanup failed: {cleanup:#}"));
    }
    if let Some(rollback) = rollback {
        failures.push(format!(
            "resource reservation rollback failed: {rollback:#}"
        ));
    }
    anyhow!(failures.join("; "))
}

struct EmuUpRequest<'a> {
    image_path: &'a Path,
    environment: &'a ResolvedEnvironment,
    parent_lease: &'a dev_resources::ParentLeaseClaim,
    run_id: &'a str,
    memory_mb: u64,
    cpus: u16,
    windowed: bool,
    case_root: &'a Path,
    dev_bundle: Option<&'a PreparedDevBundle>,
    usb_host: Option<&'a Path>,
}

fn emu_up_args(request: EmuUpRequest<'_>) -> Result<Vec<OsString>> {
    let EmuUpRequest {
        image_path,
        environment,
        parent_lease,
        run_id,
        memory_mb,
        cpus,
        windowed,
        case_root,
        dev_bundle,
        usb_host,
    } = request;
    let capabilities = &environment.definition.capabilities;
    let guest_adapter = capabilities
        .get("flow_adapter")
        .and_then(|adapter| emu::GuestAdapter::parse(adapter));
    let guest_image_revision = capabilities.get("image_revision").map(String::as_str);
    emu::child_launch_args(emu::ChildLaunch {
        operation: emu::ChildOperation::Up,
        target: image_path,
        environment_id: &environment.definition.id,
        run_id,
        parent_lease,
        guest_adapter,
        guest_image_revision,
        payload_manifest: dev_bundle.map(|bundle| bundle.payload.manifest_path.as_path()),
        payload_image: dev_bundle.map(|bundle| bundle.image.path.as_path()),
        run_root: Some(case_root),
        image_kind: Some(environment.definition.image.kind.as_str()),
        display: if windowed {
            emu::DisplayMode::Host
        } else {
            emu::DisplayMode::None
        },
        offline: dev_bundle.is_some(),
        resources: dev_resources::profile(memory_mb, u64::from(cpus))?,
        acceleration: environment
            .definition
            .capabilities
            .get("acceleration")
            .map(String::as_str),
        arch: environment.definition.image.arch.as_deref(),
        firmware: environment.definition.image.firmware.as_deref(),
        usb_host,
    })
}

fn spawn_lane(args: &[OsString], windowed: bool) -> Result<()> {
    let executable =
        std::env::current_exe().context("failed to locate the current qol executable")?;
    let mut command = Command::new(&executable);
    command.args(args);
    if !windowed {
        dev_env::clear_host_session(&mut command);
    }
    qol_process::spawn_detached(&mut command)
        .with_context(|| format!("failed to start {}", executable.display()))
}

fn wait_until_running(lane: &Lane, cancellation: &impl CancellationSource) -> Result<()> {
    let deadline = Instant::now() + READY_TIMEOUT;
    while Instant::now() < deadline {
        if cancellation.is_cancelled() {
            bail!("environment launch cancelled");
        }
        if let Some(report) = read_report_lifecycle(lane)? {
            if report.status == "running" {
                return Ok(());
            }
            if matches!(report.status.as_str(), "failed" | "skipped" | "pass") {
                bail!("emu `{}` reported status `{}`", lane.run_id, report.status);
            }
        }
        thread::sleep(READY_POLL_INTERVAL);
    }
    bail!(
        "timed out after {} seconds waiting for emu `{run_id}` to report running",
        READY_TIMEOUT.as_secs(),
        run_id = lane.run_id,
    )
}

fn read_report_lifecycle(lane: &Lane) -> Result<Option<ReportLifecycle>> {
    validate_lane_paths(lane)?;
    let Some(report) = qol_dev_env::read_report_checked(
        &lane.report_path,
        &lane.run_id,
        &qol_dev_env::ReportKind::Environment,
    )?
    else {
        return Ok(None);
    };
    let status = report.status.as_str().to_string();
    let finished_at_unix_ms = report.finished_at_unix_ms;
    let cleanup = match report.cleanup {
        qol_dev_env::CleanupState::Pending => CleanupVerification::Pending,
        qol_dev_env::CleanupState::Complete => CleanupVerification::Complete,
        qol_dev_env::CleanupState::Incomplete(error) => CleanupVerification::Incomplete(error),
    };
    Ok(Some(ReportLifecycle {
        status,
        cleanup,
        finished_at_unix_ms,
    }))
}

fn validate_lane_paths(lane: &Lane) -> Result<()> {
    if !safe_run_id(&lane.run_id) {
        bail!("environment lane has unsafe run ID `{}`", lane.run_id);
    }
    let cases_root = &lane.case_root;
    if cases_root.file_name().and_then(|name| name.to_str()) != Some("cases") {
        bail!("environment lane is outside the canonical cases directory");
    }
    let run_root = cases_root
        .parent()
        .context("environment lane has no run root")?;
    let expected_run_dir = cases_root.join(&lane.run_id);
    let expected_report = expected_run_dir.join("report.json");
    if lane.run_dir != expected_run_dir || lane.report_path != expected_report {
        bail!(
            "environment lane `{}` path contract does not match its canonical location",
            lane.run_id
        );
    }
    let canonical_root = run_root
        .canonicalize()
        .with_context(|| format!("failed to canonicalize run root {}", run_root.display()))?;
    let canonical_cases = match cases_root.canonicalize() {
        Ok(path) => path,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            return Err(error)
                .with_context(|| format!("failed to canonicalize {}", cases_root.display()))
        }
    };
    if canonical_cases != canonical_root.join("cases") {
        bail!("environment cases directory escapes its canonical run root");
    }
    let canonical_run_dir = match lane.run_dir.canonicalize() {
        Ok(path) => path,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            return Err(error)
                .with_context(|| format!("failed to canonicalize {}", lane.run_dir.display()))
        }
    };
    if canonical_run_dir != canonical_cases.join(&lane.run_id) {
        bail!("environment lane directory escapes its canonical cases root");
    }
    match lane.report_path.canonicalize() {
        Ok(path) if path == canonical_run_dir.join("report.json") => Ok(()),
        Ok(_) => bail!("environment lane report escapes its canonical run directory"),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error)
            .with_context(|| format!("failed to canonicalize {}", lane.report_path.display())),
    }
}

fn safe_run_id(run_id: &str) -> bool {
    qol_dev_env::is_safe_run_id_component(run_id)
}

fn teardown_lanes(lanes: &[Lane], verbose: bool) -> Vec<TeardownResult> {
    lanes
        .iter()
        .rev()
        .map(|lane| teardown_lane(lane, verbose, &|| false, &shutdown_exact_lane))
        .collect()
}

fn teardown_lanes_cancellable(
    lanes: &[Lane],
    verbose: bool,
    cancellation: &(impl CancellationSource + Sync),
) -> Vec<TeardownResult> {
    teardown_lanes_concurrently(lanes, verbose, cancellation, &shutdown_exact_lane)
}

fn teardown_lanes_concurrently<C, S>(
    lanes: &[Lane],
    verbose: bool,
    cancellation: &C,
    shutdown: &S,
) -> Vec<TeardownResult>
where
    C: CancellationSource + Sync,
    S: Fn(&Lane, bool) -> Result<()> + Sync,
{
    thread::scope(|scope| {
        lanes
            .iter()
            .rev()
            .map(|lane| {
                scope.spawn(move || {
                    teardown_lane(
                        lane,
                        verbose,
                        &|| cancellation.escalation_requested(),
                        shutdown,
                    )
                })
            })
            .collect::<Vec<_>>()
            .into_iter()
            .map(|worker| worker.join().expect("environment lane teardown panicked"))
            .collect()
    })
}

fn teardown_lane<E, S>(
    lane: &Lane,
    verbose: bool,
    escalation_requested: &E,
    shutdown: &S,
) -> TeardownResult
where
    E: Fn() -> bool,
    S: Fn(&Lane, bool) -> Result<()>,
{
    if lane.phase == LanePhase::Attempting {
        return TeardownResult {
            run_id: lane.run_id.clone(),
            status: "pass",
            verification: "not-started",
            report_status: None,
            stop_error: None,
        };
    }
    let deadline = Instant::now() + TEARDOWN_TIMEOUT;
    let mut stop_attempted = false;
    let mut stop_error = None;
    let mut last_report_status = None;
    while Instant::now() < deadline {
        match read_report_lifecycle(lane) {
            Ok(Some(report)) => {
                last_report_status = Some(report.status.clone());
                if report.cleanup == CleanupVerification::Complete {
                    return TeardownResult {
                        run_id: lane.run_id.clone(),
                        status: "pass",
                        verification: "verified-cleanup",
                        report_status: Some(report.status),
                        stop_error,
                    };
                }
                if let CleanupVerification::Incomplete(error) = report.cleanup {
                    if !stop_attempted {
                        stop_attempted = true;
                        if let Err(stop) = shutdown(lane, verbose) {
                            stop_error = Some(format!("cleanup retry failed: {stop:#}"));
                        }
                        thread::sleep(READY_POLL_INTERVAL);
                        continue;
                    }
                    return TeardownResult {
                        run_id: lane.run_id.clone(),
                        status: "failed",
                        verification: "cleanup-incomplete",
                        report_status: Some(report.status),
                        stop_error: Some(append_error(stop_error, error)),
                    };
                }
                if report.status == "running" && !stop_attempted {
                    stop_attempted = true;
                    if let Err(error) = shutdown(lane, verbose) {
                        stop_error = Some(format!("stop request failed: {error:#}"));
                    }
                }
            }
            Ok(None) => {}
            Err(error) => {
                stop_error = Some(format!("report inspection failed: {error:#}"));
            }
        }
        if escalation_requested() {
            if !stop_attempted {
                if let Err(error) = shutdown(lane, verbose) {
                    stop_error = Some(append_error(
                        stop_error,
                        format!("stop request failed: {error:#}"),
                    ));
                }
            }
            let escalation_error =
                "second signal stopped waiting before terminal cleanup was verified".to_string();
            return TeardownResult {
                run_id: lane.run_id.clone(),
                status: "failed",
                verification: "second-signal-unverified",
                report_status: last_report_status,
                stop_error: Some(append_error(stop_error, escalation_error)),
            };
        }
        thread::sleep(READY_POLL_INTERVAL);
    }
    if !stop_attempted {
        if let Err(error) = shutdown(lane, verbose) {
            stop_error = Some(format!("stop request failed: {error:#}"));
        }
    }
    let verification_error = format!(
        "could not verify terminal state after {} seconds",
        TEARDOWN_TIMEOUT.as_secs()
    );
    let stop_error = stop_error
        .map(|error| format!("{error}; {verification_error}"))
        .or(Some(verification_error));
    TeardownResult {
        run_id: lane.run_id.clone(),
        status: "failed",
        verification: "timeout",
        report_status: last_report_status,
        stop_error,
    }
}

fn shutdown_exact_lane(lane: &Lane, verbose: bool) -> Result<()> {
    forward_emu("down", &lane.run_id, verbose, &lane_control_roots(lane))
}

fn append_error(existing: Option<String>, error: String) -> String {
    existing
        .map(|existing| format!("{existing}; {error}"))
        .unwrap_or(error)
}

fn lane_control_roots(lane: &Lane) -> Vec<PathBuf> {
    lane.run_dir
        .parent()
        .map(Path::to_path_buf)
        .into_iter()
        .collect()
}

fn reconcile_batch_reports(
    teardown: &[TeardownResult],
    require_cleanup_complete: bool,
) -> Result<()> {
    let teardown = teardown
        .iter()
        .map(|result| (result.run_id.clone(), result.clone()))
        .collect::<BTreeMap<_, _>>();
    let roots = dev_env::discover()?
        .into_iter()
        .filter_map(|environment| environment.run_root)
        .collect::<BTreeSet<_>>();
    let mut failures = Vec::new();
    for root in roots {
        let entries = match fs::read_dir(&root) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => {
                failures.push(format!("{}: {error}", root.display()));
                continue;
            }
        };
        for entry in entries.flatten() {
            let file_type = match entry.file_type() {
                Ok(file_type) => file_type,
                Err(error) => {
                    failures.push(format!("{}: {error}", entry.path().display()));
                    continue;
                }
            };
            if !file_type.is_dir() {
                continue;
            }
            let report_path = entry.path().join("report.json");
            if let Err(error) =
                reconcile_batch_report_file(&report_path, &teardown, require_cleanup_complete)
            {
                failures.push(format!("{}: {error:#}", report_path.display()));
            }
        }
    }
    if failures.is_empty() {
        return Ok(());
    }
    bail!(
        "failed to reconcile environment batches:\n{}",
        failures.join("\n")
    )
}

fn reconcile_batch_report_file(
    path: &Path,
    teardown: &BTreeMap<String, TeardownResult>,
    require_cleanup_complete: bool,
) -> Result<()> {
    let Some(run_dir) = path.parent() else {
        bail!("environment batch report has no run directory");
    };
    let _lock = lock_batch_run(run_dir)?;
    let content = match fs::read_to_string(path) {
        Ok(content) => content,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            return Err(error).with_context(|| format!("failed to read {}", path.display()))
        }
    };
    let report: Value = serde_json::from_str(&content)
        .with_context(|| format!("failed to parse {}", path.display()))?;
    if report.get("kind").and_then(Value::as_str) != Some("environment-batch") {
        return Ok(());
    }
    let require_cleanup_complete = require_cleanup_complete
        && report
            .get("runs")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|run| run.get("run_id").and_then(Value::as_str))
            .any(|run_id| teardown.contains_key(run_id));
    if batch_owner_active(&report) {
        return Ok(());
    }
    let run_root = run_dir
        .parent()
        .context("environment batch has no canonical run root")?;
    let mut lane_states = BTreeMap::new();
    for run in report
        .get("runs")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let Some(run_id) = run.get("run_id").and_then(Value::as_str) else {
            continue;
        };
        let lifecycle = match recorded_lane_lifecycle(run_root, run)
            .with_context(|| format!("invalid environment lane `{run_id}` report"))
        {
            Ok(lifecycle) => lifecycle,
            Err(error) => Some(ReportLifecycle {
                status: "invalid-report".to_string(),
                cleanup: CleanupVerification::Incomplete(format!("{error:#}")),
                finished_at_unix_ms: None,
            }),
        };
        lane_states.insert(run_id.to_string(), lifecycle);
    }
    let settled = qol_dev_env::parse_report(path, content.as_bytes()).is_ok_and(|report| {
        report.kind == qol_dev_env::ReportKind::EnvironmentBatch
            && report.status.is_terminal()
            && report.cleanup.is_complete()
    });
    if settled {
        let mut normalized = report.clone();
        let latest_lane_finished_at_unix_ms = lane_states
            .values()
            .flatten()
            .filter_map(|lifecycle| lifecycle.finished_at_unix_ms)
            .max();
        if let Some(finished_at_unix_ms) = latest_lane_finished_at_unix_ms {
            if report.get("finished_at_unix_ms").and_then(Value::as_u64)
                != Some(finished_at_unix_ms)
            {
                normalized["finished_at_unix_ms"] = Value::from(finished_at_unix_ms);
            }
        }
        let payload_cleanup = cleanup_environment_payload(run_dir, &mut normalized);
        if normalized != report {
            write_json(path, &normalized)?;
        }
        if require_cleanup_complete {
            payload_cleanup?;
            ensure_batch_cleanup_complete(&normalized)?;
        }
        return Ok(());
    }
    let mut reconciled =
        reconciled_batch_report(&report, &lane_states, teardown, qol_dev_env::unix_millis()?);
    let payload_cleanup = cleanup_environment_payload(run_dir, &mut reconciled);
    if reconciled != report {
        fs::create_dir_all(run_dir.join("steps"))
            .with_context(|| format!("failed to create steps for {}", run_dir.display()))?;
        write_json(&run_dir.join("steps/lifecycle.json"), &reconciled["steps"])?;
        write_json(path, &reconciled)?;
    }
    if require_cleanup_complete {
        payload_cleanup?;
        ensure_batch_cleanup_complete(&reconciled)?;
    }
    Ok(())
}

fn cleanup_environment_payload(run_dir: &Path, report: &mut Value) -> Result<()> {
    let Some(payload) = report.get("payload").filter(|payload| !payload.is_null()) else {
        return Ok(());
    };
    if payload
        .get("cleanup")
        .and_then(|cleanup| cleanup.get("complete"))
        .and_then(Value::as_bool)
        == Some(true)
    {
        return Ok(());
    }
    let mut removed = Vec::new();
    let cleanup = cleanup_environment_payload_files(run_dir, report, &mut removed);
    let error = cleanup.as_ref().err().map(|error| format!("{error:#}"));
    report["payload"]["cleanup"] = json!({
        "status": if cleanup.is_ok() { "complete" } else { "incomplete" },
        "complete": cleanup.is_ok(),
        "removed": removed,
        "error": error,
    });
    cleanup
}

fn cleanup_environment_payload_files(
    run_dir: &Path,
    report: &Value,
    removed: &mut Vec<PathBuf>,
) -> Result<()> {
    let status = report
        .get("status")
        .and_then(Value::as_str)
        .map(ReportStatus::parse)
        .context("environment payload report has no status")?;
    if !status.is_terminal() {
        bail!("refusing to remove payload for a nonterminal environment batch");
    }
    if report
        .get("teardown")
        .and_then(|teardown| teardown.get("status"))
        .and_then(Value::as_str)
        != Some("complete")
    {
        bail!("refusing to remove payload before environment teardown is complete");
    }
    if report
        .get("owner")
        .and_then(|owner| owner.get("state"))
        .and_then(Value::as_str)
        != Some("released")
    {
        bail!("refusing to remove payload before the environment owner is released");
    }
    let canonical_run_dir = run_dir
        .canonicalize()
        .with_context(|| format!("failed to canonicalize batch run {}", run_dir.display()))?;
    let run_id = report
        .get("run_id")
        .and_then(Value::as_str)
        .context("environment payload report has no run ID")?;
    if canonical_run_dir.file_name().and_then(|name| name.to_str()) != Some(run_id) {
        bail!("environment payload run ID does not own its canonical run directory");
    }
    let payload_dir = canonical_run_dir.join("payload");
    let root = payload_dir.join("root");
    let manifest = root.join("manifest.json");
    let recorded_manifest = report
        .get("payload")
        .and_then(|payload| payload.get("manifest"))
        .and_then(Value::as_str)
        .map(PathBuf::from)
        .context("environment payload has no manifest path")?;
    let image = report
        .get("payload")
        .and_then(|payload| payload.get("image"))
        .and_then(Value::as_str)
        .map(PathBuf::from)
        .context("environment payload has no image path")?;
    if recorded_manifest != manifest {
        bail!("environment payload manifest escapes its canonical run directory");
    }
    if image.parent() != Some(payload_dir.as_path())
        || image.extension().and_then(|extension| extension.to_str()) != Some("iso")
    {
        bail!("environment payload image escapes its canonical run directory");
    }
    if let Some(bundle) = report.get("dev_bundle").filter(|bundle| !bundle.is_null()) {
        if bundle.get("manifest").and_then(Value::as_str) != recorded_manifest.to_str()
            || bundle.get("image").and_then(Value::as_str) != image.to_str()
        {
            bail!("development bundle paths do not match the owned payload");
        }
    }
    if !payload_dir.exists() {
        return Ok(());
    }
    let payload_metadata = fs::symlink_metadata(&payload_dir).with_context(|| {
        format!(
            "failed to inspect payload directory {}",
            payload_dir.display()
        )
    })?;
    if !payload_metadata.file_type().is_dir() || payload_metadata.file_type().is_symlink() {
        bail!(
            "refusing to remove non-directory payload path {}",
            payload_dir.display()
        );
    }
    let image_name = image
        .file_name()
        .context("environment payload image has no file name")?;
    for entry in fs::read_dir(&payload_dir).with_context(|| {
        format!(
            "failed to inspect payload directory {}",
            payload_dir.display()
        )
    })? {
        let entry = entry?;
        let name = entry.file_name();
        if name != "root" && name != "bundle.json" && name != image_name {
            bail!(
                "refusing to remove unrecognized payload entry {}",
                entry.path().display()
            );
        }
    }
    if image.exists() {
        let metadata = fs::symlink_metadata(&image)
            .with_context(|| format!("failed to inspect payload image {}", image.display()))?;
        if !metadata.file_type().is_file() {
            bail!(
                "refusing to remove non-file payload image {}",
                image.display()
            );
        }
        fs::remove_file(&image)
            .with_context(|| format!("failed to remove payload image {}", image.display()))?;
        removed.push(image.clone());
    }
    if root.exists() {
        let metadata = fs::symlink_metadata(&root)
            .with_context(|| format!("failed to inspect payload root {}", root.display()))?;
        if !metadata.file_type().is_dir() || metadata.file_type().is_symlink() {
            bail!(
                "refusing to remove non-directory payload root {}",
                root.display()
            );
        }
        removed.push(qol_dev_env::payload::remove_payload(&root)?);
    }
    let descriptor = payload_dir.join("bundle.json");
    if descriptor.exists() {
        let metadata = fs::symlink_metadata(&descriptor).with_context(|| {
            format!(
                "failed to inspect payload descriptor {}",
                descriptor.display()
            )
        })?;
        if !metadata.file_type().is_file() {
            bail!(
                "refusing to remove non-file payload descriptor {}",
                descriptor.display()
            );
        }
        fs::remove_file(&descriptor).with_context(|| {
            format!(
                "failed to remove payload descriptor {}",
                descriptor.display()
            )
        })?;
        removed.push(descriptor);
    }
    fs::remove_dir(&payload_dir).with_context(|| {
        format!(
            "failed to remove payload directory {}",
            payload_dir.display()
        )
    })?;
    removed.push(payload_dir);
    Ok(())
}

fn recorded_lane_lifecycle(run_root: &Path, run: &Value) -> Result<Option<ReportLifecycle>> {
    let run_id = run
        .get("run_id")
        .and_then(Value::as_str)
        .context("environment lane has no run ID")?;
    if !safe_run_id(run_id) {
        bail!("environment lane has unsafe run ID `{run_id}`");
    }
    let recorded_run_dir = run
        .get("run_dir")
        .and_then(Value::as_str)
        .map(PathBuf::from)
        .context("environment lane has no recorded run directory")?;
    let recorded_report = run
        .get("report")
        .and_then(Value::as_str)
        .map(PathBuf::from)
        .context("environment lane has no recorded report path")?;
    let run_dir = run_root.join("cases").join(run_id);
    let report_path = run_dir.join("report.json");
    if recorded_run_dir == run_dir && recorded_report == report_path {
        let lane = Lane {
            run_id: run_id.to_string(),
            case_root: run_root.join("cases"),
            run_dir,
            report_path,
            phase: LanePhase::Running,
            dev_session: None,
        };
        return read_report_lifecycle(&lane);
    }
    let legacy_root = run_root.parent().unwrap_or(run_root).join("qol-emu");
    let legacy_run_dir = legacy_root.join(run_id);
    let legacy_report = legacy_run_dir.join("report.json");
    if recorded_run_dir != legacy_run_dir || recorded_report != legacy_report {
        bail!("environment lane `{run_id}` recorded path escapes its canonical location");
    }
    let Some(report) = qol_dev_env::read_report_checked(
        &legacy_report,
        run_id,
        &qol_dev_env::ReportKind::Environment,
    )?
    else {
        return Ok(None);
    };
    let cleanup = match report.cleanup {
        qol_dev_env::CleanupState::Pending => CleanupVerification::Pending,
        qol_dev_env::CleanupState::Complete => CleanupVerification::Complete,
        qol_dev_env::CleanupState::Incomplete(error) => CleanupVerification::Incomplete(error),
    };
    Ok(Some(ReportLifecycle {
        status: report.status.as_str().to_string(),
        cleanup,
        finished_at_unix_ms: report.finished_at_unix_ms,
    }))
}

fn reconciled_batch_report(
    report: &Value,
    lane_states: &BTreeMap<String, Option<ReportLifecycle>>,
    teardown: &BTreeMap<String, TeardownResult>,
    finished_at_unix_ms: u64,
) -> Value {
    let mut reconciled = report.clone();
    let Some(object) = reconciled.as_object_mut() else {
        return reconciled;
    };
    let owner_interrupted = batch_owner_interrupted(object);
    let owner_released = object
        .get("owner")
        .and_then(|owner| owner.get("state"))
        .and_then(Value::as_str)
        == Some("released");
    let owner_inactive = owner_interrupted || owner_released;
    let mut active = false;
    let mut incomplete = false;
    let mut affected = false;
    let mut child_failed = false;
    let mut child_abandoned = false;
    let mut child_cancelled = false;
    let mut latest_lane_finished_at_unix_ms = None;
    let mut teardown_lanes = Vec::new();
    if let Some(runs) = object.get_mut("runs").and_then(Value::as_array_mut) {
        for run in runs {
            let Some(run_id) = run
                .get("run_id")
                .and_then(Value::as_str)
                .map(str::to_string)
            else {
                active = true;
                continue;
            };
            let lifecycle = lane_states.get(&run_id).cloned().flatten();
            latest_lane_finished_at_unix_ms = latest_lane_finished_at_unix_ms.max(
                lifecycle
                    .as_ref()
                    .and_then(|lifecycle| lifecycle.finished_at_unix_ms),
            );
            let phase = run.get("phase").and_then(Value::as_str);
            let planned_not_started = owner_inactive
                && lifecycle.is_none()
                && phase == Some(LanePhase::Attempting.as_str());
            let swept_stale_launch = owner_inactive
                && lifecycle.is_none()
                && !planned_not_started
                && run.get(SWEEP_FIELD).is_some_and(|sweep| !sweep.is_null());
            let uncertain_launch = owner_inactive
                && lifecycle.is_none()
                && !planned_not_started
                && !swept_stale_launch;
            let mut state = lifecycle.as_ref().map(|lifecycle| lifecycle.status.clone());
            let mut cleanup_complete = lifecycle
                .as_ref()
                .is_some_and(|lifecycle| lifecycle.cleanup == CleanupVerification::Complete);
            let mut cleanup_incomplete = lifecycle.as_ref().is_some_and(|lifecycle| {
                matches!(lifecycle.cleanup, CleanupVerification::Incomplete(_))
            });
            if planned_not_started {
                state = Some("not-started".to_string());
                cleanup_complete = true;
                child_abandoned = true;
            }
            if swept_stale_launch {
                cleanup_complete = true;
                child_abandoned = true;
            }
            if uncertain_launch {
                cleanup_incomplete = true;
            }
            if cleanup_complete {
                match state.as_deref() {
                    Some("failed" | "skipped") => child_failed = true,
                    Some("abandoned") => child_abandoned = true,
                    Some("cancelled") => child_cancelled = true,
                    _ => {}
                }
            }
            let lane_active = !planned_not_started
                && !uncertain_launch
                && !swept_stale_launch
                && lifecycle
                    .as_ref()
                    .is_none_or(|lifecycle| lifecycle.cleanup == CleanupVerification::Pending);
            active |= lane_active;
            if let Some(run_object) = run.as_object_mut() {
                run_object.insert(
                    "status".to_string(),
                    state.clone().map(Value::String).unwrap_or(Value::Null),
                );
            }
            let outcome = teardown.get(&run_id);
            if outcome.is_some() {
                affected = true;
            }
            let outcome_failed = outcome.is_some_and(|result| !result.succeeded());
            let lane_incomplete = cleanup_incomplete || outcome_failed;
            incomplete |= lane_incomplete;
            let teardown_lane_status = if lane_incomplete {
                "failed"
            } else if cleanup_complete {
                "pass"
            } else {
                outcome.map(|result| result.status).unwrap_or("pending")
            };
            let verification = if planned_not_started {
                "not-started"
            } else if swept_stale_launch {
                "swept-stale-launch"
            } else if cleanup_incomplete {
                "cleanup-incomplete"
            } else if cleanup_complete {
                "verified-cleanup"
            } else {
                outcome
                    .map(|result| result.verification)
                    .unwrap_or("active-or-unknown")
            };
            let teardown_report_status = if planned_not_started {
                None
            } else {
                state.clone()
            };
            teardown_lanes.push(json!({
                "run_id": run_id,
                "status": teardown_lane_status,
                "verification": verification,
                "report_status": teardown_report_status,
                "stop_error": outcome.and_then(|result| result.stop_error.as_deref()),
            }));
        }
    }
    let teardown_status = if incomplete {
        "incomplete"
    } else if active {
        "in-progress"
    } else {
        "complete"
    };
    object.insert(
        "teardown".to_string(),
        json!({ "status": teardown_status, "lanes": teardown_lanes }),
    );
    if incomplete {
        object.remove("finished_at_unix_ms");
        mark_batch_owner_orphaned(object, owner_interrupted);
        let status = incomplete_batch_status(object);
        object.insert("status".to_string(), Value::String(status.to_string()));
        update_report_steps(object, status, teardown_status);
        return reconciled;
    }
    if active {
        object.remove("finished_at_unix_ms");
        if owner_interrupted {
            object.insert(
                "status".to_string(),
                Value::String("recovering".to_string()),
            );
            mark_batch_owner_orphaned(object, true);
            update_report_steps(object, "recovering", teardown_status);
        } else if affected {
            object.insert("status".to_string(), Value::String("stopping".to_string()));
            update_report_steps(object, "stopping", teardown_status);
        }
        return reconciled;
    }
    let failed = object.get("error").is_some_and(|error| !error.is_null());
    let cancelled = matches!(
        object.get("status").and_then(Value::as_str),
        Some("cancelled" | "cancellation-cleanup-incomplete")
    );
    let status = if cancelled || child_cancelled {
        "cancelled"
    } else if failed || child_failed {
        "failed"
    } else if owner_interrupted || child_abandoned {
        "abandoned"
    } else {
        "stopped"
    };
    object.insert("status".to_string(), Value::String(status.to_string()));
    object.insert(
        "finished_at_unix_ms".to_string(),
        Value::from(latest_lane_finished_at_unix_ms.unwrap_or(finished_at_unix_ms)),
    );
    if owner_interrupted {
        if let Some(owner) = object.get_mut("owner").and_then(Value::as_object_mut) {
            owner.insert("state".to_string(), Value::String("released".to_string()));
        }
    }
    update_report_steps(object, status, teardown_status);
    reconciled
}

fn batch_owner_interrupted(report: &serde_json::Map<String, Value>) -> bool {
    let owner = report.get("owner");
    let state = owner
        .and_then(|owner| owner.get("state"))
        .and_then(Value::as_str);
    if state == Some("orphaned") {
        return true;
    }
    if state != Some("running") {
        return false;
    }
    owner.is_none_or(|owner| !batch_owner_may_be_active(owner))
}

fn batch_owner_active(report: &Value) -> bool {
    report
        .get("owner")
        .filter(|owner| owner.get("state").and_then(Value::as_str) == Some("running"))
        .is_some_and(batch_owner_may_be_active)
}

fn batch_owner_may_be_active(owner: &Value) -> bool {
    let Some(pid) = owner
        .get("pid")
        .and_then(Value::as_u64)
        .and_then(|pid| u32::try_from(pid).ok())
    else {
        return false;
    };
    if !qol_process::is_pid_alive(pid) {
        return false;
    }
    let Some(identity) = owner.get("process_identity").and_then(Value::as_str) else {
        return true;
    };
    qol_process::process_identity_matches(pid, identity)
}

fn mark_batch_owner_orphaned(report: &mut serde_json::Map<String, Value>, interrupted: bool) {
    if !interrupted {
        return;
    }
    if let Some(owner) = report.get_mut("owner").and_then(Value::as_object_mut) {
        owner.insert("state".to_string(), Value::String("orphaned".to_string()));
    }
}

fn incomplete_batch_status(report: &serde_json::Map<String, Value>) -> &'static str {
    let status = report.get("status").and_then(Value::as_str);
    if matches!(
        status,
        Some("cancelled" | "cancellation-cleanup-incomplete")
    ) {
        return "cancellation-cleanup-incomplete";
    }
    "rollback-incomplete"
}

fn ensure_batch_cleanup_complete(report: &Value) -> Result<()> {
    if report
        .get("teardown")
        .and_then(|teardown| teardown.get("status"))
        .and_then(Value::as_str)
        != Some("incomplete")
    {
        return Ok(());
    }
    let run_id = report
        .get("run_id")
        .and_then(Value::as_str)
        .unwrap_or("unknown");
    bail!("environment batch `{run_id}` has incomplete cleanup")
}

fn update_report_steps(
    report: &mut serde_json::Map<String, Value>,
    status: &str,
    teardown_status: &str,
) {
    let launch_status = match status {
        "cancelled" | "cancellation-cleanup-incomplete" => "cancelled",
        "failed" | "abandoned" | "rollback-incomplete" => "failed",
        "recovering" | "starting" | "stopping" => "running",
        _ => "pass",
    };
    let teardown_step_status = match teardown_status {
        "complete" => "pass",
        "incomplete" => "failed",
        _ => "running",
    };
    report.insert(
        "steps".to_string(),
        json!([
            { "id": "prepare", "status": "pass" },
            { "id": "launch", "status": launch_status },
            { "id": "teardown", "status": teardown_step_status },
        ]),
    );
}

fn write_batch_files(batch: &Batch<'_>) -> Result<()> {
    let _lock = lock_batch_run(batch.run_dir)?;
    let effective_environment = effective_environment(batch);
    write_json(
        &batch.run_dir.join("effective-env.json"),
        &effective_environment,
    )?;
    let preflight = host_preflight(batch);
    let preflight_path = batch.run_dir.join("host-preflight.txt");
    qol_fs::atomic_write(&preflight_path, preflight.as_bytes())
        .with_context(|| format!("failed to write {}", preflight_path.display()))?;
    let report = batch_report(batch);
    write_json(
        &batch.run_dir.join("steps/lifecycle.json"),
        &report["steps"],
    )?;
    write_json(&batch.run_dir.join("report.json"), &report)
}

fn lock_batch_run(run_dir: &Path) -> Result<File> {
    qol_dev_env::lock_run_directory(run_dir, "reconcile.lock")
}

fn batch_report(batch: &Batch<'_>) -> Value {
    let lanes = batch
        .lanes
        .iter()
        .map(|lane| {
            json!({
                "run_id": lane.run_id,
                "run_dir": lane.run_dir,
                "report": lane.report_path,
                "phase": lane.phase.as_str(),
                "dev_session": lane.dev_session,
            })
        })
        .collect::<Vec<_>>();
    let teardown = teardown_json(batch.teardown);
    let teardown_status = teardown["status"].as_str().unwrap_or("not-started");
    let launch_status = match batch.status {
        "running" | "stopped" => "pass",
        "cancelled" => "cancelled",
        "failed" | "rollback-incomplete" | "cancellation-cleanup-incomplete" => "failed",
        _ => "running",
    };
    let teardown_step_status = match teardown_status {
        "complete" => "pass",
        "incomplete" => "failed",
        "not-started" => "pending",
        _ => "running",
    };
    let mut report = json!({
        "name": "qol-env-up",
        "kind": "environment-batch",
        "run_id": batch.run_id,
        "started_at_unix_ms": batch.started_at_unix_ms,
        "status": batch.status,
        "error": batch.error,
        "owner": dev_env::run_owner(
            "interactive-environment",
            if batch.status == "starting" { "running" } else { "released" },
        ),
        "environment": {
            "id": batch.environment.definition.id,
            "name": batch.environment.definition.name,
            "family": batch.environment.definition.family,
            "backend": batch.environment.definition.backend,
            "image_path": batch.environment.image_path,
            "source": batch.environment.definition.source,
        },
        "launch": {
            "count": batch.count,
            "memory_mb": batch.memory_mb,
            "cpus": batch.cpus,
            "display": if batch.windowed { "windowed" } else { "none" },
            "mode": if batch.dev_bundle.is_some() { "qol-dev" } else { "environment" },
        },
        "dev_bundle": batch.dev_bundle.map(|bundle| json!({
            "workflow_id": dev_bundle::DEV_BUNDLE_ID,
            "manifest": bundle.payload.manifest_path,
            "manifest_sha256": bundle.image.manifest_sha256,
            "image": bundle.image.path,
            "plugin_count": bundle.descriptor.plugins.len(),
            "transport": "read-only-iso",
            "build": "host-artifacts",
        })),
        "payload": batch.dev_bundle.map(|bundle| json!({
            "manifest": bundle.payload.manifest_path,
            "image": bundle.image.path,
            "cleanup": {
                "status": "pending",
                "complete": false,
                "removed": [],
                "error": null,
            },
        })),
        "admission": {
            "available_memory_mb": batch.admission.available_memory_mb,
            "budget_percent": dev_resources::MEMORY_BUDGET_PERCENT,
            "budget_memory_mb": batch.admission.budget_memory_mb,
            "requested_memory_mb": batch.admission.requested_memory_mb,
            "reserved_lanes": batch.admission.reserved_lanes,
            "reserved_memory_mb": batch.admission.reserved_memory_mb,
            "available_cpus": batch.admission.available_cpus,
            "cpu_budget_percent": dev_resources::CPU_BUDGET_PERCENT,
            "budget_cpus": batch.admission.budget_cpus,
            "requested_cpus": batch.admission.requested_cpus,
            "reserved_cpus": batch.admission.reserved_cpus,
            "available_disk_bytes": batch.admission.available_disk_bytes,
            "disk_budget_percent": dev_resources::DISK_BUDGET_PERCENT,
            "budget_disk_bytes": batch.admission.budget_disk_bytes,
            "requested_disk_bytes": batch.admission.requested_disk_bytes,
            "reserved_disk_bytes": batch.admission.reserved_disk_bytes,
            "forced": batch.admission.forced,
        },
        "runs": lanes,
        "steps": [
            { "id": "prepare", "status": "pass" },
            { "id": "launch", "status": launch_status, "attempted": batch.lanes.len(), "requested": batch.count },
            { "id": "teardown", "status": teardown_step_status },
        ],
        "teardown": teardown,
        "artifacts": {
            "run_dir": batch.run_dir,
            "report": batch.run_dir.join("report.json"),
            "effective_environment": batch.run_dir.join("effective-env.json"),
            "host_preflight": batch.run_dir.join("host-preflight.txt"),
            "logs": batch.run_dir.join("logs"),
            "steps": batch.run_dir.join("steps"),
            "artifacts": batch.run_dir.join("artifacts"),
            "dev_bundle": batch.dev_bundle.map(|bundle| bundle.image.path.as_path()),
        },
        "next": [
            "Inspect live lanes with `qol env runs`.",
            "Capture a lane with `qol env shot <run-id>`.",
            "Stop all lanes with `qol env down --all`.",
        ],
    });
    if let Some(finished_at_unix_ms) = batch.finished_at_unix_ms {
        report["finished_at_unix_ms"] = Value::from(finished_at_unix_ms);
    }
    report
}

fn teardown_json(teardown: &[TeardownResult]) -> Value {
    if teardown.is_empty() {
        return json!({ "status": "not-started", "lanes": [] });
    }
    let complete = teardown.iter().all(TeardownResult::succeeded);
    let status = if complete { "complete" } else { "incomplete" };
    let lanes = teardown
        .iter()
        .map(|result| {
            json!({
                "run_id": result.run_id,
                "status": result.status,
                "verification": result.verification,
                "report_status": result.report_status,
                "stop_error": result.stop_error,
            })
        })
        .collect::<Vec<_>>();
    json!({ "status": status, "lanes": lanes })
}

fn effective_environment(batch: &Batch<'_>) -> Value {
    json!({
        "id": batch.environment.definition.id,
        "name": batch.environment.definition.name,
        "family": batch.environment.definition.family,
        "backend": batch.environment.definition.backend,
        "image": {
            "kind": batch.environment.definition.image.kind,
            "path": batch.environment.image_path,
            "arch": batch.environment.definition.image.arch,
            "firmware": batch.environment.definition.image.firmware,
        },
        "launch": {
            "count": batch.count,
            "memory_mb": batch.memory_mb,
            "cpus": batch.cpus,
            "display": if batch.windowed { "windowed" } else { "none" },
            "mode": if batch.dev_bundle.is_some() { "qol-dev" } else { "environment" },
        },
        "mounts": {
            "workspace": batch.environment.definition.mounts.workspace,
        },
        "capabilities": batch.environment.definition.capabilities,
    })
}

fn host_preflight(batch: &Batch<'_>) -> String {
    let available_memory = display_optional_number(batch.admission.available_memory_mb);
    let budget_memory = display_optional_number(batch.admission.budget_memory_mb);
    let available_cpus = display_optional_number(batch.admission.available_cpus);
    let budget_cpus = display_optional_number(batch.admission.budget_cpus);
    let available_disk = display_optional_number(batch.admission.available_disk_bytes);
    let budget_disk = display_optional_number(batch.admission.budget_disk_bytes);
    let admission = if batch.admission.forced {
        "forced"
    } else {
        "passed"
    };
    let mode = if batch.dev_bundle.is_some() {
        "qol-dev"
    } else {
        "environment"
    };
    format!(
        "environment={}\nmode={}\ncount={}\nmemory_mb={}\ncpus={}\navailable_memory_mb={}\nmemory_budget_percent={}\nbudget_memory_mb={}\nrequested_memory_mb={}\nreserved_lanes={}\nreserved_memory_mb={}\navailable_cpus={}\ncpu_budget_percent={}\nbudget_cpus={}\nrequested_cpus={}\nreserved_cpus={}\navailable_disk_bytes={}\ndisk_budget_percent={}\nbudget_disk_bytes={}\nrequested_disk_bytes={}\nreserved_disk_bytes={}\nadmission={}\n",
        batch.environment.definition.id,
        mode,
        batch.count,
        batch.memory_mb,
        batch.cpus,
        available_memory,
        dev_resources::MEMORY_BUDGET_PERCENT,
        budget_memory,
        batch.admission.requested_memory_mb,
        batch.admission.reserved_lanes,
        batch.admission.reserved_memory_mb,
        available_cpus,
        dev_resources::CPU_BUDGET_PERCENT,
        budget_cpus,
        batch.admission.requested_cpus,
        batch.admission.reserved_cpus,
        available_disk,
        dev_resources::DISK_BUDGET_PERCENT,
        budget_disk,
        batch.admission.requested_disk_bytes,
        batch.admission.reserved_disk_bytes,
        admission,
    )
}

fn display_optional_number(value: Option<u64>) -> String {
    value
        .map(|value| value.to_string())
        .unwrap_or_else(|| "unknown".to_string())
}

fn write_json(path: &Path, value: &Value) -> Result<()> {
    qol_dev_env::write_json_report(path, value)
}

fn forward_emu(command: &str, selector: &str, verbose: bool, run_roots: &[PathBuf]) -> Result<()> {
    let mut args = vec![OsString::from(command)];
    for root in run_roots {
        args.extend([
            OsString::from("--run-root"),
            root.as_os_str().to_os_string(),
        ]);
    }
    args.push(OsString::from(selector));
    emu::run(&args, verbose)
}

fn required_selector(args: &[OsString], usage: &str) -> Result<String> {
    if args.len() != 1 {
        bail!("usage: {usage}");
    }
    args[0]
        .to_str()
        .map(str::to_string)
        .ok_or_else(|| anyhow!("selector must be valid UTF-8\nusage: {usage}"))
}

fn require_no_args(args: &[OsString], usage: &str) -> Result<()> {
    if args.is_empty() {
        return Ok(());
    }
    bail!("usage: {usage}")
}

fn display_optional_path(path: Option<&Path>) -> String {
    path.map(|path| path.display().to_string())
        .unwrap_or_else(|| "unconfigured".to_string())
}

fn display_optional_memory(memory_mb: Option<u64>) -> String {
    memory_mb
        .map(|memory| format!("{memory} MiB"))
        .unwrap_or_else(|| "unknown".to_string())
}

fn help_text() -> &'static str {
    "qol env\n\n  list\n  doctor [--repair|--fix|--lease-clear <run-id|--all>]\n  up <environment> [--count N] [--memory-mb N] [--cpus N] [--windowed] [--dev-worktree PATH] [--usb-host PATH] [--force]\n  image import <environment> <source> --worktree <absolute-path> [--run-id ID]\n  cancel <batch-run-id>\n  runs\n  down <run-id|environment|--all>\n  shot <run-id|environment>\n  exec <run-id|environment> <absolute-program> [args...]\n  drag <run-id|environment> <x1,y1> <x2,y2>\n\nexec runs a command in the guest as the desktop user over verified guest\ncontrol; drag drives the guest pointer through QMP. Both target prepared\ndesktop lanes started by `qol env up`.\n\nDefinitions live in flows/envs/*.toml. Local image_root, run_root, and [images]\noverrides live in the dev-envs.toml path shown by `qol env doctor`. Environment\ncapabilities select the required acceleration policy."
}

fn print_help() {
    println!("{}", help_text());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::test_process::absolute;
    use qol_dev_env::{BootDefinition, EnvironmentDefinition, ImageDefinition, MountDefinition};
    use std::collections::BTreeMap;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use tempfile::tempdir;

    struct TestCancellation {
        escalated: AtomicBool,
    }

    impl CancellationSource for TestCancellation {
        fn is_cancelled(&self) -> bool {
            self.escalated.load(Ordering::Acquire)
        }

        fn escalation_requested(&self) -> bool {
            self.escalated.load(Ordering::Acquire)
        }
    }

    fn os_args(values: &[&str]) -> Vec<OsString> {
        values.iter().map(OsString::from).collect()
    }

    fn report_lifecycle(status: &str, cleanup: CleanupVerification) -> Option<ReportLifecycle> {
        report_lifecycle_at(status, cleanup, None)
    }

    fn report_lifecycle_at(
        status: &str,
        cleanup: CleanupVerification,
        finished_at_unix_ms: Option<u64>,
    ) -> Option<ReportLifecycle> {
        Some(ReportLifecycle {
            status: status.to_string(),
            cleanup,
            finished_at_unix_ms,
        })
    }

    fn terminal_payload_report(run_dir: &Path, manifest: &Path, image: &Path) -> Value {
        let run_id = run_dir.file_name().unwrap().to_str().unwrap();
        json!({
            "kind": "environment-batch",
            "run_id": run_id,
            "status": "stopped",
            "owner": { "state": "released" },
            "teardown": { "status": "complete", "lanes": [] },
            "payload": {
                "manifest": manifest,
                "image": image,
                "cleanup": {
                    "status": "pending",
                    "complete": false,
                    "removed": [],
                    "error": null,
                },
            },
            "dev_bundle": {
                "manifest": manifest,
                "image": image,
            },
        })
    }

    #[test]
    fn terminal_environment_payload_cleanup_removes_only_owned_bundle_files() {
        let temp = tempdir().unwrap();
        let canonical = temp.path().canonicalize().unwrap();
        let run_dir = canonical.join("batch-1");
        let payload_dir = run_dir.join("payload");
        fs::create_dir_all(&run_dir).unwrap();
        let source = canonical.join("qol-tray");
        fs::write(&source, b"sandbox binary").unwrap();
        let prepared = qol_dev_env::payload::stage_payload(
            &payload_dir.join("root"),
            dev_bundle::DEV_BUNDLE_ID,
            &[qol_dev_env::payload::PayloadFileSpec {
                source,
                relative_path: PathBuf::from("bin/qol-tray"),
                executable: true,
            }],
        )
        .unwrap();
        let image = payload_dir.join("digest.iso");
        fs::write(&image, b"iso").unwrap();
        fs::write(payload_dir.join("bundle.json"), b"{}").unwrap();
        let mut report = terminal_payload_report(&run_dir, &prepared.manifest_path, &image);

        cleanup_environment_payload(&run_dir, &mut report).unwrap();

        assert!(!payload_dir.exists());
        assert_eq!(report["payload"]["cleanup"]["status"], "complete");
        assert_eq!(report["payload"]["cleanup"]["complete"], true);
        assert_eq!(
            report["payload"]["cleanup"]["removed"]
                .as_array()
                .unwrap()
                .len(),
            4
        );
    }

    #[test]
    fn environment_payload_cleanup_rejects_paths_outside_the_owned_run() {
        let temp = tempdir().unwrap();
        let canonical = temp.path().canonicalize().unwrap();
        let run_dir = canonical.join("batch-1");
        let payload_dir = run_dir.join("payload");
        fs::create_dir_all(&payload_dir).unwrap();
        let manifest = payload_dir.join("root/manifest.json");
        let outside_image = canonical.join("outside.iso");
        fs::write(&outside_image, b"keep").unwrap();
        let mut report = terminal_payload_report(&run_dir, &manifest, &outside_image);

        let error = cleanup_environment_payload(&run_dir, &mut report).unwrap_err();

        assert!(error
            .to_string()
            .contains("escapes its canonical run directory"));
        assert!(outside_image.is_file());
        assert_eq!(report["payload"]["cleanup"]["status"], "incomplete");
        assert_eq!(report["payload"]["cleanup"]["complete"], false);
    }

    #[cfg(unix)]
    #[test]
    fn environment_payload_cleanup_rejects_a_symlinked_payload_directory() {
        let temp = tempdir().unwrap();
        let canonical = temp.path().canonicalize().unwrap();
        let run_dir = canonical.join("batch-1");
        let outside_payload = canonical.join("outside-payload");
        fs::create_dir_all(outside_payload.join("root")).unwrap();
        fs::create_dir_all(&run_dir).unwrap();
        std::os::unix::fs::symlink(&outside_payload, run_dir.join("payload")).unwrap();
        let manifest = run_dir.join("payload/root/manifest.json");
        let image = run_dir.join("payload/digest.iso");
        fs::write(&image, b"keep").unwrap();
        let mut report = terminal_payload_report(&run_dir, &manifest, &image);

        let error = cleanup_environment_payload(&run_dir, &mut report).unwrap_err();

        assert!(error
            .to_string()
            .contains("refusing to remove non-directory payload path"));
        assert!(outside_payload.join("digest.iso").is_file());
        assert_eq!(report["payload"]["cleanup"]["status"], "incomplete");
        assert_eq!(report["payload"]["cleanup"]["complete"], false);
    }

    fn resolved_environment(run_root: &Path) -> ResolvedEnvironment {
        ResolvedEnvironment {
            definition: EnvironmentDefinition {
                id: "linux-debian".to_string(),
                name: "Debian".to_string(),
                family: qol_platform::Os::Linux.name().to_string(),
                backend: "qemu".to_string(),
                image: ImageDefinition {
                    kind: "qcow2".to_string(),
                    base: PathBuf::from("debian.qcow2"),
                    recommended_size_gb: 16,
                    arch: Some("x86_64".to_string()),
                    firmware: Some("bios".to_string()),
                },
                boot: BootDefinition {
                    memory_mb: 1024,
                    cpus: 1,
                    display: "none".to_string(),
                },
                mounts: MountDefinition { workspace: true },
                capabilities: BTreeMap::from([(
                    "acceleration".to_string(),
                    "hardware".to_string(),
                )]),
                source: PathBuf::from("flows/envs/linux-debian.toml"),
            },
            state: ResolutionState::Ready,
            image_path: Some(PathBuf::from("/images/debian.qcow2")),
            verified_image: None,
            run_root: Some(run_root.to_path_buf()),
            messages: Vec::new(),
        }
    }

    #[test]
    fn parses_up_options_in_any_order() {
        let cases = [
            (
                vec!["debian"],
                UpArgs {
                    environment_id: "debian".to_string(),
                    run_id: None,
                    count: 1,
                    memory_mb: None,
                    cpus: None,
                    windowed: false,
                    dev_worktree: None,
                    usb_host: None,
                    force: false,
                },
            ),
            (
                vec![
                    "--count",
                    "10",
                    "--windowed",
                    "debian",
                    "--cpus",
                    "2",
                    "--memory-mb",
                    "768",
                    "--force",
                    "--run-id",
                    "debian-batch-test",
                ],
                UpArgs {
                    environment_id: "debian".to_string(),
                    run_id: Some("debian-batch-test".to_string()),
                    count: 10,
                    memory_mb: Some(768),
                    cpus: Some(2),
                    windowed: true,
                    dev_worktree: None,
                    usb_host: None,
                    force: true,
                },
            ),
        ];
        for (args, expected) in cases {
            assert_eq!(parse_up_args(&os_args(&args)).unwrap(), expected);
        }
    }

    #[test]
    fn parses_artifact_backed_development_sandbox() {
        let parsed = parse_up_args(&os_args(&[
            "linux/mint-cinnamon",
            "--dev-worktree",
            absolute("/worktrees/qol"),
        ]))
        .unwrap();
        assert_eq!(
            parsed.dev_worktree,
            Some(PathBuf::from(absolute("/worktrees/qol")))
        );
        assert!(!parsed.windowed);

        for args in [
            vec!["linux/mint-cinnamon", "--dev-worktree", "relative/qol"],
            vec![
                "linux/mint-cinnamon",
                "--dev-worktree",
                absolute("/worktrees/qol"),
                "--windowed",
            ],
        ] {
            assert!(parse_up_args(&os_args(&args)).is_err(), "args: {args:?}");
        }
    }

    #[test]
    fn image_import_parser_requires_exact_absolute_inputs() {
        let parsed = parse_image_import_args(&os_args(&[
            "linux/mint-cinnamon",
            absolute("/images/mint.qcow2"),
            "--run-id",
            "mint-import-1",
            "--worktree",
            absolute("/worktrees/mint"),
        ]))
        .unwrap();
        assert_eq!(parsed.environment_id, "linux/mint-cinnamon");
        assert_eq!(parsed.source, PathBuf::from(absolute("/images/mint.qcow2")));
        assert_eq!(parsed.worktree, PathBuf::from(absolute("/worktrees/mint")));
        assert_eq!(parsed.run_id.as_deref(), Some("mint-import-1"));

        let cases = [
            (
                vec!["linux/mint-cinnamon", absolute("/images/mint.qcow2")],
                "--worktree is required",
            ),
            (
                vec![
                    "linux/mint-cinnamon",
                    "relative.qcow2",
                    "--worktree",
                    absolute("/worktree"),
                ],
                "absolute path",
            ),
            (
                vec![
                    "linux/mint-cinnamon",
                    absolute("/images/mint.qcow2"),
                    "--worktree",
                    "relative",
                ],
                "absolute path",
            ),
            (
                vec![
                    "linux/mint-cinnamon",
                    absolute("/images/mint.qcow2"),
                    "--worktree",
                    absolute("/worktree"),
                    "--run-id",
                    "../escape",
                ],
                "invalid run id",
            ),
            (
                vec![
                    "linux/mint-cinnamon",
                    absolute("/images/mint.qcow2"),
                    "--worktree",
                    absolute("/worktree"),
                    "--unknown",
                ],
                "unknown image-import option",
            ),
        ];
        for (args, expected) in cases {
            let error = parse_image_import_args(&os_args(&args)).unwrap_err();
            assert!(
                error.to_string().contains(expected),
                "args {args:?}: {error:#}"
            );
        }
    }

    #[test]
    fn image_import_receipt_comes_from_the_exact_terminal_report() {
        let temp = tempdir().unwrap();
        let run_id = "mint-import-1";
        let image_root = temp.path().join("images");
        let report_path =
            qol_dev_env::managed_verification_report_path(&image_root, run_id).unwrap();
        let image_path = image_root.join("verified/images/digest.qcow2");
        write_json(
            &report_path,
            &json!({
                "kind": "image-import",
                "run_id": run_id,
                "status": "pass",
                "workflow": {
                    "promotion": {
                        "status": "published",
                        "image_path": image_path,
                    },
                },
                "teardown": {
                    "status": "complete",
                    "qemu_exit_verified": true,
                    "tree_exit_verified": true,
                    "staging_removed": true,
                },
            }),
        )
        .unwrap();
        let ticket = RunTicket::new(
            run_id.to_string(),
            qol_dev_env::ReportKind::ImageImport,
            report_path.clone(),
        )
        .unwrap();
        let summary = ticket.read().unwrap().unwrap().summary();

        let receipt = image_import_receipt(&ticket, summary, true).unwrap();

        assert_eq!(receipt.run_id, run_id);
        assert_eq!(receipt.image_path, image_path);
        assert_eq!(receipt.report_path, report_path);
    }

    #[test]
    fn doctor_actions_require_explicit_repair_and_clear_modes() {
        let cases = [
            (Vec::new(), DoctorAction::Inspect),
            (vec!["--repair"], DoctorAction::Repair),
            (vec!["--fix"], DoctorAction::Repair),
            (
                vec!["--lease-clear", "run-1"],
                DoctorAction::Clear(dev_resources::LeaseClearSelection::One("run-1".to_string())),
            ),
            (
                vec!["--lease-clear", "--all"],
                DoctorAction::Clear(dev_resources::LeaseClearSelection::All),
            ),
        ];
        for (args, expected) in cases {
            assert_eq!(parse_doctor_action(&os_args(&args)).unwrap(), expected);
        }
        for args in [
            vec!["--repair", "extra"],
            vec!["--lease-clear"],
            vec!["--unknown"],
        ] {
            assert!(
                parse_doctor_action(&os_args(&args)).is_err(),
                "args: {args:?}"
            );
        }
    }

    #[test]
    fn doctor_repair_upgrades_legacy_cleanup_reports_from_the_inventory() {
        let temp = tempdir().unwrap();
        let run_id = "lane-a";
        let run_dir = temp.path().join("cases").join(run_id);
        let report_path = run_dir.join("report.json");
        write_json(
            &report_path,
            &json!({
                "name": "qol-emu-run",
                "kind": "flow",
                "run_id": run_id,
                "status": "pass",
                "environment": { "id": "linux-debian" },
                "finished_at_unix_ms": 1,
                "runtime": {
                    "supervisor_pid": 10,
                    "qemu_pid": 11
                },
                "teardown": {
                    "exit": "exit status: 0",
                    "removed": [
                        run_dir.join("overlay.qcow2"),
                        run_dir.join("usb-stick.raw")
                    ]
                }
            }),
        )
        .unwrap();
        let environments = vec![resolved_environment(temp.path())];

        let result = migrate_legacy_cleanup_reports(&environments).unwrap();

        assert_eq!(result.repaired, 1);
        assert_eq!(cleanup_warning_count(&environments), 0);
        assert!(run_dir.join("report.legacy-cleanup.json").is_file());
    }

    fn stale_launch_batch(root: &Path, lane_run_id: &str) -> PathBuf {
        let run_dir = root.join("linux-debian-batch-1");
        let lane_dir = root.join("cases").join(lane_run_id);
        let report_path = run_dir.join("report.json");
        write_json(
            &report_path,
            &json!({
                "kind": "environment-batch",
                "run_id": "linux-debian-batch-1",
                "status": "rollback-incomplete",
                "error": "timed out waiting for the emu to report running",
                "owner": { "pid": 1, "state": "released" },
                "launch": { "count": 1 },
                "runs": [{
                    "run_id": lane_run_id,
                    "run_dir": lane_dir,
                    "report": lane_dir.join("report.json"),
                    "phase": "spawned",
                    "status": null,
                }],
                "teardown": {
                    "status": "incomplete",
                    "lanes": [{
                        "run_id": lane_run_id,
                        "status": "failed",
                        "verification": "cleanup-incomplete",
                        "report_status": null,
                        "stop_error": null,
                    }],
                },
            }),
        )
        .unwrap();
        report_path
    }

    #[test]
    fn doctor_repair_sweeps_a_stale_launch_whose_lane_left_nothing_behind() {
        let temp = tempdir().unwrap();
        let report_path = stale_launch_batch(temp.path(), "linux-debian-run-1");
        let environments = vec![resolved_environment(temp.path())];
        assert_eq!(cleanup_warning_count(&environments), 1);

        assert_eq!(sweep_stale_launch_lanes(&environments).unwrap(), 1);
        reconcile_batch_report_file(&report_path, &BTreeMap::new(), false).unwrap();

        assert_eq!(cleanup_warning_count(&environments), 0);
        assert_eq!(
            sweep_stale_launch_lanes(&environments).unwrap(),
            0,
            "a settled batch must not be swept twice"
        );
    }

    #[test]
    fn a_lane_that_still_owns_a_run_directory_is_never_swept() {
        let temp = tempdir().unwrap();
        let environments = vec![resolved_environment(temp.path())];
        stale_launch_batch(temp.path(), "linux-debian-run-1");
        fs::create_dir_all(temp.path().join("cases/linux-debian-run-1")).unwrap();

        assert_eq!(sweep_stale_launch_lanes(&environments).unwrap(), 0);
        assert_eq!(cleanup_warning_count(&environments), 1);
    }

    #[test]
    fn rejects_invalid_up_options() {
        let cases = [
            (vec![], "usage"),
            (vec!["debian", "mint"], "more than once"),
            (vec!["debian", "--count", "0"], "between 1 and 32"),
            (vec!["debian", "--count", "33"], "between 1 and 32"),
            (vec!["debian", "--memory-mb", "0"], "positive integer"),
            (vec!["debian", "--cpus", "0"], "positive integer"),
            (vec!["debian", "--wat"], "unknown option"),
            (vec!["debian", "--force", "--force"], "more than once"),
            (
                vec!["debian", "--run-id", "../bad"],
                "invalid resource lease",
            ),
        ];
        for (args, expected) in cases {
            let error = parse_up_args(&os_args(&args)).unwrap_err();
            assert!(
                error.to_string().contains(expected),
                "args {args:?}: {error:#}"
            );
        }
    }

    #[test]
    fn emu_arguments_are_identity_safe_and_headless_by_default() {
        let temp = tempdir().unwrap();
        let environment = resolved_environment(temp.path());
        let case_root = temp.path().join("cases");
        let parent_lease = dev_resources::ParentLeaseClaim::parse("linux-debian-batch-1").unwrap();
        let args = emu_up_args(EmuUpRequest {
            image_path: Path::new("/images/debian.qcow2"),
            environment: &environment,
            parent_lease: &parent_lease,
            run_id: "linux-debian-run-1",
            memory_mb: 768,
            cpus: 2,
            windowed: false,
            case_root: &case_root,
            dev_bundle: None,
            usb_host: None,
        })
        .unwrap();
        let actual = args
            .iter()
            .map(|arg| arg.to_string_lossy())
            .collect::<Vec<_>>();
        assert_eq!(
            actual,
            [
                "emu",
                "up",
                "/images/debian.qcow2",
                "--headless",
                "--memory-mb",
                "768",
                "--cpus",
                "2",
                "--run-id",
                "linux-debian-run-1",
                "--parent-lease",
                "linux-debian-batch-1",
                "--environment-id",
                "linux-debian",
                "--run-root",
                case_root.to_str().unwrap(),
                "--image-kind",
                "qcow2",
                "--acceleration",
                "hardware",
                "--arch",
                "x86_64",
                "--firmware",
                "bios",
            ]
        );
        let windowed = emu_up_args(EmuUpRequest {
            image_path: Path::new("/images/debian.qcow2"),
            environment: &environment,
            parent_lease: &parent_lease,
            run_id: "linux-debian-run-2",
            memory_mb: 768,
            cpus: 2,
            windowed: true,
            case_root: &case_root,
            dev_bundle: None,
            usb_host: None,
        })
        .unwrap();
        assert!(windowed.contains(&OsString::from("--windowed")));
        assert!(!windowed.contains(&OsString::from("--headless")));
    }

    #[test]
    fn plain_up_records_the_declared_guest_adapter_and_revision() {
        let temp = tempdir().unwrap();
        let mut environment = resolved_environment(temp.path());
        let capabilities = &mut environment.definition.capabilities;
        capabilities.insert("flow_adapter".to_string(), "windows-desktop".to_string());
        capabilities.insert("image_revision".to_string(), "win11-qol-1".to_string());
        let case_root = temp.path().join("cases");
        let parent_lease = dev_resources::ParentLeaseClaim::parse("windows-batch-1").unwrap();
        let args = emu_up_args(EmuUpRequest {
            image_path: Path::new("/images/windows.qcow2"),
            environment: &environment,
            parent_lease: &parent_lease,
            run_id: "windows-run-1",
            memory_mb: 4096,
            cpus: 2,
            windowed: false,
            case_root: &case_root,
            dev_bundle: None,
            usb_host: None,
        })
        .unwrap();
        let joined = args
            .iter()
            .map(|arg| arg.to_string_lossy())
            .collect::<Vec<_>>()
            .join(" ");
        assert!(
            joined.contains("--guest-adapter windows-desktop"),
            "{joined}"
        );
        assert!(
            joined.contains("--guest-image-revision win11-qol-1"),
            "{joined}"
        );
        assert!(!joined.contains("--offline"), "{joined}");
    }

    #[test]
    fn batch_report_and_stable_evidence_files_share_one_source() {
        let temp = tempdir().unwrap();
        let environment = resolved_environment(temp.path());
        let run_dir = prepare_batch_dir(temp.path(), "batch-1").unwrap();
        let lane = Lane {
            run_id: "lane-1".to_string(),
            case_root: PathBuf::from("/runs"),
            run_dir: PathBuf::from("/runs/lane-1"),
            report_path: PathBuf::from("/runs/lane-1/report.json"),
            phase: LanePhase::Running,
            dev_session: None,
        };
        let batch = Batch {
            run_id: "batch-1",
            run_dir: &run_dir,
            environment: &environment,
            count: 1,
            memory_mb: 1024,
            cpus: 1,
            windowed: false,
            dev_bundle: None,
            admission: Admission {
                available_memory_mb: Some(4096),
                budget_memory_mb: Some(3072),
                requested_memory_mb: 1024,
                reserved_lanes: 0,
                reserved_memory_mb: 0,
                available_cpus: Some(8),
                budget_cpus: Some(16),
                requested_cpus: 1,
                reserved_cpus: 0,
                available_disk_bytes: Some(128_000_000_000),
                budget_disk_bytes: Some(115_200_000_000),
                requested_disk_bytes: 16 * 1_073_741_824,
                reserved_disk_bytes: 0,
                forced: false,
            },
            lanes: &[lane],
            teardown: &[],
            status: "running",
            error: None,
            started_at_unix_ms: 1,
            finished_at_unix_ms: None,
        };
        write_batch_files(&batch).unwrap();
        let report: Value =
            serde_json::from_str(&fs::read_to_string(run_dir.join("report.json")).unwrap())
                .unwrap();
        assert_eq!(report["status"], "running");
        assert_eq!(report["environment"]["id"], "linux-debian");
        assert_eq!(report["runs"][0]["run_id"], "lane-1");
        assert_eq!(report["runs"][0]["phase"], "running");
        assert_eq!(report["launch"]["display"], "none");
        assert_eq!(
            report["owner"]["process_identity"],
            qol_process::process_identity(std::process::id()).unwrap()
        );
        assert!(report.get("finished_at_unix_ms").is_none());
        assert!(run_dir.join("effective-env.json").is_file());
        assert!(run_dir.join("host-preflight.txt").is_file());
        assert!(run_dir.join("artifacts").is_dir());
        assert!(run_dir.join("logs").is_dir());
        assert!(run_dir.join("steps/lifecycle.json").is_file());
        let preflight = fs::read_to_string(run_dir.join("host-preflight.txt")).unwrap();
        assert!(preflight.contains("budget_memory_mb=3072"));
        assert!(preflight.contains("admission=passed"));
    }

    #[test]
    fn unpublished_batch_directories_are_owned_exclusively_and_removable() {
        let temp = tempdir().unwrap();
        let owned = prepare_batch_dir(temp.path(), "owned").unwrap();
        assert!(owned.join("artifacts").is_dir());
        assert!(owned.join("logs").is_dir());
        assert!(owned.join("steps").is_dir());

        remove_unpublished_batch_dir(&owned).unwrap();
        assert!(!owned.exists());

        let existing = temp.path().join("existing");
        fs::create_dir(&existing).unwrap();
        let marker = existing.join("keep");
        fs::write(&marker, b"keep").unwrap();
        assert!(prepare_batch_dir(temp.path(), "existing").is_err());
        assert_eq!(fs::read(&marker).unwrap(), b"keep");
    }

    #[test]
    fn unresolved_unpublished_batch_cleanup_writes_durable_quarantine_evidence() {
        let temp = tempdir().unwrap();
        let run_dir = temp.path().join("quarantined");

        write_unpublished_batch_failure(&run_dir, "quarantined", "cleanup failed").unwrap();

        let report = qol_dev_env::read_report(&run_dir.join("report.json"))
            .unwrap()
            .unwrap();
        assert_eq!(report.run_id, "quarantined");
        assert_eq!(report.kind, qol_dev_env::ReportKind::Environment);
        assert_eq!(report.status, qol_dev_env::ReportStatus::CleanupIncomplete);
        assert!(matches!(
            report.cleanup,
            qol_dev_env::CleanupState::Incomplete(_)
        ));
    }

    #[test]
    fn lane_failure_rolls_back_every_attempt_in_reverse_order() {
        let temp = tempdir().unwrap();
        let mut persisted = Vec::new();
        let mut rolled_back_ids = Vec::new();
        let cancellation = qol_process::CancellationToken::new();
        let execution = execute_owned_batch(
            (0..3)
                .map(|index| Lane::attempted(format!("lane-{index}"), temp.path()))
                .collect(),
            &cancellation,
            |lane| {
                lane.phase = LanePhase::Spawned;
                if lane.run_id == "lane-1" {
                    bail!("injected launch failure");
                }
                lane.phase = LanePhase::Running;
                Ok(())
            },
            |lanes, status| {
                persisted.push((status.to_string(), lanes.len()));
                Ok(())
            },
            |lanes| {
                rolled_back_ids = lanes.iter().rev().map(|lane| lane.run_id.clone()).collect();
                lanes
                    .iter()
                    .rev()
                    .map(|lane| TeardownResult {
                        run_id: lane.run_id.clone(),
                        status: "pass",
                        verification: "terminal-report",
                        report_status: Some("pass".to_string()),
                        stop_error: None,
                    })
                    .collect()
            },
        );
        let BatchExecution::RolledBack {
            lanes,
            error,
            teardown,
            ..
        } = execution
        else {
            panic!("injected lane failure transferred ownership");
        };
        assert_eq!(lanes.len(), 3);
        assert_eq!(lanes[1].phase, LanePhase::Spawned);
        assert!(error.contains("injected launch failure"));
        assert_eq!(rolled_back_ids, ["lane-2", "lane-1", "lane-0"]);
        assert_eq!(teardown.len(), 3);
        assert!(!persisted.iter().any(|(status, _)| status == "running"));
    }

    #[test]
    fn failed_running_commit_retains_ownership_until_rollback() {
        let temp = tempdir().unwrap();
        let mut rollback_count = 0;
        let cancellation = qol_process::CancellationToken::new();
        let execution = execute_owned_batch(
            (0..2)
                .map(|index| Lane::attempted(format!("lane-{index}"), temp.path()))
                .collect(),
            &cancellation,
            |lane| {
                lane.phase = LanePhase::Running;
                Ok(())
            },
            |_, status| {
                if status == "running" {
                    bail!("injected atomic commit failure");
                }
                Ok(())
            },
            |lanes| {
                rollback_count = lanes.len();
                lanes
                    .iter()
                    .map(|lane| TeardownResult {
                        run_id: lane.run_id.clone(),
                        status: "pass",
                        verification: "terminal-report",
                        report_status: Some("pass".to_string()),
                        stop_error: None,
                    })
                    .collect()
            },
        );
        let BatchExecution::RolledBack { error, .. } = execution else {
            panic!("failed running commit transferred ownership");
        };
        assert!(error.contains("atomic commit failure"));
        assert_eq!(rollback_count, 2);
    }

    #[test]
    fn cancellation_stops_launching_and_rolls_back_every_attempt() {
        let temp = tempdir().unwrap();
        let cancellation = qol_process::CancellationToken::new();
        let launch_cancellation = cancellation.clone();
        let mut launches = 0;
        let mut rolled_back_ids = Vec::new();
        let execution = execute_owned_batch(
            (0..3)
                .map(|index| Lane::attempted(format!("lane-{index}"), temp.path()))
                .collect(),
            &cancellation,
            |lane| {
                launches += 1;
                lane.phase = LanePhase::Running;
                launch_cancellation.cancel();
                Ok(())
            },
            |_, _| Ok(()),
            |lanes| {
                rolled_back_ids = lanes.iter().rev().map(|lane| lane.run_id.clone()).collect();
                lanes
                    .iter()
                    .rev()
                    .map(|lane| TeardownResult {
                        run_id: lane.run_id.clone(),
                        status: "pass",
                        verification: "terminal-report",
                        report_status: Some("failed".to_string()),
                        stop_error: None,
                    })
                    .collect()
            },
        );
        let BatchExecution::RolledBack {
            lanes,
            error,
            teardown,
            cancelled,
        } = execution
        else {
            panic!("cancelled environment batch transferred ownership");
        };
        assert!(cancelled);
        assert_eq!(error, "environment launch cancelled");
        assert_eq!(launches, 1);
        assert_eq!(lanes.len(), 3);
        assert_eq!(rolled_back_ids, ["lane-2", "lane-1", "lane-0"]);
        assert!(teardown.iter().all(TeardownResult::succeeded));
        assert_eq!(rollback_status(cancelled, true), "cancelled");
        assert_eq!(
            rollback_status(cancelled, false),
            "cancellation-cleanup-incomplete"
        );
    }

    #[test]
    fn teardown_report_preserves_successes_and_failures() {
        let teardown = teardown_json(&[
            TeardownResult {
                run_id: "lane-1".to_string(),
                status: "pass",
                verification: "terminal-report",
                report_status: Some("pass".to_string()),
                stop_error: None,
            },
            TeardownResult {
                run_id: "lane-2".to_string(),
                status: "failed",
                verification: "timeout",
                report_status: Some("running".to_string()),
                stop_error: Some("injected stop failure".to_string()),
            },
        ]);
        assert_eq!(teardown["status"], "incomplete");
        assert_eq!(teardown["lanes"][0]["status"], "pass");
        assert_eq!(teardown["lanes"][1]["status"], "failed");
        assert_eq!(teardown["lanes"][1]["stop_error"], "injected stop failure");
    }

    #[test]
    fn second_signal_stops_all_lane_waits_after_exact_shutdown_attempts() {
        let temp = tempdir().unwrap();
        let lanes = (0..3)
            .map(|index| {
                let run_id = format!("lane-{index}");
                let run_dir = temp.path().join("cases").join(&run_id);
                fs::create_dir_all(&run_dir).unwrap();
                let report_path = run_dir.join("report.json");
                write_json(
                    &report_path,
                    &json!({
                        "kind": "environment",
                        "run_id": run_id,
                        "status": "running",
                        "teardown": null,
                    }),
                )
                .unwrap();
                Lane {
                    run_id,
                    case_root: temp.path().join("cases"),
                    run_dir,
                    report_path,
                    phase: LanePhase::Running,
                    dev_session: None,
                }
            })
            .collect::<Vec<_>>();
        let cancellation = TestCancellation {
            escalated: AtomicBool::new(false),
        };
        let shutdowns = AtomicUsize::new(0);

        let teardown = teardown_lanes_concurrently(&lanes, false, &cancellation, &|_, _| {
            shutdowns.fetch_add(1, Ordering::AcqRel);
            cancellation.escalated.store(true, Ordering::Release);
            Ok(())
        });

        assert_eq!(shutdowns.load(Ordering::Acquire), lanes.len());
        assert_eq!(
            teardown
                .iter()
                .map(|result| result.run_id.as_str())
                .collect::<Vec<_>>(),
            ["lane-2", "lane-1", "lane-0"]
        );
        assert!(teardown.iter().all(|result| {
            !result.succeeded()
                && result.verification == "second-signal-unverified"
                && result.report_status.as_deref() == Some("running")
                && result
                    .stop_error
                    .as_deref()
                    .is_some_and(|error| error.contains("terminal cleanup was verified"))
        }));
        let evidence = teardown_json(&teardown);
        assert_eq!(evidence["status"], "incomplete");
        assert!(evidence["lanes"]
            .as_array()
            .unwrap()
            .iter()
            .all(|lane| lane["verification"] == "second-signal-unverified"));
        assert_eq!(
            rollback_status(true, false),
            "cancellation-cleanup-incomplete"
        );
    }

    #[test]
    fn verified_cleanup_wins_when_second_signal_arrives() {
        let temp = tempdir().unwrap();
        let run_dir = temp.path().join("cases/lane-terminal");
        fs::create_dir_all(&run_dir).unwrap();
        let report_path = run_dir.join("report.json");
        write_json(
            &report_path,
            &json!({
                "kind": "environment",
                "run_id": "lane-terminal",
                "status": "pass",
                "teardown": {
                    "status": "complete",
                    "qemu_exit_verified": true,
                    "tree_exit_verified": true,
                    "removed": [],
                },
            }),
        )
        .unwrap();
        let lane = Lane {
            run_id: "lane-terminal".to_string(),
            case_root: temp.path().join("cases"),
            run_dir,
            report_path,
            phase: LanePhase::Running,
            dev_session: None,
        };
        let cancellation = TestCancellation {
            escalated: AtomicBool::new(true),
        };
        let shutdowns = AtomicUsize::new(0);

        let teardown = teardown_lanes_concurrently(&[lane], false, &cancellation, &|_, _| {
            shutdowns.fetch_add(1, Ordering::AcqRel);
            Ok(())
        });

        assert_eq!(shutdowns.load(Ordering::Acquire), 0);
        assert_eq!(teardown.len(), 1);
        assert!(teardown[0].succeeded());
        assert_eq!(teardown[0].verification, "verified-cleanup");
        assert_eq!(teardown[0].report_status.as_deref(), Some("pass"));
    }

    #[test]
    fn typed_lane_loader_requires_complete_orphan_evidence() {
        let cases = [
            (
                "preparing",
                json!({"status": "preparing", "teardown": null}),
                CleanupVerification::Pending,
            ),
            (
                "running",
                json!({"status": "running", "teardown": null}),
                CleanupVerification::Pending,
            ),
            (
                "cleanup-incomplete",
                json!({
                    "status": "cleanup-incomplete",
                    "teardown": {"status": "incomplete", "error": "identity mismatch"},
                }),
                CleanupVerification::Incomplete("identity mismatch".to_string()),
            ),
            (
                "abandoned",
                json!({
                    "status": "abandoned",
                    "teardown": {"status": "complete", "qemu_exit_verified": false},
                }),
                CleanupVerification::Incomplete(
                    "terminal child lacks verified process-tree exit or artifact cleanup"
                        .to_string(),
                ),
            ),
            (
                "abandoned",
                json!({
                    "status": "abandoned",
                    "teardown": {
                        "status": "complete",
                        "qemu_exit_verified": true,
                        "tree_exit_verified": true,
                    },
                }),
                CleanupVerification::Complete,
            ),
            (
                "pass",
                json!({"status": "pass", "teardown": {"removed": []}}),
                CleanupVerification::Incomplete(
                    "terminal child lacks verified process-tree exit or artifact cleanup"
                        .to_string(),
                ),
            ),
            (
                "pass",
                json!({
                    "status": "pass",
                    "teardown": {
                        "status": "complete",
                        "qemu_exit_verified": true,
                        "tree_exit_verified": true,
                        "removed": []
                    }
                }),
                CleanupVerification::Complete,
            ),
            (
                "future-status",
                json!({
                    "status": "future-status",
                    "teardown": {
                        "status": "complete",
                        "qemu_exit_verified": true,
                        "tree_exit_verified": true
                    }
                }),
                CleanupVerification::Pending,
            ),
        ];
        for (status, mut report, expected) in cases {
            let temp = tempdir().unwrap();
            let run_dir = temp.path().join("cases/lane-1");
            fs::create_dir_all(&run_dir).unwrap();
            let report_path = run_dir.join("report.json");
            report["kind"] = json!("environment");
            report["run_id"] = json!("lane-1");
            write_json(&report_path, &report).unwrap();
            let lane = Lane {
                run_id: "lane-1".to_string(),
                case_root: temp.path().join("cases"),
                run_dir,
                report_path,
                phase: LanePhase::Running,
                dev_session: None,
            };

            let lifecycle = read_report_lifecycle(&lane).unwrap().unwrap();

            assert_eq!(lifecycle.status, status);
            assert_eq!(lifecycle.cleanup, expected);
        }
    }

    #[test]
    fn readiness_rejects_wrong_kind_and_missing_run_identity() {
        let cases = [
            (
                json!({
                    "kind": "flow",
                    "run_id": "lane-1",
                    "status": "running",
                }),
                "expected `environment`",
            ),
            (
                json!({
                    "kind": "environment",
                    "status": "running",
                }),
                "has no run_id",
            ),
        ];
        for (report, expected) in cases {
            let temp = tempdir().unwrap();
            let run_dir = temp.path().join("cases/lane-1");
            fs::create_dir_all(&run_dir).unwrap();
            let report_path = run_dir.join("report.json");
            write_json(&report_path, &report).unwrap();
            let lane = Lane {
                run_id: "lane-1".to_string(),
                case_root: temp.path().join("cases"),
                run_dir,
                report_path,
                phase: LanePhase::Spawned,
                dev_session: None,
            };

            let cancellation = TestCancellation {
                escalated: AtomicBool::new(false),
            };
            let error = wait_until_running(&lane, &cancellation).unwrap_err();

            assert!(error.to_string().contains(expected));
        }
    }

    #[test]
    fn typed_lane_loader_accepts_multiple_explicit_trusted_case_roots() {
        let temp = tempdir().unwrap();
        for root in [temp.path().join("first"), temp.path().join("second")] {
            let case_root = root.join("cases");
            let lane = Lane::attempted("lane-1".to_string(), &case_root);
            fs::create_dir_all(&lane.run_dir).unwrap();
            write_json(
                &lane.report_path,
                &json!({
                    "kind": "environment",
                    "run_id": "lane-1",
                    "status": "running",
                }),
            )
            .unwrap();

            let lifecycle = read_report_lifecycle(&lane).unwrap().unwrap();

            assert_eq!(lifecycle.status, "running");
        }
    }

    #[test]
    fn typed_lane_loader_rejects_a_self_consistent_untrusted_case_root() {
        let temp = tempdir().unwrap();
        let trusted_case_root = temp.path().join("trusted/cases");
        let untrusted_run_dir = temp.path().join("untrusted/cases/lane-1");
        fs::create_dir_all(&trusted_case_root).unwrap();
        fs::create_dir_all(&untrusted_run_dir).unwrap();
        let report_path = untrusted_run_dir.join("report.json");
        write_json(
            &report_path,
            &json!({
                "kind": "environment",
                "run_id": "lane-1",
                "status": "running",
            }),
        )
        .unwrap();
        let lane = Lane {
            run_id: "lane-1".to_string(),
            case_root: trusted_case_root,
            run_dir: untrusted_run_dir,
            report_path,
            phase: LanePhase::Running,
            dev_session: None,
        };

        let error = read_report_lifecycle(&lane).unwrap_err();

        assert!(error.to_string().contains("canonical location"));
    }

    #[test]
    fn reconciliation_only_finishes_batches_after_every_lane_is_terminal() {
        let report = json!({
            "kind": "environment-batch",
            "status": "running",
            "error": null,
            "finished_at_unix_ms": 9,
            "runs": [
                { "run_id": "lane-1", "report": "/runs/lane-1/report.json" },
                { "run_id": "lane-2", "report": "/runs/lane-2/report.json" },
            ],
        });
        let active = BTreeMap::from([
            (
                "lane-1".to_string(),
                report_lifecycle("pass", CleanupVerification::Complete),
            ),
            (
                "lane-2".to_string(),
                report_lifecycle("running", CleanupVerification::Pending),
            ),
        ]);
        let untouched = reconciled_batch_report(&report, &active, &BTreeMap::new(), 99);
        assert_eq!(untouched["status"], "running");
        assert!(untouched.get("finished_at_unix_ms").is_none());
        let teardown = BTreeMap::from([(
            "lane-2".to_string(),
            TeardownResult {
                run_id: "lane-2".to_string(),
                status: "failed",
                verification: "timeout",
                report_status: Some("running".to_string()),
                stop_error: Some("injected timeout".to_string()),
            },
        )]);
        let stopping = reconciled_batch_report(&report, &active, &teardown, 100);
        assert_eq!(stopping["status"], "rollback-incomplete");
        assert!(stopping.get("finished_at_unix_ms").is_none());
        assert_eq!(stopping["teardown"]["status"], "incomplete");

        let terminal = BTreeMap::from([
            (
                "lane-1".to_string(),
                report_lifecycle("pass", CleanupVerification::Complete),
            ),
            (
                "lane-2".to_string(),
                report_lifecycle("failed", CleanupVerification::Complete),
            ),
        ]);
        let failed = reconciled_batch_report(&stopping, &terminal, &BTreeMap::new(), 101);
        assert_eq!(failed["status"], "failed");
        assert_eq!(failed["finished_at_unix_ms"], 101);
        assert_eq!(failed["teardown"]["status"], "complete");

        let abandoned = BTreeMap::from([
            (
                "lane-1".to_string(),
                report_lifecycle("pass", CleanupVerification::Complete),
            ),
            (
                "lane-2".to_string(),
                report_lifecycle("abandoned", CleanupVerification::Complete),
            ),
        ]);
        let abandoned = reconciled_batch_report(&report, &abandoned, &BTreeMap::new(), 102);
        assert_eq!(abandoned["status"], "abandoned");
        assert_eq!(abandoned["finished_at_unix_ms"], 102);
        assert_eq!(abandoned["steps"][1]["status"], "failed");
    }

    #[test]
    fn reconciliation_uses_terminal_lane_time_instead_of_repair_time() {
        let report = json!({
            "kind": "environment-batch",
            "status": "rollback-incomplete",
            "finished_at_unix_ms": 9_999,
            "runs": [{ "run_id": "lane-1", "report": "/runs/lane-1/report.json" }],
        });
        let terminal = BTreeMap::from([(
            "lane-1".to_string(),
            report_lifecycle_at("abandoned", CleanupVerification::Complete, Some(123)),
        )]);

        let reconciled = reconciled_batch_report(&report, &terminal, &BTreeMap::new(), 10_000);

        assert_eq!(reconciled["status"], "abandoned");
        assert_eq!(reconciled["finished_at_unix_ms"], 123);
        assert_eq!(reconciled["teardown"]["status"], "complete");
    }

    #[test]
    fn settled_batch_cannot_be_downgraded_by_missing_child_history() {
        let temp = tempfile::tempdir().unwrap();
        let batch_dir = temp.path().join("batch-1");
        fs::create_dir_all(&batch_dir).unwrap();
        let batch_report = batch_dir.join("report.json");
        let report = json!({
            "kind": "environment-batch",
            "run_id": "batch-1",
            "status": "abandoned",
            "finished_at_unix_ms": 123,
            "launch": { "count": 1 },
            "runs": [{
                "run_id": "lane-1",
                "phase": "running",
                "run_dir": temp.path().join("cases/lane-1"),
                "report": temp.path().join("cases/lane-1/report.json"),
            }],
            "teardown": {
                "status": "complete",
                "lanes": [{
                    "run_id": "lane-1",
                    "status": "pass",
                    "verification": "verified-cleanup",
                    "report_status": "abandoned",
                }],
            },
        });
        write_json(&batch_report, &report).unwrap();

        reconcile_batch_report_file(&batch_report, &BTreeMap::new(), false).unwrap();

        let persisted: Value = serde_json::from_slice(&fs::read(batch_report).unwrap()).unwrap();
        assert_eq!(persisted, report);
    }

    #[test]
    fn listing_reconciliation_tolerates_a_nonterminal_batch_payload() {
        let temp = tempfile::tempdir().unwrap();
        let canonical = temp.path().canonicalize().unwrap();
        let run_root = canonical.join("qol-env");
        let batch_dir = run_root.join("batch-1");
        let payload_dir = batch_dir.join("payload");
        fs::create_dir_all(payload_dir.join("root")).unwrap();
        let manifest = payload_dir.join("root/manifest.json");
        let image = payload_dir.join("digest.iso");
        fs::write(&manifest, b"{}").unwrap();
        fs::write(&image, b"iso").unwrap();
        let lane_dir = run_root.join("lane-1");
        fs::create_dir_all(&lane_dir).unwrap();
        let batch_report = batch_dir.join("report.json");
        write_json(
            &batch_report,
            &json!({
                "kind": "environment-batch",
                "run_id": "batch-1",
                "status": "starting",
                "owner": { "state": "released" },
                "runs": [{
                    "run_id": "lane-1",
                    "phase": "running",
                    "run_dir": lane_dir,
                    "report": lane_dir.join("report.json"),
                }],
                "payload": {
                    "manifest": manifest,
                    "image": image,
                    "cleanup": {
                        "status": "pending",
                        "complete": false,
                        "removed": [],
                        "error": null,
                    },
                },
            }),
        )
        .unwrap();

        reconcile_batch_report_file(&batch_report, &BTreeMap::new(), false).unwrap();

        assert!(payload_dir.is_dir());
    }

    #[test]
    fn listing_reconciliation_reclaims_a_settled_orphan_payload() {
        let temp = tempfile::tempdir().unwrap();
        let canonical = temp.path().canonicalize().unwrap();
        let run_root = canonical.join("qol-env");
        let batch_dir = run_root.join("batch-1");
        let payload_dir = batch_dir.join("payload");
        fs::create_dir_all(&batch_dir).unwrap();
        let source = canonical.join("qol-tray");
        fs::write(&source, b"sandbox binary").unwrap();
        let prepared = qol_dev_env::payload::stage_payload(
            &payload_dir.join("root"),
            dev_bundle::DEV_BUNDLE_ID,
            &[qol_dev_env::payload::PayloadFileSpec {
                source,
                relative_path: PathBuf::from("bin/qol-tray"),
                executable: true,
            }],
        )
        .unwrap();
        let image = payload_dir.join("digest.iso");
        fs::write(&image, b"iso").unwrap();
        let batch_report = batch_dir.join("report.json");
        write_json(
            &batch_report,
            &json!({
                "kind": "environment-batch",
                "run_id": "batch-1",
                "status": "stopped",
                "owner": { "state": "released" },
                "runs": [],
                "teardown": { "status": "complete", "lanes": [] },
                "payload": {
                    "manifest": prepared.manifest_path,
                    "image": image,
                    "cleanup": {
                        "status": "pending",
                        "complete": false,
                        "removed": [],
                        "error": null,
                    },
                },
            }),
        )
        .unwrap();

        reconcile_batch_report_file(&batch_report, &BTreeMap::new(), false).unwrap();

        assert!(!payload_dir.exists(), "orphan payload was not reclaimed");
    }

    #[test]
    fn dead_batch_owner_resolves_planned_lane_as_not_started() {
        let report = json!({
            "kind": "environment-batch",
            "run_id": "batch-1",
            "status": "starting",
            "error": null,
            "owner": { "pid": u32::MAX, "state": "running" },
            "runs": [{
                "run_id": "lane-1",
                "phase": "attempting",
                "report": "/runs/lane-1/report.json",
            }],
        });
        let states = BTreeMap::from([("lane-1".to_string(), None)]);

        let reconciled = reconciled_batch_report(&report, &states, &BTreeMap::new(), 300);

        assert_eq!(reconciled["status"], "abandoned");
        assert_eq!(reconciled["owner"]["state"], "released");
        assert_eq!(reconciled["runs"][0]["status"], "not-started");
        assert_eq!(reconciled["teardown"]["status"], "complete");
        assert_eq!(reconciled["finished_at_unix_ms"], 300);
    }

    #[test]
    fn reused_batch_owner_pid_resolves_planned_lane_as_not_started() {
        let report = json!({
            "kind": "environment-batch",
            "run_id": "batch-1",
            "status": "starting",
            "error": null,
            "owner": {
                "pid": std::process::id(),
                "process_identity": "stale-process-identity",
                "state": "running",
            },
            "runs": [{
                "run_id": "lane-1",
                "phase": "attempting",
                "report": "/runs/lane-1/report.json",
            }],
        });
        let states = BTreeMap::from([("lane-1".to_string(), None)]);

        assert!(!batch_owner_active(&report));
        let reconciled = reconciled_batch_report(&report, &states, &BTreeMap::new(), 300);

        assert_eq!(reconciled["status"], "abandoned");
        assert_eq!(reconciled["owner"]["state"], "released");
        assert_eq!(reconciled["runs"][0]["status"], "not-started");
        assert_eq!(reconciled["teardown"]["status"], "complete");
    }

    #[test]
    fn matching_and_legacy_batch_owner_evidence_remain_active() {
        let pid = std::process::id();
        let identity = qol_process::process_identity(pid).unwrap();
        let report = json!({
            "owner": {
                "pid": pid,
                "process_identity": identity,
                "state": "running",
            },
        });
        let legacy_report = json!({
            "owner": {
                "pid": pid,
                "state": "running",
            },
        });

        assert!(batch_owner_active(&report));
        assert!(!batch_owner_interrupted(report.as_object().unwrap()));
        assert!(batch_owner_active(&legacy_report));
        assert!(!batch_owner_interrupted(legacy_report.as_object().unwrap()));
    }

    #[test]
    fn dead_batch_owner_keeps_uncertain_launch_nonterminal() {
        let report = json!({
            "kind": "environment-batch",
            "run_id": "batch-1",
            "status": "starting",
            "error": null,
            "owner": { "pid": u32::MAX, "state": "running" },
            "runs": [{
                "run_id": "lane-1",
                "phase": "launching",
                "report": "/runs/lane-1/report.json",
            }],
        });
        let states = BTreeMap::from([("lane-1".to_string(), None)]);

        let reconciled = reconciled_batch_report(&report, &states, &BTreeMap::new(), 301);

        assert_eq!(reconciled["status"], "rollback-incomplete");
        assert_eq!(reconciled["owner"]["state"], "orphaned");
        assert_eq!(reconciled["teardown"]["status"], "incomplete");
        assert!(reconciled.get("finished_at_unix_ms").is_none());
    }

    #[test]
    fn released_batch_owner_with_missing_report_is_nonactive_and_incomplete() {
        let report = json!({
            "kind": "environment-batch",
            "run_id": "batch-1",
            "status": "running",
            "owner": { "state": "released" },
            "runs": [{
                "run_id": "lane-1",
                "phase": "running",
                "run_dir": "/runs/cases/lane-1",
                "report": "/runs/cases/lane-1/report.json",
            }],
        });
        let states = BTreeMap::from([("lane-1".to_string(), None)]);

        let reconciled = reconciled_batch_report(&report, &states, &BTreeMap::new(), 302);

        assert_eq!(reconciled["status"], "rollback-incomplete");
        assert_eq!(reconciled["owner"]["state"], "released");
        assert_eq!(reconciled["teardown"]["status"], "incomplete");
        assert_eq!(
            reconciled["teardown"]["lanes"][0]["verification"],
            "cleanup-incomplete"
        );
        assert!(reconciled.get("finished_at_unix_ms").is_none());
        assert!(!ReportStatus::parse(reconciled["status"].as_str().unwrap()).is_active());
    }

    #[test]
    fn released_batch_owner_resolves_an_attempting_lane_as_not_started() {
        let report = json!({
            "kind": "environment-batch",
            "run_id": "batch-1",
            "status": "cancellation-cleanup-incomplete",
            "owner": { "state": "released" },
            "runs": [{
                "run_id": "lane-1",
                "phase": "attempting",
                "run_dir": "/runs/cases/lane-1",
                "report": "/runs/cases/lane-1/report.json",
            }],
        });
        let states = BTreeMap::from([("lane-1".to_string(), None)]);

        let reconciled = reconciled_batch_report(&report, &states, &BTreeMap::new(), 303);

        assert_eq!(reconciled["status"], "cancelled");
        assert_eq!(reconciled["runs"][0]["status"], "not-started");
        assert_eq!(reconciled["teardown"]["status"], "complete");
        assert_eq!(
            reconciled["teardown"]["lanes"][0]["verification"],
            "not-started"
        );
        assert_eq!(
            reconciled["teardown"]["lanes"][0]["report_status"],
            Value::Null
        );
    }

    #[test]
    fn cleanup_incomplete_child_can_never_produce_successful_batch_teardown() {
        let report = json!({
            "kind": "environment-batch",
            "run_id": "batch-1",
            "status": "running",
            "error": null,
            "runs": [
                { "run_id": "lane-1", "report": "/runs/lane-1/report.json" },
            ],
        });
        let states = BTreeMap::from([(
            "lane-1".to_string(),
            report_lifecycle(
                "cleanup-incomplete",
                CleanupVerification::Incomplete("QMP identity mismatch".to_string()),
            ),
        )]);

        let reconciled = reconciled_batch_report(&report, &states, &BTreeMap::new(), 200);

        assert_eq!(reconciled["status"], "rollback-incomplete");
        assert_eq!(reconciled["teardown"]["status"], "incomplete");
        assert_eq!(reconciled["teardown"]["lanes"][0]["status"], "failed");
        assert!(reconciled.get("finished_at_unix_ms").is_none());
        assert!(ensure_batch_cleanup_complete(&reconciled).is_err());
    }

    #[test]
    fn admission_recovery_tolerates_unrelated_incomplete_history() {
        let temp = tempfile::tempdir().unwrap();
        let batch_dir = temp.path().join("batch");
        let child_dir = temp.path().join("cases/lane-1");
        fs::create_dir_all(&batch_dir).unwrap();
        fs::create_dir_all(&child_dir).unwrap();
        let child_report = child_dir.join("report.json");
        write_json(
            &child_report,
            &json!({
                "kind": "environment",
                "run_id": "lane-1",
                "status": "cleanup-incomplete",
                "teardown": { "status": "incomplete", "error": "historic failure" },
            }),
        )
        .unwrap();
        let batch_report = batch_dir.join("report.json");
        write_json(
            &batch_report,
            &json!({
                "kind": "environment-batch",
                "run_id": "batch-1",
                "status": "rollback-incomplete",
                "owner": { "state": "released" },
                "runs": [{
                    "run_id": "lane-1",
                    "phase": "running",
                    "run_dir": child_dir,
                    "report": child_report,
                }],
                "teardown": { "status": "incomplete" },
            }),
        )
        .unwrap();
        let teardown = BTreeMap::from([(
            "lane-1".to_string(),
            TeardownResult {
                run_id: "lane-1".to_string(),
                status: "failed",
                verification: "cleanup-incomplete",
                report_status: Some("cleanup-incomplete".to_string()),
                stop_error: Some("historic failure".to_string()),
            },
        )]);

        assert!(reconcile_batch_report_file(&batch_report, &teardown, false).is_ok());
        assert!(reconcile_batch_report_file(&batch_report, &teardown, true).is_err());
    }

    #[test]
    fn recovery_rejects_recorded_lane_path_escape_as_cleanup_incomplete() {
        let temp = tempfile::tempdir().unwrap();
        let batch_dir = temp.path().join("batch-1");
        let outside_dir = temp.path().join("outside/lane-1");
        fs::create_dir_all(&batch_dir).unwrap();
        fs::create_dir_all(&outside_dir).unwrap();
        let outside_report = outside_dir.join("report.json");
        write_json(
            &outside_report,
            &json!({
                "kind": "environment",
                "run_id": "lane-1",
                "status": "pass",
                "teardown": {
                    "status": "complete",
                    "qemu_exit_verified": true,
                    "tree_exit_verified": true,
                    "removed": [],
                },
            }),
        )
        .unwrap();
        let batch_report = batch_dir.join("report.json");
        write_json(
            &batch_report,
            &json!({
                "kind": "environment-batch",
                "run_id": "batch-1",
                "status": "running",
                "owner": { "state": "released" },
                "runs": [{
                    "run_id": "lane-1",
                    "phase": "running",
                    "run_dir": outside_dir,
                    "report": outside_report,
                }],
            }),
        )
        .unwrap();

        reconcile_batch_report_file(&batch_report, &BTreeMap::new(), false).unwrap();

        let reconciled: Value = serde_json::from_slice(&fs::read(&batch_report).unwrap()).unwrap();
        assert_eq!(reconciled["status"], "rollback-incomplete");
        assert_eq!(reconciled["teardown"]["status"], "incomplete");
        assert!(reconciled["teardown"]["lanes"][0]["verification"]
            .as_str()
            .unwrap()
            .contains("cleanup-incomplete"));
        assert!(outside_report.is_file());
    }

    #[test]
    fn legacy_lane_root_is_accepted_only_with_typed_child_cleanup_proof() {
        let temp = tempfile::tempdir().unwrap();
        let run_root = temp.path().join("target/qol-env");
        let run_id = "lane-1";
        let run_dir = temp.path().join("target/qol-emu").join(run_id);
        let report_path = run_dir.join("report.json");
        write_json(
            &report_path,
            &json!({
                "kind": "environment",
                "run_id": run_id,
                "status": "pass",
                "teardown": {
                    "status": "complete",
                    "qemu_exit_verified": true,
                    "tree_exit_verified": true,
                    "removed": []
                }
            }),
        )
        .unwrap();
        let run = json!({
            "run_id": run_id,
            "run_dir": run_dir,
            "report": report_path
        });

        let lifecycle = recorded_lane_lifecycle(&run_root, &run).unwrap().unwrap();

        assert_eq!(lifecycle.status, "pass");
        assert_eq!(lifecycle.cleanup, CleanupVerification::Complete);
    }
}
