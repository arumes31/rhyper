/// The commands the webview may call; each also needs its allow-* permission in capabilities/default.json.
const COMMANDS: &[&str] = &[
    "rhyper_tool", "clipboard_read", "clipboard_write", "vnc_open", "save_screenshot", "term_open", "term_write", "term_resize", "term_close",
    "list_vms", "wsl_action", "wsl_shutdown", "docker_list", "docker_stats", "docker_action", "docker_logs", "networks", "host_info",
];

fn main() {
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(tauri_build::AppManifest::new().commands(COMMANDS))).expect("tauri build");
}
