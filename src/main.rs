#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use std::{
    collections::VecDeque,
    sync::mpsc::{self, Receiver, Sender},
    thread,
    time::Duration,
};

use eframe::egui;
use sysinfo::{Disks, Networks, Pid, System};

const HISTORY_LIMIT: usize = 60;
const REFRESH_INTERVAL: Duration = Duration::from_millis(200);

#[derive(Clone, Debug)]
struct ProcessInfo {
    pid: u32,
    name: String,
    cpu: f32,
    memory: u64,
}

#[derive(Clone, Debug, Default)]
struct InfoRow {
    name: String,
    detail: String,
    status: String,
}

#[derive(Clone, Copy, Debug, Default)]
struct Metrics {
    cpu: f32,
    memory: f32,
    disk: f32,
    disk_bytes_per_second: f64,
    network_bytes_per_second: f64,
}

#[derive(Clone, Debug, Default)]
struct Snapshot {
    processes: Vec<ProcessInfo>,
    metrics: Metrics,
    total_memory: u64,
}

#[derive(Debug)]
enum WorkerMessage {
    Snapshot(Snapshot),
    Lists {
        services: Vec<InfoRow>,
        startup_apps: Vec<InfoRow>,
    },
    Notice(String),
}

#[derive(Debug)]
enum WorkerCommand {
    EndTask(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Page {
    Overview,
    Processes,
    Services,
    Startup,
}

struct TaskManagerApp {
    page: Page,
    search: String,
    snapshot: Snapshot,
    services: Vec<InfoRow>,
    startup_apps: Vec<InfoRow>,
    history: VecDeque<Metrics>,
    receiver: Receiver<WorkerMessage>,
    commands: Sender<WorkerCommand>,
    notice: Option<String>,
}

impl Default for TaskManagerApp {
    fn default() -> Self {
        let (message_sender, receiver) = mpsc::channel();
        let (commands, command_receiver) = mpsc::channel();
        let list_sender = message_sender.clone();
        thread::Builder::new()
            .name("system-monitor".to_owned())
            .spawn(move || collect_system(message_sender, command_receiver))
            .expect("failed to start system-monitor thread");
        thread::Builder::new()
            .name("windows-lists".to_owned())
            .spawn(move || {
                let (services, startup_apps) = collect_windows_lists();
                let _ = list_sender.send(WorkerMessage::Lists {
                    services,
                    startup_apps,
                });
            })
            .expect("failed to start Windows lists thread");

        Self {
            page: Page::Overview,
            search: String::new(),
            snapshot: Snapshot::default(),
            services: vec![loading_row()],
            startup_apps: vec![loading_row()],
            history: VecDeque::with_capacity(HISTORY_LIMIT),
            receiver,
            commands,
            notice: None,
        }
    }
}

impl eframe::App for TaskManagerApp {
    fn update(&mut self, context: &egui::Context, _frame: &mut eframe::Frame) {
        while let Ok(message) = self.receiver.try_recv() {
            match message {
                WorkerMessage::Snapshot(snapshot) => {
                    self.history.push_back(snapshot.metrics);
                    if self.history.len() > HISTORY_LIMIT {
                        self.history.pop_front();
                    }
                    self.snapshot = snapshot;
                }
                WorkerMessage::Lists {
                    services,
                    startup_apps,
                } => {
                    self.services = services;
                    self.startup_apps = startup_apps;
                }
                WorkerMessage::Notice(notice) => self.notice = Some(notice),
            }
        }

        egui::TopBottomPanel::top("header").show(context, |ui| {
            ui.horizontal(|ui| {
                ui.heading(page_title(self.page));
                ui.separator();
                ui.add(
                    egui::TextEdit::singleline(&mut self.search)
                        .hint_text("Search processes, PID...")
                        .desired_width(300.0),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(format!("{} processes", self.snapshot.processes.len()));
                });
            });
        });

        egui::SidePanel::left("navigation")
            .resizable(false)
            .default_width(170.0)
            .show(context, |ui| {
                ui.heading("Task Manager");
                ui.add_space(12.0);
                for (page, label) in [
                    (Page::Overview, "Performance"),
                    (Page::Processes, "Processes"),
                    (Page::Services, "Services"),
                    (Page::Startup, "Startup apps"),
                ] {
                    if ui
                        .add_sized(
                            [ui.available_width(), 34.0],
                            egui::SelectableLabel::new(self.page == page, label),
                        )
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                    {
                        self.page = page;
                    }
                }
            });

        egui::TopBottomPanel::bottom("status").show(context, |ui| {
            ui.horizontal(|ui| {
                if let Some(notice) = &self.notice {
                    ui.label(notice);
                    if ui.small_button("Dismiss").clicked() {
                        self.notice = None;
                    }
                } else {
                    ui.label("System information updates in the background");
                }
            });
        });

        egui::CentralPanel::default().show(context, |ui| match self.page {
            Page::Overview => self.show_overview(ui),
            Page::Processes => self.show_processes(ui),
            Page::Services => {
                self.show_rows(ui, "Services", &self.services, "Display name", "Status")
            }
            Page::Startup => self.show_rows(
                ui,
                "Startup apps",
                &self.startup_apps,
                "Location",
                "Command",
            ),
        });

        context.request_repaint_after(Duration::from_millis(50));
    }
}

impl TaskManagerApp {
    fn show_overview(&self, ui: &mut egui::Ui) {
        ui.heading("Performance");
        ui.add_space(8.0);

        let used_memory = (self.snapshot.total_memory as f64 * self.snapshot.metrics.memory as f64
            / 100.0) as u64;
        ui.horizontal(|ui| {
            metric_card(ui, "CPU", format!("{:.1}%", self.snapshot.metrics.cpu));
            metric_card(
                ui,
                "Memory",
                format!(
                    "{} / {}",
                    format_bytes(used_memory),
                    format_bytes(self.snapshot.total_memory)
                ),
            );
            metric_card(
                ui,
                "Disk capacity used",
                format!("{:.1}%", self.snapshot.metrics.disk),
            );
            metric_card(
                ui,
                "Network",
                format_rate(self.snapshot.metrics.network_bytes_per_second),
            );
        });
        ui.add_space(14.0);

        egui::Grid::new("performance_graphs")
            .num_columns(2)
            .spacing([16.0, 14.0])
            .show(ui, |ui| {
                graph(ui, "CPU usage", &self.history, |m| m.cpu as f64, 100.0, "%");
                graph(
                    ui,
                    "Memory usage",
                    &self.history,
                    |m| m.memory as f64,
                    100.0,
                    "%",
                );
                ui.end_row();
                let disk_max = self
                    .history
                    .iter()
                    .map(|m| m.disk_bytes_per_second)
                    .fold(0.0_f64, f64::max)
                    .max(1.0);
                graph(
                    ui,
                    "Disk activity",
                    &self.history,
                    |m| m.disk_bytes_per_second,
                    disk_max,
                    "B/s",
                );
                let network_max = self
                    .history
                    .iter()
                    .map(|m| m.network_bytes_per_second)
                    .fold(0.0_f64, f64::max)
                    .max(1.0);
                graph(
                    ui,
                    "Network throughput",
                    &self.history,
                    |m| m.network_bytes_per_second,
                    network_max,
                    "B/s",
                );
                ui.end_row();
            });
    }

