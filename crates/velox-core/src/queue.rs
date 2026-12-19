use crate::config::EngineConfig;
use crate::control::PauseCancelControl;
use crate::engine::{JobRecord, execute_job, retry_failed_files, verify_completed_job};
use crate::io_backend::detect_capabilities;
use crate::types::{
    ConflictDecision, EngineCapabilities, FileId, JobId, JobSnapshot, JobSpec, JobStatus,
};
use parking_lot::{Condvar, Mutex, RwLock};
use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

struct ManagedJob {
    id: JobId,
    record: Arc<RwLock<JobRecord>>,
    control: Arc<PauseCancelControl>,
}

enum CoordinatorTask {
    Start(JobId),
    Retry { job_id: JobId, file_id: Option<FileId> },
    Verify(JobId),
}

struct QueueInner {
    config: EngineConfig,
    jobs: Vec<ManagedJob>,
    pending_order: VecDeque<CoordinatorTask>,
    running_count: usize,
    shutdown: bool,
}

pub struct QueueManager {
    inner: Arc<(Mutex<QueueInner>, Condvar)>,
    next_id: AtomicU64,
    capabilities: EngineCapabilities,
    alive: Arc<AtomicBool>,
    coordinator: Option<JoinHandle<()>>,
}

impl QueueManager {
    pub fn new(config: EngineConfig) -> Self {
        let cfg = config.normalized();
        let inner = Arc::new((
            Mutex::new(QueueInner {
                config: cfg,
                jobs: Vec::new(),
                pending_order: VecDeque::new(),
                running_count: 0,
                shutdown: false,
            }),
            Condvar::new(),
        ));
        let alive = Arc::new(AtomicBool::new(true));
        let inner_bg = inner.clone();

        let coordinator = thread::Builder::new()
            .name("velox-queue-coordinator".into())
            .spawn(move || coordinator_loop(inner_bg))
            .ok();

        Self {
            inner,
            next_id: AtomicU64::new(1),
            capabilities: detect_capabilities(),
            alive,
            coordinator,
        }
    }

    pub fn capabilities(&self) -> EngineCapabilities {
        self.capabilities.clone()
    }

    pub fn config(&self) -> EngineConfig {
        self.inner.0.lock().config.clone()
    }

    pub fn update_config(&self, config: EngineConfig) {
        let (lock, cvar) = &*self.inner;
        let mut inner = lock.lock();
        inner.config = config.normalized();
        cvar.notify_all();
    }

    pub fn enqueue(&self, spec: JobSpec) -> JobId {
        let id = JobId(self.next_id.fetch_add(1, Ordering::Relaxed));
        let record = Arc::new(RwLock::new(JobRecord::new(id, spec)));
        let record_for_cb = record.clone();
        let control = PauseCancelControl::with_conflict_callback(move |prompt| {
            record_for_cb.write().active_conflict = prompt;
        });

        let (lock, cvar) = &*self.inner;
        let mut inner = lock.lock();
        inner.jobs.push(ManagedJob {
            id,
            record,
            control,
        });
        inner.pending_order.push_back(CoordinatorTask::Start(id));
        cvar.notify_all();
        id
    }

    pub fn pause_job(&self, id: JobId) {
        let inner = self.inner.0.lock();
        if let Some(job) = inner.jobs.iter().find(|j| j.id == id) {
            job.control.pause();
            let mut r = job.record.write();
            if matches!(r.status, JobStatus::Running | JobStatus::Verifying | JobStatus::Scanning) {
                r.pause_clock();
                r.status = JobStatus::Paused;
            }
        }
    }

    pub fn resume_job(&self, id: JobId) {
        let inner = self.inner.0.lock();
        if let Some(job) = inner.jobs.iter().find(|j| j.id == id) {
            job.control.resume();
            let mut r = job.record.write();
            if r.status == JobStatus::Paused {
                r.start_clock();
                r.status = if r.bytes_verified > 0 && r.bytes_copied >= r.total_bytes {
                    JobStatus::Verifying
                } else {
                    JobStatus::Running
                };
            }
        }
    }

    pub fn pause_all(&self) {
        let inner = self.inner.0.lock();
        for job in &inner.jobs {
            if job.record.read().status.is_active() {
                job.control.pause();
                let mut r = job.record.write();
                if matches!(r.status, JobStatus::Running | JobStatus::Verifying | JobStatus::Scanning) {
                    r.pause_clock();
                    r.status = JobStatus::Paused;
                }
            }
        }
    }

