//! Windows guest: COM2 transport, PowerShell/cmd exec, guest info and the "rhyper Guest Agent" service.

use std::io::{Read, Write};
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;

pub const PORT: &str = r"\\.\COM2";
pub const KEY: &str = r"C:\ProgramData\rhyper\agent.pub";
pub const SERVICE_NAME: &str = "rhyper-agent";
pub const DISPLAY_NAME: &str = "rhyper Guest Agent";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const UTF8_IO: &str = "[Console]::SetOut((New-Object IO.StreamWriter([Console]::OpenStandardOutput(), [Text.UTF8Encoding]::new($false)) -Property @{ AutoFlush = $true })); [Console]::SetError((New-Object IO.StreamWriter([Console]::OpenStandardError(), [Text.UTF8Encoding]::new($false)) -Property @{ AutoFlush = $true })); ";
pub static STOP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn system32(rel: &str) -> String {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    format!(r"{root}\System32\{rel}")
}

/// `powershell.exe -NoProfile -NonInteractive -Command <sh>`, or `cmd.exe /C <sh>` when `shell` is "cmd".
pub fn command(msg: &super::Msg) -> std::process::Command {
    let mut c = if msg.shell == "cmd" {
        let mut c = std::process::Command::new(system32("cmd.exe"));
        // cmd parses its own command line (std's quoting would break it); /S with one outer pair keeps inner quotes
        c.args(["/S", "/C"]).raw_arg(format!("\"chcp 65001 >nul 2>nul & {}\"", msg.sh));
        c
    } else {
        let mut c = std::process::Command::new(system32(r"WindowsPowerShell\v1.0\powershell.exe"));
        c.args(["-NoProfile", "-NonInteractive", "-Command", &format!("{UTF8_IO}& {{\n{}\n}}", msg.sh)]);
        c
    };
    c.creation_flags(CREATE_NO_WINDOW);
    c
}

/// PowerShell reading its whole script from stdin (exec_stdin): `-Command -` would run it line by line and break
/// multi-line statements, so read it all and dot-source it as one script block (dot-sourced, `$script:` names the
/// same scope as the script's own top level, as with -Command). The command line holds only this text.
/// Its own output and errors go out as UTF-8 through new writers (no variable the script sees); [Console]::OutputEncoding (the console code page that
/// native programs write and PowerShell decodes them in) stays as it is. Terminating errors go through trap as their
/// message only (ParseException: its error messages); CategoryView omits source lines for non-terminating errors
/// without wrapping native stderr in 2>&1 (which turns benign stderr into terminating errors under Stop).
pub fn stdin_command() -> std::process::Command {
    let mut c = std::process::Command::new(system32(r"WindowsPowerShell\v1.0\powershell.exe"));
    c.args(["-NoProfile", "-NonInteractive", "-Command", &format!("[Console]::InputEncoding = [Text.UTF8Encoding]::new($false); {UTF8_IO}$ErrorView = 'CategoryView'; trap {{ if ($_.Exception -is [Management.Automation.ParseException]) {{ $_.Exception.Errors | ForEach-Object {{ [Console]::Error.WriteLine($_.Message) }} }} else {{ [Console]::Error.WriteLine($_.Exception.Message) }}; exit 1 }}; . ([scriptblock]::Create([Console]::In.ReadToEnd()))")]);
    c.creation_flags(CREATE_NO_WINDOW);
    c
}