    fn show_processes(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.heading("Processes");
        });
        ui.add_space(8.0);

        egui::ScrollArea::vertical().show(ui, |ui| {
            process_header(ui);
            ui.separator();
            let needle = self.search.to_lowercase();
            for process in self.snapshot.processes.iter().filter(|process| {
                needle.is_empty()
                    || process.name.to_lowercase().contains(&needle)
                    || process.pid.to_string().contains(&needle)
            }) {
                ui.horizontal(|ui| {
                    ui.add_sized(
                        [270.0, 22.0],
                        egui::Label::new(&process.name).truncate(true),
                    );
                    ui.add_sized([85.0, 22.0], egui::Label::new(process.pid.to_string()));
                    ui.add_sized(
                        [100.0, 22.0],
                        egui::Label::new(format!("{:.1}%", process.cpu)),
                    );
                    ui.add_sized(
                        [120.0, 22.0],
                        egui::Label::new(format_bytes(process.memory)),
                    );
                    let is_self = process.pid == std::process::id();
                    if ui
                        .add_enabled(!is_self, egui::Button::new("End task"))
                        .clicked()
                    {
                        if let Err(error) = self.commands.send(WorkerCommand::EndTask(process.pid))
                        {
                            self.notice = Some(format!("Could not send End Task request: {error}"));
                        } else {
                            self.notice = Some(format!("End Task requested for {}.", process.name));
                        }
                    }
                });
                ui.separator();
            }
        });
    }

    fn show_rows(
        &self,
        ui: &mut egui::Ui,
        title: &str,
        rows: &[InfoRow],
        second: &str,
        third: &str,
    ) {
        ui.heading(title);
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.add_sized(
                [220.0, 22.0],
                egui::Label::new(egui::RichText::new("Name").strong()),
            );
            ui.add_sized(
                [200.0, 22.0],
                egui::Label::new(egui::RichText::new(second).strong()),
            );
            ui.add_sized(
                [ui.available_width(), 22.0],
                egui::Label::new(egui::RichText::new(third).strong()),
            );
        });
        ui.separator();
        egui::ScrollArea::vertical().show(ui, |ui| {
            for row in rows {
                ui.horizontal(|ui| {
                    ui.add_sized([220.0, 22.0], egui::Label::new(&row.name).truncate(true));
                    ui.add_sized([200.0, 22.0], egui::Label::new(&row.detail).truncate(true));
                    ui.add_sized(
                        [ui.available_width(), 22.0],
                        egui::Label::new(&row.status).truncate(true),
                    );
                });
                ui.separator();
            }
        });
    }
}