    pub fn resume_all(&self) {
        let inner = self.inner.0.lock();
        for job in &inner.jobs {
            if job.record.read().status == JobStatus::Paused {
                job.control.resume();
                let mut r = job.record.write();
                r.start_clock();
                r.status = if r.bytes_verified > 0 && r.bytes_copied >= r.total_bytes {
                    JobStatus::Verifying
                } else {
                    JobStatus::Running
                };
            }
        }
    }

    pub fn cancel_job(&self, id: JobId) {
        let (lock, cvar) = &*self.inner;
        let mut inner = lock.lock();
        inner.pending_order.retain(|t| match t {
            CoordinatorTask::Start(tid) | CoordinatorTask::Verify(tid) => *tid != id,
            CoordinatorTask::Retry { job_id, .. } => *job_id != id,
        });
        if let Some(job) = inner.jobs.iter().find(|j| j.id == id) {
            job.control.cancel();
            let mut r = job.record.write();
            if matches!(r.status, JobStatus::Queued | JobStatus::Paused) {
                r.pause_clock();
                r.status = JobStatus::Cancelled;
            }
        }
        cvar.notify_all();
    }

    pub fn remove_job(&self, id: JobId) {
        self.cancel_job(id);
        let mut inner = self.inner.0.lock();
        inner.jobs.retain(|j| {
            if j.id == id {
                j.record.read().status.is_finished()
                    || j.record.read().status == JobStatus::Queued
            } else {
                true
            }
        });
    }

    pub fn clear_finished(&self) {
        let mut inner = self.inner.0.lock();
        inner.jobs.retain(|j| !j.record.read().status.is_finished());
    }

    pub fn move_job_up(&self, id: JobId) {
        let mut inner = self.inner.0.lock();
        if let Some(pos) = inner.jobs.iter().position(|j| j.id == id)
            && pos > 0
            && inner.jobs[pos].record.read().status == JobStatus::Queued
            && inner.jobs[pos - 1].record.read().status == JobStatus::Queued
        {
            inner.jobs.swap(pos, pos - 1);
            reorder_pending(&mut inner.pending_order, id, true);
        }
    }

    pub fn move_job_down(&self, id: JobId) {
        let mut inner = self.inner.0.lock();
        if let Some(pos) = inner.jobs.iter().position(|j| j.id == id)
            && pos + 1 < inner.jobs.len()
            && inner.jobs[pos].record.read().status == JobStatus::Queued
            && inner.jobs[pos + 1].record.read().status == JobStatus::Queued
        {
            inner.jobs.swap(pos, pos + 1);
            reorder_pending(&mut inner.pending_order, id, false);
        }
    }

    pub fn skip_current_file(&self, id: JobId) {
        let inner = self.inner.0.lock();
        if let Some(job) = inner.jobs.iter().find(|j| j.id == id) {
            job.control.skip_current_file();
        }
    }

    pub fn skip_file(&self, id: JobId, file_id: FileId) {
        let inner = self.inner.0.lock();
        if let Some(job) = inner.jobs.iter().find(|j| j.id == id) {
            job.control.skip_file(file_id);
        }
    }

    pub fn retry_all_failed(&self, id: JobId) {
        let (lock, cvar) = &*self.inner;
        let mut inner = lock.lock();
        if inner.jobs.iter().any(|j| j.id == id) {
            inner.pending_order.push_back(CoordinatorTask::Retry {
                job_id: id,
                file_id: None,
            });
            cvar.notify_all();
        }
    }

    pub fn retry_file(&self, id: JobId, file_id: FileId) {
        let (lock, cvar) = &*self.inner;
        let mut inner = lock.lock();
        if inner.jobs.iter().any(|j| j.id == id) {
            inner.pending_order.push_back(CoordinatorTask::Retry {
                job_id: id,
                file_id: Some(file_id),
            });
            cvar.notify_all();
        }
    }

    pub fn verify_job_now(&self, id: JobId) {
        let (lock, cvar) = &*self.inner;
        let mut inner = lock.lock();
        if inner.jobs.iter().any(|j| j.id == id) {
            inner.pending_order.push_back(CoordinatorTask::Verify(id));
            cvar.notify_all();
        }
    }

