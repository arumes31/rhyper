//! rhyperd as the Windows service "rhyper" (LocalSystem, automatic start): the daemon runs from boot, before
//! anyone logs in, and starts the VMs marked auto_start. Stopping the service (an upgrade) leaves VMs running
//! for the next daemon to adopt; only a host shutdown runs each VM's automatic stop action.

use std::sync::OnceLock;
use windows_sys::Win32::System::Services::*;

static STATUS: OnceLock<usize> = OnceLock::new();

/// True in the service process: the client token is then sealed machine-wide (clients cannot unseal LocalSystem's
/// user-scope DPAPI); the daemon's own secrets stay user-scope (LocalSystem).
pub fn active() -> bool { STATUS.get().is_some() }

/// Reports STOPPED and exits once the control handler has returned (exiting inside it fails the SCM's ControlService call).
/// `work` (stopping VMs at host shutdown) runs on this thread too: the handler must return at once.
fn stop_soon(work: fn()) {
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(200));
        let _ = std::panic::catch_unwind(work);
        set(SERVICE_STOPPED);
        std::process::exit(0)
    });
}

fn wide(s: &str) -> Vec<u16> { s.encode_utf16().chain([0]).collect() }

fn set(state: SERVICE_STATUS_CURRENT_STATE) {
    let Some(&h) = STATUS.get() else { return };
    let accept = if state == SERVICE_RUNNING { SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_PRESHUTDOWN } else { 0 };
    let st = SERVICE_STATUS {
        dwServiceType: SERVICE_WIN32_OWN_PROCESS, dwCurrentState: state, dwControlsAccepted: accept,
        dwWin32ExitCode: 0, dwServiceSpecificExitCode: 0, dwCheckPoint: 0, dwWaitHint: if state == SERVICE_STOP_PENDING { 60_000 } else { 0 },
    };
    // SAFETY: h is the handle RegisterServiceCtrlHandlerExW returned, valid for the process; st lives across the call
    unsafe { SetServiceStatus(h as _, &st) };
}

/// The SCM's control callback. A panic must not unwind into the SCM (undefined behaviour), so it is caught.
unsafe extern "system" fn handler(ctrl: u32, _: u32, _: *mut core::ffi::c_void, _: *mut core::ffi::c_void) -> u32 {
    let _ = std::panic::catch_unwind(|| match ctrl {
        SERVICE_CONTROL_STOP => {
            crate::host::event(false, "rhyperd service stopping; VMs keep running");
            set(SERVICE_STOP_PENDING);
            stop_soon(|| {});
        }
        SERVICE_CONTROL_PRESHUTDOWN => {
            set(SERVICE_STOP_PENDING);
            stop_soon(|| crate::store_from_env().stop_all()); // host shutdown: each VM's automatic stop action
        }
        _ => {}
    });
    0
}

unsafe extern "system" fn service_main(_: u32, _: *mut windows_sys::core::PWSTR) {
    let _ = std::panic::catch_unwind(|| {
        let name = wide("rhyper");
        // SAFETY: name is a NUL-terminated UTF-16 string that outlives the call; handler matches LPHANDLER_FUNCTION_EX
        let h = unsafe { RegisterServiceCtrlHandlerExW(name.as_ptr(), Some(handler), std::ptr::null()) };
        if h.is_null() { return; }
        STATUS.get_or_init(|| h as usize);
        set(SERVICE_RUNNING);
        let listen = std::env::var("RHYPER_LISTEN").ok();
        std::thread::spawn(move || {
            // serve() never returns (it exits on its own errors); a panic is reported to the SCM as a stop
            let _ = std::panic::catch_unwind(|| crate::daemon::serve(crate::store_from_env(), listen));
            crate::host::event(true, "rhyperd service: the daemon panicked; stopping (VMs keep running)");
            set(SERVICE_STOPPED);
            std::process::exit(1);
        });
    });
}

/// Hands this process to the service control manager; returns only if it is not started as a service.
pub fn run() -> Result<(), String> {
    let mut name = wide("rhyper");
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