fn process_header(ui: &mut egui::Ui) {
    ui.horizontal(|ui| {
        ui.add_sized(
            [270.0, 22.0],
            egui::Label::new(egui::RichText::new("Process name").strong()),
        );
        ui.add_sized(
            [85.0, 22.0],
            egui::Label::new(egui::RichText::new("PID").strong()),
        );
        ui.add_sized(
            [100.0, 22.0],
            egui::Label::new(egui::RichText::new("CPU").strong()),
        );
        ui.add_sized(
            [120.0, 22.0],
            egui::Label::new(egui::RichText::new("Memory").strong()),
        );
        ui.add_sized([74.0, 22.0], egui::Label::new(""));
    });
}

fn metric_card(ui: &mut egui::Ui, title: &str, value: String) {
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.set_min_width((ui.available_width() / 4.0).max(120.0));
        ui.label(title);
        ui.heading(value);
    });
}

fn graph(
    ui: &mut egui::Ui,
    title: &str,
    history: &VecDeque<Metrics>,
    value: impl Fn(&Metrics) -> f64,
    maximum: f64,
    unit: &str,
) {
    ui.vertical(|ui| {
        ui.label(title);
        let (rect, _) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), 150.0),
            egui::Sense::hover(),
        );
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 4.0, ui.visuals().faint_bg_color);
        let graph_rect = rect.shrink2(egui::vec2(8.0, 8.0));
        for i in 0..=3 {
            let y = graph_rect.top() + graph_rect.height() * i as f32 / 3.0;
            painter.line_segment(
                [
                    egui::pos2(graph_rect.left(), y),
                    egui::pos2(graph_rect.right(), y),
                ],
                egui::Stroke::new(1.0_f32, ui.visuals().widgets.noninteractive.bg_stroke.color),
            );
        }
        if history.len() > 1 {
            let points: Vec<_> = history
                .iter()
                .enumerate()
                .map(|(index, metrics)| {
                    let x = graph_rect.left()
                        + graph_rect.width() * index as f32 / (HISTORY_LIMIT - 1) as f32;
                    let normalized = (value(metrics) / maximum).clamp(0.0, 1.0) as f32;
                    egui::pos2(x, graph_rect.bottom() - graph_rect.height() * normalized)
                })
                .collect();
            painter.add(egui::Shape::line(
                points,
                egui::Stroke::new(2.0_f32, egui::Color32::from_rgb(77, 170, 255)),
            ));
        }
        if unit == "B/s" {
            let current = history.back().map(value).unwrap_or_default();
            painter.text(
                rect.right_top() + egui::vec2(-10.0, 5.0),
                egui::Align2::RIGHT_TOP,
                format_rate(current),
                egui::FontId::proportional(11.0),
                ui.visuals().text_color(),
            );
        }
    });
}

fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    format!("{value:.1} {}", UNITS[unit])
}

fn format_rate(bytes_per_second: f64) -> String {
    format!("{}/s", format_bytes(bytes_per_second.max(0.0) as u64))
}

