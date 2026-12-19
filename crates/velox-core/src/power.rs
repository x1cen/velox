use crate::error::VeloxError;
use serde::{Deserialize, Serialize};
use std::fmt;
#[cfg(not(target_os = "windows"))]
use std::process::Command;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum PowerAction {
    #[default]
    None,
    Shutdown,
    Sleep,
    Hibernate,
    QuitApp,
}

impl PowerAction {
    pub const ALL: [Self; 5] = [
        Self::None,
        Self::Shutdown,
        Self::Sleep,
        Self::Hibernate,
        Self::QuitApp,
    ];

    pub const AUTO_OPTIONS: [Self; 4] = [
        Self::Shutdown,
        Self::Sleep,
        Self::Hibernate,
        Self::QuitApp,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::None => "Do nothing",
            Self::Shutdown => "Shut down PC",
            Self::Sleep => "Sleep PC",
            Self::Hibernate => "Hibernate PC",
            Self::QuitApp => "Close Velox",
        }
    }

    pub fn verb_present(self) -> &'static str {
        match self {
            Self::None => "Idle",
            Self::Shutdown => "Shutting down PC",
            Self::Sleep => "Putting PC to sleep",
            Self::Hibernate => "Hibernating PC",
            Self::QuitApp => "Closing Velox",
        }
    }
}

impl fmt::Display for PowerAction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

pub trait PowerExecutor: Send + Sync {
    fn execute(&self, action: PowerAction) -> Result<(), VeloxError>;
}

pub struct SystemPowerExecutor;

impl PowerExecutor for SystemPowerExecutor {
    fn execute(&self, action: PowerAction) -> Result<(), VeloxError> {
        match action {
            PowerAction::None | PowerAction::QuitApp => Ok(()),
            PowerAction::Shutdown => platform_shutdown(),
            PowerAction::Sleep => platform_sleep(),
            PowerAction::Hibernate => platform_hibernate(),
        }
    }
}

#[cfg(target_os = "linux")]
fn run_first_ok(cmds: &[(&str, &[&str])]) -> Result<(), VeloxError> {
    let mut last_err = String::new();
    for (prog, args) in cmds {
        match Command::new(prog).args(*args).status() {
            Ok(status) if status.success() => return Ok(()),
            Ok(status) => last_err = format!("{prog} exited with {status}"),
            Err(e) => last_err = format!("{prog} failed: {e}"),
        }
    }
    Err(VeloxError::Power(last_err))
}

#[cfg(target_os = "linux")]
fn platform_shutdown() -> Result<(), VeloxError> {
    run_first_ok(&[
        ("systemctl", &["poweroff"]),
        ("loginctl", &["poweroff"]),
    ])
}

#[cfg(target_os = "linux")]
fn platform_sleep() -> Result<(), VeloxError> {
    run_first_ok(&[
        ("systemctl", &["suspend"]),
        ("loginctl", &["suspend"]),
    ])
}

#[cfg(target_os = "linux")]
fn platform_hibernate() -> Result<(), VeloxError> {
    run_first_ok(&[
        ("systemctl", &["hibernate"]),
        ("loginctl", &["hibernate"]),
    ])
}

#[cfg(target_os = "windows")]
fn enable_shutdown_privilege() -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, LUID};
    use windows_sys::Win32::Security::{
        AdjustTokenPrivileges, LookupPrivilegeValueW, SE_PRIVILEGE_ENABLED, TOKEN_ADJUST_PRIVILEGES,
        TOKEN_PRIVILEGES, TOKEN_QUERY,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    let mut token: HANDLE = std::ptr::null_mut();
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, &mut token) } == 0 {
        return false;
    }

    let priv_name: Vec<u16> = "SeShutdownPrivilege"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let mut luid = LUID { LowPart: 0, HighPart: 0 };
    let ok = unsafe { LookupPrivilegeValueW(std::ptr::null(), priv_name.as_ptr(), &mut luid) } != 0;
    if ok {
        let mut tp = TOKEN_PRIVILEGES {
            PrivilegeCount: 1,
            Privileges: [windows_sys::Win32::Security::LUID_AND_ATTRIBUTES {
                Luid: luid,
                Attributes: SE_PRIVILEGE_ENABLED,
            }],
        };
        unsafe {
            AdjustTokenPrivileges(token, 0, &mut tp, 0, std::ptr::null_mut(), std::ptr::null_mut());
        }
    }
    unsafe {
        CloseHandle(token);
    }
    ok
}

