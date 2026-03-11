//! Provides abstractions for system interactions, allowing for easier testing and mocking.
use anyhow::{Context, Result};
use cnproc::{PidEvent, PidMonitor};
use log::debug;
use procfs::process::{all_processes, Process};
use procfs::WithCurrentSystemInfo;

/// Contains essential information about a process for the purpose of this tool.
#[derive(Debug, Clone)]
pub struct ProcInfo {
    /// The user ID of the process.
    pub uid: u32,
    /// The time the process started.
    pub starttime: chrono::DateTime<chrono::Local>,
    /// The command associated with the process.
    pub comm: String,
}

/// A predicate used to identify `kworker` processes that should be monitored.
///
/// This trait allows filtering processes in two stages to optimize performance. First, by
/// checking the process command name (`comm`), and then by checking other info like `uid`.
pub trait IsKworkerFn {
    /// Returns true if the given process command matches the target.
    fn matches_comm(&self, comm: &str) -> bool;
    /// Returns true if the given user ID matches the target.
    fn matches_info(&self, uid: u32) -> bool;
}

impl<T: IsKworkerFn> IsKworkerFn for &T {
    fn matches_comm(&self, comm: &str) -> bool {
        (*self).matches_comm(comm)
    }

    fn matches_info(&self, uid: u32) -> bool {
        (*self).matches_info(uid)
    }
}

/// Defines the contract for system-level operations required by the workaround.
///
/// This trait allows for a mock implementation to be used during testing, isolating the core
/// logic from actual system calls.
pub trait System {
    /// Finds the oldest running process that matches the given predicate.
    fn find_oldest_kworker<F: IsKworkerFn>(&self, is_kworker: F) -> Result<Option<ProcInfo>>;
    /// Returns the current system time.
    fn now(&self) -> chrono::DateTime<chrono::Local>;
    /// Blocks until a new `kworker` process appears or a timeout occurs.
    ///
    /// This method uses the `cnproc` kernel connector to avoid busy-polling, which is more
    /// efficient. The `timeout` ensures that even on a busy system where kernel events might be
    /// missed, a full process scan is periodically performed.
    fn wait_for_kworker<F: IsKworkerFn>(
        &self,
        is_kworker: F,
        timeout: std::time::Duration,
    ) -> Result<()>;
    /// Triggers a system-wide `sync` to flush filesystem buffers.
    fn sync(&self);
}

/// The production implementation of the `System` trait, interacting with the live system.
pub struct LiveSystem;

impl System for LiveSystem {
    fn find_oldest_kworker<F: IsKworkerFn>(&self, is_kworker: F) -> Result<Option<ProcInfo>> {
        let processes = all_processes().context("failed to list all processes")?;
        let oldest_kworker = processes
            .filter_map(Result::ok)
            .filter_map(|p| {
                let stat = p.stat().ok()?;

                // Fast path: filter by comm first
                if !is_kworker.matches_comm(&stat.comm) {
                    return None;
                }

                // Slower path: check uid and compute starttime
                let uid = p.uid().ok()?;
                if !is_kworker.matches_info(uid) {
                    return None;
                }

                let starttime = stat.starttime().get().ok()?;
                Some(ProcInfo {
                    uid,
                    comm: stat.comm,
                    starttime,
                })
            })
            .min_by_key(|p| p.starttime);
        Ok(oldest_kworker)
    }

    fn now(&self) -> chrono::DateTime<chrono::Local> {
        chrono::Local::now()
    }

    fn wait_for_kworker<F: IsKworkerFn>(
        &self,
        is_kworker: F,
        timeout: std::time::Duration,
    ) -> Result<()> {
        let mut monitor =
            PidMonitor::new().context("failed to create process event monitor (cnproc)")?;
        let start = std::time::Instant::now();
        loop {
            // On a busy system, the kernel may drop netlink events. To safeguard against this,
            // we'll periodically re-scan the full process list.
            if start.elapsed() >= timeout {
                debug!("wait_for_kworker timed out after {timeout:?}, forcing a full process scan");
                return Ok(());
            }

            let event = monitor
                .recv()
                .context("failed to receive process event from kernel")?;

            let pid = match event {
                PidEvent::Exec { process_pid, .. } => process_pid,
                PidEvent::Fork { child_pid, .. } => child_pid,
                _ => continue,
            };

            if let Ok(proc) = Process::new(pid) {
                if let Ok(stat) = proc.stat() {
                    if is_kworker.matches_comm(&stat.comm) {
                        if let Ok(uid) = proc.uid() {
                            if is_kworker.matches_info(uid) {
                                debug!(
                                    "Detected matching kworker (pid {}, comm: '{}'), returning",
                                    pid, stat.comm
                                );
                                return Ok(());
                            }
                        }
                    }
                }
            }
        }
    }

    fn sync(&self) {
        rustix::fs::sync();
    }
}