fn collect_system(sender: Sender<WorkerMessage>, commands: Receiver<WorkerCommand>) {
    let mut system = System::new();
    system.refresh_cpu();
    system.refresh_memory();
    system.refresh_processes();
    let mut disks = Disks::new_with_refreshed_list();
    let mut networks = Networks::new_with_refreshed_list();
    let mut previous_network_bytes = network_total(&networks);
    let mut previous_sample = std::time::Instant::now();
    let mut previous_disk_refresh = std::time::Instant::now();

    loop {
        if previous_disk_refresh.elapsed() >= Duration::from_secs(5) {
            disks.refresh();
            previous_disk_refresh = std::time::Instant::now();
        }
        system.refresh_cpu();
        system.refresh_memory();
        system.refresh_processes();
        networks.refresh();

        let current_network_bytes = network_total(&networks);
        let elapsed = previous_sample.elapsed().as_secs_f64().max(0.001);
        let network_bytes_per_second =
            current_network_bytes.saturating_sub(previous_network_bytes) as f64 / elapsed;
        previous_network_bytes = current_network_bytes;
        previous_sample = std::time::Instant::now();

        let total_disk = disks.iter().map(|disk| disk.total_space()).sum::<u64>();
        let available_disk = disks.iter().map(|disk| disk.available_space()).sum::<u64>();
        let disk_usage = if total_disk == 0 {
            0.0
        } else {
            ((total_disk.saturating_sub(available_disk)) as f64 / total_disk as f64 * 100.0) as f32
        };
        let total_memory = system.total_memory();
        let memory_usage = if total_memory == 0 {
            0.0
        } else {
            (system.used_memory() as f64 / total_memory as f64 * 100.0) as f32
        };
        let disk_bytes = system
            .processes()
            .values()
            .map(|process| {
                let usage = process.disk_usage();
                usage.read_bytes.saturating_add(usage.written_bytes)
            })
            .sum::<u64>();
        let mut processes: Vec<_> = system
            .processes()
            .iter()
            .map(|(pid, process)| ProcessInfo {
                pid: pid.as_u32(),
                name: process.name().to_owned(),
                cpu: process.cpu_usage(),
                memory: process.memory(),
            })
            .collect();
        processes.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));

        let snapshot = Snapshot {
            processes,
            metrics: Metrics {
                cpu: system.global_cpu_info().cpu_usage(),
                memory: memory_usage,
                disk: disk_usage,
                disk_bytes_per_second: disk_bytes as f64 / elapsed,
                network_bytes_per_second,
            },
            total_memory,
        };
        if sender.send(WorkerMessage::Snapshot(snapshot)).is_err() {
            break;
        }

        match commands.recv_timeout(REFRESH_INTERVAL) {
            Ok(command) => handle_command(command, &system, &sender),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
        while let Ok(command) = commands.try_recv() {
            handle_command(command, &system, &sender);
        }
    }
}

fn handle_command(command: WorkerCommand, system: &System, sender: &Sender<WorkerMessage>) {
    match command {
        WorkerCommand::EndTask(pid) => {
            let result = match system.process(Pid::from_u32(pid)) {
                Some(process) if process.kill() => format!("Process {pid} was ended."),
                Some(_) => format!("Could not end process {pid}."),
                None => format!("Process {pid} is no longer running."),
            };
            let _ = sender.send(WorkerMessage::Notice(result));
        }
    }
}

fn network_total(networks: &Networks) -> u64 {
    networks
        .iter()
        .map(|(_, network)| {
            network
                .total_received()
                .saturating_add(network.total_transmitted())
        })
        .sum()
}

fn loading_row() -> InfoRow {
    InfoRow {
        name: "Loading...".to_owned(),
        ..InfoRow::default()
    }
}

fn page_title(page: Page) -> &'static str {
    match page {
        Page::Overview => "Performance",
        Page::Processes => "Processes",
        Page::Services => "Services",
        Page::Startup => "Startup apps",
    }
}

#[cfg(windows)]
fn collect_windows_lists() -> (Vec<InfoRow>, Vec<InfoRow>) {
    let services = run_powershell(
        "Get-Service | Select-Object -First 100 | ForEach-Object { \"$($_.Name)`t$($_.DisplayName)`t$($_.Status)\" }",
    )
    .unwrap_or_else(|error| vec![InfoRow {
        name: "Unavailable".to_owned(),
        detail: error.clone(),
        status: String::new(),
    }]);
    let startup_apps = run_powershell(
        "Get-CimInstance Win32_StartupCommand | Select-Object -First 100 | ForEach-Object { \"$($_.Name)`t$($_.Location)`t$($_.Command)\" }",
    )
    .unwrap_or_else(|error| vec![InfoRow {
        name: "Unavailable".to_owned(),
        detail: error.clone(),
        status: String::new(),
    }]);
    (services, startup_apps)
}

#[cfg(windows)]
fn run_powershell(command: &str) -> Result<Vec<InfoRow>, String> {
    use std::process::Command;

    let output = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", command])
        .output()
        .map_err(|error| format!("PowerShell could not start: {error}"))?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_owned());
    }
    let rows: Vec<_> = String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| {
            let mut columns = line.splitn(3, '\t');
            let name = columns.next()?.trim();
            if name.is_empty() {
                return None;
            }
            Some(InfoRow {
                name: name.to_owned(),
                detail: columns.next().unwrap_or_default().trim().to_owned(),
                status: columns.next().unwrap_or_default().trim().to_owned(),
            })
        })
        .collect();
    Ok(rows)
}

#[cfg(not(windows))]
fn collect_windows_lists() -> (Vec<InfoRow>, Vec<InfoRow>) {
    let unavailable = |feature: &str| {
        vec![InfoRow {
            name: "Windows only".to_owned(),
            detail: format!("{feature} are collected on Windows."),
            status: String::new(),
        }]
    };
    (unavailable("Services"), unavailable("Startup apps"))
}

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1100.0, 760.0])
            .with_min_inner_size([760.0, 560.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Rust Task Manager",
        options,
        Box::new(|creation_context| {
            creation_context.egui_ctx.set_visuals(egui::Visuals::dark());
            Box::<TaskManagerApp>::default()
        }),
    )
}
