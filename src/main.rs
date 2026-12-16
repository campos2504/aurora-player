#![cfg_attr(all(target_os = "windows", not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(not(target_os = "android"))]
fn main() {
    aurora_player::run();
}

// Android entra por `android_main` na cdylib de `android/`.
#[cfg(target_os = "android")]
fn main() {}
