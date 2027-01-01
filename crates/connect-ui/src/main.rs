//! EasyConnect — standalone native GPU desktop client (GPUI + original teal/aqua glass).
//! Zero runtime dependency on EasySpace, zero cloud/account requirement, zero idle polling.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod explorer;
mod icons;
mod ipc_client;
mod model;
mod settings;
mod theme_bridge;

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use connect_core::{DeviceOs, Visibility};
use connect_theme::{BRAND_AQUA, BackdropPref, GlassMode, Palette, ThemePref};
use gpui_kit::assets::IconName as L;
use gpui_kit::component::{Icon, TitleBar};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::icons::app_logo_image;
use crate::model::{
    ActiveTransferRow, ActivityDirectionFilter, ActivityStatusFilter, ActivityTimeFilter,
    AgentSnapshot, NavTab, SelectedSummary, TransferTracker, filter_history_full, format_bytes,
    os_label, progress_fraction, single_eligible_peer, state_label,
};
use crate::settings::{PerformanceProfile, StartupMode, UiSettings, VisibilityMode};
use crate::theme_bridge::{to_hsla, window_background};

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
        t.background = transparent_black();
        t.title_bar = transparent_black();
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
        NavTab::Activity => L::Clock,
        NavTab::ActiveTransfers => L::Activity,
        NavTab::Devices => L::Monitor,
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

struct EasyConnectView {
    tab: NavTab,
    ui_settings: UiSettings,
    system_dark: bool,
    easyspace_accent: Option<u32>,
    palette: Palette,
    snapshot: AgentSnapshot,
    selected_peer: Option<String>,
    selected_files: SelectedSummary,
    tracker: TransferTracker,
    activity_dir: ActivityDirectionFilter,
    activity_time: ActivityTimeFilter,
    activity_status: ActivityStatusFilter,
    starting_agent: bool,
    explorer_enabled: bool,
    show_more_themes: bool,
    busy: bool,
    share_mode: bool,
    status_note: Option<String>,
}

impl EasyConnectView {
    fn new(initial_paths: Vec<PathBuf>, share_mode: bool, cx: &mut Context<Self>) -> Self {
        let mut ui_settings = UiSettings::load();
        let mut easyspace_accent = None;
        if ui_settings.theme.follow_easyspace
            && let Some(es) = connect_theme::read_easyspace_appearance()
        {
            if let Some(t) = es.theme {
                ui_settings.theme.pref = t;
            }
            if let Some(b) = es.backdrop {
                ui_settings.theme.backdrop = b;
            }
            if let Some(op) = es.opacity {
                ui_settings.theme.opacity = op;
            }
            easyspace_accent = es.accent_rgb;
        }
        let system_dark = true;
        let palette = ui_settings.theme.resolve(system_dark, easyspace_accent);
        let mut view = Self {
            tab: NavTab::Send,
            ui_settings,
            system_dark,
            easyspace_accent,
            palette,
            snapshot: AgentSnapshot::default(),
            selected_peer: None,
            selected_files: SelectedSummary::from_paths(initial_paths),
            tracker: TransferTracker::default(),
            activity_dir: ActivityDirectionFilter::All,
            activity_time: ActivityTimeFilter::Last7Days,
            activity_status: ActivityStatusFilter::All,
            starting_agent: false,
            explorer_enabled: explorer::is_registered(),
            show_more_themes: false,
            busy: false,
            share_mode,
            status_note: None,
        };
        view.refresh_agent(cx);
        view
    }

