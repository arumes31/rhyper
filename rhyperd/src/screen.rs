//! Screen, keyboard and mouse control of a VM through its VNC console (OpenVMM's RFB 3.8 server),
//! and command execution in Windows guests over SSH.
//!
//! Clients connect shared, so the desktop app's console stays connected; OpenVMM allows 16 clients
//! by default and rhyper does not pass --vnc-evict-oldest.

use crate::vm::Store;
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

/// A tool result that starts with this carries a PNG (base64) up to the first newline; mcp.rs turns it into image content.
pub const IMAGE: &str = "\u{1}image/png;base64,";

pub fn tools(name: &Value) -> Value {
    let mw = json!({ "type": "integer", "default": 1280, "description": "Downscale screenshots wider than this; x/y of vm_mouse are in this scale too" });
    json!([
        { "name": "vm_screenshot", "description": "Screenshot of a running VM's display (needs vnc_port). Returns a PNG image and its resolution.",
          "inputSchema": { "type": "object", "required": ["name"], "properties": { "name": name, "max_width": mw } } },
        { "name": "vm_type", "description": "Type text on a VM's keyboard (needs vnc_port). ASCII, newline and tab work everywhere; other Latin-1 characters are typed with Alt+Numpad and work in Windows only.",
          "inputSchema": { "type": "object", "required": ["name", "text"], "properties": { "name": name, "text": { "type": "string" } } } },
        { "name": "vm_keys", "description": "Press key combos in order on a VM's keyboard (needs vnc_port), e.g. ctrl+alt+del, win+r, enter, alt+f4, f12, shift+tab. Modifiers: ctrl, alt, shift, win. Keys: a-z, 0-9, punctuation, enter, esc, tab, space, backspace, delete, insert, home, end, pgup, pgdn, up, down, left, right, f1-f12.",
          "inputSchema": { "type": "object", "required": ["name", "keys"], "properties": { "name": name, "keys": { "type": "array", "items": { "type": "string" } } } } },
        { "name": "vm_mouse", "description": "Move or click the mouse at x, y in vm_screenshot pixels (needs vnc_port). The pointer is Hyper-V's absolute synthetic mouse (nested_virt VMs: a virtio tablet): it works in Windows and Linux desktops, not in UEFI/BIOS screens or text consoles.",
          "inputSchema": { "type": "object", "required": ["name", "x", "y"], "properties": { "name": name, "x": { "type": "integer" }, "y": { "type": "integer" },
            "action": { "type": "string", "enum": ["move", "click", "double", "right", "drag"], "default": "click" },
            "button": { "type": "string", "enum": ["left", "middle", "right"], "default": "left" },
            "to_x": { "type": "integer", "description": "drag: end point" }, "to_y": { "type": "integer", "description": "drag: end point" }, "max_width": mw } } },
        { "name": "vm_wait_screen", "description": "Wait until a VM's screen changes (until_changed, default) or stops changing for 3 s, then return a screenshot. On timeout returns the last screenshot and says so.",
          "inputSchema": { "type": "object", "required": ["name"], "properties": { "name": name, "timeout_s": { "type": "integer", "default": 60 }, "until_changed": { "type": "boolean", "default": true }, "max_width": mw } } }
    ])
}

/// Handles the screen tools; None for any other tool.
pub fn call(store: &Store, tool: &str, a: &Value) -> Option<Result<String, String>> {
    if !matches!(tool, "vm_screenshot" | "vm_type" | "vm_keys" | "vm_mouse" | "vm_wait_screen") { return None; }
    Some(run(store, tool, a))
}

