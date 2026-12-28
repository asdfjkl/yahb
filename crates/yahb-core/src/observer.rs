//! Observer trait, cooperative cancellation flag, and run statistics.

use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::Arc;
use std::time::Duration;

use crate::types::BackupPhase;

const CANCEL_IDLE: i32 = 0;
const CANCEL_REQUESTED: i32 = 1;

/// Thread-safe cooperative cancellation token wired into both loops and `CopyFileExW`.
#[derive(Clone, Debug)]
pub struct CancelFlag {
    inner: Arc<AtomicI32>,
}

impl CancelFlag {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(AtomicI32::new(CANCEL_IDLE)),
        }
    }

    pub fn cancel(&self) {
        self.inner.store(CANCEL_REQUESTED, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.inner.load(Ordering::Relaxed) != CANCEL_IDLE
    }

    pub(crate) fn as_atomic(&self) -> &AtomicI32 {
        &self.inner
    }
}

impl Default for CancelFlag {
    fn default() -> Self {
        Self::new()
    }
}

/// Summary metrics returned after a backup run completes or aborts.
#[derive(Debug, Clone, Default)]
pub struct BackupStats {
    pub dirs_created: usize,
    pub files_copied: usize,
    pub files_linked: usize,
    pub files_vss: usize,
    pub errors: usize,
    pub aborted: bool,
    pub elapsed: Duration,
}

/// Presentation-layer callback implemented by CLI and GUI frontends.
pub trait BackupObserver: Send + Sync {
    fn on_log(&self, line: &str);
    fn on_phase(&self, phase: BackupPhase);
    fn on_progress(&self, percent: u8, etr_secs: Option<u64>);
}
