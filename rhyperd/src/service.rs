//! rhyperd as the Windows service "rhyper" (LocalSystem, automatic start): the daemon runs from boot, before
//! anyone logs in, and starts the VMs marked auto_start. Stopping the service (an upgrade) leaves VMs running
//! for the next daemon to adopt; only a host shutdown runs each VM's automatic stop action.

use std::sync::OnceLock;
use windows_sys::Win32::System::Services::*;

static STATUS: OnceLock<usize> = OnceLock::new();

/// True in the service process: secrets are then sealed machine-wide (LocalSystem's user-scope DPAPI is unusable by clients).
pub fn active() -> bool { STATUS.get().is_some() }

/// Reports STOPPED and exits once the control handler has returned (exiting inside it fails the SCM's ControlService call).
fn stop_soon() {
    std::thread::spawn(|| { std::thread::sleep(std::time::Duration::from_millis(200)); set(SERVICE_STOPPED); std::process::exit(0) });
}

fn wide(s: &str) -> Vec<u16> { s.encode_utf16().chain([0]).collect() }

fn set(state: SERVICE_STATUS_CURRENT_STATE) {
    let Some(&h) = STATUS.get() else { return };
    let accept = if state == SERVICE_RUNNING { SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_PRESHUTDOWN } else { 0 };
    let st = SERVICE_STATUS {
        dwServiceType: SERVICE_WIN32_OWN_PROCESS, dwCurrentState: state, dwControlsAccepted: accept,
        dwWin32ExitCode: 0, dwServiceSpecificExitCode: 0, dwCheckPoint: 0, dwWaitHint: if state == SERVICE_STOP_PENDING { 60_000 } else { 0 },
    };
    unsafe { SetServiceStatus(h as _, &st) };
}

unsafe extern "system" fn handler(ctrl: u32, _: u32, _: *mut core::ffi::c_void, _: *mut core::ffi::c_void) -> u32 {
    match ctrl {
        SERVICE_CONTROL_STOP => {
            crate::host::event(false, "rhyperd service stopping; VMs keep running");
            set(SERVICE_STOP_PENDING);
            stop_soon();
            0
        }
        SERVICE_CONTROL_PRESHUTDOWN => {
            set(SERVICE_STOP_PENDING);
            crate::store_from_env().stop_all(); // host shutdown: each VM's automatic stop action
            stop_soon();
            0
        }
        _ => 0,
    }
}

unsafe extern "system" fn service_main(_: u32, _: *mut windows_sys::core::PWSTR) {
    let name = wide("rhyper");
    let h = unsafe { RegisterServiceCtrlHandlerExW(name.as_ptr(), Some(handler), std::ptr::null()) };
    if h.is_null() { return; }
    STATUS.get_or_init(|| h as usize);
    set(SERVICE_RUNNING);
    let listen = std::env::var("RHYPER_LISTEN").ok();
    std::thread::spawn(move || crate::daemon::serve(crate::store_from_env(), listen));
}

/// Hands this process to the service control manager; returns only if it is not started as a service.
pub fn run() -> Result<(), String> {
    let mut name = wide("rhyper");
    let table = [
        SERVICE_TABLE_ENTRYW { lpServiceName: name.as_mut_ptr(), lpServiceProc: Some(service_main) },
        SERVICE_TABLE_ENTRYW { lpServiceName: std::ptr::null_mut(), lpServiceProc: None },
    ];
    if unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) } == 0 {
        return Err(format!("not started by the service control manager: {}", std::io::Error::last_os_error()));
    }
    Ok(())
}
