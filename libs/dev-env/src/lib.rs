use anyhow::Result;
use std::path::Path;

pub mod cancellation;
mod hash;
pub mod inventory;
pub mod payload;
pub mod registry;
pub mod report;
pub mod resources;
pub mod run_dir;
mod session;
mod time;

pub fn cached_image_sha256(path: &Path) -> Result<String> {
    hash::sha256_file_cached(path)
}

pub use cancellation::{clear_cancellation_request, request_cancellation, CancellationInbox};
pub use inventory::{scan_inventory, EnvironmentSnapshot, Inventory, InventoryIssue};
pub use registry::{
    managed_verification_report_path, managed_verified_image_path, register_verified_image,
    BootDefinition, EnvironmentDefinition, ImageDefinition, LocalConfig, LocalImage,
    MountDefinition, ResolutionState, ResolvedEnvironment, VerifiedImageRegistration,
    VERIFIED_IMAGE_PROVENANCE,
};
pub use report::{
    migrate_legacy_cleanup_report, parse_report, read_report, read_report_checked, CleanupState,
    LegacyCleanupRepair, ReportKind, ReportStatus, RunConcern, RunReport, RunSummary,
};
pub use resources::validate_run_id;
pub use run_dir::{
    is_safe_run_id_component, lock_run_directory, remove_unpublished_run_dir, write_json_report,
};
pub use session::{clear_host_session, require_host_session_cleared};
pub use time::unix_millis;
