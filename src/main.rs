#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use std::{
    collections::{HashMap, VecDeque},
    sync::mpsc::{self, Receiver, Sender},
    thread,
    time::Duration,
};

use eframe::egui;
use sysinfo::{Disks, Networks, Pid, ProcessRefreshKind, System, UpdateKind};

const HISTORY_LIMIT: usize = 150;
const REFRESH_INTERVAL: Duration = Duration::from_millis(200);
const PROCESS_REFRESH_INTERVAL: Duration = Duration::from_millis(750);

#[derive(Clone, Debug)]
struct ProcessInfo {
    pid: u32,
    name: String,
    cpu: f32,
    memory: u64,
    status: String,
    executable: String,
}

#[derive(Clone, Debug)]
struct DiskInfo {
    name: String,
    mount_point: String,
    file_system: String,
    kind: String,
    total_space: u64,
    available_space: u64,
    removable: bool,
}

#[derive(Clone, Debug, Default)]
struct NetworkInfo {
    name: String,
    received_per_second: f64,
    transmitted_per_second: f64,
}

#[derive(Clone, Debug, Default)]
struct InfoRow {
    name: String,
    detail: String,
    status: String,
}

#[derive(Clone, Debug, Default)]
struct Metrics {
    cpu: f32,
    cpu_cores: Vec<f32>,
    memory: f32,
    disk_bytes_per_second: f64,
    network_bytes_per_second: f64,
}

#[derive(Clone, Debug, Default)]
struct Snapshot {
    metrics: Metrics,
    total_memory: u64,
    used_memory: u64,
    available_memory: u64,
    total_swap: u64,
    used_swap: u64,
    cpu_name: String,
    cpu_frequency_mhz: u64,
    logical_processors: usize,
    disks: Vec<DiskInfo>,
    networks: Vec<NetworkInfo>,
}

#[derive(Debug)]
enum WorkerMessage {
    Snapshot(Snapshot),
    Processes(Vec<ProcessInfo>),
    Lists {
        services: Vec<InfoRow>,
        startup_apps: Vec<InfoRow>,
        gpu_names: Vec<String>,
        physical_disks: Vec<InfoRow>,
    },
    Notice(String),
}

