//! EasyConnect — standalone native GPU desktop client (Light & Dark themes only).
//! Matches the approved aqua/teal glass desktop & mobile design system.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod explorer;
mod icons;
mod ipc_client;
mod model;
mod motion;
mod settings;
mod theme_bridge;

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use chrono::{DateTime, Local};
use connect_core::{Capability, DeviceOs, PermissionDecision, Visibility};
use connect_ipc::{IpcRequest, IpcResponse, PairStage, TransferStateDto};
use connect_theme::{Color, Palette};
use gpui_kit::assets::IconName as L;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::component::{Icon, TitleBar};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::icons::app_logo_image;
use crate::model::{
    ActiveTransferRow, ActivityDirectionFilter, ActivityStatusFilter, ActivityTimeFilter,
    AgentSnapshot, NavTab, SelectedSummary, TransferTracker, filter_history_full, format_bytes,
    os_label, progress_fraction, single_eligible_peer, state_label,
};
use crate::settings::{AppTheme, PerformanceProfile, StartupMode, UiSettings, VisibilityMode};
use crate::theme_bridge::{resolve_palette, to_hsla};

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn sync_component_theme(palette: Palette, cx: &mut App) {
    use gpui_kit::component::theme::{Theme, ThemeMode};
    let mode = if palette.dark {
        ThemeMode::Dark
    } else {
        ThemeMode::Light
    };
    Theme::change(mode, None, cx);
    Theme::update(cx, |t| {
        t.background = to_hsla(palette.window_bg);
        t.title_bar = to_hsla(palette.titlebar_bg);
        t.title_bar_border = to_hsla(palette.divider);
        t.foreground = to_hsla(palette.text);
        t.danger = rgb(0xC42B1C).into();
        t.danger_active = rgb(0xB3271A).into();
        t.danger_foreground = white();
    });
}

fn tab_icon(tab: NavTab) -> L {
    match tab {
        NavTab::Send => L::Send,
        NavTab::Activity => L::Activity,
        NavTab::ActiveTransfers => L::ArrowUpDown,
        NavTab::Devices => L::Laptop,
        NavTab::Settings => L::Settings,
    }
}

fn device_icon(os: DeviceOs) -> L {
    match os {
        DeviceOs::Android | DeviceOs::Ios => L::Smartphone,
        DeviceOs::Windows | DeviceOs::Linux | DeviceOs::Macos => L::Laptop,
        DeviceOs::Unknown => L::HardDrive,
    }
}

use icons::{Art, artwork};

fn backdrop(settings: &UiSettings) -> WindowBackgroundAppearance {
    if settings.performance_profile == PerformanceProfile::Eco {
        WindowBackgroundAppearance::Opaque
    } else if settings.frosted {
        WindowBackgroundAppearance::Blurred
    } else {
        WindowBackgroundAppearance::MicaBackdrop
    }
}

fn glass(dark: bool) -> Background {
    let (top, bottom) = if dark {
        (0x213440, 0x12222f)
    } else {
        (0xf3f8fd, 0xe5f1f9)
    };
    linear_gradient(
        155.,
        linear_color_stop(rgb(top), 0.),
        linear_color_stop(rgb(bottom), 1.),
    )
}

fn action_fill() -> Background {
    linear_gradient(
        180.,
        linear_color_stop(rgb(0x00beb1), 0.),
        linear_color_stop(rgb(0x007977), 1.),
    )
}

fn section(p: Palette, icon: L, title: &'static str) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(9.))
        .p(px(12.))
        .bg(glass(p.dark))
        .rounded(px(14.))
        .border_1()
        .border_color(to_hsla(p.border))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(12.))
                .border_b_1()
                .border_color(to_hsla(p.divider))
                .pb(px(8.))
                .font_weight(FontWeight::BOLD)
                .text_size(px(17.))
                .child(
                    Icon::new(icon)
                        .size(px(22.))
                        .text_color(to_hsla(p.focus_ring)),
                )
                .child(title),
        )
}

fn motion_enabled() -> bool {
    #[cfg(windows)]
    {
        use winreg::RegKey;
        let key = RegKey::predef(winreg::enums::HKEY_CURRENT_USER);
        if let Ok(desktop) = key.open_subkey(r"Control Panel\Desktop") {
            if let Ok(mask) = desktop.get_raw_value("UserPreferencesMask")
                && mask.bytes.get(4).is_some_and(|b| b & 2 == 0)
            {
                return false;
            }
        }
    }
    true
}

struct EasyConnectView {
    samples: std::collections::HashMap<String, (u64, std::time::Instant, f64, u64)>,
    pairing: Option<(String, PairStage)>,
    pair_busy: bool,
    rename_input: Option<(Option<String>, Entity<InputState>)>,
    motion: bool,
    last_tab: NavTab,
    slide: f32,
    tab: NavTab,
    ui_settings: UiSettings,
    palette: Palette,
    snapshot: AgentSnapshot,
    selected_peer: Option<String>,
    selected_files: SelectedSummary,
    tracker: TransferTracker,
    downloads: Vec<connect_ipc::LiveReceive>,
    received_generation: u64,
    opacity: Entity<SliderState>,
    highlight: Entity<SliderState>,
    search: Entity<InputState>,
    transfer_filter: usize,
    activity_detail: Option<String>,
    activity_dir: ActivityDirectionFilter,
    activity_time: ActivityTimeFilter,
    activity_status: ActivityStatusFilter,
    starting_agent: bool,
    explorer_enabled: bool,
    busy: bool,
    share_mode: bool,
    status_note: Option<String>,
}

impl EasyConnectView {
    fn new(
        initial_paths: Vec<PathBuf>,
        share_mode: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let ui_settings = UiSettings::load();
        let palette = resolve_palette(ui_settings.app_theme);
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search activity"));
        cx.observe(&search, |_, _, cx| cx.notify()).detach();
        let opacity = cx.new(|_| {
            SliderState::new()
                .min(50.)
                .max(100.)
                .step(1.)
                .default_value(ui_settings.opacity as f32)
        });
        let highlight = cx.new(|_| {
            SliderState::new()
                .min(0.)
                .max(100.)
                .step(1.)
                .default_value(ui_settings.highlight as f32)
        });
        for (state, is_opacity) in [(&opacity, true), (&highlight, false)] {
            cx.subscribe(state, move |view, _, event: &SliderEvent, cx| {
                let value = match event {
                    SliderEvent::Change(v) | SliderEvent::Release(v) => v.start() as u8,
                };
                if is_opacity {
                    view.ui_settings.opacity = value;
                } else {
                    view.ui_settings.highlight = value;
                }
                if matches!(event, SliderEvent::Release(_)) {
                    view.save_settings();
                }
                cx.notify();
            })
            .detach();
        }
        let mut view = Self {
            opacity,
            highlight,
            search,
            transfer_filter: 0,
            tab: NavTab::Send,
            last_tab: NavTab::Send,
            slide: 0.,
            motion: motion_enabled(),
            pairing: None,
            pair_busy: false,
            rename_input: None,
            samples: Default::default(),
            ui_settings,
            palette,
            snapshot: AgentSnapshot::default(),
            selected_peer: None,
            selected_files: SelectedSummary::from_paths(initial_paths),
            tracker: TransferTracker::default(),
            downloads: Vec::new(),
            received_generation: 0,
            activity_detail: None,
            activity_dir: ActivityDirectionFilter::All,
            activity_time: ActivityTimeFilter::Last7Days,
            activity_status: ActivityStatusFilter::All,
            starting_agent: false,
            explorer_enabled: explorer::is_registered(),
            busy: false,
            share_mode,
            status_note: None,
        };
        view.refresh_agent(cx);
        view.monitor(cx);
        view
    }

    fn set_theme(&mut self, theme: AppTheme, cx: &mut Context<Self>) {
        self.ui_settings.app_theme = theme;
        self.palette = resolve_palette(theme);
        sync_component_theme(self.palette, cx);
        let _ = self.ui_settings.save();
        cx.notify();
    }

    fn save_settings(&mut self) {
        let _ = self.ui_settings.save();
    }

    fn refresh_agent(&mut self, cx: &mut Context<Self>) {
        self.busy = true;
        let task = cx
            .background_executor()
            .spawn(async move { ipc_client::fetch_snapshot() });
        cx.spawn(async move |this, cx| {
            let snap = task.await;
            let _ = this.update(cx, |v, cx| {
                v.busy = false;
                if snap.online {
                    v.starting_agent = false;
                } else if !v.starting_agent && !v.snapshot.online {
                    v.start_agent(cx);
                } else {
                    v.starting_agent = false;
                }
                if snap.online
                    && !snap.peers.iter().any(|peer| {
                        peer.trusted && v.selected_peer.as_deref() == Some(&peer.id.to_string())
                    })
                {
                    v.selected_peer = None;
                }
                if v.selected_peer.is_none()
                    && let Some(only) = single_eligible_peer(&snap.peers)
                {
                    v.selected_peer = Some(only.id.to_string());
                } else if v.selected_peer.is_none()
                    && let Some(first) = snap.peers.first()
                    && first.trusted
                    && snap.peers.len() == 1
                {
                    v.selected_peer = Some(first.id.to_string());
                }
                for job in &snap.local_jobs {
                    if !v.tracker.contains(&job.transfer_id) {
                        let peer_name = snap
                            .peers
                            .iter()
                            .find(|p| p.id.as_str() == job.device_id)
                            .map(|p| p.name.clone())
                            .unwrap_or_else(|| "Device".into());
                        v.tracker.apply(ActiveTransferRow {
                            transfer_id: job.transfer_id.clone(),
                            operation_id: job.operation_id.clone(),
                            peer_name,
                            item_count: job.item_count as usize,
                            total_bytes: job.total_bytes,
                            bytes_done: 0,
                            state: TransferStateDto::Queued,
                            revision: job.revision,
                            error: None,
                        });
                    }
                }
                v.snapshot = snap;
                cx.notify();
            });
        })
        .detach();
    }