fn run(store: &Store, tool: &str, a: &Value) -> Result<String, String> {
    let name = a.get("name").and_then(Value::as_str).ok_or("missing argument: name")?;
    let vm = store.load(name)?;
    let port = vm.settings.vnc_port.ok_or(format!("{name} has no vnc_port (set one with vm_configure)"))?;
    if !crate::vm::running(name) { return Err(format!("{name} is not running")); }
    let max_w = a.get("max_width").and_then(Value::as_u64).unwrap_or(1280).clamp(64, 8192) as usize;
    let mut c = Rfb::connect(port)?;
    match tool {
        "vm_screenshot" => { c.shot()?; c.png(max_w) }
        "vm_wait_screen" => {
            let timeout = Duration::from_secs(a.get("timeout_s").and_then(Value::as_u64).unwrap_or(60).clamp(1, 3600));
            let changed = a.get("until_changed").and_then(Value::as_bool).unwrap_or(true);
            let start = Instant::now();
            c.shot()?;
            // frames are compared by hash, not kept: a framebuffer is megabytes
            let digest = |c: &Rfb| { use std::hash::{Hash, Hasher}; let mut h = std::collections::hash_map::DefaultHasher::new(); (c.w, c.h, &c.fb).hash(&mut h); h.finish() };
            let (first, mut last, mut since) = (digest(&c), digest(&c), Instant::now());
            loop {
                std::thread::sleep(Duration::from_millis(500));
                c.shot()?;
                let now = digest(&c);
                if now != last { last = now; since = Instant::now(); }
                let done = if changed { now != first } else { since.elapsed() >= Duration::from_secs(3) };
                if done { return Ok(c.png(max_w)? + if changed { " (changed)" } else { " (settled)" }); }
                if start.elapsed() >= timeout { return Ok(c.png(max_w)? + " (timed out)"); }
            }
        }
        "vm_type" => {
            let text = a.get("text").and_then(Value::as_str).ok_or("missing argument: text")?;
            if let Some(ch) = text.chars().find(|&ch| ch as u32 > 0xff || (ch < ' ' && ch != '\n' && ch != '\t')) {
                return Err(format!("cannot type {ch:?}: only Latin-1 text, newline and tab"));
            }
            for ch in text.chars() {
                match ch {
                    '\n' => c.tap(0xff0d)?,
                    '\t' => c.tap(0xff09)?,
                    ' '..='~' => c.tap(ch as u32)?,
                    // OpenVMM pastes its clipboard on ctrl+alt+p, Latin-1 through Windows Alt+Numpad
                    _ => { c.cut(ch as u8)?; c.combo(&[0xffe3, 0xffe9, 'p' as u32])?; }
                }
            }
            Ok(format!("typed {} characters", text.chars().count()))
        }
        "vm_keys" => {
            let keys: Vec<&str> = a.get("keys").and_then(Value::as_array).ok_or("missing argument: keys")?.iter().filter_map(Value::as_str).collect();
            let combos = keys.iter().map(|k| parse_combo(k)).collect::<Result<Vec<_>, _>>()?;
            for k in &combos { c.combo(k)?; }
            Ok(format!("pressed {}", keys.join(", ")))
        }
        "vm_mouse" => {
            let num = |k: &str| a.get(k).and_then(Value::as_f64).ok_or(format!("missing argument: {k}"));
            // screenshot pixels to framebuffer pixels when vm_screenshot downscaled
            let s = if c.w > max_w { c.w as f64 / max_w as f64 } else { 1.0 };
            let (fw, fh) = (c.w as f64, c.h as f64);
            let pt = |x: f64, y: f64| ((x * s).round().clamp(0.0, fw - 1.0) as u16, (y * s).round().clamp(0.0, fh - 1.0) as u16);
            let (x, y) = pt(num("x")?, num("y")?);
            let action = a.get("action").and_then(Value::as_str).unwrap_or("click");
            let mut b = match a.get("button").and_then(Value::as_str).unwrap_or("left") { "left" => 1, "middle" => 2, "right" => 4, o => return Err(format!("unknown button {o}")) };
            if action == "right" { b = 4; }
            c.pointer(0, x, y)?;
            match action {
                "move" => {}
                "click" | "right" => c.click(b, x, y)?,
                "double" => { c.click(b, x, y)?; c.click(b, x, y)?; }
                "drag" => {
                    let (tx, ty) = pt(num("to_x")?, num("to_y")?);
                    c.pointer(b, x, y)?;
                    let lerp = |a: u16, z: u16, i: u16| (a as f64 + (z as f64 - a as f64) * i as f64 / 10.0) as u16;
                    for i in 1..=10 { c.pointer(b, lerp(x, tx, i), lerp(y, ty, i))?; }
                    c.pointer(b, tx, ty)?;
                    c.pointer(0, tx, ty)?;
                }
                o => return Err(format!("unknown action {o}")),
            }
            Ok(format!("mouse {action} at {x},{y} (framebuffer {}x{})", c.w, c.h))
        }
        _ => unreachable!(),
    }
}

