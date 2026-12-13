import sys, os
out = sys.argv[1]
os.makedirs(out, exist_ok=True)
SANS = "'Segoe UI Variable','Segoe UI',system-ui,-apple-system,Helvetica,Arial,sans-serif"
MONO = "ui-monospace,'Cascadia Mono',Consolas,Menlo,monospace"
T = {
 'light': dict(bg1='#FFFFFF', bg2='#E6F0FA', bg3='#F7F9FB', fg='#1B2430', mut='#6B7685', acc='#2F3B4A', acc2='#0B559E', blob1='#7DB2EC', blob2='#2F3B4A', blob3='#5CC4F0', grid='#1B2430', card='#FFFFFF', ln='#E1E6ED', ba=.35),
 'dark':  dict(bg1='#12171E', bg2='#1A212B', bg3='#0E1319', fg='#DDE3EA', mut='#8A96A6', acc='#7DB2EC', acc2='#7DB2EC', blob1='#1E3A5C', blob2='#24476F', blob3='#0B559E', grid='#DDE3EA', card='#1A212B', ln='#2A3340', ba=.55),
}
RM = "@media (prefers-reduced-motion:reduce){*{animation:none!important}}"
def grid(c, op):
    return f'<pattern id="g" width="32" height="32" patternUnits="userSpaceOnUse"><path d="M32 0H0V32" fill="none" stroke="{c}" stroke-width="1"/></pattern>', f'<rect width="100%" height="100%" fill="url(#g)" opacity="{op}"/>'
def bgdefs(t, w):
    return f'<linearGradient id="bg" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="{t["bg1"]}"/><stop offset=".5" stop-color="{t["bg2"]}"/><stop offset="1" stop-color="{t["bg3"]}"/></linearGradient><filter id="blur" x="-50%" y="-50%" width="200%" height="200%"><feGaussianBlur stdDeviation="48"/></filter>'
def bg(t, w, h):
    return (f'<g class="sh"><rect x="-{w//2}" y="-{h//2}" width="{w*2}" height="{h*2}" fill="url(#bg)"/></g>'
            f'<g filter="url(#blur)" opacity="{t["ba"]}"><circle class="b1" cx="{int(w*.18)}" cy="{int(h*.3)}" r="{int(h*.45)}" fill="{t["blob1"]}"/>'
            f'<circle class="b2" cx="{int(w*.82)}" cy="{int(h*.75)}" r="{int(h*.5)}" fill="{t["blob2"]}" opacity=".5"/>'
            f'<circle class="b3" cx="{int(w*.55)}" cy="{int(h*.1)}" r="{int(h*.35)}" fill="{t["blob3"]}" opacity=".6"/></g>')
BGCSS = (".sh{animation:sh 8s ease-in-out infinite alternate}@keyframes sh{from{transform:translate(0,0)}to{transform:translate(-25%,-20%)}}"
         ".b1{animation:bm 8s ease-in-out infinite alternate}.b2{animation:bm 8s ease-in-out -3s infinite alternate-reverse}.b3{animation:bm 8s ease-in-out -5s infinite alternate}"
         "@keyframes bm{from{transform:translate(0,0)}to{transform:translate(40px,-24px)}}")
# logo mark: a stacked "VM" box (rounded square with two slots), drawn then filled
def mark(t, x, y, s):
    return (f'<g transform="translate({x} {y}) scale({s})"><rect class="mk" x="4" y="4" width="92" height="92" rx="20" fill="{t["acc"]}" stroke="{t["acc"]}" stroke-width="6" pathLength="1"/>'
            f'<path class="mk2" d="M26 34h48M26 50h48M26 66h30" stroke="{t["bg1"]}" stroke-width="8" stroke-linecap="round" fill="none" pathLength="1"/>'
            f'<circle class="mk2" cx="72" cy="66" r="5" fill="{t["bg1"]}"/></g>')