/// Guest details as one JSON object: os, kernel, hostname, uptime_s, memory, ips and logged-on users.
pub const INFO_PS: &str = r#"$ErrorActionPreference = 'SilentlyContinue'
$os = Get-CimInstance Win32_OperatingSystem
$users = @(Get-CimInstance Win32_Process -Filter "Name='explorer.exe'" | ForEach-Object { $o = Invoke-CimMethod -InputObject $_ -MethodName GetOwner; if ($o.User) { "$($o.Domain)\$($o.User)" } } | Sort-Object -Unique)
$ips = @(Get-NetIPAddress -AddressFamily IPv4 | Where-Object { $_.IPAddress -ne '127.0.0.1' -and $_.IPAddress -notlike '169.254.*' } | ForEach-Object { $_.IPAddress })
[pscustomobject]@{ os = "$($os.Caption) ($($os.Version))"; kernel = $os.Version; hostname = [Net.Dns]::GetHostName()
  uptime_s = [int]((Get-Date) - $os.LastBootUpTime).TotalSeconds; mem_total_mb = [int]($os.TotalVisibleMemorySize / 1024)
  mem_available_mb = [int]($os.FreePhysicalMemory / 1024); ips = $ips; users = $users } | ConvertTo-Json -Compress"#;

pub fn info() -> std::process::Command {
    command(&super::Msg { n: 0, op: "exec".into(), sh: INFO_PS.into(), shell: String::new(), s: String::new(), t: 0 })
}

/// 115200 8N1, and reads that return as soon as any byte arrives (or after 1 s with none, see `Waiting`).
/// No-ops on handles that are not serial ports.
pub fn make_raw(f: &std::fs::File) {
    use windows_sys::Win32::Devices::Communication::*;
    unsafe {
        let h = f.as_raw_handle() as _;
        let mut dcb: DCB = std::mem::zeroed();
        dcb.DCBlength = std::mem::size_of::<DCB>() as u32;
        if GetCommState(h, &mut dcb) != 0 {
            dcb.BaudRate = 115200;
            dcb.ByteSize = 8;
            dcb.Parity = NOPARITY;
            dcb.StopBits = ONESTOPBIT;
            dcb._bitfield = 1 | (1 << 4) | (1 << 12); // fBinary, DTR on, RTS on; no flow control
            SetCommState(h, &dcb);
        }
        // serial.sys keeps 4 KB of input by default and, without flow control, drops what overflows: a request line
        // over ~4 KB (a long vm_exec script) arrived cut and was refused. Room for the longest line the agent accepts.
        if SetupComm(h, (super::MAX_LINE as u32) * 2, 4096) == 0 { log("SetupComm failed: requests over 4 KB may arrive cut"); }
        let t = COMMTIMEOUTS { ReadIntervalTimeout: u32::MAX, ReadTotalTimeoutMultiplier: u32::MAX, ReadTotalTimeoutConstant: 1000, WriteTotalTimeoutMultiplier: 0, WriteTotalTimeoutConstant: 0 };
        SetCommTimeouts(h, &t);
    }
}

/// A serial read that times out returns 0 bytes, which `lines()` would take for end of file: retry instead.
pub struct Waiting(pub std::fs::File);
impl Read for Waiting {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if buf.is_empty() { return Ok(0); }
        loop {
            if STOP.load(std::sync::atomic::Ordering::Relaxed) { return Ok(0); }
            match self.0.read(buf)? {
                0 => std::thread::sleep(std::time::Duration::from_millis(10)), // no busy loop if the timeouts did not apply
                n => return Ok(n),
            }
        }
    }
}

/// Appends to C:\ProgramData\rhyper\agent.log (writable by SYSTEM and admins only), rotating at 1 MiB, else stderr.
pub fn log(msg: &str) {
    let path = std::path::Path::new(r"C:\ProgramData\rhyper\agent.log");
    if std::fs::metadata(path).is_ok_and(|m| m.len() >= 1 << 20) {
        let _ = std::fs::rename(path, r"C:\ProgramData\rhyper\agent.log.1");
    }
    let line = format!("rhyper-agent: {msg}\n");
    match std::fs::OpenOptions::new().create(true).append(true).open(path) {
        Ok(mut f) => { let _ = f.write_all(line.as_bytes()); }
        Err(_) => eprint!("{line}"),
    }
}

windows_service::define_windows_service!(ffi_service_main, service_main);

