#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(windows)]
fn main() {
    let start_minimized = std::env::args().any(|a| a == "--minimized");
    dual_audio::ui::run(start_minimized);
}

#[cfg(not(windows))]
fn main() {
    println!("DualAudio targets Windows (x86_64-pc-windows-gnu). Run `cargo test --offline` on Linux or build with `--target x86_64-pc-windows-gnu`.");
}