MARKCSS = (".mk{stroke-dasharray:1;animation:draw 1.2s ease-out backwards,fill .5s 1.1s backwards}"
           "@keyframes draw{from{stroke-dashoffset:1;fill-opacity:0}to{stroke-dashoffset:0;fill-opacity:0}}@keyframes fill{from{fill-opacity:0}}"
           ".mk2{animation:fade .5s 1.4s backwards}@keyframes fade{from{opacity:0}}")
def svg(w, h, css, body, defs, label):
    return (f'<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 {w} {h}" role="img" aria-label="{label}">'
            f'<style>{css}{RM}</style><defs>{defs}</defs>{body}</svg>\n')

TAG = "Hyper-V replacement for Windows 11, built on OpenVMM"
for name, t in T.items():
    W, H = 1280, 320
    gd, gr = grid(t['grid'], .05)
    n = len(TAG); cw = 12.9  # 22px mono char width (Consolas)
    tw = int(n * cw) + 4
    css = (BGCSS + MARKCSS +
           f".nm{{animation:up .8s .9s cubic-bezier(.2,.7,.2,1) backwards}}@keyframes up{{from{{opacity:0;transform:translateY(18px)}}}}"
           f".ty{{animation:ty 2.6s 1.6s steps({n}) backwards}}@keyframes ty{{from{{transform:scaleX(0)}}}}"
           f".ca{{animation:mv 2.6s 1.6s steps({n}) backwards,bl 1s 4.2s step-end infinite}}@keyframes mv{{from{{transform:translateX(-{n*cw:.0f}px)}}}}@keyframes bl{{50%{{opacity:0}}}}"
           f".sub{{animation:fade .8s 4.4s backwards}}")
    tx = 420
    fg_ = (mark(t, 270, 92, 1.2) +
            f'<text class="nm" x="{tx}" y="172" font-family="{SANS}" font-size="84" font-weight="700" fill="{t["fg"]}" letter-spacing="-2">rhyper</text>'
            f'<g clip-path="url(#c)"><text x="{tx+4}" y="222" font-family="{MONO}" font-size="22" fill="{t["mut"]}">{TAG}</text></g>'
            f'<rect class="ca" x="{tx+8+int(n*cw)}" y="204" width="3" height="24" fill="{t["acc2"]}"/>'
            f'<text class="sub" x="{tx+4}" y="262" font-family="{SANS}" font-size="16" fill="{t["mut"]}">rhyperd service · MCP tools · desktop app · guest agents · WSL and Docker Desktop keep working</text>')
    body = bg(t, W, H) + gr + fg_
    if name == 'dark' and len(sys.argv) > 2:  # social preview source (1280x640), not committed
        open(sys.argv[2], "w", encoding="utf-8").write(svg(W, 640, css, bg(t, W, 640) + gr + f'<g transform="translate(0 160)">{fg_}</g>', bgdefs(t, W) + gd + f'<clipPath id="c"><rect class="ty" x="{tx}" y="196" width="{tw+4}" height="36"/></clipPath>', "rhyper"))
    defs = bgdefs(t, W) + gd + f'<clipPath id="c"><rect class="ty" x="{tx}" y="196" width="{tw+4}" height="36" style="transform-origin:{tx}px 0"/></clipPath>'
    open(f"{out}/banner-{name}.svg", "w", encoding="utf-8").write(svg(W, H, css, body, defs, "rhyper: Hyper-V replacement for Windows 11, built on OpenVMM"))

    # features 3x2
    FE = [("OpenVMM on WHP", "VMs run on OpenVMM over the Windows", "Hypervisor Platform; WSL 2 keeps working"),
          ("rhyperd + MCP", "A Windows service owns every VM and", "exposes it as MCP tools for agents"),
          ("Desktop app", "Tauri console: ribbon, grid, VNC and", "serial consoles, Light Graphite theme"),
          ("Unattended installs", "Windows 11, Server 2019/2022/2025 and", "Ubuntu, Debian, Fedora, Rocky, Alpine, Kali"),
          ("Guest agents", "Linux and Windows agents run only", "commands signed with the VM's own key"),
          ("Switches and nodes", "NAT, internal, private, external switches;", "other rhyper hosts over pinned TLS 1.3")]
    W, H = 1280, 470
    gd, gr = grid(t['grid'], .04)
    cards = ""
    css = BGCSS + ".cd{animation:cu .7s cubic-bezier(.2,.7,.2,1) backwards}@keyframes cu{from{opacity:0;transform:translateY(20px)}}"
    for i, (h1, l1, l2) in enumerate(FE):
        cx, cy = 40 + (i % 3) * 408, 40 + (i // 3) * 205
        cards += (f'<g class="cd" style="animation-delay:{.15*i:.2f}s"><g transform="translate({cx} {cy})">'
                  f'<rect width="384" height="185" rx="16" fill="{t["card"]}" fill-opacity=".85" stroke="{t["ln"]}"/>'
                  f'<rect x="28" y="28" width="44" height="44" rx="12" fill="{t["acc"]}"/>'
                  f'<text x="50" y="58" text-anchor="middle" font-family="{SANS}" font-size="20" font-weight="700" fill="{t["bg1"]}">{i+1}</text>'
                  f'<text x="28" y="112" font-family="{SANS}" font-size="22" font-weight="600" fill="{t["fg"]}">{h1}</text>'
                  f'<text x="28" y="140" font-family="{SANS}" font-size="15" fill="{t["mut"]}">{l1.replace("&","&amp;")}</text>'
                  f'<text x="28" y="162" font-family="{SANS}" font-size="15" fill="{t["mut"]}">{l2}</text></g></g>')
    open(f"{out}/features-{name}.svg", "w", encoding="utf-8").write(svg(W, H, css, bg(t, W, H) + gr + cards, bgdefs(t, W) + gd, "rhyper features"))

    # how it works: 4 steps
    ST = [("Install", "scripts/install.ps1", "builds and installs"), ("rhyperd", "Windows service", "owns every VM"),
          ("Create", "app, MCP or a node", "wizard or vm_create"), ("Run", "OpenVMM on WHP", "agent, console, NAT")]
    W, H = 1280, 300
    gd, gr = grid(t['grid'], .04)
    css = (BGCSS + ".cd{animation:cu .6s cubic-bezier(.2,.7,.2,1) backwards}@keyframes cu{from{opacity:0;transform:translateY(16px)}}"
           ".fl{stroke-dasharray:10 14;animation:fl 1.2s linear infinite}@keyframes fl{to{stroke-dashoffset:-24}}")
    body = bg(t, W, H) + gr + f'<path class="fl" d="M180 150H1100" stroke="{t["acc2"]}" stroke-width="4" stroke-linecap="round" fill="none"/>'
    for i, (h1, l1, l2) in enumerate(ST):
        x = 40 + i * 310
        body += (f'<g class="cd" style="animation-delay:{.25*i:.2f}s"><g transform="translate({x} 60)">'
                 f'<rect width="270" height="180" rx="16" fill="{t["card"]}" stroke="{t["ln"]}"/>'
                 f'<circle cx="44" cy="46" r="22" fill="{t["acc"]}"/><text x="44" y="53" text-anchor="middle" font-family="{SANS}" font-size="18" font-weight="700" fill="{t["bg1"]}">{i+1}</text>'
                 f'<text x="24" y="110" font-family="{SANS}" font-size="24" font-weight="600" fill="{t["fg"]}">{h1}</text>'
                 f'<text x="24" y="138" font-family="{MONO}" font-size="14" fill="{t["acc2"]}">{l1}</text>'
                 f'<text x="24" y="160" font-family="{SANS}" font-size="15" fill="{t["mut"]}">{l2}</text></g></g>')
    open(f"{out}/how-it-works-{name}.svg", "w", encoding="utf-8").write(svg(W, H, css, body, bgdefs(t, W) + gd, "How rhyper works: install, rhyperd service, create a VM, run it on OpenVMM over WHP"))