/// Entry point of `rhyper-agent.exe service`, as the service control manager starts it.
pub fn service() {
    if let Err(e) = windows_service::service_dispatcher::start(SERVICE_NAME, ffi_service_main) {
        eprintln!("rhyper-agent: {DISPLAY_NAME} must be started by the service control manager ({e}); run it without arguments for console mode");
        std::process::exit(1);
    }
}

fn service_main(_args: Vec<std::ffi::OsString>) {
    use std::sync::atomic::Ordering;
    use windows_service::service::*;
    use windows_service::service_control_handler::{register, ServiceControlHandlerResult};
    STOP.store(false, Ordering::Relaxed);
    let (tx, rx) = std::sync::mpsc::channel();
    let tx_stop = tx.clone();
    let handler = move |c| match c {
        ServiceControl::Stop | ServiceControl::Shutdown => {
            STOP.store(true, Ordering::Relaxed);
            let _ = tx_stop.send(false);
            ServiceControlHandlerResult::NoError
        }
        ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
        _ => ServiceControlHandlerResult::NotImplemented,
    };
    let Ok(h) = register(SERVICE_NAME, handler) else { return };
    let status = |state, code| ServiceStatus {
        service_type: ServiceType::OWN_PROCESS, current_state: state,
        controls_accepted: if state == ServiceState::Running { ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN } else { ServiceControlAccept::empty() },
        exit_code: ServiceExitCode::Win32(code), checkpoint: 0, wait_hint: std::time::Duration::default(), process_id: None,
    };
    let key = match super::load_key(KEY) {
        Ok(k) => k,
        Err(e) => {
            log(&e);
            let _ = h.set_service_status(status(ServiceState::Stopped, 2)); // ERROR_FILE_NOT_FOUND
            return;
        }
    };
    let _ = h.set_service_status(status(ServiceState::Running, 0));
    let worker = std::thread::spawn(move || {
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            while !STOP.load(Ordering::Relaxed) {
                super::agent(PORT, &key);
                for _ in 0..10 {
                    if STOP.load(Ordering::Relaxed) { break; }
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
            }
        }));
        if r.is_err() {
            log("agent worker panicked");
            let _ = tx.send(true);
        }
    });
    let panicked = rx.recv().unwrap_or(false);
    STOP.store(true, Ordering::Relaxed);
    let end = std::time::Instant::now() + std::time::Duration::from_secs(3);
    while !worker.is_finished() && std::time::Instant::now() < end { std::thread::sleep(std::time::Duration::from_millis(50)); }
    let _ = h.set_service_status(status(ServiceState::Stopped, if panicked { 1064 } else { 0 }));
}

#[cfg(test)]
mod tests {
    use super::super::*;

    fn msg(sh: &str, shell: &str) -> Msg {
        Msg { n: 1, op: "exec".into(), sh: sh.into(), shell: shell.into(), s: String::new(), t: 0 }
    }

