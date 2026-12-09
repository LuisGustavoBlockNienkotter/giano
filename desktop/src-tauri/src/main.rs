// No console window behind the app in release builds on Windows.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // `--mcp`: the Giano MCP server of a chat (started by Claude Code), no window.
    if let Some(code) = giano_desktop_lib::run_mcp() {
        std::process::exit(code);
    }
    giano_desktop_lib::run()
}