/// X keysyms of "ctrl+alt+del": modifiers first, the key last. Only keysyms OpenVMM's scancode table knows.
pub fn parse_combo(combo: &str) -> Result<Vec<u32>, String> {
    let parts: Vec<String> = combo.split('+').map(|p| p.trim().to_ascii_lowercase()).collect();
    // "+" standalone, or "ctrl++" meaning ctrl and the + key
    let parts: Vec<&str> = if combo.trim() == "+" {
        vec!["+"]
    } else if combo.ends_with("++") {
        parts[..parts.len() - 2].iter().map(String::as_str).chain(["+"]).collect()
    } else {
        parts.iter().map(String::as_str).collect()
    };
    let mut syms = parts.iter().map(|p| {
        Ok(match *p {
            "ctrl" | "control" => 0xffe3, "alt" => 0xffe9, "shift" => 0xffe1, "win" | "super" | "meta" | "cmd" => 0xffe7,
            "enter" | "return" => 0xff0d, "esc" | "escape" => 0xff1b, "tab" => 0xff09, "space" => ' ' as u32, "backspace" => 0xff08,
            "delete" | "del" => 0xffff, "insert" | "ins" => 0xff63, "home" => 0xff50, "end" => 0xff57,
            "pgup" | "pageup" => 0xff55, "pgdn" | "pagedown" => 0xff56, "left" => 0xff51, "up" => 0xff52, "right" => 0xff53, "down" => 0xff54,
            f if f.len() > 1 && f.starts_with('f') && f[1..].parse::<u32>().is_ok_and(|n| (1..=12).contains(&n)) => 0xffbd + f[1..].parse::<u32>().unwrap(),
            k if k.len() == 1 && (' '..='~').contains(&k.chars().next().unwrap()) => k.chars().next().unwrap() as u32,
            _ => return Err(format!("unknown key {p:?} in {combo:?}")),
        })
    }).collect::<Result<Vec<u32>, String>>()?;
    // OpenVMM releases a held shift for unshifted characters: send the shifted one (US layout) instead
    if syms.contains(&0xffe1) {
        if let Some(k) = syms.last_mut().filter(|k| (' ' as u32..0x7f).contains(k)) {
            let c = char::from_u32(*k).unwrap();
            let shifted = "`1234567890-=[]\\;',./".find(c).map(|i| "~!@#$%^&*()_+{}|:\"<>?".chars().nth(i).unwrap()).unwrap_or(c.to_ascii_uppercase());
            *k = shifted as u32;
        }
    }
    Ok(syms)
}

/// Largest framebuffer side and size the client accepts from a server (a guest controls its resolution).
const MAX_SIDE: usize = 8192;
const MAX_FB: usize = 64 << 20;

/// A screen size the client will allocate for.
fn check_size(w: usize, h: usize) -> Result<(), String> {
    if !(1..=MAX_SIDE).contains(&w) || !(1..=MAX_SIDE).contains(&h) || w * h * 4 > MAX_FB { return Err(format!("VNC screen size {w}x{h} out of range")); }
    Ok(())
}

/// Minimal blocking RFB 3.8 client: no auth, raw encoding, 32-bit BGRX pixels.
pub(crate) struct Rfb { s: TcpStream, pub(crate) w: usize, pub(crate) h: usize, pub(crate) fb: Vec<u8> }

