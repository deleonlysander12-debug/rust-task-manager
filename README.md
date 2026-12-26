# Rust Task Manager

A lightweight Windows desktop task manager built with Rust, `eframe` 0.27, and `sysinfo` 0.30. System data is collected on a background thread so the interface stays responsive.

## Build and run

1. Install the Rust toolchain from [rustup.rs](https://rustup.rs/) on the build machine.
2. From this project directory, run:

   ```sh
   cargo run --release
   ```

The Windows release workflow can also be started from the GitHub **Actions** tab using **Build Windows release**. Download its `RustTaskManager` artifact and run `rust-task-manager.exe`; end users do not need Rust installed.

The app includes searchable processes and End Task, CPU and memory graphs, disk-I/O and network-throughput graphs, plus basic Windows services and startup-app lists. Services and startup entries are Windows-specific; they are shown as unavailable on other platforms.

## Notes

- End Task terminates a selected process immediately; the current task-manager process cannot be ended from its own list.
- Disk graph shows used disk capacity, not real-time disk I/O.
