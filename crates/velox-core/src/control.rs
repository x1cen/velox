use crate::error::VeloxError;
use crate::types::{ConflictDecision, ConflictPrompt, FileId};
use parking_lot::{Condvar, Mutex};
use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

struct ControlState {
    paused: bool,
    cancelled: bool,
    pending_conflict: Option<ConflictPrompt>,
    conflict_response: Option<ConflictDecision>,
    skipped_files: HashSet<FileId>,
    skip_all_flag: bool,
    overwrite_all_flag: bool,
}

pub struct PauseCancelControl {
    paused: AtomicBool,
    cancelled: AtomicBool,
    skip_current: AtomicBool,
    state: Mutex<ControlState>,
    conflict_gate: Mutex<()>,
    condvar: Condvar,
    on_conflict_changed: Option<Box<dyn Fn(Option<ConflictPrompt>) + Send + Sync>>,
}

impl PauseCancelControl {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            paused: AtomicBool::new(false),
            cancelled: AtomicBool::new(false),
            skip_current: AtomicBool::new(false),
            state: Mutex::new(ControlState {
                paused: false,
                cancelled: false,
                pending_conflict: None,
                conflict_response: None,
                skipped_files: HashSet::new(),
                skip_all_flag: false,
                overwrite_all_flag: false,
            }),
            conflict_gate: Mutex::new(()),
            condvar: Condvar::new(),
            on_conflict_changed: None,
        })
    }

    pub fn with_conflict_callback(
        callback: impl Fn(Option<ConflictPrompt>) + Send + Sync + 'static,
    ) -> Arc<Self> {
        Arc::new(Self {
            paused: AtomicBool::new(false),
            cancelled: AtomicBool::new(false),
            skip_current: AtomicBool::new(false),
            state: Mutex::new(ControlState {
                paused: false,
                cancelled: false,
                pending_conflict: None,
                conflict_response: None,
                skipped_files: HashSet::new(),
                skip_all_flag: false,
                overwrite_all_flag: false,
            }),
            conflict_gate: Mutex::new(()),
            condvar: Condvar::new(),
            on_conflict_changed: Some(Box::new(callback)),
        })
    }

    pub fn pause(&self) {
        self.paused.store(true, Ordering::Release);
        let mut st = self.state.lock();
        st.paused = true;
    }

    pub fn resume(&self) {
        self.paused.store(false, Ordering::Release);
        let mut st = self.state.lock();
        st.paused = false;
        self.condvar.notify_all();
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        self.paused.store(false, Ordering::Release);
        let cb_notify = {
            let mut st = self.state.lock();
            st.cancelled = true;
            st.paused = false;
            let had_conflict = st.pending_conflict.take().is_some();
            if had_conflict {
                st.conflict_response = Some(ConflictDecision::CancelJob);
            }
            self.condvar.notify_all();
            had_conflict
        };
        if cb_notify && let Some(cb) = &self.on_conflict_changed {
            cb(None);
        }
    }

    pub fn reset_for_retry(&self) {
        self.cancelled.store(false, Ordering::Release);
        self.paused.store(false, Ordering::Release);
        self.skip_current.store(false, Ordering::Release);
        let mut st = self.state.lock();
        st.cancelled = false;
        st.paused = false;
        st.skipped_files.clear();
        st.pending_conflict = None;
        st.conflict_response = None;
    }

    pub fn is_paused(&self) -> bool {
        self.paused.load(Ordering::Acquire)
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    pub fn skip_current_file(&self) {
        self.skip_current.store(true, Ordering::Release);
    }

    pub fn take_skip_current(&self) -> bool {
        self.skip_current.swap(false, Ordering::AcqRel)
    }

    pub fn skip_file(&self, id: FileId) {
        self.state.lock().skipped_files.insert(id);
    }

    pub fn is_file_skipped(&self, id: FileId) -> bool {
        self.state.lock().skipped_files.contains(&id)
    }

    pub fn wait_if_paused_or_cancelled(&self) -> Result<(), VeloxError> {
        if self.cancelled.load(Ordering::Acquire) {
            return Err(VeloxError::Cancelled);
        }
        if !self.paused.load(Ordering::Acquire) {
            return Ok(());
        }
        let mut st = self.state.lock();
        while st.paused && !st.cancelled {
            self.condvar.wait(&mut st);
        }
        if st.cancelled {
            Err(VeloxError::Cancelled)
        } else {
            Ok(())
        }
    }

    pub fn check_file(&self, id: FileId) -> Result<(), VeloxError> {
        self.wait_if_paused_or_cancelled()?;
        if self.is_file_skipped(id) {
            return Err(VeloxError::Skipped("Skipped by user".into()));
        }
        Ok(())
    }

    pub fn resolve_conflict(&self, decision: ConflictDecision) {
        {
            let mut st = self.state.lock();
            match decision {
                ConflictDecision::OverwriteAll => st.overwrite_all_flag = true,
                ConflictDecision::SkipAll => st.skip_all_flag = true,
                ConflictDecision::CancelJob => {
                    st.cancelled = true;
                    st.paused = false;
                    self.cancelled.store(true, Ordering::Release);
                    self.paused.store(false, Ordering::Release);
                }
                _ => {}
            }
            st.pending_conflict = None;
            st.conflict_response = Some(decision);
            self.condvar.notify_all();
        }
        if let Some(cb) = &self.on_conflict_changed {
            cb(None);
        }
    }

    pub fn request_conflict(&self, prompt: ConflictPrompt) -> Result<ConflictDecision, VeloxError> {
        // Serialize concurrent conflict prompts so the user answers one at a time cleanly.
        let _guard = self.conflict_gate.lock();

        {
            let mut st = self.state.lock();
            if st.cancelled {
                return Err(VeloxError::Cancelled);
            }
            if st.overwrite_all_flag {
                return Ok(ConflictDecision::Overwrite);
            }
            if st.skip_all_flag {
                return Ok(ConflictDecision::Skip);
            }
            st.pending_conflict = Some(prompt.clone());
            st.conflict_response = None;
        }

        if let Some(cb) = &self.on_conflict_changed {
            cb(Some(prompt));
        }

        let mut st = self.state.lock();
        while st.conflict_response.is_none() && !st.cancelled {
            self.condvar.wait(&mut st);
        }
        if st.cancelled {
            st.pending_conflict = None;
            return Err(VeloxError::Cancelled);
        }
        Ok(st.conflict_response.take().unwrap_or(ConflictDecision::Skip))
    }

    pub fn sticky_conflict_override(&self) -> Option<ConflictDecision> {
        let st = self.state.lock();
        if st.overwrite_all_flag {
            Some(ConflictDecision::Overwrite)
        } else if st.skip_all_flag {
            Some(ConflictDecision::Skip)
        } else {
            None
        }
    }
}