#[cfg(target_os = "windows")]
fn platform_shutdown() -> Result<(), VeloxError> {
    use std::process::Command;
    use windows_sys::Win32::System::Shutdown::{
        InitiateSystemShutdownExW, SHTDN_REASON_FLAG_PLANNED, SHTDN_REASON_MAJOR_APPLICATION,
    };

    enable_shutdown_privilege();
    let msg: Vec<u16> = "Velox completed all file transfers."
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let ok = unsafe {
        InitiateSystemShutdownExW(
            std::ptr::null(),
            msg.as_ptr(),
            0,
            0,
            0,
            SHTDN_REASON_MAJOR_APPLICATION | SHTDN_REASON_FLAG_PLANNED,
        )
    };
    if ok != 0 {
        return Ok(());
    }
    let status = Command::new("shutdown")
        .args(["/s", "/t", "0"])
        .status()
        .map_err(|e| VeloxError::Power(e.to_string()))?;
    if status.success() {
        Ok(())
    } else {
        Err(VeloxError::Power(format!("shutdown exited with {status}")))
    }
}

#[cfg(target_os = "windows")]
fn platform_sleep() -> Result<(), VeloxError> {
    use windows_sys::Win32::System::Power::SetSuspendState;
    enable_shutdown_privilege();
    let ok = unsafe { SetSuspendState(false, false, false) };
    if ok {
        Ok(())
    } else {
        Err(VeloxError::Power("SetSuspendState(sleep) failed".into()))
    }
}

