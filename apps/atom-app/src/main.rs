// No console window behind the app on Windows.
#![cfg_attr(windows, windows_subsystem = "windows")]

fn main() {
    atom_app::run()
}