#[derive(Debug)]
enum WorkerCommand {
    EndTask(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Page {
    Performance,
    Processes,
    Services,
    Startup,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Component {
    Cpu,
    Memory,
    Disk(String),
    Network(String),
    Gpu(String),
}

struct TaskManagerApp {
    page: Page,
    component: Component,
    search: String,
    snapshot: Snapshot,
    processes: Vec<ProcessInfo>,
    services: Vec<InfoRow>,
    startup_apps: Vec<InfoRow>,
    gpu_names: Vec<String>,
    physical_disks: Vec<InfoRow>,
    gpu_detection_complete: bool,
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
                let (services, startup_apps, gpu_names, physical_disks) = collect_windows_lists();
                let _ = list_sender.send(WorkerMessage::Lists {
                    services,
                    startup_apps,
                    gpu_names,
                    physical_disks,
                });
            })
            .expect("failed to start Windows lists thread");

        Self {
            page: Page::Performance,
            component: Component::Cpu,
            search: String::new(),
            snapshot: Snapshot::default(),
            processes: Vec::new(),
            services: vec![loading_row()],
            startup_apps: vec![loading_row()],
            gpu_names: Vec::new(),
            physical_disks: Vec::new(),
            gpu_detection_complete: false,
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
                    self.history.push_back(snapshot.metrics.clone());
                    if self.history.len() > HISTORY_LIMIT {
                        self.history.pop_front();
                    }
                    self.snapshot = snapshot;
                }
                WorkerMessage::Processes(processes) => self.processes = processes,
                WorkerMessage::Lists {
                    services,
                    startup_apps,
                    gpu_names,
                    physical_disks,
                } => {
                    self.services = services;
                    self.startup_apps = startup_apps;
                    self.gpu_names = gpu_names;
                    self.physical_disks = physical_disks;
                    self.gpu_detection_complete = true;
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
                    ui.label(format!("{} processes", self.processes.len()));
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
                    (Page::Processes, "Processes"),
                    (Page::Performance, "Performance"),
                    (Page::Startup, "Startup apps"),
                    (Page::Services, "Services"),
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
                ui.separator();
                ui.label("Performance");
                for (component, label) in self.component_choices() {
                    if ui
                        .add_sized(
                            [ui.available_width(), 30.0],
                            egui::SelectableLabel::new(self.component == component, label),
                        )
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                    {
                        self.component = component;
                        self.page = Page::Performance;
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
            Page::Performance => self.show_performance(ui),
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
    fn component_choices(&self) -> Vec<(Component, String)> {
        let mut choices = vec![
            (
                Component::Cpu,
                format!(
                    "CPU  {}",
                    nonempty(&self.snapshot.cpu_name, "Detecting CPU")
                ),
            ),
            (Component::Memory, "Memory".to_owned()),
        ];
        choices.extend(self.snapshot.disks.iter().map(|disk| {
            (
                Component::Disk(disk.mount_point.clone()),
                format!("Disk  {}", disk.mount_point),
            )
        }));
        choices.extend(self.snapshot.networks.iter().map(|network| {
            (
                Component::Network(network.name.clone()),
                format!("Network  {}", network.name),
            )
        }));
        choices.extend(
            self.gpu_names
                .iter()
                .map(|gpu| (Component::Gpu(gpu.clone()), format!("GPU  {gpu}"))),
        );
        if self.gpu_names.is_empty() {
            choices.push((
                Component::Gpu("GPU name unavailable".to_owned()),
                format!(
                    "GPU  {}",
                    if self.gpu_detection_complete {
                        "Name unavailable"
                    } else {
                        "Detecting device name"
                    }
                ),
            ));
        }
        choices
    }

    fn snapshot_cpu_cores(&self) -> impl Iterator<Item = f32> + '_ {
        self.history
            .back()
            .map(|metrics| metrics.cpu_cores.iter().copied())
            .into_iter()
            .flatten()
    }

    fn show_performance(&self, ui: &mut egui::Ui) {
        let title = match &self.component {
            Component::Cpu => "CPU",
            Component::Memory => "Memory",
            Component::Disk(name) => name,
            Component::Network(name) => name,
            Component::Gpu(name) => name,
        };
        ui.horizontal(|ui| {
            ui.heading(title);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(format!(
                    "{} logical processors",
                    self.snapshot.logical_processors
                ));
            });
        });
        ui.separator();

        match &self.component {
            Component::Cpu => {
                ui.label(nonempty(
                    &self.snapshot.cpu_name,
                    "CPU name is not available yet",
                ));
                ui.add_space(8.0);
                graph(
                    ui,
                    "CPU utilization",
                    &self.history,
                    |m| m.cpu as f64,
                    100.0,
                    "%",
                );
                ui.horizontal(|ui| {
                    metric_card(
                        ui,
                        "Utilization",
                        format!("{:.1}%", self.snapshot.metrics.cpu),
                    );
                    metric_card(
                        ui,
                        "Current speed",
                        format!("{:.2} GHz", self.snapshot.cpu_frequency_mhz as f64 / 1000.0),
                    );
                    metric_card(
                        ui,
                        "Logical processors",
                        self.snapshot.logical_processors.to_string(),
                    );
                });
                ui.add_space(12.0);
                ui.label("Logical processor utilization");
                egui::Grid::new("cpu_core_graphs")
                    .num_columns(4)
                    .spacing([8.0, 8.0])
                    .show(ui, |ui| {
                        for (index, cpu) in self.snapshot_cpu_cores().enumerate() {
                            small_cpu_graph(ui, &self.history, index, cpu);
                            if (index + 1) % 4 == 0 {
                                ui.end_row();
                            }
                        }
                    });
            }
            Component::Memory => {
                graph(
                    ui,
                    "Memory utilization",
                    &self.history,
                    |metrics| metrics.memory as f64,
                    100.0,
                    "%",
                );
                ui.horizontal(|ui| {
                    metric_card(ui, "In use", format_bytes(self.snapshot.used_memory));
                    metric_card(
                        ui,
                        "Available",
                        format_bytes(self.snapshot.available_memory),
                    );
                    metric_card(ui, "Total", format_bytes(self.snapshot.total_memory));
                    metric_card(
                        ui,
                        "Swap in use",
                        format!(
                            "{} / {}",
                            format_bytes(self.snapshot.used_swap),
                            format_bytes(self.snapshot.total_swap)
                        ),
                    );
                });
            }
            Component::Disk(mount_point) => {
                if let Some(disk) = self
                    .snapshot
                    .disks
                    .iter()
                    .find(|disk| &disk.mount_point == mount_point)
                {
                    ui.label(format!(
                        "{}  |  {}  |  {}  |  {}",
                        disk.name,
                        disk.file_system,
                        disk.kind,
                        if disk.removable { "Removable" } else { "Fixed" }
                    ));
                    if let Some(physical_disk) = self.physical_disks.iter().find(|physical| {
                        disk.mount_point
                            .chars()
                            .next()
                            .map(|letter| physical.name.eq_ignore_ascii_case(&format!("{letter}:")))
                            .unwrap_or(false)
                    }) {
                        ui.label(format!(
                            "Physical drive: {} ({})",
                            physical_disk.detail, physical_disk.status
                        ));
                    }
                    ui.add_space(8.0);
                    let disk_max = self
                        .history
                        .iter()
                        .map(|metrics| metrics.disk_bytes_per_second)
                        .fold(0.0_f64, f64::max)
                        .max(1.0);
                    graph(
                        ui,
                        "Total system disk I/O throughput",
                        &self.history,
                        |metrics| metrics.disk_bytes_per_second,
                        disk_max,
                        "B/s",
                    );
                    ui.horizontal(|ui| {
                        metric_card(
                            ui,
                            "Used",
                            format_bytes(disk.total_space.saturating_sub(disk.available_space)),
                        );
                        metric_card(ui, "Available", format_bytes(disk.available_space));
                        metric_card(ui, "Capacity", format_bytes(disk.total_space));
                    });
                } else {
                    ui.label("Disk details are being collected.");
                }
            }
            Component::Network(adapter) => {
                if let Some(network) = self
                    .snapshot
                    .networks
                    .iter()
                    .find(|network| &network.name == adapter)
                {
                    ui.label(format!("Adapter: {}", network.name));
                    let network_max = self
                        .history
                        .iter()
                        .map(|metrics| metrics.network_bytes_per_second)
                        .fold(0.0_f64, f64::max)
                        .max(1.0);
                    graph(
                        ui,
                        "Total network throughput",
                        &self.history,
                        |metrics| metrics.network_bytes_per_second,
                        network_max,
                        "B/s",
                    );
                    ui.horizontal(|ui| {
                        metric_card(ui, "Receive rate", format_rate(network.received_per_second));
                        metric_card(ui, "Send rate", format_rate(network.transmitted_per_second));
                    });
                } else {
                    ui.label("Network adapter details are being collected.");
                }
            }
            Component::Gpu(name) => {
                if self.gpu_names.is_empty() && self.gpu_detection_complete {
                    ui.label("Windows did not return a graphics-adapter name.");
                } else {
                    ui.label(format!("Display adapter: {name}"));
                    ui.add_space(8.0);
                    ui.label("GPU utilization counters are not provided by sysinfo 0.30.");
                    ui.label("Model name is collected from Windows device information.");
                }
            }
        }
    }

    fn show_processes(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.heading("Processes");
        });
        ui.add_space(8.0);

