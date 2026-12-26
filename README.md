# Rust Task Manager

A lightweight Windows desktop task manager built with Rust, `eframe` 0.27, and `sysinfo` 0.30. It uses a dark, Task Manager-inspired layout, shows the first system snapshot without waiting for the periodic refresh, updates CPU, memory, and network information in the background every 200 ms, and refreshes the more expensive process list every 750 ms. Windows services, startup apps, and graphics-adapter names load separately so those queries do not pause the live process and performance views.

## Build and run

1. Install the Rust toolchain from [rustup.rs](https://rustup.rs/) on the build machine.
2. From this project directory, run:

   ```sh
   cargo run --release
   ```

The Windows release workflow can also be started from the GitHub **Actions** tab using **Build Windows release**. Download its `RustTaskManager` artifact and run `rust-task-manager.exe`; end users do not need Rust installed.

The app includes searchable processes with PID, CPU, memory, status, executable path, and End Task; named CPU and logical-processor graphs; memory and swap details; disk volumes and physical-drive models; network adapters with per-adapter send/receive rates; graphics-adapter names; and basic Windows services and startup-app lists. Services, startup entries, physical-drive models, and graphics-adapter names are Windows-specific.

## Notes

- End Task terminates a selected process immediately; the current task-manager process cannot be ended from its own list.
- Disk activity is estimated from process I/O counters across the system; it is not per-drive hardware activity. Disk capacity details refresh every five seconds.
- `sysinfo` does not expose GPU utilization, so the app reports the Windows graphics-adapter names but does not invent GPU usage readings.