impl Rfb {
    pub(crate) fn connect(port: u16) -> Result<Self, String> {
        let s = TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), Duration::from_secs(5)).map_err(|e| format!("VNC 127.0.0.1:{port}: {e}"))?;
        s.set_read_timeout(Some(Duration::from_secs(30))).ok();
        s.set_write_timeout(Some(Duration::from_secs(30))).ok();
        s.set_nodelay(true).ok();
        let mut c = Rfb { s, w: 0, h: 0, fb: vec![] };
        c.read(12)?;
        c.write(b"RFB 003.008\n")?;
        let n = c.read(1)?[0] as usize;
        if n == 0 { return Err("VNC server refused the connection (client limit?)".into()); }
        if !c.read(n)?.contains(&1) { return Err("VNC server wants authentication".into()); }
        c.write(&[1])?;
        if c.read(4)? != [0, 0, 0, 0] { return Err("VNC security handshake failed".into()); }
        c.write(&[1])?; // shared: keep other viewers (the app's console) connected
        let si = c.read(24)?;
        (c.w, c.h) = (u16::from_be_bytes([si[0], si[1]]) as usize, u16::from_be_bytes([si[2], si[3]]) as usize);
        check_size(c.w, c.h)?;
        let name_len = u32::from_be_bytes([si[20], si[21], si[22], si[23]]) as usize;
        if name_len > 4096 { return Err("VNC desktop name too long".into()); }
        c.read(name_len)?;
        c.fb = vec![0; c.w * c.h * 4];
        // SetPixelFormat 32bpp depth 24 little-endian true colour, red at 16 -> bytes B G R X
        c.write(&[0, 0, 0, 0, 32, 24, 0, 1, 0, 255, 0, 255, 0, 255, 16, 8, 0, 0, 0, 0])?;
        c.write(&[2, 0, 0, 2, 0, 0, 0, 0, 0xff, 0xff, 0xff, 0x21])?; // SetEncodings: raw, DesktopSize
        Ok(c)
    }
    fn read(&mut self, n: usize) -> Result<Vec<u8>, String> {
        let mut b = vec![0; n];
        self.s.read_exact(&mut b).map_err(|e| format!("VNC read: {e}"))?;
        Ok(b)
    }
    fn write(&mut self, b: &[u8]) -> Result<(), String> { self.s.write_all(b).map_err(|e| format!("VNC write: {e}")) }

    /// Reads one full framebuffer into fb (bounded to 30 s overall so bell/clipboard/resize spam cannot hang).
    pub(crate) fn shot(&mut self) -> Result<(), String> {
        let req = |c: &mut Self| { let (w, h) = ((c.w as u16).to_be_bytes(), (c.h as u16).to_be_bytes()); c.write(&[3, 0, 0, 0, 0, 0, w[0], w[1], h[0], h[1]]) };
        let deadline = Instant::now() + Duration::from_secs(30);
        req(self)?;
        loop {
            if Instant::now() >= deadline { return Err("VNC screenshot timed out".into()); }
            match self.read(1)?[0] {
                0 => {
                    let hd = self.read(3)?;
                    let (mut pixels, mut resized) = (false, false);
                    for _ in 0..u16::from_be_bytes([hd[1], hd[2]]) {
                        let r = self.read(12)?;
                        let g = |i: usize| u16::from_be_bytes([r[i], r[i + 1]]) as usize;
                        let (x, y, w, h, enc) = (g(0), g(2), g(4), g(6), i32::from_be_bytes([r[8], r[9], r[10], r[11]]));
                        match enc {
                            -223 => { check_size(w, h)?; (self.w, self.h) = (w, h); self.fb = vec![0; w * h * 4]; resized = true; pixels = false; }
                            0 => {
                                // checked before reading: the size bounds the read
                                if x + w > self.w || y + h > self.h { return Err("VNC rectangle outside the screen".into()); }
                                let d = self.read(w * h * 4)?;
                                for j in 0..h { self.fb[((y + j) * self.w + x) * 4..][..w * 4].copy_from_slice(&d[j * w * 4..][..w * 4]); }
                                pixels = true;
                            }
                            e => return Err(format!("VNC encoding {e} not requested")),
                        }
                    }
                    if pixels { return Ok(()); }
                    if resized { req(self)?; }
                }
                1 => { let h = self.read(5)?; self.read(u16::from_be_bytes([h[3], h[4]]) as usize * 6)?; }
                2 => {}
                3 => {
                    let h = self.read(7)?;
                    let n = u32::from_be_bytes([h[3], h[4], h[5], h[6]]) as usize;
                    if n > 1 << 20 { return Err("VNC clipboard text too long".into()); }
                    self.read(n)?;
                }
                t => return Err(format!("VNC message type {t}")),
            }
        }
    }

    /// The framebuffer as an IMAGE result string, downscaled to max_w.
    fn png(&self, max_w: usize) -> Result<String, String> {
        let (w, h) = if self.w > max_w { (max_w, (self.h * max_w / self.w).max(1)) } else { (self.w, self.h) };
        let mut rgb = Vec::with_capacity(w * h * 3);
        // shortcut: nearest-neighbour scaling, blurs small text; use a box filter if agents misread scaled screens
        for y in 0..h { for x in 0..w {
            let i = ((y * self.h / h) * self.w + x * self.w / w) * 4;
            rgb.extend_from_slice(&[self.fb[i + 2], self.fb[i + 1], self.fb[i]]);
        } }
        let mut out = Vec::new();
        {
            let mut e = png::Encoder::new(&mut out, w as u32, h as u32);
            e.set_color(png::ColorType::Rgb);
            e.set_depth(png::BitDepth::Eight);
            e.write_header().and_then(|mut wr| wr.write_image_data(&rgb)).map_err(|e| format!("PNG: {e}"))?;
        }
        use base64::Engine;
        let scaled = if (w, h) != (self.w, self.h) { format!(", scaled to {w}x{h}") } else { String::new() };
        Ok(format!("{IMAGE}{}\nscreen {}x{}{scaled}", base64::engine::general_purpose::STANDARD.encode(out), self.w, self.h))
    }

    fn key(&mut self, sym: u32, down: bool) -> Result<(), String> {
        let s = sym.to_be_bytes();
        self.write(&[4, down as u8, 0, 0, s[0], s[1], s[2], s[3]])?;
        std::thread::sleep(Duration::from_millis(10)); // let slow guest keyboards (PS/2 in BIOS) keep up
        Ok(())
    }
    pub(crate) fn tap(&mut self, sym: u32) -> Result<(), String> { self.key(sym, true)?; self.key(sym, false) }
    fn combo(&mut self, syms: &[u32]) -> Result<(), String> {
        for &s in syms { self.key(s, true)?; }
        for &s in syms.iter().rev() { self.key(s, false)?; }
        Ok(())
    }
    fn cut(&mut self, latin1: u8) -> Result<(), String> { self.write(&[6, 0, 0, 0, 0, 0, 0, 1, latin1]) }
    fn pointer(&mut self, mask: u8, x: u16, y: u16) -> Result<(), String> {
        let (x, y) = (x.to_be_bytes(), y.to_be_bytes());
        self.write(&[5, mask, x[0], x[1], y[0], y[1]])?;
        std::thread::sleep(Duration::from_millis(30));
        Ok(())
    }
    fn click(&mut self, b: u8, x: u16, y: u16) -> Result<(), String> { self.pointer(b, x, y)?; self.pointer(0, x, y) }
}