    fn apply_and_save_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.palette = self
            .ui_settings
            .theme
            .resolve(self.system_dark, self.easyspace_accent);
        let bg = window_background(
            self.ui_settings.theme.backdrop,
            self.ui_settings.theme.reduced_transparency,
            self.palette,
        );
        window.set_background_appearance(bg);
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
                }
                // Q05: Auto-preselect when exactly ONE eligible peer exists.
                if v.selected_peer.is_none()
                    && let Some(only) = single_eligible_peer(&snap.peers)
                {
                    v.selected_peer = Some(only.id.to_string());
                } else if v.selected_peer.is_none()
                    && let Some(first) = snap.peers.first()
                    && snap.peers.len() == 1
                {
                    v.selected_peer = Some(first.id.to_string());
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
                        v.status_note = Some("Transfer queued.".into());
                        v.tab = NavTab::ActiveTransfers;
                        v.refresh_agent(cx);
                    }
                    Ok(_) => {
                        v.selected_files = SelectedSummary::from_paths(Vec::new());
                        v.status_note = Some("Transfer queued.".into());
                        v.tab = NavTab::ActiveTransfers;
                        v.refresh_agent(cx);
                    }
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
        match ipc_client::spawn_agent_listener() {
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
            "EasyConnect UI v0.1.0\nAgent online: {}\nTrusted peers: {}\nActive transfers: {}\nProfile: {}\nStartup: {}\nVisibility: {}\nTheme: {} / {} / {}\nOpacity: {:.0}%\nExplorer verb: {}\n(Redacted: no paths, names, keys, or IDs)",
            self.snapshot.online,
            self.snapshot.trusted_count,
            self.tracker.count(),
            self.ui_settings.performance_profile.label(),
            self.ui_settings.startup_mode.label(),
            self.ui_settings.visibility_mode.label(),
            self.ui_settings.theme.pref.label(),
            self.ui_settings.theme.glass_mode.label(),
            self.ui_settings.theme.backdrop.label(),
            self.ui_settings.theme.opacity * 100.0,
            if self.explorer_enabled { "on" } else { "off" },
        );
        cx.write_to_clipboard(ClipboardItem::new_string(diag));
        self.status_note = Some("Redacted diagnostics copied to clipboard.".into());
        cx.notify();
    }

    fn launch_pair_invite_terminal(&mut self, cx: &mut Context<Self>) {
        let Ok(exe) = std::env::current_exe() else {
            return;
        };
        let Some(dir) = exe.parent() else {
            return;
        };
        #[cfg(target_os = "windows")]
        let agent = dir.join("easyconnect-agent.exe");
        #[cfg(not(target_os = "windows"))]
        let agent = dir.join("easyconnect-agent");
        if !agent.is_file() {
            self.status_note = Some("Agent binary not found next to UI.".into());
            cx.notify();
            return;
        }
        #[cfg(target_os = "windows")]
        {
            let _ = std::process::Command::new("cmd.exe")
                .args([
                    "/c",
                    "start",
                    "EasyConnect Pairing",
                    "cmd.exe",
                    "/k",
                    &format!("\"{}\" pair-invite --bind 0.0.0.0:44550", agent.display()),
                ])
                .spawn();
        }
        self.status_note = Some("Opened local pairing invite session (single-use, 120s).".into());
        cx.notify();
    }

    fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette;
        let active_count = self.tracker.count();
        let aqua = connect_theme::Color::solid(BRAND_AQUA);

        let mut nav = div().flex().flex_col().gap(px(4.));

        for &t in NavTab::ALL {
            let active = self.tab == t;
            let badge = if t == NavTab::ActiveTransfers && active_count > 0 {
                Some(active_count)
            } else {
                None
            };
            let btn = div()
                .id(("nav", t as usize))
                .flex()
                .items_center()
                .justify_between()
                .px(px(10.))
                .py(px(8.))
                .rounded(px(10.))
                .cursor_pointer()
                .text_size(px(13.))
                .text_color(to_hsla(if active { p.text } else { p.text_secondary }))
                .when(active, |d| {
                    d.bg(to_hsla(p.selection))
                        .border_1()
                        .border_color(to_hsla(p.selection_border))
                        .font_weight(FontWeight::MEDIUM)
                })
                .when(!active, |d| d.border_1().border_color(rgba(0x00000000)))
                .hover(|s| s.bg(to_hsla(p.hover)))
                .on_click(cx.listener(move |v, _, _, cx| {
                    v.tab = t;
                    cx.notify();
                }))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .child(
                            Icon::new(tab_icon(t))
                                .size(px(15.))
                                .text_color(to_hsla(if active {
                                    aqua
                                } else {
                                    p.text_secondary
                                })),
                        )
                        .child(t.label()),
                )
                .when_some(badge, |d, n| {
                    d.child(
                        div()
                            .px(px(6.))
                            .py(px(1.))
                            .rounded_full()
                            .bg(to_hsla(p.accent))
                            .text_size(px(10.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(to_hsla(p.accent_text))
                            .child(n.to_string()),
                    )
                });
            nav = nav.child(btn);
        }

        // Single connection indicator at bottom of sidebar (never duplicated top-right).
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
            .w(px(196.))
            .h_full()
            .flex()
            .flex_col()
            .justify_between()
            .bg(to_hsla(p.sidebar_bg))
            .border_r_1()
            .border_color(to_hsla(p.divider))
            .px(px(12.))
            .py(px(14.))
            .child(nav)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .pt(px(12.))
                    .px(px(6.))
                    .border_t_1()
                    .border_color(to_hsla(p.divider))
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
                                    .text_color(to_hsla(p.text_secondary))
                                    .child(status_label),
                            ),
                    )
                    .child(
                        div()
                            .id("btn-refresh-icon")
                            .p(px(5.))
                            .rounded(px(6.))
                            .cursor_pointer()
                            .hover(|s| s.bg(to_hsla(p.hover)))
                            .on_click(cx.listener(|v, _, _, cx| v.refresh_agent(cx)))
                            .child(
                                Icon::new(L::RefreshCw)
                                    .size(px(13.))
                                    .text_color(to_hsla(p.text_secondary)),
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

        Some(
            div()
                .flex()
                .items_center()
                .justify_between()
                .p(px(14.))
                .mb(px(14.))
                .rounded(px(self.ui_settings.theme.corner_radius))
                .bg(to_hsla(p.card_bg))
                .border_1()
                .border_color(to_hsla(p.accent))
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
                )
                .child(
                    div()
                        .flex()
                        .gap(px(8.))
                        .child(
                            div()
                                .id("btn-decline-offer")
                                .px(px(12.))
                                .py(px(6.))
                                .rounded(px(8.))
                                .border_1()
                                .border_color(to_hsla(p.border))
                                .text_size(px(12.))
                                .text_color(to_hsla(p.text))
                                .cursor_pointer()
                                .hover(|s| s.bg(to_hsla(p.hover)))
                                .on_click(cx.listener(move |v, _, _, cx| {
                                    let id = oid_decline.clone();
                                    let t = cx.background_executor().spawn(async move {
                                        ipc_client::decide_offer(id, false)
                                    });
                                    cx.spawn(async move |this, cx| {
                                        let _ = t.await;
                                        let _ = this.update(cx, |v, cx| v.refresh_agent(cx));
                                    })
                                    .detach();
                                    v.status_note = Some("Declined incoming transfer.".into());
                                    cx.notify();
                                }))
                                .child("Decline"),
                        )
                        .child(
                            div()
                                .id("btn-accept-offer")
                                .px(px(14.))
                                .py(px(6.))
                                .rounded(px(8.))
                                .bg(to_hsla(p.accent))
                                .text_size(px(12.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(to_hsla(p.accent_text))
                                .cursor_pointer()
                                .on_click(cx.listener(move |v, _, _, cx| {
                                    let id = oid_accept.clone();
                                    let t = cx.background_executor().spawn(async move {
                                        ipc_client::decide_offer(id, true)
                                    });
                                    cx.spawn(async move |this, cx| {
                                        let _ = t.await;
                                        let _ = this.update(cx, |v, cx| v.refresh_agent(cx));
                                    })
                                    .detach();
                                    v.status_note = Some("Accepted incoming transfer.".into());
                                    cx.notify();
                                }))
                                .child("Accept"),
                        ),
                )
                .into_any_element(),
        )
    }

    fn render_send(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette;
        let radius = px(self.ui_settings.theme.corner_radius);
        let aqua = connect_theme::Color::solid(BRAND_AQUA);
        let mut root = div().flex().flex_col().gap(px(16.)).flex_1();

        // Automatically collapse & remove this panel once the agent is online (§3.1).
        if !self.snapshot.online {
            root = root.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(18.))
                    .py(px(14.))
                    .rounded(radius)
                    .bg(to_hsla(p.card_bg))
                    .border_1()
                    .border_color(to_hsla(p.border))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(14.))
                            .child(
                                Icon::new(L::Power)
                                    .size(px(22.))
                                    .text_color(to_hsla(aqua)),
                            )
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
                                            .child("Connect to nearby devices"),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(12.))
                                            .text_color(to_hsla(p.text_secondary))
                                            .child("Start EasyConnect to discover and receive files."),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .id("btn-start-agent")
                            .px(px(16.))
                            .py(px(8.))
                            .rounded(px(9.))
                            .bg(to_hsla(p.accent))
                            .text_size(px(13.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(to_hsla(p.accent_text))
                            .cursor_pointer()
                            .on_click(cx.listener(|v, _, _, cx| v.start_agent(cx)))
                            .child(if self.starting_agent {
                                "Starting…"
                            } else {
                                "Start EasyConnect"
                            }),
                    ),
            );
        }

        // Two-column main area matching the approved layout.
        let drop_zone = div()
            .id("drop-zone")
            .flex_1()
            .min_h(px(240.))
            .p(px(16.))
            .rounded(radius)
            .bg(to_hsla(p.card_bg))
            .border_1()
            .border_color(to_hsla(p.border))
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
                div()
                    .size_full()
                    .rounded(px(10.))
                    .border_1()
                    .border_dashed()
                    .border_color(to_hsla(p.selection_border))
                    .bg(to_hsla(p.tile_bg))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(10.))
                    .child(
                        Icon::new(L::FolderOpen)
                            .size(px(40.))
                            .text_color(to_hsla(aqua)),
                    )
                    .child(
                        div()
                            .text_size(px(17.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(to_hsla(p.text))
                            .child(if self.selected_files.is_empty() {
                                "Drop files here".to_string()
                            } else if self.selected_files.size_known {
                                format!(
                                    "{} item(s) · {}",
                                    self.selected_files.paths.len(),
                                    format_bytes(self.selected_files.total_bytes)
                                )
                            } else {
                                format!("{} item(s) ready", self.selected_files.paths.len())
                            }),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(to_hsla(p.text_secondary))
                            .child("or choose files to send"),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(10.))
                            .pt(px(6.))
                            .child(
                                div()
                                    .id("btn-pick-files")
                                    .flex()
                                    .items_center()
                                    .gap(px(7.))
                                    .px(px(14.))
                                    .py(px(8.))
                                    .rounded(px(9.))
                                    .border_1()
                                    .border_color(to_hsla(p.border))
                                    .bg(to_hsla(p.tile_hover))
                                    .text_size(px(13.))
                                    .text_color(to_hsla(p.text))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(to_hsla(p.hover)))
                                    .on_click(cx.listener(|v, _, _, cx| v.pick_files(false, cx)))
                                    .child(
                                        Icon::new(L::File)
                                            .size(px(14.))
                                            .text_color(to_hsla(p.text)),
                                    )
                                    .child("Choose files"),
                            )
                            .child(
                                div()
                                    .id("btn-pick-folder")
                                    .flex()
                                    .items_center()
                                    .gap(px(7.))
                                    .px(px(14.))
                                    .py(px(8.))
                                    .rounded(px(9.))
                                    .border_1()
                                    .border_color(to_hsla(p.border))
                                    .bg(to_hsla(p.tile_hover))
                                    .text_size(px(13.))
                                    .text_color(to_hsla(p.text))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(to_hsla(p.hover)))
                                    .on_click(cx.listener(|v, _, _, cx| v.pick_files(true, cx)))
                                    .child(
                                        Icon::new(L::Folder)
                                            .size(px(14.))
                                            .text_color(to_hsla(p.text)),
                                    )
                                    .child("Choose folder"),
                            ),
                    ),
            );

        let mut send_to = div()
            .w(px(238.))
            .min_h(px(240.))
            .p(px(16.))
            .rounded(radius)
            .bg(to_hsla(p.card_bg))
            .border_1()
            .border_color(to_hsla(p.border))
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                div()
                    .text_size(px(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(to_hsla(p.text))
                    .child("Send to"),
            );

        if self.snapshot.peers.is_empty() {
            send_to = send_to.child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                Icon::new(L::Smartphone)
                                    .size(px(24.))
                                    .text_color(to_hsla(p.text_secondary)),
                            )
                            .child(
                                Icon::new(L::Laptop)
                                    .size(px(30.))
                                    .text_color(to_hsla(p.text_secondary)),
                            ),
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
                            .text_size(px(12.))
                            .text_color(to_hsla(p.text_secondary))
                            .child("Pair a device to get started."),
                    )
                    .child(
                        div()
                            .id("btn-pair-cta")
                            .mt(px(4.))
                            .px(px(14.))
                            .py(px(7.))
                            .rounded(px(8.))
                            .border_1()
                            .border_color(to_hsla(p.border))
                            .bg(to_hsla(p.tile_hover))
                            .text_size(px(12.))
                            .text_color(to_hsla(p.text))
                            .cursor_pointer()
                            .hover(|s| s.bg(to_hsla(p.hover)))
                            .on_click(cx.listener(|v, _, _, cx| {
                                v.tab = NavTab::Devices;
                                cx.notify();
                            }))
                            .child("Pair device"),
                    ),
            );
        } else {
            let mut sorted_peers = self.snapshot.peers.clone();
            let favs = &self.ui_settings.favorite_peers;
            sorted_peers.sort_by_key(|p| !favs.contains(&p.id.to_string()));
            for (idx, peer) in sorted_peers.iter().enumerate() {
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
                        .gap(px(10.))
                        .p(px(10.))
                        .rounded(px(10.))
                        .bg(to_hsla(if selected { p.selection } else { p.tile_bg }))
                        .border_1()
                        .border_color(to_hsla(if selected {
                            p.selection_border
                        } else {
                            p.border
                        }))
                        .cursor_pointer()
                        .hover(|s| s.bg(to_hsla(p.tile_hover)))
                        // Q05: Dropping files straight onto a device card selects it & stages files.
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
                            Icon::new(device_icon(peer.os))
                                .size(px(18.))
                                .text_color(to_hsla(if selected {
                                    aqua
                                } else {
                                    p.text_secondary
                                })),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(1.))
                                .child(
                                    div()
                                        .text_size(px(13.))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(to_hsla(p.text))
                                        .child(if is_fav {
                                            format!("★ {}", peer.name)
                                        } else {
                                            peer.name.clone()
                                        }),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(to_hsla(p.text_secondary))
                                        .child(format!("{} · {state_text}", os_label(peer.os))),
                                ),
                        ),
                );
            }
        }

        root = root.child(
            div()
                .flex()
                .flex_1()
                .gap(px(14.))
                .child(drop_zone)
                .child(send_to),
        );

        // Bottom send bar + subtle security footer.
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
                .pt(px(12.))
                .border_t_1()
                .border_color(to_hsla(p.divider))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(to_hsla(p.text_secondary))
                                .child(selection_text),
                        )
                        .when(!self.selected_files.is_empty(), |d| {
                            d.child(
                                div()
                                    .id("btn-clear-files")
                                    .text_size(px(12.))
                                    .text_color(to_hsla(aqua))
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
                        .px(px(18.))
                        .py(px(8.))
                        .rounded(px(9.))
                        .bg(to_hsla(if can_send { p.accent } else { p.tile_hover }))
                        .border_1()
                        .border_color(to_hsla(if can_send { p.accent } else { p.border }))
                        .text_size(px(13.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(to_hsla(if can_send {
                            p.accent_text
                        } else {
                            p.text_tertiary
                        }))
                        .when(can_send, |d| {
                            d.cursor_pointer()
                                .on_click(cx.listener(|v, _, _, cx| v.trigger_send(cx)))
                        })
                        .child(send_label),
                ),
        );

        root
    }

    fn render_activity(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette;
        let radius = px(self.ui_settings.theme.corner_radius);
        let filtered = filter_history_full(
            &self.snapshot.history,
            now_unix(),
            self.activity_dir,
            self.activity_time,
            self.activity_status,
        );

        let mut status_pills = div().flex().gap(px(6.));
        for (idx, &st) in ActivityStatusFilter::ALL.iter().enumerate() {
            let active = self.activity_status == st;
            status_pills = status_pills.child(self.chip_btn(
                ("act-st", idx),
                st.label(),
                active,
                cx.listener(move |v, _, _, cx| {
                    v.activity_status = st;
                    cx.notify();
                }),
            ));
        }

        let mut dir_pills = div().flex().gap(px(6.));
        for (idx, &d) in ActivityDirectionFilter::ALL.iter().enumerate() {
            let active = self.activity_dir == d;
            dir_pills = dir_pills.child(
                div()
                    .id(("act-dir", idx))
                    .px(px(12.))
                    .py(px(5.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(to_hsla(if active { p.accent } else { p.border }))
                    .bg(to_hsla(if active { p.selection } else { p.tile_bg }))
                    .text_size(px(12.))
                    .text_color(to_hsla(p.text))
                    .cursor_pointer()
                    .on_click(cx.listener(move |v, _, _, cx| {
                        v.activity_dir = d;
                        cx.notify();
                    }))
                    .child(d.label()),
            );
        }

        let mut time_pills = div().flex().gap(px(6.));
        for (idx, &tw) in ActivityTimeFilter::ALL.iter().enumerate() {
            let active = self.activity_time == tw;
            time_pills = time_pills.child(
                div()
                    .id(("act-time", idx))
                    .px(px(10.))
                    .py(px(5.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(to_hsla(if active { p.accent } else { p.border }))
                    .bg(to_hsla(if active { p.selection } else { p.tile_bg }))
                    .text_size(px(12.))
                    .text_color(to_hsla(p.text))
                    .cursor_pointer()
                    .on_click(cx.listener(move |v, _, _, cx| {
                        v.activity_time = tw;
                        cx.notify();
                    }))
                    .child(tw.label()),
            );
        }

        let mut list = div().flex().flex_col().gap(px(8.));
        if filtered.is_empty() {
            list = list.child(
                div()
                    .p(px(18.))
                    .rounded(radius)
                    .bg(to_hsla(p.card_bg))
                    .border_1()
                    .border_color(to_hsla(p.border))
                    .text_size(px(13.))
                    .text_color(to_hsla(p.text_secondary))
                    .child("No transfers in this window. History is kept locally for 7 days."),
            );
        } else {
            for item in &filtered {
                let is_send = item.direction.eq_ignore_ascii_case("send");
                let status_color = match item.status.as_str() {
                    "ok" => p.success,
                    "failed" => p.danger,
                    _ => p.text_secondary,
                };
                list = list.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .p(px(12.))
                        .rounded(radius)
                        .bg(to_hsla(p.card_bg))
                        .border_1()
                        .border_color(to_hsla(p.border))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(10.))
                                .child(
                                    Icon::new(if is_send {
                                        L::ArrowUpRight
                                    } else {
                                        L::ArrowDownLeft
                                    })
                                    .size(px(16.))
                                    .text_color(to_hsla(p.accent)),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap(px(2.))
                                        .child(
                                            div()
                                                .text_size(px(13.))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(to_hsla(p.text))
                                                .child(format!(
                                                    "{} · {} item(s) · {}",
                                                    if is_send { "Sent" } else { "Received" },
                                                    item.item_count,
                                                    format_bytes(item.total_bytes)
                                                )),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(11.))
                                                .text_color(to_hsla(p.text_secondary))
                                                .child(
                                                    item.error
                                                        .clone()
                                                        .unwrap_or_else(|| item.peer_id.clone()),
                                                ),
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(12.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(to_hsla(status_color))
                                .child(if item.status == "ok" {
                                    "Completed".to_string()
                                } else {
                                    item.status.clone()
                                }),
                        ),
                );
            }
        }

        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(dir_pills)
                            .child(status_pills),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(time_pills)
                            .child(self.chip_btn(
                                ("open-recv", 0),
                                "Open folder",
                                false,
                                cx.listener(|v, _, _, cx| v.open_receive_folder(cx)),
                            )),
                    ),
            )
            .child(list)
    }

    fn render_active_transfers(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette;
        let radius = px(self.ui_settings.theme.corner_radius);
        let rows = self.tracker.active();
        let mut col = div().flex().flex_col().gap(px(10.));
        if rows.is_empty() {
            col = col.child(
                div()
                    .p(px(18.))
                    .rounded(radius)
                    .bg(to_hsla(p.card_bg))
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
                col = col.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .p(px(14.))
                        .rounded(radius)
                        .bg(to_hsla(p.card_bg))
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
                                                    "{} / {}",
                                                    format_bytes(row.bytes_done),
                                                    format_bytes(row.total_bytes)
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
                                                .child(state_label(&row.state)),
                                        )
                                        .when(can_cancel, |d| {
                                            d.child(self.chip_btn(
                                                ("cancel-tx", idx),
                                                "Cancel",
                                                false,
                                                cx.listener(move |v, _, _, cx| {
                                                    let id = cancel_id.clone();
                                                    let t = cx.background_executor().spawn(
                                                        async move {
                                                            ipc_client::cancel_transfer(id)
                                                        },
                                                    );
                                                    cx.spawn(async move |this, cx| {
                                                        let _ = t.await;
                                                        let _ = this.update(cx, |v, cx| {
                                                            v.refresh_agent(cx)
                                                        });
                                                    })
                                                    .detach();
                                                    v.status_note = Some("Cancel requested.".into());
                                                    cx.notify();
                                                }),
                                            ))
                                        }),
                                ),
                        )
                        // Honest determinate progress bar (never shows 100% until Completed).
                        .child(
                            div()
                                .w_full()
                                .h(px(5.))
                                .rounded_full()
                                .bg(to_hsla(p.tile_bg))
                                .child(
                                    div()
                                        .h_full()
                                        .w(relative(frac))
                                        .rounded_full()
                                        .bg(to_hsla(p.accent)),
                                ),
                        ),
                );
            }
        }
        col
    }

    fn render_devices(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette;
        let radius = px(self.ui_settings.theme.corner_radius);
        let aqua = connect_theme::Color::solid(BRAND_AQUA);

        let mut vis_row = div().flex().flex_wrap().gap(px(6.));
        for (idx, &vm) in VisibilityMode::ALL.iter().enumerate() {
            let active = self.ui_settings.visibility_mode == vm;
            vis_row = vis_row.child(
                div()
                    .id(("vis", idx))
                    .px(px(10.))
                    .py(px(6.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(to_hsla(if active { p.accent } else { p.border }))
                    .bg(to_hsla(if active { p.selection } else { p.tile_bg }))
                    .text_size(px(12.))
                    .text_color(to_hsla(p.text))
                    .cursor_pointer()
                    .on_click(cx.listener(move |v, _, _, cx| {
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
                    }))
                    .child(vm.label()),
            );
        }

        let mut col = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                div()
                    .p(px(14.))
                    .rounded(radius)
                    .bg(to_hsla(p.card_bg))
                    .border_1()
                    .border_color(to_hsla(p.border))
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .child(
                                        Icon::new(L::Wifi)
                                            .size(px(15.))
                                            .text_color(to_hsla(aqua)),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(13.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(to_hsla(p.text))
                                            .child("Visibility"),
                                    ),
                            )
                            .child(self.chip_btn(
                                ("btn-pair-invite", 0),
                                "New pairing invite",
                                true,
                                cx.listener(|v, _, _, cx| v.launch_pair_invite_terminal(cx)),
                            )),
                    )
                    .child(vis_row),
            );

        if self.snapshot.peers.is_empty() {
            col = col.child(
                div()
                    .p(px(18.))
                    .rounded(radius)
                    .bg(to_hsla(p.card_bg))
                    .border_1()
                    .border_color(to_hsla(p.border))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(
                        Icon::new(L::QrCode)
                            .size(px(28.))
                            .text_color(to_hsla(aqua)),
                    )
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
                                    .child("No paired devices yet"),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(to_hsla(p.text_secondary))
                                    .child("Pair over local Wi-Fi or hotspot using QR or 6-digit confirmation code."),
                            ),
                    ),
            );
        }

        for (idx, peer) in self.snapshot.peers.iter().enumerate() {
            let id_fav = peer.id.to_string();
            let is_fav = self.ui_settings.favorite_peers.contains(&id_fav);
            let id_allow = peer.id.to_string();
            let id_prompt = peer.id.to_string();
            let id_revoke = peer.id.to_string();
            col = col.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .p(px(14.))
                    .rounded(radius)
                    .bg(to_hsla(p.card_bg))
                    .border_1()
                    .border_color(to_hsla(p.border))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(12.))
                            .child(
                                Icon::new(device_icon(peer.os))
                                    .size(px(20.))
                                    .text_color(to_hsla(aqua)),
                            )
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
                                            .child(format!("{} · {}", os_label(peer.os), peer.id)),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(6.))
                            .child(self.chip_btn(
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
                            .child(self.chip_btn(
                                ("allow", idx),
                                "Auto-accept",
                                false,
                                cx.listener(move |v, _, _, cx| {
                                    let id = id_allow.clone();
                                    let t = cx.background_executor().spawn(async move {
                                        ipc_client::set_receive_permission(id, true)
                                    });
                                    cx.spawn(async move |this, cx| {
                                        let _ = t.await;
                                        let _ = this.update(cx, |v, cx| v.refresh_agent(cx));
                                    })
                                    .detach();
                                    v.status_note = Some("Auto-accept enabled for peer.".into());
                                    cx.notify();
                                }),
                            ))
                            .child(self.chip_btn(
                                ("prompt", idx),
                                "Ask",
                                false,
                                cx.listener(move |v, _, _, cx| {
                                    let id = id_prompt.clone();
                                    let t = cx.background_executor().spawn(async move {
                                        ipc_client::set_receive_permission(id, false)
                                    });
                                    cx.spawn(async move |this, cx| {
                                        let _ = t.await;
                                        let _ = this.update(cx, |v, cx| v.refresh_agent(cx));
                                    })
                                    .detach();
                                    v.status_note = Some("Set to ask before receiving.".into());
                                    cx.notify();
                                }),
                            ))
                            .child(
                                div()
                                    .id(("revoke", idx))
                                    .px(px(10.))
                                    .py(px(5.))
                                    .rounded(px(7.))
                                    .border_1()
                                    .border_color(to_hsla(p.danger))
                                    .text_size(px(11.))
                                    .text_color(to_hsla(p.danger))
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |v, _, _, cx| {
                                        let id = id_revoke.clone();
                                        let t = cx.background_executor().spawn(async move {
                                            ipc_client::revoke_peer(id)
                                        });
                                        cx.spawn(async move |this, cx| {
                                            let _ = t.await;
                                            let _ = this.update(cx, |v, cx| v.refresh_agent(cx));
                                        })
                                        .detach();
                                        v.status_note = Some("Peer forgotten.".into());
                                        cx.notify();
                                    }))
                                    .child("Forget"),
                            ),
                    ),
            );
        }
        col
    }

    fn render_settings(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette;
        let radius = px(self.ui_settings.theme.corner_radius);

        let mut perf_row = div().flex().flex_wrap().gap(px(6.));
        for (idx, &pp) in PerformanceProfile::ALL.iter().enumerate() {
            let active = self.ui_settings.performance_profile == pp;
            perf_row = perf_row.child(self.chip_btn(
                ("perf", idx),
                pp.label(),
                active,
                cx.listener(move |v, _, _, cx| {
                    v.ui_settings.performance_profile = pp;
                    v.save_settings();
                    cx.notify();
                }),
            ));
        }

        let mut startup_row = div().flex().flex_wrap().gap(px(6.));
        for (idx, &sm) in StartupMode::ALL.iter().enumerate() {
            let active = self.ui_settings.startup_mode == sm;
            startup_row = startup_row.child(self.chip_btn(
                ("startup", idx),
                sm.label(),
                active,
                cx.listener(move |v, _, _, cx| {
                    v.ui_settings.startup_mode = sm;
                    v.save_settings();
                    cx.notify();
                }),
            ));
        }

        let mut theme_grid = div().flex().flex_wrap().gap(px(6.));
        for (idx, &pref) in ThemePref::ALL.iter().enumerate() {
            let active = self.ui_settings.theme.pref == pref;
            theme_grid = theme_grid.child(self.chip_btn(
                ("theme", idx),
                pref.label(),
                active,
                cx.listener(move |v, _, window, cx| {
                    v.ui_settings.theme.follow_easyspace = false;
                    v.ui_settings.theme.pref = pref;
                    if matches!(pref, ThemePref::Dark | ThemePref::Translucent | ThemePref::Acrylic) {
                        v.ui_settings.theme.accent_override = Some(connect_theme::BRAND_TEAL);
                    }
                    v.apply_and_save_theme(window, cx);
                }),
            ));
        }

        let mut glass_row = div().flex().flex_wrap().gap(px(6.));
        for (idx, &gm) in GlassMode::ALL.iter().enumerate() {
            let active = self.ui_settings.theme.glass_mode == gm;
            glass_row = glass_row.child(self.chip_btn(
                ("glass", idx),
                gm.label(),
                active,
                cx.listener(move |v, _, window, cx| {
                    v.ui_settings.theme.glass_mode = gm;
                    v.apply_and_save_theme(window, cx);
                }),
            ));
        }

        let mut backdrop_grid = div().flex().flex_wrap().gap(px(6.));
        for (idx, &bd) in BackdropPref::ALL.iter().enumerate() {
            let active = self.ui_settings.theme.backdrop == bd;
            backdrop_grid = backdrop_grid.child(self.chip_btn(
                ("backdrop", idx),
                bd.label(),
                active,
                cx.listener(move |v, _, window, cx| {
                    v.ui_settings.theme.backdrop = bd;
                    v.apply_and_save_theme(window, cx);
                }),
            ));
        }

        let mut opacity_row = div().flex().flex_wrap().gap(px(6.));
        for (idx, &(lbl, val)) in [("Clear", 0.38f32), ("Balanced", 0.54f32), ("Solid", 1.0f32)]
            .iter()
            .enumerate()
        {
            let active = (self.ui_settings.theme.opacity - val).abs() < 0.08;
            opacity_row = opacity_row.child(self.chip_btn(
                ("opacity", idx),
                lbl,
                active,
                cx.listener(move |v, _, window, cx| {
                    v.ui_settings.theme.opacity = val;
                    v.ui_settings.theme.backdrop = if val >= 0.98 {
                        BackdropPref::Solid
                    } else {
                        BackdropPref::Glass
                    };
                    v.apply_and_save_theme(window, cx);
                }),
            ));
        }

        let is_glass = self.ui_settings.theme.backdrop != BackdropPref::Solid
            && self.ui_settings.theme.pref == ThemePref::Dark
            && self.ui_settings.theme.glass_mode == GlassMode::Frosted;
        let is_dark = self.ui_settings.theme.backdrop == BackdropPref::Solid
            && self.ui_settings.theme.pref == ThemePref::Dark;
        let is_light = self.ui_settings.theme.pref == ThemePref::Light;
        let is_oled = self.ui_settings.theme.pref == ThemePref::Black;

        let simple_row = div()
            .flex()
            .flex_wrap()
            .gap(px(6.))
            .child(self.chip_btn(
                ("simple-glass", 0),
                "Glass",
                is_glass,
                cx.listener(|v, _, window, cx| {
                    v.ui_settings.theme.follow_easyspace = false;
                    v.ui_settings.theme.pref = ThemePref::Dark;
                    v.ui_settings.theme.backdrop = BackdropPref::Glass;
                    v.ui_settings.theme.glass_mode = GlassMode::Frosted;
                    v.ui_settings.theme.opacity = 0.54;
                    v.ui_settings.theme.reduced_transparency = false;
                    v.apply_and_save_theme(window, cx);
                }),
            ))
            .child(self.chip_btn(
                ("simple-dark", 0),
                "Dark",
                is_dark,
                cx.listener(|v, _, window, cx| {
                    v.ui_settings.theme.follow_easyspace = false;
                    v.ui_settings.theme.pref = ThemePref::Dark;
                    v.ui_settings.theme.backdrop = BackdropPref::Solid;
                    v.ui_settings.theme.glass_mode = GlassMode::Standard;
                    v.apply_and_save_theme(window, cx);
                }),
            ))
            .child(self.chip_btn(
                ("simple-light", 0),
                "Light",
                is_light,
                cx.listener(|v, _, window, cx| {
                    v.ui_settings.theme.follow_easyspace = false;
                    v.ui_settings.theme.pref = ThemePref::Light;
                    v.ui_settings.theme.backdrop = BackdropPref::Solid;
                    v.ui_settings.theme.glass_mode = GlassMode::Standard;
                    v.apply_and_save_theme(window, cx);
                }),
            ))
            .child(self.chip_btn(
                ("simple-oled", 0),
                "OLED Black",
                is_oled,
                cx.listener(|v, _, window, cx| {
                    v.ui_settings.theme.follow_easyspace = false;
                    v.ui_settings.theme.pref = ThemePref::Black;
                    v.ui_settings.theme.backdrop = BackdropPref::Solid;
                    v.ui_settings.theme.glass_mode = GlassMode::Standard;
                    v.apply_and_save_theme(window, cx);
                }),
            ))
            .child(self.chip_btn(
                ("more-themes", 0),
                if self.show_more_themes {
                    "Fewer options"
                } else {
                    "More…"
                },
                self.show_more_themes,
                cx.listener(|v, _, _, cx| {
                    v.show_more_themes = !v.show_more_themes;
                    cx.notify();
                }),
            ));

        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                div()
                    .p(px(14.))
                    .rounded(radius)
                    .bg(to_hsla(p.card_bg))
                    .border_1()
                    .border_color(to_hsla(p.border))
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .child(
                                        Icon::new(L::Gauge)
                                            .size(px(15.))
                                            .text_color(to_hsla(p.accent)),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(13.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(to_hsla(p.text))
                                            .child("Performance & Startup"),
                                    ),
                            )
                            .child(self.chip_btn(
                                ("copy-diag", 0),
                                "Copy diagnostics",
                                false,
                                cx.listener(|v, _, _, cx| v.copy_diagnostics(cx)),
                            )),
                    )
                    .child(perf_row)
                    .child(startup_row)
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(6.))
                            .pt(px(2.))
                            .child(self.chip_btn(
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
                                                "Added 'Send with EasyConnect' to Explorer (current user).".into()
                                            } else {
                                                "Removed Explorer menu entry.".into()
                                            });
                                        }
                                        Err(e) => v.status_note = Some(e),
                                    }
                                    cx.notify();
                                }),
                            ))
                            .child(self.chip_btn(
                                ("sound", 0),
                                if self.ui_settings.completion_sound {
                                    "Completion sound: On"
                                } else {
                                    "Completion sound: Off"
                                },
                                self.ui_settings.completion_sound,
                                cx.listener(|v, _, _, cx| {
                                    v.ui_settings.completion_sound =
                                        !v.ui_settings.completion_sound;
                                    v.save_settings();
                                    cx.notify();
                                }),
                            )),
                    ),
            )
            .child(
                div()
                    .p(px(14.))
                    .rounded(radius)
                    .bg(to_hsla(p.card_bg))
                    .border_1()
                    .border_color(to_hsla(p.border))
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
                                    .child("Default receive folder"),
                            )
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(to_hsla(p.text_secondary))
                                    .child(format!(
                                        "{} (collisions always ask: Replace / Rename / Cancel)",
                                        self.ui_settings.receive_dir
                                    )),
                            ),
                    )
                    .child(self.chip_btn(
                        ("recv-dir", 0),
                        "Change folder",
                        false,
                        cx.listener(|v, _, _, cx| v.pick_receive_dir(cx)),
                    )),
            )
            .child(
                div()
                    .p(px(14.))
                    .rounded(radius)
                    .bg(to_hsla(p.card_bg))
                    .border_1()
                    .border_color(to_hsla(p.border))
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                Icon::new(L::Palette)
                                    .size(px(15.))
                                    .text_color(to_hsla(p.accent)),
                            )
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(to_hsla(p.text))
                                    .child("Appearance"),
                            ),
                    )
                    .child(simple_row)
                    .child(opacity_row)
                    .when(self.show_more_themes, |d| {
                        d.child(theme_grid)
                            .child(glass_row)
                            .child(backdrop_grid)
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .gap(px(6.))
                                    .pt(px(4.))
                                    .child(self.chip_btn(
                                        ("t-follow", 0),
                                        "Follow EasySpace",
                                        self.ui_settings.theme.follow_easyspace,
                                        cx.listener(|v, _, window, cx| {
                                            v.ui_settings.theme.follow_easyspace =
                                                !v.ui_settings.theme.follow_easyspace;
                                            if v.ui_settings.theme.follow_easyspace
                                                && let Some(es) =
                                                    connect_theme::read_easyspace_appearance()
                                            {
                                                if let Some(t) = es.theme {
                                                    v.ui_settings.theme.pref = t;
                                                }
                                                if let Some(b) = es.backdrop {
                                                    v.ui_settings.theme.backdrop = b;
                                                }
                                                v.easyspace_accent = es.accent_rgb;
                                            } else {
                                                v.easyspace_accent = None;
                                                v.ui_settings.theme.accent_override =
                                                    Some(connect_theme::BRAND_TEAL);
                                            }
                                            v.apply_and_save_theme(window, cx);
                                        }),
                                    ))
                                    .child(self.chip_btn(
                                        ("t-rt", 0),
                                        "Reduced transparency",
                                        self.ui_settings.theme.reduced_transparency,
                                        cx.listener(|v, _, window, cx| {
                                            v.ui_settings.theme.reduced_transparency =
                                                !v.ui_settings.theme.reduced_transparency;
                                            v.apply_and_save_theme(window, cx);
                                        }),
                                    ))
                                    .child(self.chip_btn(
                                        ("t-hc", 0),
                                        "High contrast",
                                        self.ui_settings.theme.high_contrast,
                                        cx.listener(|v, _, window, cx| {
                                            v.ui_settings.theme.high_contrast =
                                                !v.ui_settings.theme.high_contrast;
                                            v.apply_and_save_theme(window, cx);
                                        }),
                                    ))
                                    .child(self.chip_btn(
                                        ("t-rm", 0),
                                        "Reduced motion",
                                        self.ui_settings.theme.reduced_motion,
                                        cx.listener(|v, _, _, cx| {
                                            v.ui_settings.theme.reduced_motion =
                                                !v.ui_settings.theme.reduced_motion;
                                            v.save_settings();
                                            cx.notify();
                                        }),
                                    )),
                            )
                    }),
            )
    }

    fn chip_btn(
        &self,
        id: (&'static str, usize),
        label: &'static str,
        active: bool,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> impl IntoElement {
        let p = self.palette;
        div()
            .id(id)
            .px(px(11.))
            .py(px(6.))
            .rounded(px(8.))
            .border_1()
            .border_color(to_hsla(if active { p.accent } else { p.border }))
            .bg(to_hsla(if active { p.selection } else { p.tile_bg }))
            .text_size(px(12.))
            .text_color(to_hsla(p.text))
            .cursor_pointer()
            .hover(|s| s.bg(to_hsla(p.tile_hover)))
            .on_click(on_click)
            .child(label)
    }
}

impl Render for EasyConnectView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette;
        let (title, subtitle) = match self.tab {
            NavTab::Send if self.share_mode => (
                "Share with EasyConnect",
                "Choose a paired device to send your selection.",
            ),
            NavTab::Send => (
                "Send files",
                "Share directly with your nearby devices.",
            ),
            NavTab::Activity => (
                "Activity",
                "Recent transfers retained locally for 7 days.",
            ),
            NavTab::ActiveTransfers => (
                "Active Transfers",
                "Live queue and incoming transfer requests.",
            ),
            NavTab::Devices => (
                "Devices",
                "Manage trusted peers, visibility, and permissions.",
            ),
            NavTab::Settings => (
                "Settings",
                "Local preferences, performance profile, and appearance.",
            ),
        };
        let body: AnyElement = match self.tab {
            NavTab::Send => self.render_send(cx).into_any_element(),
            NavTab::Activity => self.render_activity(cx).into_any_element(),
            NavTab::ActiveTransfers => self.render_active_transfers(cx).into_any_element(),
            NavTab::Devices => self.render_devices(cx).into_any_element(),
            NavTab::Settings => self.render_settings(cx).into_any_element(),
        };

        let logo_el: AnyElement = match app_logo_image() {
            Some(im) => img(im).size(px(20.)).rounded(px(5.)).into_any_element(),
            None => Icon::new(L::Send)
                .size(px(15.))
                .text_color(to_hsla(connect_theme::Color::solid(BRAND_AQUA)))
                .into_any_element(),
        };

        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(to_hsla(p.window_bg))
            .text_color(to_hsla(p.text))
            .on_key_down(cx.listener(|v, ev: &KeyDownEvent, _, cx| {
                // Escape closes expanded options safely without ever declining an active transfer.
                if ev.keystroke.key == "escape" && v.show_more_themes {
                    v.show_more_themes = false;
                    cx.notify();
                }
            }))
            .child(
                TitleBar::new().child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(logo_el)
                        .child(
                            div()
                                .text_size(px(13.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(to_hsla(p.text))
                                .child("EasyConnect"),
                        ),
                ),
            )
            .child(
                div()
                    .flex_1()
                    .w_full()
                    .flex()
                    .child(self.render_sidebar(cx))
                    .child(
                        div()
                            .flex_1()
                            .h_full()
                            .flex()
                            .flex_col()
                            .px(px(24.))
                            .pt(px(20.))
                            .pb(px(14.))
                            .bg(to_hsla(p.content_bg))
                            .child(
                                div()
                                    .pb(px(16.))
                                    .flex()
                                    .flex_col()
                                    .gap(px(3.))
                                    .child(
                                        div()
                                            .text_size(px(22.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(to_hsla(p.text))
                                            .child(title),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(13.))
                                            .text_color(to_hsla(p.text_secondary))
                                            .child(subtitle),
                                    ),
                            )
                            .when_some(self.render_pending_offers(cx), |d, el| d.child(el))
                            .child(div().flex_1().flex().flex_col().child(body))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .pt(px(10.))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(6.))
                                            .child(
                                                Icon::new(L::ShieldCheck)
                                                    .size(px(13.))
                                                    .text_color(to_hsla(p.text_tertiary)),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(11.))
                                                    .text_color(to_hsla(p.text_tertiary))
                                                    .child("Local transfers · No account required"),
                                            ),
                                    )
                                    .when_some(self.status_note.clone(), |d, note| {
                                        d.child(
                                            div()
                                                .text_size(px(11.))
                                                .text_color(to_hsla(p.text_secondary))
                                                .child(note),
                                        )
                                    }),
                            ),
                    ),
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
    let initial_palette = initial_settings.theme.resolve(true, None);
    let initial_bg = window_background(
        initial_settings.theme.backdrop,
        initial_settings.theme.reduced_transparency,
        initial_palette,
    );

    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            sync_component_theme(initial_palette, cx);
            let size_pair = if share_mode {
                (px(680.), px(480.))
            } else {
                (px(940.), px(620.))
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
                window_min_size: Some(size(px(680.), px(460.))),
                window_background: initial_bg,
                ..Default::default()
            };
            let _ = cx.open_window(opts, move |_window, cx| {
                cx.new(|cx| EasyConnectView::new(paths, share_mode, cx))
            });
        });
}
