//! Windows guest: COM2 transport, PowerShell/cmd exec, guest info and the "rhyper Guest Agent" service.

use std::io::{Read, Write};
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;

pub const PORT: &str = r"\\.\COM2";
pub const KEY: &str = r"C:\ProgramData\rhyper\agent.pub";
pub const SERVICE_NAME: &str = "rhyper-agent";
pub const DISPLAY_NAME: &str = "rhyper Guest Agent";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// `powershell.exe -NoProfile -NonInteractive -Command <sh>`, or `cmd.exe /C <sh>` when `shell` is "cmd".
pub fn command(msg: &super::Msg) -> std::process::Command {
    let mut c = if msg.shell == "cmd" {
        let mut c = std::process::Command::new("cmd.exe");
        // cmd parses its own command line (std's quoting would break it); /S with one outer pair keeps inner quotes
        c.args(["/S", "/C"]).raw_arg(format!("\"{}\"", msg.sh));
        c
    } else {
        let mut c = std::process::Command::new("powershell.exe");
        c.args(["-NoProfile", "-NonInteractive", "-Command", &msg.sh]);
        c
    };
    c.creation_flags(CREATE_NO_WINDOW);
    c
}

/// PowerShell reading its whole script from stdin (exec_stdin): `-Command -` would run it line by line and break
/// multi-line statements, so read it all and dot-source it as one script block (dot-sourced, `$script:` names the
/// same scope as the script's own top level, as with -Command). The command line holds only this text.
/// Its own output and errors go out as UTF-8 through new writers (no variable the script sees); [Console]::OutputEncoding (the console code page that
/// native programs write and PowerShell decodes them in) stays as it is. Errors go to stderr as their message only (a
/// terminating one through trap, exit 1): the default view would quote the script line, and the prelude holds passwords.
/// A parse error's own message quotes its source line, so only its errors' messages go out.
pub fn stdin_command() -> std::process::Command {
    let mut c = std::process::Command::new("powershell.exe");
    c.args(["-NoProfile", "-NonInteractive", "-Command", "[Console]::InputEncoding = [Text.UTF8Encoding]::new($false); [Console]::SetOut((New-Object IO.StreamWriter([Console]::OpenStandardOutput(), [Text.UTF8Encoding]::new($false)) -Property @{ AutoFlush = $true })); [Console]::SetError((New-Object IO.StreamWriter([Console]::OpenStandardError(), [Text.UTF8Encoding]::new($false)) -Property @{ AutoFlush = $true })); trap { if ($_.Exception -is [Management.Automation.ParseException]) { $_.Exception.Errors | ForEach-Object { [Console]::Error.WriteLine($_.Message) } } else { [Console]::Error.WriteLine($_.Exception.Message) }; exit 1 }; $s = [Console]::In.ReadToEnd(); . ([scriptblock]::Create($s)) 2>&1 | ForEach-Object { if ($_ -is [Management.Automation.ErrorRecord]) { [Console]::Error.WriteLine($_.Exception.Message) } else { $_ } }"]);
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
        loop {
            match self.0.read(buf)? {
                0 => std::thread::sleep(std::time::Duration::from_millis(10)), // no busy loop if the timeouts did not apply
                n => return Ok(n),
            }
        }
    }
}

/// Appends to C:\ProgramData\rhyper\agent.log (writable by SYSTEM and admins only), else stderr.
pub fn log(msg: &str) {
    let line = format!("rhyper-agent: {msg}\n");
    match std::fs::OpenOptions::new().create(true).append(true).open(r"C:\ProgramData\rhyper\agent.log") {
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
    use windows_service::service::*;
    use windows_service::service_control_handler::{register, ServiceControlHandlerResult};
    let (tx, rx) = std::sync::mpsc::channel();
    let handler = move |c| match c {
        ServiceControl::Stop | ServiceControl::Shutdown => { let _ = tx.send(()); ServiceControlHandlerResult::NoError }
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
    std::thread::spawn(move || loop {
        super::agent(PORT, &key);
        std::thread::sleep(std::time::Duration::from_secs(1)); // the port closed: open it again
    });
    let _ = rx.recv();
    let _ = h.set_service_status(status(ServiceState::Stopped, 0));
    std::process::exit(0); // the agent thread may be blocked in a read
}

#[cfg(test)]
mod tests {
    use super::super::*;

    fn msg(sh: &str, shell: &str) -> Msg {
        Msg { n: 1, op: "exec".into(), sh: sh.into(), shell: shell.into(), s: String::new(), t: 0 }
    }

    #[test]
    fn powershell_and_cmd_exec() {
        let r = run(&msg("Write-Output out; [Console]::Error.WriteLine('err'); exit 3", ""), "S");
        assert_eq!((r["out"].as_str().map(str::trim), r["err"].as_str().map(str::trim), r["code"].as_i64()), (Some("out"), Some("err"), Some(3)), "{r}");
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
        let sh = "$Secret = 'Pw-not-in-argv'\n$v = $null\nfunction S { $script:v = 'set' }\nfunction F($a) {\n  \"got $a $v\"\n}\nS\nF multi\n\"utf8=\" + ([int][char]'é' -eq 233) + ' échoé'\n[Console]::Error.WriteLine('err-é')\nWrite-Error 'boom'\n\"w=\" + ($null -eq $w)\n(Get-CimInstance Win32_Process -Filter \"ProcessId=$PID\").CommandLine\nexit 4";
        let mut m = msg(sh, "");
        m.op = "exec_stdin".into();
        let r = run(&m, "S");
        let out = r["out"].as_str().unwrap();
        assert!(r["code"] == 4 && out.starts_with("got multi set") && out.contains("utf8=True échoé") && out.contains("w=True") && r["err"].as_str().unwrap().contains("err-é") && r["err"].as_str().unwrap().contains("boom"), "{r}");
        assert!(!r["err"].as_str().unwrap().contains("Pw-not-in-argv"), "an error must not quote the script (its secrets): {r}");
        assert!(!out.contains("Pw-not-in-argv") && out.contains("ReadToEnd"), "the command line holds only the fixed reader: {out}");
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
