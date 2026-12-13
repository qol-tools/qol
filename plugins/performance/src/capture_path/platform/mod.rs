#[cfg(target_os = "linux")]
mod linux;
#[cfg(not(target_os = "linux"))]
mod unsupported;

#[cfg(target_os = "linux")]
pub(crate) use linux::{
    claim, frontend_version, leftovers, other_backends, refusal, release, report, serve, session,
    stream, support,
};
#[cfg(not(target_os = "linux"))]
pub(crate) use unsupported::{
    claim, frontend_version, leftovers, other_backends, refusal, release, report, serve, session,
    stream, support,
};