        egui::ScrollArea::both().show(ui, |ui| {
            process_header(ui);
            ui.separator();
            let needle = self.search.to_lowercase();
            for process in self.processes.iter().filter(|process| {
                needle.is_empty()
                    || process.name.to_lowercase().contains(&needle)
                    || process.pid.to_string().contains(&needle)
                    || process.executable.to_lowercase().contains(&needle)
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
                    ui.add_sized(
                        [100.0, 22.0],
                        egui::Label::new(&process.status).truncate(true),
                    );
                    ui.add_sized(
                        [240.0, 22.0],
                        egui::Label::new(&process.executable).truncate(true),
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
        egui::ScrollArea::both().show(ui, |ui| {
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
        ui.add_sized(
            [100.0, 22.0],
            egui::Label::new(egui::RichText::new("Status").strong()),
        );
        ui.add_sized(
            [240.0, 22.0],
            egui::Label::new(egui::RichText::new("Executable").strong()),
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

fn small_cpu_graph(
    ui: &mut egui::Ui,
    history: &VecDeque<Metrics>,
    core_index: usize,
    current: f32,
) {
    ui.vertical(|ui| {
        ui.label(format!("CPU {core_index}  {current:.0}%"));
        let (rect, _) = ui.allocate_exact_size(egui::vec2(110.0, 62.0), egui::Sense::hover());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 2.0, ui.visuals().faint_bg_color);
        let graph_rect = rect.shrink(4.0);
        painter.line_segment(
            [
                egui::pos2(graph_rect.left(), graph_rect.center().y),
                egui::pos2(graph_rect.right(), graph_rect.center().y),
            ],
            egui::Stroke::new(1.0_f32, ui.visuals().widgets.noninteractive.bg_stroke.color),
        );
        if history.len() > 1 {
            let points: Vec<_> = history
                .iter()
                .enumerate()
                .filter_map(|(sample_index, metrics)| {
                    let usage = *metrics.cpu_cores.get(core_index)?;
                    let x = graph_rect.left()
                        + graph_rect.width() * sample_index as f32 / (HISTORY_LIMIT - 1) as f32;
                    let y =
                        graph_rect.bottom() - graph_rect.height() * usage.clamp(0.0, 100.0) / 100.0;
                    Some(egui::pos2(x, y))
                })
                .collect();
            painter.add(egui::Shape::line(
                points,
                egui::Stroke::new(1.5_f32, egui::Color32::from_rgb(77, 190, 225)),
            ));
        }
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

fn nonempty<'a>(value: &'a str, fallback: &'a str) -> &'a str {
    if value.trim().is_empty() {
        fallback
    } else {
        value
    }
}

fn collect_system(sender: Sender<WorkerMessage>, commands: Receiver<WorkerCommand>) {
    let mut system = System::new();
    system.refresh_cpu();
    system.refresh_memory();
    let total_memory = system.total_memory();
    let available_memory = system.available_memory();
    let used_memory = total_memory.saturating_sub(available_memory);
    let initial_snapshot = Snapshot {
        metrics: Metrics {
            cpu: system.global_cpu_info().cpu_usage(),
            cpu_cores: system.cpus().iter().map(|cpu| cpu.cpu_usage()).collect(),
            memory: if total_memory == 0 {
                0.0
            } else {
                (used_memory as f64 / total_memory as f64 * 100.0) as f32
            },
            ..Metrics::default()
        },
        total_memory,
        used_memory,
        available_memory,
        total_swap: system.total_swap(),
        used_swap: system.used_swap(),
        cpu_name: system
            .cpus()
            .first()
            .map(|cpu| cpu.brand().trim().to_owned())
            .unwrap_or_default(),
        cpu_frequency_mhz: system.cpus().first().map_or(0, |cpu| cpu.frequency()),
        logical_processors: system.cpus().len(),
        ..Snapshot::default()
    };
    if sender
        .send(WorkerMessage::Snapshot(initial_snapshot))
        .is_err()
    {
        return;
    }
    system.refresh_processes_specifics(process_refresh_kind());
    if sender
        .send(WorkerMessage::Processes(collect_process_rows(&system)))
        .is_err()
    {
        return;
    }
    let mut disks = Disks::new_with_refreshed_list();
    let mut networks = Networks::new_with_refreshed_list();
    let mut previous_network_bytes = network_total(&networks);
    let mut previous_networks = network_counters(&networks);
    let mut previous_sample = std::time::Instant::now();
    let mut previous_disk_refresh = std::time::Instant::now();
    let mut previous_process_refresh = std::time::Instant::now();
    let mut previous_cpu_info_refresh = std::time::Instant::now();
    let mut disk_bytes_per_second = 0.0;
    let mut next_refresh = std::time::Instant::now();

    loop {
        if previous_disk_refresh.elapsed() >= Duration::from_secs(5) {
            disks.refresh();
            previous_disk_refresh = std::time::Instant::now();
        }
        if previous_cpu_info_refresh.elapsed() >= Duration::from_secs(5) {
            system.refresh_cpu();
            previous_cpu_info_refresh = std::time::Instant::now();
        } else {
            system.refresh_cpu_usage();
        }
        system.refresh_memory();
        networks.refresh();
        let process_elapsed = previous_process_refresh.elapsed().as_secs_f64().max(0.001);
        if process_elapsed >= PROCESS_REFRESH_INTERVAL.as_secs_f64() {
            system.refresh_processes_specifics(process_refresh_kind());
            let disk_bytes = system
                .processes()
                .values()
                .map(|process| {
                    let usage = process.disk_usage();
                    usage.read_bytes.saturating_add(usage.written_bytes)
                })
                .sum::<u64>();
            disk_bytes_per_second = disk_bytes as f64 / process_elapsed;
            previous_process_refresh = std::time::Instant::now();
            if sender
                .send(WorkerMessage::Processes(collect_process_rows(&system)))
                .is_err()
            {
                break;
            }
        }

        let current_network_bytes = network_total(&networks);
        let elapsed = previous_sample.elapsed().as_secs_f64().max(0.001);
        let network_bytes_per_second =
            current_network_bytes.saturating_sub(previous_network_bytes) as f64 / elapsed;
        previous_network_bytes = current_network_bytes;
        previous_sample = std::time::Instant::now();
        let current_networks = network_counters(&networks);
        let network_details = current_networks
            .iter()
            .map(|(name, (received, transmitted))| {
                let (old_received, old_transmitted) =
                    previous_networks.get(name).copied().unwrap_or_default();
                NetworkInfo {
                    name: name.clone(),
                    received_per_second: received.saturating_sub(old_received) as f64 / elapsed,
                    transmitted_per_second: transmitted.saturating_sub(old_transmitted) as f64
                        / elapsed,
                }
            })
            .collect();
        previous_networks = current_networks;

        let disk_details: Vec<_> = disks
            .iter()
            .map(|disk| DiskInfo {
                name: disk.name().to_string_lossy().into_owned(),
                mount_point: disk.mount_point().to_string_lossy().into_owned(),
                file_system: disk.file_system().to_string_lossy().into_owned(),
                kind: format!("{:?}", disk.kind()),
                total_space: disk.total_space(),
                available_space: disk.available_space(),
                removable: disk.is_removable(),
            })
            .collect();
        let total_memory = system.total_memory();
        let available_memory = system.available_memory();
        let used_memory = total_memory.saturating_sub(available_memory);
        let memory_usage = if total_memory == 0 {
            0.0
        } else {
            (used_memory as f64 / total_memory as f64 * 100.0) as f32
        };
        let first_cpu = system.cpus().first();
        let cpu_name = first_cpu
            .map(|cpu| cpu.brand().trim().to_owned())
            .unwrap_or_default();
        let cpu_frequency_mhz = first_cpu.map_or(0, |cpu| cpu.frequency());

        let snapshot = Snapshot {
            metrics: Metrics {
                cpu: system.global_cpu_info().cpu_usage(),
                cpu_cores: system.cpus().iter().map(|cpu| cpu.cpu_usage()).collect(),
                memory: memory_usage,
                disk_bytes_per_second,
                network_bytes_per_second,
            },
            total_memory,
            used_memory,
            available_memory,
            total_swap: system.total_swap(),
            used_swap: system.used_swap(),
            cpu_name,
            cpu_frequency_mhz,
            logical_processors: system.cpus().len(),
            disks: disk_details,
            networks: network_details,
        };
        if sender.send(WorkerMessage::Snapshot(snapshot)).is_err() {
            break;
        }

        next_refresh = (next_refresh.max(std::time::Instant::now())) + REFRESH_INTERVAL;
        let delay = next_refresh.saturating_duration_since(std::time::Instant::now());
        match commands.recv_timeout(delay) {
            Ok(command) => handle_command(command, &system, &sender),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
        while let Ok(command) = commands.try_recv() {
            handle_command(command, &system, &sender);
        }
    }
}

fn collect_process_rows(system: &System) -> Vec<ProcessInfo> {
    let mut processes: Vec<_> = system
        .processes()
        .iter()
        .map(|(pid, process)| ProcessInfo {
            pid: pid.as_u32(),
            name: process.name().to_owned(),
            cpu: process.cpu_usage(),
            memory: process.memory(),
            status: process.status().to_string(),
            executable: process
                .exe()
                .map(|path| path.to_string_lossy().into_owned())
                .unwrap_or_default(),
        })
        .collect();
    processes.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.pid.cmp(&b.pid))
    });
    processes
}

fn process_refresh_kind() -> ProcessRefreshKind {
    ProcessRefreshKind::new()
        .with_cpu()
        .with_memory()
        .with_disk_usage()
        .with_exe(UpdateKind::OnlyIfNotSet)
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

fn network_counters(networks: &Networks) -> HashMap<String, (u64, u64)> {
    networks
        .iter()
        .map(|(name, network)| {
            (
                name.clone(),
                (network.total_received(), network.total_transmitted()),
            )
        })
        .collect()
}

fn loading_row() -> InfoRow {
    InfoRow {
        name: "Loading...".to_owned(),
        ..InfoRow::default()
    }
}

fn page_title(page: Page) -> &'static str {
    match page {
        Page::Performance => "Performance",
        Page::Processes => "Processes",
        Page::Services => "Services",
        Page::Startup => "Startup apps",
    }
}

#[cfg(windows)]
fn collect_windows_lists() -> (Vec<InfoRow>, Vec<InfoRow>, Vec<String>, Vec<InfoRow>) {
    let services = run_powershell(
        "Get-Service | ForEach-Object { \"$($_.Name)`t$($_.DisplayName)`t$($_.Status)\" }",
    )
    .unwrap_or_else(|error| {
        vec![InfoRow {
            name: "Unavailable".to_owned(),
            detail: error.clone(),
            status: String::new(),
        }]
    });
    let startup_apps = run_powershell(
        "Get-CimInstance Win32_StartupCommand | ForEach-Object { \"$($_.Name)`t$($_.Location)`t$($_.Command)\" }",
    )
    .unwrap_or_else(|error| vec![InfoRow {
        name: "Unavailable".to_owned(),
        detail: error.clone(),
        status: String::new(),
    }]);
    let gpu_names = run_powershell(
        "Get-CimInstance Win32_VideoController | ForEach-Object { \"$($_.Name)`t$($_.DriverVersion)`t$($_.VideoProcessor)\" }",
    )
    .map(|rows| {
        rows.into_iter()
            .map(|row| row.name)
            .filter(|name| !name.is_empty())
            .collect()
    })
    .unwrap_or_default();
    let physical_disks = run_powershell(
        "Get-Partition | Where-Object DriveLetter | ForEach-Object { $drive = Get-Disk -Number $_.DiskNumber; \"$($_.DriveLetter):`t$($drive.FriendlyName)`t$($drive.BusType)\" }",
    )
    .unwrap_or_default();
    (services, startup_apps, gpu_names, physical_disks)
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
fn collect_windows_lists() -> (Vec<InfoRow>, Vec<InfoRow>, Vec<String>, Vec<InfoRow>) {
    let unavailable = |feature: &str| {
        vec![InfoRow {
            name: "Windows only".to_owned(),
            detail: format!("{feature} are collected on Windows."),
            status: String::new(),
        }]
    };
    (
        unavailable("Services"),
        unavailable("Startup apps"),
        Vec::new(),
        Vec::new(),
    )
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
