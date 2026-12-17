//! mek's desktop app. `cargo run` opens the window; in a debug build,
//! `cargo run -- --snap review.png --scene review` renders a surface headless.

// Release builds on Windows are GUI apps: no console window opens beside the app.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
#![deny(unsafe_code)]

fn main() {
    // First, before anything else: start the GPU and its shaders while the window is made.
    #[cfg(target_os = "macos")]
    rune::prewarm_gpu();
    mek_app::start();
}