    pub fn resolve_conflict(&self, id: JobId, decision: ConflictDecision) {
        let inner = self.inner.0.lock();
        if let Some(job) = inner.jobs.iter().find(|j| j.id == id) {
            job.control.resolve_conflict(decision);
        }
    }

    pub fn snapshots(&self) -> Vec<JobSnapshot> {
        let now = Instant::now();
        let inner = self.inner.0.lock();
        inner
            .jobs
            .iter()
            .map(|j| {
                let mut r = j.record.write();
                r.sample_speed(now);
                r.snapshot()
            })
            .collect()
    }

    pub fn snapshot(&self, id: JobId) -> Option<JobSnapshot> {
        let now = Instant::now();
        let inner = self.inner.0.lock();
        inner.jobs.iter().find(|j| j.id == id).map(|j| {
            let mut r = j.record.write();
            r.sample_speed(now);
            r.snapshot()
        })
    }

    pub fn has_active_or_queued(&self) -> bool {
        let inner = self.inner.0.lock();
        inner.running_count > 0
            || !inner.pending_order.is_empty()
            || inner
                .jobs
                .iter()
                .any(|j| !j.record.read().status.is_finished())
    }

    pub fn all_finished(&self) -> bool {
        let inner = self.inner.0.lock();
        !inner.jobs.is_empty()
            && inner.running_count == 0
            && inner.pending_order.is_empty()
            && inner
                .jobs
                .iter()
                .all(|j| j.record.read().status.is_finished())
    }

    /// Blocks until the queue becomes idle or `timeout` elapses. Returns `true` if idle.
    pub fn wait_until_idle(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if !self.has_active_or_queued() {
                return true;
            }
            thread::sleep(Duration::from_millis(20));
        }
        !self.has_active_or_queued()
    }
}

impl Drop for QueueManager {
    fn drop(&mut self) {
        self.alive.store(false, Ordering::Release);
        {
            let (lock, cvar) = &*self.inner;
            let mut inner = lock.lock();
            inner.shutdown = true;
            for job in &inner.jobs {
                job.control.cancel();
            }
            cvar.notify_all();
        }
        if let Some(handle) = self.coordinator.take() {
            let _ = handle.join();
        }
    }
}

fn reorder_pending(pending: &mut VecDeque<CoordinatorTask>, id: JobId, move_up: bool) {
    let pos = pending.iter().position(|t| {
        matches!(t, CoordinatorTask::Start(tid) if *tid == id)
    });
    let Some(pos) = pos else {
        return;
    };
    if move_up && pos > 0 {
        pending.swap(pos, pos - 1);
    } else if !move_up && pos + 1 < pending.len() {
        pending.swap(pos, pos + 1);
    }
}

fn coordinator_loop(shared: Arc<(Mutex<QueueInner>, Condvar)>) {
    loop {
        let dispatch = {
            let (lock, cvar) = &*shared;
            let mut inner = lock.lock();
            while !inner.shutdown
                && (inner.pending_order.is_empty()
                    || inner.running_count >= inner.config.max_concurrent_jobs.max(1))
            {
                cvar.wait(&mut inner);
            }
            if inner.shutdown {
                return;
            }
            let Some(task) = inner.pending_order.pop_front() else {
                continue;
            };
            let target_id = match &task {
                CoordinatorTask::Start(id)
                | CoordinatorTask::Verify(id)
                | CoordinatorTask::Retry { job_id: id, .. } => *id,
            };
            let Some(job) = inner.jobs.iter().find(|j| j.id == target_id) else {
                continue;
            };
            let record = job.record.clone();
            let control = job.control.clone();
            let cfg = inner.config.clone();
            inner.running_count += 1;
            (task, record, control, cfg)
        };

        let (task, record, control, cfg) = dispatch;
        let shared_done = shared.clone();

        thread::Builder::new()
            .name("velox-job-worker".into())
            .spawn(move || {
                match task {
                    CoordinatorTask::Start(_) => execute_job(record, cfg, control),
                    CoordinatorTask::Retry { file_id, .. } => {
                        retry_failed_files(record, file_id, cfg, control)
                    }
                    CoordinatorTask::Verify(_) => verify_completed_job(record, cfg, control),
                }
                let (lock, cvar) = &*shared_done;
                let mut inner = lock.lock();
                inner.running_count = inner.running_count.saturating_sub(1);
                cvar.notify_all();
            })
            .ok();
    }
}