    #[test]
    fn powershell_and_cmd_exec() {
        let r = run(&msg("Write-Output 'out-é'; [Console]::Error.WriteLine('err-é'); exit 3", ""), "S");
        assert_eq!((r["out"].as_str().map(str::trim), r["err"].as_str().map(str::trim), r["code"].as_i64()), (Some("out-é"), Some("err-é"), Some(3)), "{r}");
        let r = run(&msg(r#"echo "a b" & exit /b 4"#, "cmd"), "S");
        assert_eq!((r["out"].as_str().map(str::trim), r["code"].as_i64()), (Some("\"a b\""), Some(4)), "{r}");
        // a quoted program path with spaces stays quoted (cmd /S /C): where.exe from such a folder finds cmd.exe
        let d = std::env::temp_dir().join(format!("rhyper q {}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::copy(r"C:\Windows\System32\where.exe", d.join("where.exe")).unwrap();
        let r = run(&msg(&format!(r#""{}" cmd.exe"#, d.join("where.exe").display()), "cmd"), "S");
        let _ = std::fs::remove_dir_all(&d);
        assert_eq!(r["code"].as_i64(), Some(0), "{r}");
        assert!(r["out"].as_str().unwrap().to_ascii_lowercase().contains("cmd.exe"), "{r}");
    }

    #[test]
    fn exec_stdin_keeps_the_script_off_the_command_line() {
        let sh = "$Secret = 'Pw-not-in-argv'\n$v = $null\nfunction S { $script:v = 'set' }\nfunction F($a) {\n  \"got $a $v\"\n}\nS\nF multi\n\"utf8=\" + ([int][char]'é' -eq 233) + ' échoé'\n[Console]::Error.WriteLine('err-é')\nWrite-Error 'boom'\n\"w=\" + ($null -eq $w) + \" s=\" + ($null -eq $s)\n(Get-CimInstance Win32_Process -Filter \"ProcessId=$PID\").CommandLine\nexit 4";
        let mut m = msg(sh, "");
        m.op = "exec_stdin".into();
        let r = run(&m, "S");
        let out = r["out"].as_str().unwrap();
        assert!(r["code"] == 4 && out.starts_with("got multi set") && out.contains("utf8=True échoé") && out.contains("w=True s=True") && r["err"].as_str().unwrap().contains("err-é") && r["err"].as_str().unwrap().contains("WriteErrorException"), "{r}");
        assert!(!r["err"].as_str().unwrap().contains("Pw-not-in-argv"), "an error must not quote the script (its secrets): {r}");
        assert!(!out.contains("Pw-not-in-argv") && out.contains("ReadToEnd"), "the command line holds only the fixed reader: {out}");

        // benign native stderr under $ErrorActionPreference = 'Stop' must not terminate the script
        let mut m2 = msg("$ErrorActionPreference = 'Stop'\ncmd.exe /c \"echo native-warn 1>&2\"\nWrite-Output 'after-stderr'", "");
        m2.op = "exec_stdin".into();
        let r2 = run(&m2, "S");
        assert!(r2["out"].as_str().unwrap().contains("after-stderr") && r2["err"].as_str().unwrap().contains("native-warn"), "{r2}");

        // Waiting::read returns Ok(0) on an empty buffer instead of spinning
        let f = std::fs::File::open(std::env::current_exe().unwrap()).unwrap();
        assert_eq!(std::io::Read::read(&mut super::Waiting(f), &mut []).unwrap(), 0);
    }

    #[test]
    fn exec_stdin_parse_error_does_not_quote_the_script() {
        let mut m = msg("$P = 'Pw-parse-secret'; )\n'never'", "");
        m.op = "exec_stdin".into();
        let r = run(&m, "S");
        let err = r["err"].as_str().unwrap();
        assert!(r["code"] == 1 && err.contains("Unexpected token") && !err.contains("Pw-parse-secret"), "{r}");
    }

    #[test]
    fn exec_is_killed_with_its_children_at_the_deadline() {
        let t = std::time::Instant::now();
        let mut m = msg("Write-Output before; Start-Process -NoNewWindow -Wait ping.exe '-n 60 127.0.0.1'", "");
        m.t = 5; // a cold PowerShell start on a CI runner can take seconds
        let r = run(&m, "S");
        assert!(t.elapsed().as_secs() < 20 && r["code"] == -1 && r["err"].as_str().unwrap().contains("killed after 5 s"), "{r}");
        assert!(r["out"].as_str().unwrap().contains("before"), "{r}");
    }

    #[test]
    fn info_reports_host_details() {
        let r = run(&Msg { n: 2, op: "info".into(), sh: String::new(), shell: String::new(), s: String::new(), t: 0 }, "S");
        let v: Value = serde_json::from_str(r["out"].as_str().unwrap()).unwrap_or_else(|e| panic!("{e}: {r}"));
        assert!(v["os"].as_str().unwrap().contains("Windows") && !v["hostname"].as_str().unwrap().is_empty(), "{v}");
        assert!(v["uptime_s"].as_u64().unwrap() > 0 && v["mem_total_mb"].as_u64().unwrap() > 0 && v["ips"].is_array() && v["users"].is_array(), "{v}");
    }
}