/// Runs `command` in a guest over SSH (Windows: OpenSSH Server; the default shell is cmd.exe) through the VM's
/// NAT forward to guest port 22. The password goes to ssh through SSH_ASKPASS (rhyperd itself) and is never stored.
pub fn ssh_exec(store: &Store, a: &Value, timeout: Duration) -> Result<String, String> {
    let s = |k: &str| a.get(k).and_then(Value::as_str);
    let name = s("name").ok_or("missing argument: name")?;
    let (user, cmd) = (s("user").unwrap_or_default(), s("command").ok_or("missing argument: command")?);
    crate::ssh::check_user(user)?;
    let vm = store.load(name)?;
    if !crate::vm::running(name) { return Err(format!("{name} is not running")); }
    let port = match a.get("ssh_port").and_then(Value::as_u64) {
        Some(p) => crate::ssh::port_arg(p)?,
        None => crate::ssh::forward_port(&vm.settings.port_forwards).ok_or(format!("{name} has no port forward to guest port 22 (add e.g. tcp:127.0.0.1:2222-:22) and no ssh_port"))?,
    };
    let mut c = crate::ssh::command("ssh", port, &crate::ssh::known_hosts(&store.vm_dir(name)), Some(s("password").unwrap_or_default()));
    let mut child = c.args(["-l", user, "--", "127.0.0.1", cmd])
        .stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped())
        .spawn().map_err(|e| format!("ssh: {e}"))?;
    const MAX_SSH_OUT: usize = 32 << 20;
    let pipe = |r: Option<Box<dyn Read + Send>>| std::thread::spawn(move || {
        let mut out = Vec::new();
        let mut cut = false;
        if let Some(mut r) = r {
            let mut chunk = [0u8; 65536];
            loop {
                match r.read(&mut chunk) {
                    Ok(0) => break,
                    Ok(k) => {
                        let room = MAX_SSH_OUT.saturating_sub(out.len());
                        out.extend_from_slice(&chunk[..k.min(room)]);
                        if k > room { cut = true; }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                }
            }
        }
        let mut s = String::from_utf8_lossy(&out).into_owned();
        if cut { s.push_str("\n[output truncated at 32 MiB]"); }
        s
    });
    let (out, err) = (pipe(child.stdout.take().map(|r| Box::new(r) as _)), pipe(child.stderr.take().map(|r| Box::new(r) as _)));
    let start = Instant::now();
    let code = loop {
        if let Some(st) = child.try_wait().map_err(|e| e.to_string())? { break st.code().unwrap_or(-1) as i64; }
        if start.elapsed() > timeout { let _ = child.kill(); let _ = child.wait(); return Err(format!("timed out after {}s", timeout.as_secs())); }
        std::thread::sleep(Duration::from_millis(100));
    };
    let (out, err) = (out.join().unwrap_or_default(), err.join().unwrap_or_default());
    if code == 255 { return Err(format!("ssh failed: {}", err.trim())); }
    Ok(serde_json::to_string_pretty(&json!({ "exit_code": code, "stdout": out, "stderr": err })).unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn combos() {
        assert_eq!(parse_combo("ctrl+alt+del").unwrap(), [0xffe3, 0xffe9, 0xffff]);
        assert_eq!(parse_combo("Win+R").unwrap(), [0xffe7, 'r' as u32]);
        assert_eq!(parse_combo("alt+f4").unwrap(), [0xffe9, 0xffc1]);
        assert_eq!(parse_combo("f12").unwrap(), [0xffc9]);
        assert_eq!(parse_combo("ctrl++").unwrap(), [0xffe3, '+' as u32]);
        assert_eq!(parse_combo("+").unwrap(), ['+' as u32]);
        assert_eq!(parse_combo("shift+tab").unwrap(), [0xffe1, 0xff09]);
        assert_eq!(parse_combo("win+shift+s").unwrap(), [0xffe7, 0xffe1, 'S' as u32]);
        assert_eq!(parse_combo("shift+1").unwrap(), [0xffe1, '!' as u32]);
        assert_eq!(parse_combo("shift+/").unwrap(), [0xffe1, '?' as u32]);
        for bad in ["f13", "hyper+x", "", "ctrl+"] { assert!(parse_combo(bad).is_err(), "{bad}"); }
    }

    /// A server that sends `init` (24 bytes: size, pixel format, name length) and then `update` after the request.
    fn fake(init: Vec<u8>, update: Vec<u8>) -> u16 {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let rd = |s: &mut TcpStream, n: usize| { let mut b = vec![0; n]; let _ = s.read_exact(&mut b); };
            s.write_all(b"RFB 003.008\n").unwrap();
            rd(&mut s, 12);
            s.write_all(&[1, 1]).unwrap();
            rd(&mut s, 1);
            s.write_all(&[0, 0, 0, 0]).unwrap();
            rd(&mut s, 1);
            let _ = s.write_all(&init);
            rd(&mut s, 20 + 12 + 10);
            let _ = s.write_all(&update);
            std::thread::sleep(Duration::from_millis(200));
        });
        port
    }

    fn init(w: u16, h: u16) -> Vec<u8> { let mut si = [w.to_be_bytes(), h.to_be_bytes()].concat(); si.extend([0; 16]); si.extend([0, 0, 0, 0]); si }

    #[test]
    fn rfb_rejects_bad_sizes_and_rectangles() {
        for (w, h) in [(0, 10), (10, 0), (65535, 65535), (8193, 1)] {
            assert!(Rfb::connect(fake(init(w, h), vec![])).err().unwrap().contains("out of range"), "{w}x{h}");
        }
        // a rectangle past the screen, then a DesktopSize far too large
        let rect = |x: u16, w: u16, enc: i32| { let mut u = vec![0, 0, 0, 1]; u.extend(x.to_be_bytes()); u.extend([0, 0]); u.extend(w.to_be_bytes()); u.extend(1u16.to_be_bytes()); u.extend(enc.to_be_bytes()); u };
        let mut c = Rfb::connect(fake(init(2, 1), rect(1, 2, 0))).unwrap();
        assert!(c.shot().unwrap_err().contains("outside"));
        let mut c = Rfb::connect(fake(init(2, 1), rect(0, 60000, -223))).unwrap();
        assert!(c.shot().unwrap_err().contains("out of range"));
    }

    /// The RFB messages against a fake server: handshake, a raw update, keys and pointer events.
    #[test]
    fn rfb_protocol() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let srv = std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let rd = |s: &mut TcpStream, n: usize| { let mut b = vec![0; n]; s.read_exact(&mut b).unwrap(); b };
            s.write_all(b"RFB 003.008\n").unwrap();
            assert_eq!(rd(&mut s, 12), b"RFB 003.008\n");
            s.write_all(&[1, 1]).unwrap();
            assert_eq!(rd(&mut s, 1), [1]);
            s.write_all(&[0, 0, 0, 0]).unwrap();
            assert_eq!(rd(&mut s, 1), [1], "shared");
            let mut si = vec![0, 2, 0, 1]; si.extend([0; 16]); si.extend([0, 0, 0, 1, b'x']);
            s.write_all(&si).unwrap();
            rd(&mut s, 20 + 12);
            assert_eq!(rd(&mut s, 10), [3, 0, 0, 0, 0, 0, 0, 2, 0, 1]);
            s.write_all(&[0, 0, 0, 1, 0, 0, 0, 0, 0, 2, 0, 1, 0, 0, 0, 0, 1, 2, 3, 0, 4, 5, 6, 0]).unwrap();
            let rest = rd(&mut s, 8 * 2 + 6 * 2);
            assert_eq!(&rest[..8], [4, 1, 0, 0, 0, 0, 0xff, 0x0d]);
            assert_eq!(&rest[16..], [5, 4, 0, 1, 0, 0, 5, 0, 0, 1, 0, 0]);
        });
        let mut c = Rfb::connect(port).unwrap();
        c.shot().unwrap();
        assert_eq!(c.fb, [1, 2, 3, 0, 4, 5, 6, 0]);
        assert!(c.png(1280).unwrap().starts_with(IMAGE));
        c.tap(0xff0d).unwrap();
        c.click(4, 1, 0).unwrap();
        srv.join().unwrap();
    }
}
