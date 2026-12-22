//! rhyperd as the Windows service "rhyper" (LocalSystem, automatic start): the daemon runs from boot, before
//! anyone logs in, and starts the VMs marked auto_start. Stopping the service (an upgrade) leaves VMs running
//! for the next daemon to adopt; only a host shutdown runs each VM's automatic stop action.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;
use windows_sys::Win32::Foundation::ERROR_CALL_NOT_IMPLEMENTED;
use windows_sys::Win32::System::Services::*;

static STATUS: OnceLock<usize> = OnceLock::new();
static STOPPING: AtomicBool = AtomicBool::new(false);
static CURRENT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(SERVICE_START_PENDING);

/// True in the service process: the client token is then sealed machine-wide (clients cannot unseal LocalSystem's
/// user-scope DPAPI); the daemon's own secrets stay user-scope (LocalSystem).
pub fn active() -> bool { STATUS.get().is_some() }

/// Called by daemon::serve once daemon.json is written so Start-Service only succeeds when the daemon is ready.
pub(crate) fn running() { set(SERVICE_RUNNING, 0); }

/// Called before exiting on fatal error or rhyper/shutdown so SCM sees a clean stop instead of a crash.
pub(crate) fn stopped(code: u32) { set(SERVICE_STOPPED, code); }

/// Reports STOPPED and exits once the control handler has returned (exiting inside it fails the SCM's ControlService call).
/// `work` (stopping VMs at host shutdown) runs on this thread too: the handler must return at once.
fn stop_soon(work: fn()) {
    if STOPPING.swap(true, Ordering::SeqCst) { return; }
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(200));
        let done = std::sync::Arc::new(AtomicBool::new(false));
        let beat_done = done.clone();
        // keep bumping dwCheckPoint while VMs shut down so SCM doesn't terminate mid-shutdown
        let beat = std::thread::spawn(move || {
            let mut cp = 1u32;
            while !beat_done.load(Ordering::Relaxed) {
                std::thread::sleep(std::time::Duration::from_secs(5));
                if !beat_done.load(Ordering::Relaxed) {
                    set_checkpoint(SERVICE_STOP_PENDING, 0, cp);
                    cp = cp.wrapping_add(1).max(1);
                }
            }
        });
        let _ = std::panic::catch_unwind(work);
        done.store(true, Ordering::Relaxed);
        let _ = beat.join();
        set(SERVICE_STOPPED, 0);
        std::process::exit(0)
    });
}

fn set(state: SERVICE_STATUS_CURRENT_STATE, code: u32) {
    set_checkpoint(state, code, 0);
}

fn set_checkpoint(state: SERVICE_STATUS_CURRENT_STATE, code: u32, checkpoint: u32) {
    CURRENT.store(state, Ordering::Relaxed);
    let Some(&h) = STATUS.get() else { return };
    let accept = if state == SERVICE_RUNNING { SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_PRESHUTDOWN } else { 0 };
    let st = SERVICE_STATUS {
        dwServiceType: SERVICE_WIN32_OWN_PROCESS, dwCurrentState: state, dwControlsAccepted: accept,
        dwWin32ExitCode: code, dwServiceSpecificExitCode: 0, dwCheckPoint: checkpoint, dwWaitHint: if state == SERVICE_STOP_PENDING || state == SERVICE_START_PENDING { 60_000 } else { 0 },
    };
    // SAFETY: h is the handle RegisterServiceCtrlHandlerExW returned, valid for the process; st lives across the call
    unsafe { SetServiceStatus(h as _, &st) };
}

/// The SCM's control callback. A panic must not unwind into the SCM (undefined behaviour), so it is caught.
unsafe extern "system" fn handler(ctrl: u32, _: u32, _: *mut core::ffi::c_void, _: *mut core::ffi::c_void) -> u32 {
    std::panic::catch_unwind(|| match ctrl {
        SERVICE_CONTROL_STOP => {
            crate::host::event(false, "rhyperd service stopping; VMs keep running");
            set_checkpoint(SERVICE_STOP_PENDING, 0, 1);
            stop_soon(|| {});
            0
        }
        SERVICE_CONTROL_PRESHUTDOWN => {
            set_checkpoint(SERVICE_STOP_PENDING, 0, 1);
            stop_soon(|| crate::store_from_env().stop_all()); // host shutdown: each VM's automatic stop action
            0
        }
        SERVICE_CONTROL_INTERROGATE => {
            set(CURRENT.load(Ordering::Relaxed), 0);
            0
        }
        _ => ERROR_CALL_NOT_IMPLEMENTED,
    }).unwrap_or(0)
}

unsafe extern "system" fn service_main(_: u32, _: *mut windows_sys::core::PWSTR) {
    let _ = std::panic::catch_unwind(|| {
        let name = crate::wide("rhyper");
        // SAFETY: name is a NUL-terminated UTF-16 string that outlives the call; handler matches LPHANDLER_FUNCTION_EX
        let h = unsafe { RegisterServiceCtrlHandlerExW(name.as_ptr(), Some(handler), std::ptr::null()) };
        if h.is_null() { return; }
        STATUS.get_or_init(|| h as usize);
        set_checkpoint(SERVICE_START_PENDING, 0, 1);
        let listen = std::env::var("RHYPER_LISTEN").ok().filter(|s| !s.is_empty());
        std::thread::spawn(move || {
            // serve() never returns (it exits on its own errors after calling stopped()); a panic is reported to the SCM as a stop
            let _ = std::panic::catch_unwind(|| crate::daemon::serve(crate::store_from_env(), listen));
            crate::host::event(true, "rhyperd service: the daemon panicked; stopping (VMs keep running)");
            set(SERVICE_STOPPED, 1);
            std::process::exit(1);
        });
    });
}

/// Hands this process to the service control manager; returns only if it is not started as a service.
pub fn run() -> Result<(), String> {
    let mut name = crate::wide("rhyper");
    let table = [
        SERVICE_TABLE_ENTRYW { lpServiceName: name.as_mut_ptr(), lpServiceProc: Some(service_main) },
        SERVICE_TABLE_ENTRYW { lpServiceName: std::ptr::null_mut(), lpServiceProc: None },
    ];
    // SAFETY: table is NULL-terminated and, with name, lives until the dispatcher returns (when the service stops)
    if unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) } == 0 {
        return Err(format!("not started by the service control manager: {}", std::io::Error::last_os_error()));
    }
    Ok(())
}