    fn pick_files(&mut self, folder: bool, cx: &mut Context<Self>) {
        let task = cx.background_executor().spawn(async move {
            let dlg = rfd::FileDialog::new();
            if folder {
                dlg.pick_folder().into_iter().collect::<Vec<_>>()
            } else {
                dlg.pick_files().unwrap_or_default()
            }
        });
        cx.spawn(async move |this, cx| {
            let picked = task.await;
            if !picked.is_empty() {
                let _ = this.update(cx, |v, cx| {
                    let mut all = v.selected_files.paths.clone();
                    all.extend(picked);
                    v.selected_files = SelectedSummary::from_paths(all);
                    v.status_note = None;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn pick_receive_dir(&mut self, cx: &mut Context<Self>) {
        let task = cx
            .background_executor()
            .spawn(async move { rfd::FileDialog::new().pick_folder() });
        cx.spawn(async move |this, cx| {
            if let Some(dir) = task.await {
                let _ = this.update(cx, |v, cx| {
                    v.ui_settings.receive_dir = dir.to_string_lossy().into_owned();
                    v.save_settings();
                    v.status_note = Some("Default receive folder updated.".into());
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn paste_clipboard(&mut self, cx: &mut Context<Self>) {
        let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) else {
            self.status_note = Some("Clipboard has no text to send.".into());
            cx.notify();
            return;
        };
        let Some(peer_id) = self.selected_peer.clone() else {
            self.status_note = Some("Select a paired device to send clipboard.".into());
            cx.notify();
            return;
        };
        let peer_addr = self
            .snapshot
            .peers
            .iter()
            .find(|p| p.id.to_string() == peer_id)
            .and_then(|p| p.last_addr.clone())
            .unwrap_or_default();
        if peer_addr.is_empty() {
            self.status_note = Some("Selected device has no cached address.".into());
            cx.notify();
            return;
        }
        if text.len() > 200_000 {
            self.status_note = Some("Clipboard text is too large. Send a file instead.".into());
            cx.notify();
            return;
        }
        self.status_note = Some("Sending clipboard…".into());
        cx.notify();
        let t = cx.background_executor().spawn(async move {
            ipc_client::request(&IpcRequest::SendClipboard {
                peer_id,
                addr: peer_addr,
                text,
                sensitive_hint: false,
            })
        });
        cx.spawn(async move |this, cx| {
            let result = t.await;
            let _ = this.update(cx, |v, cx| {
                v.status_note = Some(match result {
                    Ok(IpcResponse::Ok { .. }) => "Clipboard sent".into(),
                    Err(message) | Ok(IpcResponse::Error { message })
                        if message.contains("clipboard_receive") =>
                        "On the receiving phone, open Settings → Clipboard and enable Receive from this PC.".into(),
                    Err(message) | Ok(IpcResponse::Error { message }) => message,
                    _ => "Clipboard could not be delivered".into(),
                });
                cx.notify();
            });
        })
        .detach();
    }

    fn trigger_send(&mut self, cx: &mut Context<Self>) {
        let Some(peer_id) = self.selected_peer.clone() else {
            self.status_note = Some("Select a paired device first.".into());
            cx.notify();
            return;
        };
        if self.selected_files.is_empty() {
            self.status_note = Some("Choose files to send first.".into());
            cx.notify();
            return;
        }
        let paths: Vec<String> = self
            .selected_files
            .paths
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
        self.busy = true;
        self.status_note = Some("Queueing transfer…".into());
        cx.notify();

        let task = cx
            .background_executor()
            .spawn(async move { ipc_client::send_local_files(peer_id, paths) });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |v, cx| {
                v.busy = false;
                match res {
                    Ok(connect_ipc::IpcResponse::TransferQueued {
                        operation_id,
                        transfer_id,
                        revision,
                        ..
                    }) => {
                        let peer_name = v
                            .snapshot
                            .peers
                            .iter()
                            .find(|p| Some(p.id.to_string()) == v.selected_peer)
                            .map(|p| p.name.clone())
                            .unwrap_or_else(|| "Device".into());
                        let total = v.selected_files.total_bytes;
                        let cnt = v.selected_files.paths.len();
                        v.tracker.apply(ActiveTransferRow {
                            transfer_id,
                            operation_id,
                            peer_name,
                            item_count: cnt,
                            bytes_done: 0,
                            total_bytes: total,
                            state: connect_ipc::TransferStateDto::Queued,
                            revision,
                            error: None,
                        });
                        v.selected_files = SelectedSummary::from_paths(Vec::new());
                        v.status_note = None;
                        v.transfer_filter = 0;
                        v.tab = NavTab::ActiveTransfers;
                        v.refresh_agent(cx);
                    }
                    Ok(IpcResponse::Error { message }) => {
                        v.status_note = Some(format!("Could not send: {message}"));
                    }
                    Ok(_) => v.status_note = Some("Unexpected response from agent".into()),
                    Err(e) => {
                        v.status_note = Some(format!("Could not send: {e}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn start_agent(&mut self, cx: &mut Context<Self>) {
        if self.starting_agent {
            return;
        }
        match ipc_client::spawn_agent_listener(
            self.ui_settings.visibility_mode == VisibilityMode::Hidden,
        ) {
            Ok(()) => {
                self.starting_agent = true;
                self.status_note = None;
                cx.spawn(async move |this, cx| {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(650))
                        .await;
                    let _ = this.update(cx, |v, cx| v.refresh_agent(cx));
                })
                .detach();
            }
            Err(e) => {
                self.starting_agent = false;
                self.status_note = Some(e);
            }
        }
        cx.notify();
    }

    fn open_receive_folder(&mut self, cx: &mut Context<Self>) {
        let dir = self.ui_settings.receive_dir.clone();
        let _ = std::fs::create_dir_all(&dir);
        #[cfg(target_os = "windows")]
        {
            let _ = std::process::Command::new("explorer.exe").arg(&dir).spawn();
        }
        self.status_note = Some("Opened receive folder.".into());
        cx.notify();
    }

    fn copy_diagnostics(&mut self, cx: &mut Context<Self>) {
        let diag = format!(
            "EasyConnect UI v0.2.0\nTheme: {}\nAgent online: {}\nTrusted peers: {}\nActive transfers: {}\nProfile: {}\nStartup: {}\nVisibility: {}\nExplorer menu: {}\n(Redacted: no paths, names, keys, or IDs)",
            self.ui_settings.app_theme.label(),
            self.snapshot.online,
            self.snapshot.trusted_count,
            self.tracker.count(),
            self.ui_settings.performance_profile.label(),
            self.ui_settings.startup_mode.label(),
            self.ui_settings.visibility_mode.label(),
            if self.explorer_enabled { "on" } else { "off" },
        );
        cx.write_to_clipboard(ClipboardItem::new_string(diag));
        self.status_note = Some("Redacted diagnostics copied.".into());
        cx.notify();
    }

    fn monitor(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let mut tick = 0u32;
            loop {
                let Ok((rows, pairing, online, receiving)) = this.update(cx, |v, _| {
                    let pairing = v.pairing.as_ref().and_then(|(id, stage)| {
                        (!matches!(stage, PairStage::Finished { .. })).then(|| id.clone())
                    });
                    (v.tracker.active(), pairing, v.snapshot.online, !v.downloads.is_empty())
                }) else {
                    break;
                };
                let active = receiving || !rows.is_empty();
                let check_offers = !active || tick.is_multiple_of(5);
                tick = tick.wrapping_add(1);
                let delay = if active {
                    175
                } else if pairing.is_some() {
                    350
                } else {
                    600
                };
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(delay))
                    .await;
                if !online {
                    if tick.is_multiple_of(5) {
                        let _ = this.update(cx, |v, cx| {
                            if !v.busy && !v.starting_agent {
                                v.refresh_agent(cx)
                            }
                        });
                    }
                    continue;
                }
                let check_external = tick.is_multiple_of(if active { 12 } else { 4 });
                let (jobs, pair, offers, external, downloads) = cx
                    .background_executor()
                    .spawn(async move {
                        let mut jobs = Vec::new();
                        for row in rows {
                            if model::is_terminal(&row.state) {
                                continue;
                            }
                            if let Ok(IpcResponse::LocalSendState { state, sent, link_bps }) =
                                ipc_client::snapshot_read(&IpcRequest::LocalSendStatus {
                                    operation_id: row.operation_id.clone(),
                                })
                            {
                                jobs.push((row, state, sent, link_bps));
                            }
                        }
                        let pair = pairing.and_then(|session| {
                            ipc_client::snapshot_read(&IpcRequest::PairStatus { session }).ok()
                        });
                        let offers = check_offers.then(|| {
                            ipc_client::snapshot_read(&IpcRequest::ListPendingOffers {
                                request_id: ipc_client::req_id("watch"),
                            })
                        });
                        let external = check_external.then(||ipc_client::snapshot_read(&IpcRequest::ListLocalSends));
                        let downloads = ipc_client::snapshot_read(&IpcRequest::ListReceives);
                        (jobs, pair, offers, external, downloads)
                    })
                    .await;
                if this
                    .update(cx, |v, cx| {
                        if let Ok(IpcResponse::Receives { rows, generation }) = downloads {
                            if generation != v.received_generation && !v.busy {
                                v.received_generation = generation;
                                v.refresh_agent(cx);
                            }
                            if rows != v.downloads {
                                v.downloads = rows;
                                cx.notify();
                            }
                        }
                        if !v.busy && (matches!(&external,Some(Ok(IpcResponse::LocalSends { jobs })) if jobs.iter().any(|job|!v.tracker.contains(&job.transfer_id))) ||
                            matches!(external,Some(Err(_)))) {
                            v.refresh_agent(cx);
                        }
                        if let Some(Ok(IpcResponse::PendingOffers { offers, .. })) = offers
                            && offers != v.snapshot.pending_offers
                        {
                            v.snapshot.pending_offers = offers;
                            cx.notify();
                        }
                        if let Some(IpcResponse::PairState { session, stage }) = pair
                            && v.pairing.as_ref().is_some_and(|(id, current)| {
                                *id == session
                                    && !matches!(current, PairStage::Finished { .. })
                                    && !(matches!(current, PairStage::Confirmed)
                                        && matches!(stage, PairStage::Verify { .. }))
                            })
                        {
                            if matches!(stage, PairStage::Finished { .. }) {
                                v.refresh_agent(cx);
                            }
                            v.pairing = Some((session, stage));
                            cx.notify();
                        }
                        for (mut row, state, sent, link_bps) in jobs {
                            if !v.tracker.contains(&row.transfer_id) {
                                continue;
                            }
                            let previous = row.bytes_done;
                            row.bytes_done = sent.max(previous);
                            row.state = match state.as_str() {
                                "queued" => TransferStateDto::Queued,
                                "transferring" if sent == 0 => TransferStateDto::AwaitingApproval,
                                "transferring" => TransferStateDto::Transferring,
                                "completed" => {
                                    row.bytes_done = row.total_bytes;
                                    TransferStateDto::Completed
                                }
                                "cancelled" => TransferStateDto::Cancelled,
                                _ => TransferStateDto::Failed,
                            };
                            let id = row.transfer_id.clone();
                            let terminal = model::is_terminal(&row.state);
                            if !v.tracker.apply(row.clone()) {
                                continue;
                            }
                            if row.bytes_done != previous {
                                let now = std::time::Instant::now();
                                let elapsed = v
                                    .samples
                                    .get(&id)
                                    .map(|(_, time, _, _)| now.duration_since(*time).as_secs_f64())
                                    .unwrap_or_default();
                                let speed = if elapsed > 0.0 {
                                    (row.bytes_done - previous) as f64 / elapsed / 1e6
                                } else {
                                    0.0
                                };
                                let speed = match v.samples.get(&id) {
                                    Some((_, _, prior, _)) if *prior > 0. && !terminal => {
                                        let alpha = 1. - (-elapsed / 0.65).exp();
                                        prior + alpha * (speed - prior)
                                    }
                                    _ => speed,
                                };
                                v.samples.insert(id.clone(), (previous, now, speed, link_bps));
                            }
                            if terminal {
                                v.status_note = Some(match row.state {
                                    TransferStateDto::Completed => {
                                        format!("Sent to {}", row.peer_name)
                                    }
                                    TransferStateDto::Cancelled => "Transfer cancelled".into(),
                                    _ => "Transfer failed. Check Activity for details.".into(),
                                });
                                v.refresh_agent(cx);
                                cx.spawn(async move |this, cx| {
                                    cx.background_executor()
                                        .timer(std::time::Duration::from_millis(1300))
                                        .await;
                                    let _ = this.update(cx, |v, cx| {
                                        v.tracker.remove(&id);
                                        v.samples.remove(&id);
                                        cx.notify();
                                    });
                                })
                                .detach();
                            }
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }

    fn pair_action(&mut self, request: IpcRequest, cx: &mut Context<Self>) {
        self.tab = NavTab::Devices;
        if !self.snapshot.online {
            self.status_note = Some("Start EasyConnect to pair a device.".into());
            cx.notify();
            return;
        }
        if self.pair_busy {
            return;
        }
        self.pair_busy = true;
        self.status_note = None;
        let task = cx
            .background_executor()
            .spawn(async move { ipc_client::request(&request) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |v, cx| {
                v.pair_busy = false;
                match result {
                    Ok(IpcResponse::PairState { session, stage }) => {
                        v.pairing = Some((session, stage))
                    }
                    Ok(IpcResponse::Error { message }) | Err(message) => {
                        v.status_note = Some(message)
                    }
                    _ => v.status_note = Some("Unexpected response from agent".into()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn rename(
        &mut self,
        id: Option<String>,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = cx.new(|cx| InputState::new(window, cx).default_value(name));
        self.rename_input = Some((id, input));
        cx.notify();
    }

    fn change_device(&mut self, req: IpcRequest, message: &'static str, cx: &mut Context<Self>) {
        let task = cx
            .background_executor()
            .spawn(async move { ipc_client::request(&req) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |v, cx| {
                v.status_note = Some(match result {
                    Ok(IpcResponse::Ok { .. }) => {
                        v.rename_input = None;
                        v.refresh_agent(cx);
                        message.into()
                    }
                    Ok(IpcResponse::Error { message }) | Err(message) => message,
                    _ => "Change could not be saved".into(),
                });
                cx.notify();
            });
        })
        .detach();
    }

    fn render_pair(&self, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let mut panel = section(p, L::Link, "Pair device");
        if let Some((session, stage)) = &self.pairing {
            let id = session.clone();
            let cancel = self.pill_btn(
                ("cancel-pair", 0),
                "Cancel",
                false,
                cx.listener(move |v, _, _, cx| {
                    v.pair_action(
                        IpcRequest::DecidePair {
                            session: id.clone(),
                            accept: false,
                        },
                        cx,
                    )
                }),
            );
            let number = |value: String| {
                div()
                    .text_color(to_hsla(p.focus_ring))
                    .text_size(px(28.))
                    .font_weight(FontWeight::BOLD)
                    .child(value)
            };
            match stage {
                PairStage::Waiting {
                    code,
                    expires,
                    port,
                } => {
                    return panel
                        .child("Enter this code on your phone in Devices.")
                        .child(number(format!("{}   {}", &code[..4], &code[4..])))
                        .child(format!(
                            "Expires in {}s  ·  Manual port {}",
                            (expires - now_unix()).max(0),
                            port
                        ))
                        .child(div().flex().child(cancel));
                }
                PairStage::Verify { name, comparison } => {
                    let id = session.clone();
                    return panel
                        .child(format!("Does this number match on {name}?"))
                        .child(number(comparison.clone()))
                        .child(
                            div()
                                .flex()
                                .gap(px(8.))
                                .child(self.pill_btn(
                                    ("confirm-pair", 0),
                                    "Codes match",
                                    true,
                                    cx.listener(move |v, _, _, cx| {
                                        v.pair_action(
                                            IpcRequest::DecidePair {
                                                session: id.clone(),
                                                accept: true,
                                            },
                                            cx,
                                        )
                                    }),
                                ))
                                .child(cancel),
                        );
                }
                PairStage::Confirmed => {
                    return panel.child("Waiting for confirmation on your phone…");
                }
                PairStage::Finished { message } => panel = panel.child(message.clone()),
            }
        } else {
            panel = panel.child("Connect another device on the same Wi-Fi network.");
        }
        panel.child(div().flex().child(self.pill_btn(
            ("new-code", 0),
            "Create pairing code",
            true,
            cx.listener(|v, _, _, cx| v.pair_action(IpcRequest::StartPairing, cx)),
        )))
    }

    fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette;
        let active_count = self.tracker.count() + self.snapshot.pending_offers.len() + self.downloads.len();
        let logo_el: AnyElement = match app_logo_image() {
            Some(im) => img(im).size(px(46.)).rounded(px(8.)).into_any_element(),
            None => Icon::new(L::Send)
                .size(px(20.))
                .text_color(to_hsla(p.accent))
                .into_any_element(),
        };

        let mut nav = div().flex().flex_col().gap(px(7.)).child(
            div()
                .flex()
                .items_center()
                .gap(px(5.))
                .px(px(1.))
                .pb(px(18.))
                .child(div().child(logo_el).with_animation(
                    "logo-reveal",
                    Animation::new(std::time::Duration::from_millis(if self.motion {
                        520
                    } else {
                        1
                    })),
                    {
                        let motion = self.motion;
                        move |d, t| {
                            let remaining = if motion { (1. - t).powi(3) } else { 0. };
                            d.relative()
                                .left(px(-14. * remaining))
                                .opacity(1. - remaining)
                        }
                    },
                ))
                .child(
                    div()
                        .text_size(px(18.))
                        .font_weight(FontWeight::BOLD)
                        .text_color(to_hsla(p.text))
                        .child("EasyConnect"),
                ),
        );

        for &t in NavTab::ALL {
            let active = self.tab == t;
            let label = if t == NavTab::Send {
                "Send files"
            } else {
                t.label()
            };
            let badge = if t == NavTab::ActiveTransfers && active_count > 0 {
                Some(active_count)
            } else {
                None
            };
            nav =
                nav.child(
                    div()
                        .id(("nav", t as usize))
                        .flex()
                        .items_center()
                        .justify_between()
                        .px(px(12.))
                        .h(px(39.))
                        .rounded(px(12.))
                        .cursor_pointer()
                        .text_size(px(15.))
                        .text_color(to_hsla(if active {
                            if p.dark { p.text } else { p.accent }
                        } else {
                            p.text
                        }))
                        .when(active, |d| {
                            d.bg(to_hsla(p.selection))
                                .border_1()
                                .border_color(to_hsla(p.selection_border))
                                .font_weight(FontWeight::SEMIBOLD)
                        })
                        .hover(|s| s.bg(to_hsla(p.hover)))
                        .active(|s| s.opacity(motion::PRESS_OPACITY))
                        .on_click(cx.listener(move |v, _, _, cx| {
                            v.tab = t;
                            if !v.busy {
                                v.refresh_agent(cx);
                            }
                            cx.notify();
                        }))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(if badge.is_some() { 8. } else { 14. }))
                                .child(Icon::new(tab_icon(t)).size(px(21.)).text_color(to_hsla(
                                    if active { p.focus_ring } else { p.text },
                                )))
                                .child(label),
                        )
                        .when_some(badge, |d, n| {
                            d.child(
                                div()
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .ml(px(4.))
                                    .h(px(18.))
                                    .min_w(px(18.))
                                    .px(px(4.))
                                    .border_1()
                                    .border_color(to_hsla(p.selection_border))
                                    .rounded_full()
                                    .bg(to_hsla(p.accent))
                                    .text_size(px(10.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(to_hsla(p.accent_text))
                                    .child(if n > 99 { "99+".into() } else { n.to_string() }),
                            )
                        }),
                );
        }

        let dot_color = if self.snapshot.online {
            p.success
        } else {
            p.text_tertiary
        };
        let status_label = if self.snapshot.online {
            "Ready"
        } else if self.starting_agent {
            "Starting…"
        } else {
            "Offline"
        };

        div()
            .w(px(211.))
            .h_full()
            .flex()
            .flex_col()
            .justify_between()
            .bg(to_hsla(p.sidebar_bg))
            .border_r_1()
            .border_color(to_hsla(p.divider))
            .pl(px(12.))
            .pr(px(7.))
            .py(px(18.))
            .child(nav)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(6.))
                    .pt(px(10.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .w(px(8.))
                                    .h(px(8.))
                                    .rounded_full()
                                    .bg(to_hsla(dot_color)),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(to_hsla(p.text))
                                    .child(status_label),
                            ),
                    )
                    .child(
                        div()
                            .id("btn-refresh-icon")
                            .p(px(5.))
                            .rounded(px(7.))
                            .cursor_pointer()
                            .hover(|s| s.bg(to_hsla(p.hover)))
                            .on_click(cx.listener(|v, _, _, cx| v.refresh_agent(cx)))
                            .child(
                                Icon::new(L::RefreshCw)
                                    .size(px(13.))
                                    .text_color(to_hsla(p.text)),
                            ),
                    ),
            )
    }

    fn render_pending_offers(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.snapshot.pending_offers.is_empty() {
            return None;
        }
        let p = self.palette;
        let offer = self.snapshot.pending_offers[0].clone();
        let oid_accept = offer.offer_id.clone();
        let oid_decline = offer.offer_id.clone();

        let banner = div()
            .flex()
            .items_center()
            .justify_between()
            .p(px(14.))
            .mb(px(12.))
            .rounded(px(16.))
            .bg(glass(p.dark))
            .border_1()
            .border_color(to_hsla(p.accent))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child({
                        let dot = div().size(px(10.)).rounded_full().bg(to_hsla(p.accent));
                        if self.motion {
                            dot.with_animation(
                                ("offer-pulse", self.snapshot.pending_offers.len()),
                                Animation::new(std::time::Duration::from_millis(1400))
                                    .repeat()
                                    .with_easing(pulsating_between(0.35, 1.0)),
                                |el, a| el.opacity(a),
                            )
                            .into_any_element()
                        } else {
                            dot.into_any_element()
                        }
                    })
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(to_hsla(p.text))
                                    .child(format!("Incoming from {}", offer.peer_name)),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(to_hsla(p.text_secondary))
                                    .child(format!(
                                        "{} item(s) · {}",
                                        offer.item_count,
                                        format_bytes(offer.total_bytes)
                                    )),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .child(self.pill_btn(
                        ("btn-decline", 0),
                        "Decline",
                        false,
                        cx.listener(move |_, _, _, cx| {
                            let id = oid_decline.clone();
                            let t = cx
                                .background_executor()
                                .spawn(async move { ipc_client::decide_offer(id, false) });
                            cx.spawn(async move |this, cx| {
                                let result = t.await;
                                let _ = this.update(cx, |v, cx| {
                                    v.status_note = Some(match result {
                                        Ok(IpcResponse::OfferDecided { .. }) => {
                                            "Declined incoming transfer.".into()
                                        }
                                        Ok(IpcResponse::Error { message }) | Err(message) => {
                                            message
                                        }
                                        _ => "Could not update request".into(),
                                    });
                                    v.refresh_agent(cx);
                                });
                            })
                            .detach();
                            cx.notify();
                        }),
                    ))
                    .child(self.pill_btn(
                        ("btn-accept", 0),
                        "Accept",
                        true,
                        cx.listener(move |_, _, _, cx| {
                            let id = oid_accept.clone();
                            let t = cx
                                .background_executor()
                                .spawn(async move { ipc_client::decide_offer(id, true) });
                            cx.spawn(async move |this, cx| {
                                let result = t.await;
                                let _ = this.update(cx, |v, cx| {
                                    v.status_note = Some(match result {
                                        Ok(IpcResponse::OfferDecided { .. }) => {
                                            "Accepted incoming transfer.".into()
                                        }
                                        Ok(IpcResponse::Error { message }) | Err(message) => {
                                            message
                                        }
                                        _ => "Could not update request".into(),
                                    });
                                    v.refresh_agent(cx);
                                });
                            })
                            .detach();
                            cx.notify();
                        }),
                    )),
            );

        Some(motion::enter_rise(
            banner,
            ("offer-enter", self.snapshot.pending_offers.len()),
            self.motion,
            -8.0,
            motion::PANEL_MS,
        ))
    }

    fn render_send(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette;
        let mut root = div()
            .id("send-body")
            .min_h(px(0.))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(10.))
            .flex_1();

        if !self.snapshot.online {
            root = root.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(18.))
                    .py(px(12.))
                    .rounded(px(16.))
                    .bg(glass(p.dark))
                    .shadow_sm()
                    .border_1()
                    .border_color(to_hsla(p.border))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(12.))
                            .child(
                                Icon::new(L::Power)
                                    .size(px(18.))
                                    .text_color(to_hsla(p.accent)),
                            )
                            .child(
                                div()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(to_hsla(p.text))
                                    .child("Start EasyConnect to discover and receive files."),
                            ),
                    )
                    .child(self.pill_btn(
                        ("btn-start-agent", 0),
                        if self.starting_agent {
                            "Starting…"
                        } else {
                            "Start EasyConnect"
                        },
                        true,
                        cx.listener(|v, _, _, cx| v.start_agent(cx)),
                    )),
            );
        }

        // Main 2-column row matching Image 3.
        let hero_card = div()
            .id("drop-zone")
            .flex_1()
            .px(px(20.))
            .pb(px(16.))
            .rounded(px(18.))
            .bg(glass(p.dark))
            .shadow_sm()
            .border_1()
            .border_color(to_hsla(p.border))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(0.))
            .drag_over::<ExternalPaths>(move |s, _, _, _| {
                s.border_2()
                    .border_color(to_hsla(p.accent))
                    .bg(to_hsla(p.selection))
            })
            .on_drop(cx.listener(|v, paths: &ExternalPaths, _, cx| {
                let dropped: Vec<PathBuf> = paths.paths().to_vec();
                if !dropped.is_empty() {
                    let mut all = v.selected_files.paths.clone();
                    all.extend(dropped);
                    v.selected_files = SelectedSummary::from_paths(all);
                    v.status_note = None;
                    cx.notify();
                }
            }))
            .child(
                img(artwork(Art::Folder, p.dark))
                    .w_full()
                    .h(px(170.))
                    .object_fit(ObjectFit::Contain),
            )
            .child(
                div()
                    .w_full()
                    .py(px(10.))
                    .mb(px(14.))
                    .px(px(16.))
                    .rounded(px(14.))
                    .border_1()
                    .border_dashed()
                    .border_color(to_hsla(p.border))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(4.))
                    .child(
                        Icon::new(L::Download)
                            .size(px(30.))
                            .text_color(to_hsla(p.focus_ring)),
                    )
                    .child(
                        div()
                            .text_size(px(21.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(to_hsla(p.text))
                            .child("Drop files here"),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(to_hsla(p.text_secondary))
                            .child("or choose files, a folder, or paste from clipboard"),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(
                        div()
                            .id("btn-pick-files")
                            .px(px(32.))
                            .py(px(9.))
                            .rounded_full()
                            .bg(action_fill())
                            .border_t_1()
                            .border_color(to_hsla(Color::rgba(0x7CEEE0, 0.45)))
                            .text_size(px(16.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(to_hsla(p.accent_text))
                            .cursor_pointer()
                            .on_click(cx.listener(|v, _, _, cx| v.pick_files(false, cx)))
                            .child("Choose files"),
                    )
                    .child(
                        div()
                            .id("btn-pick-folder")
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .px(px(16.))
                            .py(px(9.))
                            .rounded_full()
                            .border_1()
                            .border_color(to_hsla(p.border))
                            .bg(to_hsla(p.tile_bg))
                            .text_size(px(14.))
                            .text_color(to_hsla(p.text))
                            .cursor_pointer()
                            .hover(|s| s.bg(to_hsla(p.tile_hover)))
                            .on_click(cx.listener(|v, _, _, cx| v.pick_files(true, cx)))
                            .child(
                                Icon::new(L::Folder)
                                    .size(px(19.))
                                    .text_color(to_hsla(p.focus_ring)),
                            )
                            .child("Choose folder"),
                    )
                    .child(
                        div()
                            .id("btn-clipboard")
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .px(px(16.))
                            .py(px(9.))
                            .rounded_full()
                            .border_1()
                            .border_color(to_hsla(p.border))
                            .bg(to_hsla(p.tile_bg))
                            .text_size(px(14.))
                            .text_color(to_hsla(p.text))
                            .cursor_pointer()
                            .hover(|s| s.bg(to_hsla(p.tile_hover)))
                            .on_click(cx.listener(|v, _, _, cx| v.paste_clipboard(cx)))
                            .child(
                                Icon::new(L::Clipboard)
                                    .size(px(19.))
                                    .text_color(to_hsla(p.focus_ring)),
                            )
                            .child("Clipboard"),
                    ),
            );

        let mut send_to = div()
            .w(relative(0.366))
            .id("send-peers")
            .overflow_y_scroll()
            .px(px(9.))
            .py(px(14.))
            .rounded(px(18.))
            .bg(glass(p.dark))
            .shadow_sm()
            .border_1()
            .border_color(to_hsla(p.border))
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                div()
                    .pl(px(8.))
                    .text_size(px(21.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(to_hsla(p.text))
                    .child("Send to"),
            );

        if self.snapshot.peers.is_empty() {
            send_to = send_to.child(
                div()
                    .p(px(16.))
                    .rounded(px(14.))
                    .bg(to_hsla(p.tile_bg))
                    .border_1()
                    .border_color(to_hsla(p.border))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        Icon::new(L::Smartphone)
                            .size(px(28.))
                            .text_color(to_hsla(p.accent)),
                    )
                    .child(
                        div()
                            .text_size(px(14.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(to_hsla(p.text))
                            .child("No paired devices"),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(to_hsla(p.text_secondary))
                            .child("Pair a device to get started."),
                    ),
            );
        } else {
            let mut sorted = self.snapshot.peers.clone();
            let favs = &self.ui_settings.favorite_peers;
            sorted.sort_by_key(|peer| !favs.contains(&peer.id.to_string()));
            for (idx, peer) in sorted.iter().enumerate() {
                let id_str = peer.id.to_string();
                let id_drop = id_str.clone();
                let is_fav = favs.contains(&id_str);
                let selected = self.selected_peer.as_deref() == Some(id_str.as_str());
                let state_text = if !peer.trusted {
                    "Revoked"
                } else if peer.online {
                    "Connected"
                } else if peer.last_addr.is_some() {
                    "Ready"
                } else {
                    "Offline"
                };
                send_to = send_to.child(
                    div()
                        .id(("peer", idx))
                        .flex()
                        .items_center()
                        .justify_between()
                        .px(px(10.))
                        .py(px(5.))
                        .flex_shrink_0()
                        .rounded(px(14.))
                        .bg(to_hsla(if selected { p.selection } else { p.tile_bg }))
                        .border_1()
                        .border_color(to_hsla(if selected {
                            p.selection_border
                        } else {
                            p.border
                        }))
                        .cursor_pointer()
                        .on_drop(cx.listener(move |v, paths: &ExternalPaths, _, cx| {
                            let dropped: Vec<PathBuf> = paths.paths().to_vec();
                            if !dropped.is_empty() {
                                v.selected_peer = Some(id_drop.clone());
                                v.selected_files = SelectedSummary::from_paths(dropped);
                                v.trigger_send(cx);
                            }
                        }))
                        .on_click(cx.listener(move |v, _, _, cx| {
                            v.selected_peer = Some(id_str.clone());
                            cx.notify();
                        }))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(10.))
                                .child(match peer.os {
                                    DeviceOs::Android | DeviceOs::Ios => {
                                        img(artwork(Art::Phone, p.dark))
                                            .w(px(51.))
                                            .h(px(70.))
                                            .into_any_element()
                                    }
                                    _ => Icon::new(device_icon(peer.os))
                                        .size(px(34.))
                                        .text_color(to_hsla(p.focus_ring))
                                        .into_any_element(),
                                })
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap(px(1.))
                                        .child(
                                            div()
                                                .text_size(px(17.))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(to_hsla(p.text))
                                                .truncate()
                                                .child(if is_fav {
                                                    format!("★ {}", peer.name)
                                                } else {
                                                    peer.name.clone()
                                                }),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(13.))
                                                .text_color(to_hsla(p.text_secondary))
                                                .child(format!(
                                                    "{} · {state_text}",
                                                    os_label(peer.os)
                                                )),
                                        ),
                                ),
                        )
                        .when(selected, |d| {
                            d.child(
                                div()
                                    .size(px(20.))
                                    .rounded_full()
                                    .bg(to_hsla(p.success))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(Icon::new(L::Check).size(px(12.)).text_color(to_hsla(
                                        if p.dark {
                                            Color::solid(0x061317)
                                        } else {
                                            Color::solid(0xFFFFFF)
                                        },
                                    ))),
                            )
                        }),
                );
            }
        }

        if !p.dark && !self.snapshot.peers.is_empty() {
            send_to = send_to.child(
                div()
                    .id("link-pair-another")
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .px(px(4.))
                    .pt(px(2.))
                    .cursor_pointer()
                    .text_size(px(12.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(to_hsla(p.accent))
                    .on_click(cx.listener(|v, _, _, cx| {
                        v.pair_action(IpcRequest::StartPairing, cx);
                    }))
                    .child(
                        Icon::new(L::Link)
                            .size(px(13.))
                            .text_color(to_hsla(p.accent)),
                    )
                    .child("Pair another device"),
            );
        }

        root = root.child(
            div()
                .flex()
                .h(px(351.))
                .flex_shrink_0()
                .gap(px(14.))
                .child(hero_card)
                .child(send_to),
        );

        if !p.dark || !self.selected_files.is_empty() {
            let mut table = div()
                .id("files-list")
                .flex_1()
                .min_h(px(55.))
                .overflow_y_scroll()
                .w_full()
                .rounded(px(14.))
                .bg(glass(p.dark))
                .shadow_sm()
                .border_1()
                .border_color(to_hsla(p.border))
                .px(px(16.))
                .py(px(10.))
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .pb(px(4.))
                        .border_b_1()
                        .border_color(to_hsla(p.divider))
                        .text_size(px(11.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(to_hsla(p.text_secondary))
                        .child("Name")
                        .child(div().flex().gap(px(48.)).child("Size").child("Type")),
                );

            for (idx, path) in self.selected_files.paths.iter().enumerate() {
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "item".into());
                let (size_s, type_s) = match std::fs::metadata(path) {
                    Ok(m) if m.is_dir() => ("—".into(), "Folder".into()),
                    Ok(m) => (
                        format_bytes(m.len()),
                        path.extension()
                            .map(|e| e.to_string_lossy().to_uppercase())
                            .unwrap_or_else(|| "File".into()),
                    ),
                    Err(_) => ("—".into(), "File".into()),
                };
                table = table.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .text_size(px(12.))
                        .text_color(to_hsla(p.text))
                        .child(div().flex_1().min_w(px(0.)).truncate().child(name))
                        .child(
                            div()
                                .flex()
                                .gap(px(48.))
                                .text_color(to_hsla(p.text_secondary))
                                .child(size_s)
                                .child(type_s)
                                .child(
                                    div()
                                        .id(("remove-file", idx))
                                        .cursor_pointer()
                                        .on_click(cx.listener(move |v, _, _, cx| {
                                            let mut paths = v.selected_files.paths.clone();
                                            if idx < paths.len() {
                                                paths.remove(idx);
                                                v.selected_files =
                                                    SelectedSummary::from_paths(paths);
                                                cx.notify();
                                            }
                                        }))
                                        .child(Icon::new(L::X).size(px(15.))),
                                ),
                        ),
                );
            }
            root = root.child(table);
        } else {
            root = root.child(div().flex_1());
        }

        // Bottom send bar matching Image 3.
        let target_name = self
            .selected_peer
            .as_deref()
            .and_then(|id| self.snapshot.peers.iter().find(|p| p.id.to_string() == id))
            .map(|p| p.name.clone());
        let can_send = self.snapshot.online
            && self.selected_peer.is_some()
            && !self.selected_files.is_empty()
            && !self.busy;
        let selection_text = if self.selected_files.is_empty() {
            "No files selected".to_string()
        } else if self.selected_files.size_known {
            format!(
                "{} file(s) · {}",
                self.selected_files.paths.len(),
                format_bytes(self.selected_files.total_bytes)
            )
        } else {
            format!("{} item(s) selected", self.selected_files.paths.len())
        };
        let send_label = match target_name {
            Some(n) => format!("Send to {n}"),
            None => "Send files".to_string(),
        };

        root = root.child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .px(px(16.))
                .py(px(10.))
                .rounded(px(14.))
                .bg(glass(p.dark))
                .shadow_sm()
                .border_1()
                .border_color(to_hsla(p.border))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .child(
                            Icon::new(L::File)
                                .size(px(15.))
                                .text_color(to_hsla(p.text_secondary)),
                        )
                        .child(
                            div()
                                .text_size(px(14.))
                                .text_color(to_hsla(p.text_secondary))
                                .child(selection_text),
                        )
                        .when(!self.selected_files.is_empty(), |d| {
                            d.child(
                                div()
                                    .id("btn-clear-files")
                                    .text_size(px(12.))
                                    .text_color(to_hsla(p.accent))
                                    .cursor_pointer()
                                    .on_click(cx.listener(|v, _, _, cx| {
                                        v.selected_files = SelectedSummary::from_paths(Vec::new());
                                        cx.notify();
                                    }))
                                    .child("Clear"),
                            )
                        }),
                )
                .child(
                    div()
                        .id("btn-send-primary")
                        .flex()
                        .items_center()
                        .gap(px(7.))
                        .px(px(20.))
                        .py(px(8.))
                        .rounded_full()
                        .bg(to_hsla(if can_send { p.accent } else { p.tile_hover }))
                        .text_size(px(14.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(to_hsla(if can_send {
                            p.accent_text
                        } else {
                            p.text_tertiary
                        }))
                        .when(can_send, |d| {
                            d.cursor_pointer()
                                .on_click(cx.listener(|v, _, _, cx| v.trigger_send(cx)))
                        })
                        .child(
                            Icon::new(L::Send)
                                .size(px(19.))
                                .text_color(to_hsla(if can_send {
                                    p.accent_text
                                } else {
                                    p.text_tertiary
                                })),
                        )
                        .child(send_label),
                ),
        );

        root
    }

    fn render_activity(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette;
        let filtered = filter_history_full(
            &self.snapshot.history,
            now_unix(),
            self.activity_dir,
            self.activity_time,
            self.activity_status,
        );

        let mut dir_pills = div().flex().gap(px(6.));
        for (idx, &d) in ActivityDirectionFilter::ALL.iter().enumerate() {
            dir_pills = dir_pills.child(self.pill_btn(
                ("act-dir", idx),
                d.label(),
                self.activity_dir == d,
                cx.listener(move |v, _, _, cx| {
                    v.activity_dir = d;
                    cx.notify();
                }),
            ));
        }

        let mut status_pills = div().flex().gap(px(6.));
        for (idx, &st) in ActivityStatusFilter::ALL.iter().enumerate() {
            status_pills = status_pills.child(self.pill_btn(
                ("act-st", idx),
                st.label(),
                self.activity_status == st,
                cx.listener(move |v, _, _, cx| {
                    v.activity_status = st;
                    cx.notify();
                }),
            ));
        }

        let mut time_pills = div().flex().gap(px(6.));
        for (idx, &tw) in ActivityTimeFilter::ALL.iter().enumerate() {
            time_pills = time_pills.child(self.pill_btn(
                ("act-time", idx),
                tw.label(),
                self.activity_time == tw,
                cx.listener(move |v, _, _, cx| {
                    v.activity_time = tw;
                    cx.notify();
                }),
            ));
        }

        let query = self.search.read(cx).value().to_lowercase();
        let mut list = div()
            .id("activity-list")
            .flex_1()
            .min_h(px(100.))
            .overflow_y_scroll()
            .rounded(px(14.))
            .bg(glass(p.dark))
            .border_1()
            .border_color(to_hsla(p.border));
        let mut last_day = None;
        let today = Local::now().date_naive();
        if filtered.is_empty() {
            list = list.child(
                div()
                    .p(px(18.))
                    .rounded(px(16.))
                    .bg(glass(p.dark))
                    .border_1()
                    .border_color(to_hsla(p.border))
                    .text_size(px(13.))
                    .text_color(to_hsla(p.text_secondary))
                    .child("No matching transfers"),
            );
        } else {
            for (idx, item) in filtered.iter().enumerate() {
                let is_send = item.direction.eq_ignore_ascii_case("send");
                let peer = self
                    .snapshot
                    .peers
                    .iter()
                    .find(|peer| peer.id.to_string() == item.peer_id)
                    .map(|peer| peer.name.clone())
                    .unwrap_or_else(|| "Unknown device".into());
                let status = if item.status == "ok" {
                    "Completed"
                } else {
                    item.status.as_str()
                };
                let direction = if is_send { "Sent to" } else { "Received from" };
                let size = format_bytes(item.total_bytes);
                if !format!("{peer} {status} {direction} {size} {}", item.transfer_id)
                    .to_lowercase()
                    .contains(&query)
                {
                    continue;
                }
                let Some(time) = DateTime::from_timestamp(item.completed_at_unix, 0)
                    .map(|t| t.with_timezone(&Local))
                else {
                    continue;
                };
                let day = time.date_naive();
                if last_day != Some(day) {
                    let label = match (today - day).num_days() {
                        0 => "Today".to_owned(),
                        1 => "Yesterday".to_owned(),
                        _ => time.format("%d %b").to_string(),
                    };
                    list = list.child(
                        div()
                            .bg(to_hsla(p.tile_bg))
                            .px(px(18.))
                            .py(px(8.))
                            .font_weight(FontWeight::BOLD)
                            .child(label),
                    );
                    last_day = Some(day);
                }
                let color = to_hsla(if item.status == "ok" {
                    p.success
                } else {
                    p.danger
                });
                let key = item.transfer_id.clone();
                let expanded = self.activity_detail.as_ref() == Some(&key);
                let details_peer = peer.clone();
                list = list.child(
                    div()
                        .id(("history-detail", idx))
                        .cursor_pointer()
                        .on_click(cx.listener(move |v, _, _, cx| {
                            v.activity_detail = (!expanded).then(|| key.clone());
                            cx.notify();
                        }))
                        .flex()
                        .items_center()
                        .px(px(18.))
                        .py(px(14.))
                        .gap(px(12.))
                        .border_b_1()
                        .border_color(to_hsla(p.divider))
                        .child(
                            Icon::new(L::File)
                                .size(px(24.))
                                .text_color(to_hsla(p.focus_ring)),
                        )
                        .child(div().w(relative(0.18)).flex().flex_col().child(if item.item_count == 1 {
                            "1 item".to_string()
                        } else {
                            format!("{} items", item.item_count)
                        }).child(div().text_size(px(12.)).text_color(to_hsla(p.focus_ring))
                            .child(if expanded { "Hide details" } else { "File details" })))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .child(direction)
                                .child(div().text_size(px(12.)).truncate().child(peer)),
                        )
                        .child(div().w(relative(0.18)).flex().flex_col().gap(px(3.)).child(size)
                            .when(item.status == "ok", |d| d.child(
                                div().text_size(px(12.)).text_color(to_hsla(p.text_secondary))
                                    .child(item.bytes_per_sec.map(|r| format!("Avg {:.1} MB/s", r as f64 / 1e6))
                                        .unwrap_or_else(|| "Speed unavailable".to_string()))
                            )))
                        .child(
                            div()
                                .w(relative(0.14))
                                .child(time.format("%I:%M %p").to_string()),
                        )
                        .child(
                            div()
                                .w(px(125.))
                                .flex()
                                .flex_col()
                                .items_start()
                                .child(
                                    div()
                                        .rounded_full()
                                        .px(px(10.))
                                        .py(px(3.))
                                        .border_1()
                                        .border_color(color)
                                        .text_color(color)
                                        .child(status.to_owned()),
                                )
                                .when_some(item.error.clone(), |d, error| {
                                    d.child(div().text_size(px(11.)).child(error))
                                }),
                        ),
                );
                if expanded {
                    let rate = item.bytes_per_sec.map(|n| format!("{:.1} MB/s", n as f64 / 1e6))
                        .unwrap_or_else(|| "Unavailable".into());
                    list = list.child(div().flex().flex_col().gap(px(5.)).px(px(54.)).py(px(12.))
                        .bg(to_hsla(p.tile_bg)).text_size(px(13.))
                        .child(format!("{direction} {details_peer}  ·  {}", time.format("%d %b %Y, %I:%M:%S %p")))
                        .child(format!("{} bytes  ·  Average speed  {rate}", item.total_bytes))
                        .when(item.item_count > 1, |d| d.child("Speed covers all items in this transfer.")));
                }
            }
            if last_day.is_none() {
                list = list.child(div().p(px(20.)).child("No matching transfers"));
            }
        }
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.))
            .gap(px(14.))
            .text_size(px(14.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(
                        div().flex_1().child(
                            Input::new(&self.search)
                                .prefix(Icon::new(L::Search))
                                .cleanable(true),
                        ),
                    )
                    .child(dir_pills),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(12.))
                    .child(status_pills)
                    .child(time_pills)
                    .child(self.pill_btn(
                        ("open-recv", 0),
                        "Open folder",
                        false,
                        cx.listener(|v, _, _, cx| v.open_receive_folder(cx)),
                    )),
            )
            .child(
                div()
                    .flex()
                    .gap(px(12.))
                    .px(px(18.))
                    .text_size(px(13.))
                    .child(div().w(px(24.)))
                    .child(div().w(relative(0.18)).child("Items"))
                    .child(div().flex_1().child("Direction"))
                    .child(div().w(relative(0.18)).child("Size / Speed"))
                    .child(div().w(relative(0.14)).child("Time"))
                    .child(div().w(px(125.)).child("Status")),
            )
            .child(list)
            .child(
                div()
                    .flex()
                    .justify_center()
                    .text_color(to_hsla(p.text_secondary))
                    .child("History is kept for 7 days."),
            )
    }

    fn render_active_transfers(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette;
        let mut filters = div().flex().gap(px(12.));
        for (i, label) in ["All", "Sending", "Receiving"].into_iter().enumerate() {
            filters = filters.child(self.pill_btn(
                ("active-filter", i),
                label,
                self.transfer_filter == i,
                cx.listener(move |v, _, _, cx| {
                    v.transfer_filter = i;
                    cx.notify();
                }),
            ));
        }
        let mut rows = self.tracker.active();

        // The local tracker owns outgoing jobs. Incoming offers come from the agent.
        if self.transfer_filter == 2 {
            rows.clear();
        }

        let mut col = div().flex().flex_col().gap(px(14.)).child(filters);
        if self.transfer_filter != 1 {
            for rx in &self.downloads {
                let fraction = (rx.received as f64 / rx.total.max(1) as f64).min(1.) as f32;
                let rate = rx.bytes_per_sec.filter(|r| *r > 0).map(|r| {
                    let seconds = rx.total.saturating_sub(rx.received).div_ceil(r);
                    if seconds == 0 { format!("{:.1} MB/s  ·  Verifying", r as f64 / 1e6) }
                    else { format!("{:.1} MB/s  ·  About {seconds} s left", r as f64 / 1e6) }
                }).unwrap_or_else(|| "Starting…".into());
                col = col.child(
                    div().flex().flex_col().gap(px(9.)).p(px(14.)).rounded(px(16.))
                        .bg(glass(p.dark)).border_1().border_color(to_hsla(p.accent))
                        .child(div().flex().items_center().gap(px(10.))
                            .child(Icon::new(L::Download).size(px(22.)).text_color(to_hsla(p.accent)))
                            .child(div().flex_1().min_w(px(0.)).truncate().font_weight(FontWeight::SEMIBOLD)
                                .child(format!("Receiving from {} · {} item(s)", rx.peer, rx.items)))
                            .child(div().text_size(px(14.)).font_weight(FontWeight::MEDIUM)
                                .text_color(to_hsla(p.focus_ring)).child(rate)))
                        .child(div().text_size(px(12.)).text_color(to_hsla(p.text_secondary))
                            .child(format!("{} of {}  ·  {:.0}%", format_bytes(rx.received), format_bytes(rx.total), fraction * 100.)))
                        .child(div().w_full().h(px(6.)).rounded_full().bg(to_hsla(p.tile_bg))
                            .child(div().h_full().w(relative(fraction)).rounded_full().bg(action_fill())))
                );
            }
            for offer in &self.snapshot.pending_offers {
                col = col.child(
                    section(p, L::Download, "Awaiting approval").child(offer.peer_name.clone()),
                );
            }
        }
        if rows.is_empty() && (self.transfer_filter == 1 || (self.snapshot.pending_offers.is_empty() && self.downloads.is_empty()))
        {
            col = col.child(
                div()
                    .p(px(18.))
                    .rounded(px(16.))
                    .bg(glass(p.dark))
                    .border_1()
                    .border_color(to_hsla(p.border))
                    .text_size(px(13.))
                    .text_color(to_hsla(p.text_secondary))
                    .child("No active transfers right now."),
            );
        } else {
            for (idx, row) in rows.iter().enumerate() {
                let frac = progress_fraction(row.bytes_done, row.total_bytes, &row.state);
                let can_cancel = !crate::model::is_terminal(&row.state);
                let cancel_id = row.transfer_id.clone();
                let sample = self.samples.get(&cancel_id);
                let start = sample
                    .map(|s| {
                        progress_fraction(s.0, row.total_bytes, &TransferStateDto::Transferring)
                    })
                    .unwrap_or(0.);
                let speed = sample.map(|s| s.2).unwrap_or_default();
                let motion = self.motion;
                let end = row.bytes_done;
                let label = if speed > 0. && can_cancel && end == row.total_bytes {
                    format!("{speed:.1} MB/s  ·  Verifying")
                } else if speed > 0. && can_cancel && end < row.total_bytes {
                    format!(
                        "{:.1} MB/s{}  ·  About {:.0} s left",
                        speed,
                        sample.filter(|s| s.3 > 0).map(|s| format!("  ·  {:.0} Mbps link", s.3 as f64 / 1e6)).unwrap_or_default(),
                        (row.total_bytes.saturating_sub(end) as f64 / 1e6 / speed).ceil()
                    )
                } else {
                    state_label(&row.state).to_owned()
                };
                col = col.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .p(px(14.))
                        .rounded(px(16.))
                        .bg(glass(p.dark))
                        .border_1()
                        .border_color(to_hsla(p.accent))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap(px(2.))
                                        .child(
                                            div()
                                                .text_size(px(13.))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(to_hsla(p.text))
                                                .child(format!(
                                                    "To {} · {} item(s)",
                                                    row.peer_name, row.item_count
                                                )),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(11.))
                                                .text_color(to_hsla(p.text_secondary))
                                                .child(format!(
                                                    "{} of {}   ·   {:.0}%",
                                                    format_bytes(row.bytes_done),
                                                    format_bytes(row.total_bytes),
                                                    frac * 100.
                                                )),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(8.))
                                        .child(
                                            div()
                                                .text_size(px(12.))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(to_hsla(p.accent))
                                                .child(label),
                                        )
                                        .when(can_cancel, |d| {
                                            d.child(self.pill_btn(
                                                ("cancel-tx", idx),
                                                "Cancel",
                                                false,
                                                cx.listener(move |v, _, _, cx| {
                                                    let id = cancel_id.clone();
                                                    let tx = id.clone();
                                                    let t =
                                                        cx.background_executor().spawn(
                                                            async move {
                                                                ipc_client::cancel_transfer(tx)
                                                            },
                                                        );
                                                    cx.spawn(async move |this, cx| {
                                                        let result = t.await;
                                                        let _ = this.update(cx, |v, cx| {
                                                            v.status_note = Some(match result {
                                                                Ok(IpcResponse::Ok { message }) => {
                                                                    v.tracker.remove(&id);
                                                                    v.samples.remove(&id);
                                                                    message
                                                                }
                                                                Ok(IpcResponse::Error {
                                                                    message,
                                                                })
                                                                | Err(message) => message,
                                                                _ => {
                                                                    "Could not cancel this transfer"
                                                                        .into()
                                                                }
                                                            });
                                                            v.refresh_agent(cx);
                                                        });
                                                    })
                                                    .detach();
                                                    v.status_note = Some("Cancelling…".into());
                                                    cx.notify();
                                                }),
                                            ))
                                        }),
                                ),
                        )
                        .child(
                            div()
                                .w_full()
                                .h(px(6.))
                                .rounded_full()
                                .bg(to_hsla(p.tile_bg))
                                .overflow_hidden()
                                .child(
                                    div()
                                        .h_full()
                                        .w(relative(frac))
                                        .rounded_full()
                                        .bg(action_fill())
                                        .with_animation(
                                            (
                                                "send-progress",
                                                (end as usize).wrapping_mul(37).wrapping_add(idx),
                                            ),
                                            Animation::new(std::time::Duration::from_millis(
                                                if motion { motion::PROGRESS_MS } else { 1 },
                                            ))
                                            .with_easing(ease_out_quint()),
                                            move |d, t| {
                                                d.w(relative(if motion {
                                                    start + (frac - start) * t
                                                } else {
                                                    frac
                                                }))
                                            },
                                        ),
                                ),
                        ),
                );
            }
        }
        col
    }

    fn render_devices(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette;
        let mut vis_row = div().flex().flex_wrap().gap(px(6.));
        for (idx, &vm) in VisibilityMode::ALL.iter().enumerate() {
            let active = self.ui_settings.visibility_mode == vm;
            vis_row = vis_row.child(self.pill_btn(
                ("vis", idx),
                vm.label(),
                active,
                cx.listener(move |v, _, _, cx| {
                    v.ui_settings.visibility_mode = vm;
                    v.save_settings();
                    let vis = match vm {
                        VisibilityMode::PairedOnly => Visibility::Trusted,
                        VisibilityMode::Everyone | VisibilityMode::Everyone10Min => {
                            Visibility::Pairing
                        }
                        VisibilityMode::Hidden => Visibility::Off,
                    };
                    let t = cx
                        .background_executor()
                        .spawn(async move { ipc_client::set_visibility(vis) });
                    cx.spawn(async move |this, cx| {
                        let _ = t.await;
                        let _ = this.update(cx, |v, cx| v.refresh_agent(cx));
                    })
                    .detach();
                    cx.notify();
                }),
            ));
        }

        let mut devices = section(p, L::Wifi, "Receiving visibility").child(vis_row);
        if let Some((id, input)) = &self.rename_input {
            let peer = id.clone();
            let editor = input.clone();
            devices = devices
                .child(if peer.is_some() {
                    "Local nickname"
                } else {
                    "This PC’s name"
                })
                .child(Input::new(input))
                .child(
                    div()
                        .flex()
                        .gap(px(8.))
                        .child(self.pill_btn(
                            ("save-name", 0),
                            "Save",
                            true,
                            cx.listener(move |v, _, _, cx| {
                                let name = editor.read(cx).value().to_string();
                                v.change_device(
                                    IpcRequest::RenameDevice {
                                        device_id: peer.clone(),
                                        name,
                                    },
                                    "Name saved",
                                    cx,
                                );
                            }),
                        ))
                        .child(self.pill_btn(
                            ("cancel-name", 0),
                            "Cancel",
                            false,
                            cx.listener(|v, _, _, cx| {
                                v.rename_input = None;
                                cx.notify();
                            }),
                        )),
                );
        } else {
            devices = devices.child(
                div()
                    .flex()
                    .gap(px(10.))
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .truncate()
                            .child(format!("This PC · {}", self.snapshot.device_name)),
                    )
                    .child(self.pill_btn(
                        ("rename-pc", 0),
                        "Rename",
                        false,
                        cx.listener(|v, _, window, cx| {
                            v.rename(None, v.snapshot.device_name.clone(), window, cx);
                        }),
                    )),
            );
        }
        let mut details = None;
        if self.snapshot.peers.is_empty() {
            devices = devices.child("No paired devices yet");
        }
        for (idx, peer) in self.snapshot.peers.iter().enumerate() {
            let id_fav = peer.id.to_string();
            let is_fav = self.ui_settings.favorite_peers.contains(&id_fav);
            let id_rename = peer.id.to_string();
            let name = peer.name.clone();
            let permission = self.snapshot.receive.get(&id_rename).copied();
            let id_allow = peer.id.to_string();
            let id_prompt = peer.id.to_string();
            let clip_id = peer.id.to_string();
            let clip_allowed = self.snapshot.easyclip.contains(&clip_id);
            let id_revoke = peer.id.to_string();
            let state = if !peer.trusted {
                "Revoked"
            } else if peer.online {
                "Connected"
            } else if peer.last_addr.is_some() {
                "Ready"
            } else {
                "Paired"
            };
            let id = peer.id.to_string();
            let selected = self.selected_peer.as_ref() == Some(&id);
            let illustration = || match peer.os {
                DeviceOs::Android | DeviceOs::Ios => img(artwork(Art::Phone, p.dark))
                    .w(px(47.))
                    .h(px(66.))
                    .into_any_element(),
                _ => Icon::new(device_icon(peer.os))
                    .size(px(32.))
                    .text_color(to_hsla(p.focus_ring))
                    .into_any_element(),
            };
            devices = devices.child(
                div()
                    .id(("device-choice", idx))
                    .flex()
                    .gap(px(14.))
                    .items_center()
                    .p(px(9.))
                    .rounded(px(12.))
                    .border_1()
                    .border_color(to_hsla(if selected {
                        p.selection_border
                    } else {
                        p.border
                    }))
                    .when(selected, |d| d.bg(to_hsla(p.selection)))
                    .cursor_pointer()
                    .on_click(cx.listener(move |v, _, _, cx| {
                        v.selected_peer = Some(id.clone());
                        cx.notify();
                    }))
                    .child(illustration())
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .child(
                                div()
                                    .truncate()
                                    .font_weight(FontWeight::BOLD)
                                    .child(peer.name.clone()),
                            )
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .child(format!("{} · {state}", os_label(peer.os))),
                            ),
                    ),
            );
            if !selected {
                continue;
            }
            details = Some(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(18.))
                    .p(px(14.))
                    .rounded(px(16.))
                    .bg(glass(p.dark))
                    .border_1()
                    .border_color(to_hsla(p.border))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(12.))
                            .child(illustration())
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.))
                                    .child(
                                        div()
                                            .text_size(px(14.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(to_hsla(p.text))
                                            .child(peer.name.clone()),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.))
                                            .text_color(to_hsla(p.text_secondary))
                                            .child(format!("{} · {}", os_label(peer.os), state)),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(14.))
                            .child(self.pill_btn(
                                ("fav", idx),
                                if is_fav { "★ Pinned" } else { "Pin" },
                                is_fav,
                                cx.listener(move |v, _, _, cx| {
                                    if let Some(pos) = v
                                        .ui_settings
                                        .favorite_peers
                                        .iter()
                                        .position(|x| x == &id_fav)
                                    {
                                        v.ui_settings.favorite_peers.remove(pos);
                                    } else {
                                        v.ui_settings.favorite_peers.push(id_fav.clone());
                                    }
                                    v.save_settings();
                                    cx.notify();
                                }),
                            ))
                            .child(self.pill_btn(
                                ("rename", idx),
                                "Rename device",
                                false,
                                cx.listener(move |v, _, w, cx| {
                                    v.rename(Some(id_rename.clone()), name.clone(), w, cx)
                                }),
                            ))
                            .child(self.pill_btn(
                                ("allow", idx),
                                "Auto-accept",
                                permission == Some(PermissionDecision::Allow),
                                cx.listener(move |v, _, _, cx| {
                                    v.change_device(
                                        IpcRequest::SetPermission {
                                            device_id: id_allow.clone(),
                                            capability: Capability::TransferReceive,
                                            decision: PermissionDecision::Allow,
                                        },
                                        "Auto-accept enabled for this device",
                                        cx,
                                    )
                                }),
                            ))
                            .child(self.pill_btn(
                                ("prompt", idx),
                                "Ask before receiving",
                                permission == Some(PermissionDecision::Prompt),
                                cx.listener(move |v, _, _, cx| {
                                    v.change_device(
                                        IpcRequest::SetPermission {
                                            device_id: id_prompt.clone(),
                                            capability: Capability::TransferReceive,
                                            decision: PermissionDecision::Prompt,
                                        },
                                        "Incoming files from this device now require approval",
                                        cx,
                                    )
                                }),
                            ))
                            .child(self.pill_btn(
                                ("easyclip", idx),
                                if clip_allowed {
                                    "EasyClip receiving · On"
                                } else {
                                    "Allow text in EasyClip"
                                },
                                clip_allowed,
                                cx.listener(move |v, _, _, cx| {
                                    v.change_device(
                                        IpcRequest::SetPermission {
                                            device_id: clip_id.clone(),
                                            capability: Capability::ClipboardReceive,
                                            decision: if clip_allowed {
                                                PermissionDecision::Deny
                                            } else {
                                                PermissionDecision::Allow
                                            },
                                        },
                                        if clip_allowed {
                                            "EasyClip receiving disabled"
                                        } else {
                                            "EasyClip receiving enabled for this device"
                                        },
                                        cx,
                                    )
                                }),
                            ))
                            .child(
                                div()
                                    .id(("revoke", idx))
                                    .px(px(12.))
                                    .py(px(6.))
                                    .rounded_full()
                                    .border_1()
                                    .border_color(to_hsla(p.danger))
                                    .text_size(px(11.))
                                    .text_color(to_hsla(p.danger))
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |v, _, _, cx| {
                                        let id = id_revoke.clone();
                                        let t = cx
                                            .background_executor()
                                            .spawn(async move { ipc_client::revoke_peer(id) });
                                        cx.spawn(async move |this, cx| {
                                            let _ = t.await;
                                            let _ = this.update(cx, |v, cx| v.refresh_agent(cx));
                                        })
                                        .detach();
                                        v.status_note = Some("Peer forgotten.".into());
                                        cx.notify();
                                    }))
                                    .child("Forget device"),
                            ),
                    ),
            );
        }
        let pair = self.render_pair(cx);
        let right = details.unwrap_or_else(|| {
            section(p, L::Laptop, "Device permissions")
                .child("Select a paired device to manage receiving permissions.")
        });
        div()
            .flex()
            .items_start()
            .gap(px(14.))
            .text_size(px(14.))
            .child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .gap(px(14.))
                    .child(devices)
                    .child(pair),
            )
            .child(div().flex_1().child(right))
    }

    fn render_settings(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette;

        // Strictly 2 themes: Light and Dark!
        let mut theme_row = div().flex().gap(px(8.));
        for (idx, &theme) in AppTheme::ALL.iter().enumerate() {
            theme_row = theme_row.child(self.pill_btn(
                ("app-theme", idx),
                theme.label(),
                self.ui_settings.app_theme == theme,
                cx.listener(move |v, _, _, cx| v.set_theme(theme, cx)),
            ));
        }

        let mut perf_row = div().flex().flex_wrap().gap(px(6.));
        for (idx, &pp) in PerformanceProfile::ALL.iter().enumerate() {
            perf_row = perf_row.child(self.pill_btn(
                ("perf", idx),
                pp.label(),
                self.ui_settings.performance_profile == pp,
                cx.listener(move |v, _, window, cx| {
                    v.ui_settings.performance_profile = pp;
                    window.set_background_appearance(backdrop(&v.ui_settings));
                    v.save_settings();
                    cx.notify();
                }),
            ));
        }

        let mut startup_row = div().flex().flex_wrap().gap(px(6.));
        for (idx, &sm) in StartupMode::ALL.iter().enumerate() {
            startup_row = startup_row.child(self.pill_btn(
                ("startup", idx),
                sm.label(),
                self.ui_settings.startup_mode == sm,
                cx.listener(move |v, _, _, cx| {
                    v.ui_settings.startup_mode = sm;
                    v.save_settings();
                    cx.notify();
                }),
            ));
        }

        let slider = |name: &'static str, state: &Entity<SliderState>, percent: u8| {
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .child(div().w(px(80.)).child(name))
                .child(
                    div().flex_1().child(
                        Slider::new(state)
                            .bg(to_hsla(p.focus_ring))
                            .text_color(white())
                            .accessibility_label(name),
                    ),
                )
                .child(div().w(px(44.)).child(format!("{percent}%")))
        };
        let appearance = section(p, L::Palette, "Appearance")
            .child(
                div()
                    .flex()
                    .justify_between()
                    .items_center()
                    .child("Theme")
                    .child(theme_row),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child("Glass style")
                    .child(
                        if self.ui_settings.performance_profile == PerformanceProfile::Eco {
                            div().child("Solid").into_any_element()
                        } else {
                            self.pill_btn(
                                ("glass", 0),
                                if self.ui_settings.frosted {
                                    "Frosted"
                                } else {
                                    "Adaptive"
                                },
                                false,
                                cx.listener(|v, _, win, cx| {
                                    v.ui_settings.frosted = !v.ui_settings.frosted;
                                    win.set_background_appearance(backdrop(&v.ui_settings));
                                    v.save_settings();
                                    cx.notify();
                                }),
                            )
                            .into_any_element()
                        },
                    ),
            )
            .child(slider(
                "Highlights",
                &self.highlight,
                self.ui_settings.highlight,
            ))
            .child(slider("Opacity", &self.opacity, self.ui_settings.opacity));
        let left = div()
            .flex_1()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(appearance)
            .child(
                section(p, L::Zap, "Performance")
                    .child("Transfer mode")
                    .child(perf_row),
            )
            .child(
                section(p, L::Folder, "Storage")
                    .child("Default receiving destination")
                    .child(
                        div()
                            .truncate()
                            .text_size(px(12.))
                            .child(self.ui_settings.receive_dir.clone()),
                    )
                    .child(div().flex().child(self.pill_btn(
                        ("recv-dir", 0),
                        "Change folder",
                        false,
                        cx.listener(|v, _, _, cx| v.pick_receive_dir(cx)),
                    ))),
            );
        let right = div()
            .flex_1()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(section(p, L::Power, "Startup behavior").child(startup_row))
            .child(
                section(p, L::Laptop, "Receiving visibility").child(div().flex().child(
                    self.pill_btn(
                        ("visibility", 0),
                        self.ui_settings.visibility_mode.label(),
                        false,
                        cx.listener(|v, _, _, cx| {
                            v.tab = NavTab::Devices;
                            cx.notify();
                        }),
                    ),
                )),
            )
            .child(
                section(p, L::Bell, "Notifications").child(div().flex().child(self.pill_btn(
                    ("sound", 0),
                    if self.ui_settings.completion_sound {
                        "Completion sound: On"
                    } else {
                        "Completion sound: Off"
                    },
                    self.ui_settings.completion_sound,
                    cx.listener(|v, _, _, cx| {
                        v.ui_settings.completion_sound = !v.ui_settings.completion_sound;
                        v.save_settings();
                        cx.notify();
                    }),
                ))),
            )
            .child(
                section(p, L::Puzzle, "Integration").child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(6.))
                        .child(self.pill_btn(
                            ("explorer-verb", 0),
                            if self.explorer_enabled {
                                "Explorer menu: On"
                            } else {
                                "Explorer menu: Off"
                            },
                            self.explorer_enabled,
                            cx.listener(|v, _, _, cx| {
                                let res = if v.explorer_enabled {
                                    explorer::unregister_current_user()
                                } else {
                                    explorer::register_current_user()
                                };
                                match res {
                                    Ok(()) => {
                                        v.explorer_enabled = explorer::is_registered();
                                        v.status_note = Some(if v.explorer_enabled {
                                            "Added 'Send with EasyConnect' to Explorer.".into()
                                        } else {
                                            "Removed Explorer menu entry.".into()
                                        });
                                    }
                                    Err(e) => v.status_note = Some(e),
                                }
                                cx.notify();
                            }),
                        ))
                        .child(self.pill_btn(
                            ("copy-diag", 0),
                            "Copy diagnostics",
                            false,
                            cx.listener(|v, _, _, cx| v.copy_diagnostics(cx)),
                        )),
                ),
            );
        div()
            .flex()
            .items_start()
            .gap(px(14.))
            .text_size(px(14.))
            .child(left)
            .child(right)
    }

    fn pill_btn(
        &self,
        id: (&'static str, usize),
        label: &'static str,
        active: bool,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> impl IntoElement {
        let p = self.palette;
        div()
            .id(id)
            .px(px(14.))
            .py(px(7.))
            .rounded_full()
            .border_1()
            .border_color(to_hsla(if active { p.accent } else { p.border }))
            .bg(if active { action_fill() } else { glass(p.dark) })
            .text_size(px(12.))
            .font_weight(if active {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::MEDIUM
            })
            .text_color(to_hsla(if active { p.accent_text } else { p.text }))
            .hover(move |s| {
                if active {
                    s.opacity(0.92)
                } else {
                    s.bg(to_hsla(p.hover))
                }
            })
            .active(|s| s.opacity(motion::PRESS_OPACITY))
            .cursor_pointer()
            .on_click(on_click)
            .child(label)
    }
}

impl Render for EasyConnectView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette;
        if self.tab != self.last_tab {
            self.slide = if (self.tab as usize) > self.last_tab as usize {
                1.
            } else {
                -1.
            };
            self.last_tab = self.tab;
        }
        let slide = if self.motion { self.slide } else { 0. };
        let title = match self.tab {
            NavTab::Send if self.share_mode => "Share with EasyConnect",
            NavTab::Send => "Send files",
            NavTab::Activity => "Activity",
            NavTab::ActiveTransfers => "Active Transfers",
            NavTab::Devices => "Devices",
            NavTab::Settings => "Settings",
        };
        let body: AnyElement = match self.tab {
            NavTab::Send => self.render_send(cx).into_any_element(),
            NavTab::Activity => self.render_activity(cx).into_any_element(),
            NavTab::ActiveTransfers => self.render_active_transfers(cx).into_any_element(),
            NavTab::Devices => self.render_devices(cx).into_any_element(),
            NavTab::Settings => self.render_settings(cx).into_any_element(),
        };

        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(to_hsla(Color::rgba(
                p.window_bg.rgb,
                if self.ui_settings.performance_profile == PerformanceProfile::Eco {
                    1.
                } else {
                    self.ui_settings.opacity as f32 / 100.
                },
            )))
            .text_color(to_hsla(p.text))
            .child(TitleBar::new())
            .child(
                div()
                    .min_h(px(0.))
                    .flex_1()
                    .w_full()
                    .flex()
                    .child(self.render_sidebar(cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .min_h(px(0.))
                            .h_full()
                            .flex()
                            .flex_col()
                            .px(px(14.))
                            .pt(px(11.))
                            .pb(px(18.))
                            .relative()
                            .child(
                                img(artwork(Art::Wave, p.dark))
                                    .opacity(self.ui_settings.highlight as f32 / 100.)
                                    .absolute()
                                    .left(relative(0.22))
                                    .top(px(-20.))
                                    .w(relative(0.59))
                                    .h(px(94.)),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .pb(px(16.))
                                    .child(
                                        div()
                                            .pl(px(12.))
                                            .text_size(px(35.))
                                            .line_height(px(44.))
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(to_hsla(p.text))
                                            .child(title),
                                    )
                                    .when(
                                        matches!(self.tab, NavTab::Send | NavTab::Devices),
                                        |d| {
                                            d.child(
                                                div()
                                                    .id("btn-pair-top")
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(8.))
                                                    .px(px(16.))
                                                    .py(px(8.))
                                                    .rounded(px(12.))
                                                    .bg(glass(p.dark))
                                                    .border_1()
                                                    .border_color(to_hsla(p.border))
                                                    .text_size(px(15.))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(to_hsla(p.text))
                                                    .cursor_pointer()
                                                    .hover(|s| s.bg(to_hsla(p.tile_hover)))
                                                    .on_click(cx.listener(|v, _, _, cx| {
                                                        v.pair_action(IpcRequest::StartPairing, cx);
                                                    }))
                                                    .child(
                                                        Icon::new(L::QrCode)
                                                            .size(px(22.))
                                                            .text_color(to_hsla(p.focus_ring)),
                                                    )
                                                    .child("Pair device"),
                                            )
                                        },
                                    ),
                            )
                            .when_some(self.render_pending_offers(cx), |d, el| d.child(el))
                            .child(
                                div()
                                    .id(("tab-body", self.tab as usize))
                                    .flex_1()
                                    .min_h(px(0.))
                                    .when(
                                        !matches!(self.tab, NavTab::Activity | NavTab::Send),
                                        |d| d.overflow_y_scroll(),
                                    )
                                    .flex()
                                    .flex_col()
                                    .child(motion::enter_slide_flex(
                                        body,
                                        ("tab-slide", self.tab as usize),
                                        self.motion,
                                        slide,
                                    )),
                            )
                            .when_some(self.status_note.clone(), |d, note| {
                                let note_key = note.len();
                                d.child(motion::enter_rise(
                                    div()
                                        .pt(px(8.))
                                        .text_size(px(11.))
                                        .text_color(to_hsla(p.text_secondary))
                                        .child(note),
                                    ("status-note-in", note_key),
                                    self.motion,
                                    5.0,
                                    motion::TOAST_MS,
                                ))
                            }),
                    ),
            )
            .with_animation(
                "app-entry",
                Animation::new(std::time::Duration::from_millis(if self.motion {
                    motion::PANEL_MS
                } else {
                    1
                }))
                .with_easing(ease_out_quint()),
                {
                    let motion = self.motion;
                    move |d, t| {
                        let rest = if motion { 1. - t } else { 0. };
                        d.opacity(1. - rest * 0.72).relative().top(px(10. * rest))
                    }
                },
            )
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let share_mode = args.first().map(|s| s == "--share").unwrap_or(false);
    let initial_paths: Vec<PathBuf> = if share_mode {
        args.into_iter().skip(1).map(PathBuf::from).collect()
    } else {
        Vec::new()
    };

    let initial_settings = UiSettings::load();
    let initial_palette = resolve_palette(initial_settings.app_theme);

    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            sync_component_theme(initial_palette, cx);
            let size_pair = if share_mode {
                (px(930.), px(610.))
            } else {
                (px(1040.), px(650.))
            };
            let bounds = Bounds::centered(None, size(size_pair.0, size_pair.1), cx);
            let paths = initial_paths.clone();
            let opts = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some("EasyConnect".into()),
                    appears_transparent: true,
                    ..Default::default()
                }),
                window_min_size: Some(size(px(920.), px(555.))),
                window_background: backdrop(&initial_settings),
                ..Default::default()
            };
            let _ = cx.open_window(opts, move |_window, cx| {
                cx.new(|cx| EasyConnectView::new(paths, share_mode, _window, cx))
            });
        });
}