#[cfg(target_os = "windows")]
fn platform_hibernate() -> Result<(), VeloxError> {
    use windows_sys::Win32::System::Power::SetSuspendState;
    enable_shutdown_privilege();
    let ok = unsafe { SetSuspendState(true, false, false) };
    if ok {
        Ok(())
    } else {
        Err(VeloxError::Power("SetSuspendState(hibernate) failed".into()))
    }
}

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
fn platform_shutdown() -> Result<(), VeloxError> {
    Err(VeloxError::Power("Shutdown not implemented on this OS".into()))
}

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
fn platform_sleep() -> Result<(), VeloxError> {
    Err(VeloxError::Power("Sleep not implemented on this OS".into()))
}

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
fn platform_hibernate() -> Result<(), VeloxError> {
    Err(VeloxError::Power("Hibernate not implemented on this OS".into()))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PowerState {
    Idle,
    Armed(PowerAction),
    Countdown {
        action: PowerAction,
        remaining_secs: u64,
    },
    Executed(PowerAction),
    Cancelled,
}

pub struct AutoPowerController {
    state: PowerState,
    countdown_secs: u64,
    executor: Box<dyn PowerExecutor>,
}

impl AutoPowerController {
    pub fn new(countdown_secs: u64, executor: Box<dyn PowerExecutor>) -> Self {
        Self {
            state: PowerState::Idle,
            countdown_secs: countdown_secs.max(1),
            executor,
        }
    }

    pub fn system(countdown_secs: u64) -> Self {
        Self::new(countdown_secs, Box::new(SystemPowerExecutor))
    }

    pub fn state(&self) -> &PowerState {
        &self.state
    }

    pub fn set_countdown_secs(&mut self, secs: u64) {
        self.countdown_secs = secs.max(1);
    }

    pub fn arm(&mut self, action: PowerAction) {
        if action == PowerAction::None {
            self.state = PowerState::Idle;
        } else {
            self.state = PowerState::Armed(action);
        }
    }

    pub fn disarm(&mut self) {
        self.state = PowerState::Idle;
    }

    /// Call whenever all queued and active jobs finish.
    pub fn on_queue_idle(&mut self) {
        if let PowerState::Armed(action) = self.state
            && action != PowerAction::None
        {
            self.state = PowerState::Countdown {
                action,
                remaining_secs: self.countdown_secs,
            };
        }
    }

    /// Call if a new job starts while counting down — automatically re-arms!
    pub fn on_queue_busy(&mut self) {
        if let PowerState::Countdown { action, .. } = self.state {
            self.state = PowerState::Armed(action);
        }
    }

    /// Advances an active countdown by 1 second. Returns `Some(Ok(action))` if executed now.
    pub fn tick_one_second(&mut self) -> Option<Result<PowerAction, VeloxError>> {
        let (action, remaining) = match self.state {
            PowerState::Countdown {
                action,
                remaining_secs,
            } => (action, remaining_secs),
            _ => return None,
        };

        if remaining <= 1 {
            return Some(self.execute_now());
        }

        self.state = PowerState::Countdown {
            action,
            remaining_secs: remaining - 1,
        };
        None
    }

    pub fn cancel(&mut self) {
        self.state = PowerState::Cancelled;
    }

    pub fn execute_now(&mut self) -> Result<PowerAction, VeloxError> {
        let action = match self.state {
            PowerState::Armed(a) | PowerState::Countdown { action: a, .. } => a,
            _ => return Ok(PowerAction::None),
        };
        self.executor.execute(action)?;
        self.state = PowerState::Executed(action);
        Ok(action)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    struct MockExecutor {
        actions: Arc<Mutex<Vec<PowerAction>>>,
    }

    impl PowerExecutor for MockExecutor {
        fn execute(&self, action: PowerAction) -> Result<(), VeloxError> {
            self.actions.lock().unwrap().push(action);
            Ok(())
        }
    }

    #[test]
    fn countdown_triggers_execution_at_zero() {
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let mut ctrl = AutoPowerController::new(
            3,
            Box::new(MockExecutor {
                actions: recorded.clone(),
            }),
        );

        ctrl.arm(PowerAction::Sleep);
        assert_eq!(ctrl.state(), &PowerState::Armed(PowerAction::Sleep));

        ctrl.on_queue_idle();
        assert_eq!(
            ctrl.state(),
            &PowerState::Countdown {
                action: PowerAction::Sleep,
                remaining_secs: 3
            }
        );

        assert!(ctrl.tick_one_second().is_none());
        assert!(ctrl.tick_one_second().is_none());
        let res = ctrl.tick_one_second().unwrap();
        assert_eq!(res.unwrap(), PowerAction::Sleep);
        assert_eq!(ctrl.state(), &PowerState::Executed(PowerAction::Sleep));
        assert_eq!(*recorded.lock().unwrap(), vec![PowerAction::Sleep]);
    }

    #[test]
    fn cancel_aborts_countdown_without_executing() {
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let mut ctrl = AutoPowerController::new(
            2,
            Box::new(MockExecutor {
                actions: recorded.clone(),
            }),
        );
        ctrl.arm(PowerAction::Shutdown);
        ctrl.on_queue_idle();
        ctrl.cancel();
        assert_eq!(ctrl.state(), &PowerState::Cancelled);
        assert!(ctrl.tick_one_second().is_none());
        assert!(recorded.lock().unwrap().is_empty());
    }

    #[test]
    fn busy_queue_rearms_active_countdown() {
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let mut ctrl = AutoPowerController::new(
            5,
            Box::new(MockExecutor {
                actions: recorded,
            }),
        );
        ctrl.arm(PowerAction::Shutdown);
        ctrl.on_queue_idle();
        ctrl.tick_one_second();
        ctrl.on_queue_busy();
        assert_eq!(ctrl.state(), &PowerState::Armed(PowerAction::Shutdown));
    }
}
