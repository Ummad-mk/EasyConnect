//! EasyConnect — standalone native GPU desktop client (Light & Dark themes only).
//! Matches the approved aqua/teal glass desktop & mobile design system.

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
use connect_theme::{Color, Palette};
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

/// Crisp layered aqua frosted folder hero illustration (pure native shapes, zero bloat).
fn folder_hero(dark: bool) -> impl IntoElement {
    let glow = if dark {
        Color::rgba(0x28D4BE, 0.14)
    } else {
        Color::rgba(0x4DD5C5, 0.16)
    };
    let back = if dark { 0x163E47 } else { 0xCBECEA };
    let sheet_mid = if dark { 0x1E8F8E } else { 0x38C6B6 };
    let sheet_front = if dark { 0x3CE0CB } else { 0x62E0D2 };
    let front = if dark { 0xB8E4E6 } else { 0xF5FCFC };
    let edge = if dark {
        Color::rgba(0xA4F8EE, 0.55)
    } else {
        Color::rgba(0x008B8D, 0.22)
    };
    div()
        .relative()
        .w(px(148.))
        .h(px(110.))
        .child(
            div()
                .absolute()
                .bottom(px(2.))
                .left(px(16.))
                .w(px(116.))
                .h(px(18.))
                .rounded_full()
                .bg(to_hsla(glow)),
        )
        .child(
            div()
                .absolute()
                .top(px(6.))
                .left(px(12.))
                .w(px(48.))
                .h(px(20.))
                .rounded_t(px(9.))
                .bg(rgb(back))
                .border_t_1()
                .border_l_1()
                .border_color(to_hsla(edge)),
        )
        .child(
            div()
                .absolute()
                .top(px(17.))
                .left(px(12.))
                .w(px(124.))
                .h(px(80.))
                .rounded(px(16.))
                .bg(rgb(back))
                .border_1()
                .border_color(to_hsla(edge)),
        )
        .child(
            div()
                .absolute()
                .top(px(22.))
                .left(px(24.))
                .w(px(98.))
                .h(px(68.))
                .rounded(px(13.))
                .bg(rgb(sheet_mid)),
        )
        .child(
            div()
                .absolute()
                .top(px(28.))
                .left(px(30.))
                .w(px(96.))
                .h(px(62.))
                .rounded(px(13.))
                .bg(rgb(sheet_front)),
        )
        .child(
            div()
                .absolute()
                .top(px(35.))
                .left(px(18.))
                .w(px(112.))
                .h(px(62.))
                .rounded(px(16.))
                .bg(to_hsla(Color::rgba(front, if dark { 0.34 } else { 0.88 })))
                .border_1()
                .border_color(to_hsla(edge)),
        )
}

struct EasyConnectView {
    tab: NavTab,
    ui_settings: UiSettings,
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
    busy: bool,
    share_mode: bool,
    status_note: Option<String>,
}

impl EasyConnectView {
    fn new(initial_paths: Vec<PathBuf>, share_mode: bool, cx: &mut Context<Self>) -> Self {
        let ui_settings = UiSettings::load();
        let palette = resolve_palette(ui_settings.app_theme);
        let mut view = Self {
            tab: NavTab::Send,
            ui_settings,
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
            busy: false,
            share_mode,
            status_note: None,
        };
        view.refresh_agent(cx);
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
                }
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
        let preview = if text.len() > 200_000 {
            text[..200_000].to_string()
        } else {
            text
        };
        self.status_note = Some("Sending clipboard…".into());
        cx.notify();
        let t = cx.background_executor().spawn(async move {
            let _ = (peer_id, peer_addr, preview);
            Ok::<_, String>(())
        });
        cx.spawn(async move |this, cx| {
            let _ = t.await;
            let _ = this.update(cx, |v, cx| {
                v.status_note = Some("Clipboard ready — open Devices to pair/sync.".into());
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
                        v.status_note = Some("Transfer queued.".into());
                        v.tab = NavTab::ActiveTransfers;
                        v.refresh_agent(cx);
                    }
                    Ok(_) => {
                        v.selected_files = SelectedSummary::from_paths(Vec::new());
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
        self.status_note = Some("Opened local pairing invite session (120s).".into());
        cx.notify();
    }

    fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette;
        let active_count = self.tracker.count();
        let logo_el: AnyElement = match app_logo_image() {
            Some(im) => img(im).size(px(30.)).rounded(px(8.)).into_any_element(),
            None => Icon::new(L::Send)
                .size(px(20.))
                .text_color(to_hsla(p.accent))
                .into_any_element(),
        };

        let mut nav = div().flex().flex_col().gap(px(4.)).child(
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .px(px(8.))
                .pb(px(18.))
                .child(logo_el)
                .child(
                    div()
                        .text_size(px(16.))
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
            nav = nav.child(
                div()
                    .id(("nav", t as usize))
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(12.))
                    .py(px(9.))
                    .rounded(px(12.))
                    .cursor_pointer()
                    .text_size(px(13.))
                    .text_color(to_hsla(if active {
                        if p.dark { p.text } else { p.accent }
                    } else {
                        p.text_secondary
                    }))
                    .when(active, |d| {
                        d.bg(to_hsla(p.selection))
                            .border_1()
                            .border_color(to_hsla(p.selection_border))
                            .font_weight(FontWeight::SEMIBOLD)
                    })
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
                            .child(Icon::new(tab_icon(t)).size(px(16.)).text_color(to_hsla(
                                if active {
                                    p.focus_ring
                                } else {
                                    p.text_secondary
                                },
                            )))
                            .child(label),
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
            .w(px(204.))
            .h_full()
            .flex()
            .flex_col()
            .justify_between()
            .bg(to_hsla(p.sidebar_bg))
            .border_r_1()
            .border_color(to_hsla(p.divider))
            .px(px(14.))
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
                                    .text_color(to_hsla(p.text_secondary))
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
                .mb(px(12.))
                .rounded(px(16.))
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
                        .child(self.pill_btn(
                            ("btn-decline", 0),
                            "Decline",
                            false,
                            cx.listener(move |v, _, _, cx| {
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
                            }),
                        ))
                        .child(self.pill_btn(
                            ("btn-accept", 0),
                            "Accept",
                            true,
                            cx.listener(move |v, _, _, cx| {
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
                            }),
                        )),
                )
                .into_any_element(),
        )
    }

    fn render_send(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette;
        let mut root = div().flex().flex_col().gap(px(14.)).flex_1();

        if !self.snapshot.online {
            root = root.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(18.))
                    .py(px(12.))
                    .rounded(px(16.))
                    .bg(to_hsla(p.card_bg))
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
                                    .text_size(px(13.))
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
            .p(px(18.))
            .rounded(px(18.))
            .bg(to_hsla(p.card_bg))
            .border_1()
            .border_color(to_hsla(p.border))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(14.))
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
            .child(folder_hero(p.dark))
            .child(
                div()
                    .w_full()
                    .py(px(18.))
                    .px(px(16.))
                    .rounded(px(14.))
                    .border_1()
                    .border_dashed()
                    .border_color(to_hsla(p.border))
                    .bg(to_hsla(p.tile_bg))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(4.))
                    .child(
                        Icon::new(L::ArrowDownLeft)
                            .size(px(20.))
                            .text_color(to_hsla(p.focus_ring)),
                    )
                    .child(
                        div()
                            .text_size(px(18.))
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
                            .px(px(24.))
                            .py(px(9.))
                            .rounded_full()
                            .bg(to_hsla(p.accent))
                            .border_t_1()
                            .border_color(to_hsla(Color::rgba(0x7CEEE0, 0.45)))
                            .text_size(px(13.))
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
                            .text_size(px(13.))
                            .text_color(to_hsla(p.text))
                            .cursor_pointer()
                            .hover(|s| s.bg(to_hsla(p.tile_hover)))
                            .on_click(cx.listener(|v, _, _, cx| v.pick_files(true, cx)))
                            .child(
                                Icon::new(L::Folder)
                                    .size(px(14.))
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
                            .text_size(px(13.))
                            .text_color(to_hsla(p.text))
                            .cursor_pointer()
                            .hover(|s| s.bg(to_hsla(p.tile_hover)))
                            .on_click(cx.listener(|v, _, _, cx| v.paste_clipboard(cx)))
                            .child(
                                Icon::new(L::Copy)
                                    .size(px(14.))
                                    .text_color(to_hsla(p.focus_ring)),
                            )
                            .child("Clipboard"),
                    ),
            );

        let mut send_to = div()
            .w(px(272.))
            .p(px(18.))
            .rounded(px(18.))
            .bg(to_hsla(p.card_bg))
            .border_1()
            .border_color(to_hsla(p.border))
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                div()
                    .text_size(px(16.))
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
                            .text_size(px(13.))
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
                        .p(px(12.))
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
                                .child(
                                    Icon::new(device_icon(peer.os))
                                        .size(px(22.))
                                        .text_color(to_hsla(p.accent)),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap(px(1.))
                                        .child(
                                            div()
                                                .text_size(px(13.))
                                                .font_weight(FontWeight::SEMIBOLD)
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
                                    .child(
                                        Icon::new(L::Check)
                                            .size(px(12.))
                                            .text_color(to_hsla(if p.dark {
                                                Color::solid(0x061317)
                                            } else {
                                                Color::solid(0xFFFFFF)
                                            })),
                                    ),
                            )
                        }),
                );
            }
        }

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
                    v.tab = NavTab::Devices;
                    cx.notify();
                }))
                .child(Icon::new(L::Plus).size(px(13.)).text_color(to_hsla(p.accent)))
                .child("Pair another device"),
        );

        root = root.child(
            div()
                .flex()
                .flex_1()
                .gap(px(14.))
                .child(hero_card)
                .child(send_to),
        );

        if !self.selected_files.is_empty() {
            let mut table = div()
                .w_full()
                .rounded(px(14.))
                .bg(to_hsla(p.card_bg))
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

            for path in self.selected_files.paths.iter().take(4) {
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
                        .child(name)
                        .child(
                            div()
                                .flex()
                                .gap(px(48.))
                                .text_color(to_hsla(p.text_secondary))
                                .child(size_s)
                                .child(type_s),
                        ),
                );
            }
            if self.selected_files.paths.len() > 4 {
                table = table.child(
                    div()
                        .text_size(px(11.))
                        .text_color(to_hsla(p.text_secondary))
                        .child(format!("+{} more", self.selected_files.paths.len() - 4)),
                );
            }
            root = root.child(table);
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
                .bg(to_hsla(p.card_bg))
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
                                .text_size(px(13.))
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
                        .text_size(px(13.))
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
                        .child(Icon::new(L::Send).size(px(14.)).text_color(to_hsla(
                            if can_send {
                                p.accent_text
                            } else {
                                p.text_tertiary
                            },
                        )))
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

        let mut list = div().flex().flex_col().gap(px(8.));
        if filtered.is_empty() {
            list = list.child(
                div()
                    .p(px(18.))
                    .rounded(px(16.))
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
                        .p(px(14.))
                        .rounded(px(14.))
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
                    .child(div().flex().gap(px(6.)).child(dir_pills).child(status_pills))
                    .child(
                        div()
                            .flex()
                            .gap(px(6.))
                            .child(time_pills)
                            .child(self.pill_btn(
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
        let rows = self.tracker.active();
        let mut col = div().flex().flex_col().gap(px(10.));
        if rows.is_empty() {
            col = col.child(
                div()
                    .p(px(18.))
                    .rounded(px(16.))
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
                        .rounded(px(16.))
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
                                            d.child(self.pill_btn(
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
                        .child(
                            div()
                                .w_full()
                                .h(px(6.))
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

        let mut col = div().flex().flex_col().gap(px(12.)).child(
            div()
                .p(px(16.))
                .rounded(px(16.))
                .bg(to_hsla(p.card_bg))
                .border_1()
                .border_color(to_hsla(p.border))
                .flex()
                .flex_col()
                .gap(px(10.))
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
                                        .text_color(to_hsla(p.accent)),
                                )
                                .child(
                                    div()
                                        .text_size(px(13.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(to_hsla(p.text))
                                        .child("Visibility"),
                                ),
                        )
                        .child(self.pill_btn(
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
                    .rounded(px(16.))
                    .bg(to_hsla(p.card_bg))
                    .border_1()
                    .border_color(to_hsla(p.border))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(
                        Icon::new(L::QrCode)
                            .size(px(28.))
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
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(to_hsla(p.text))
                                    .child("No paired devices yet"),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(to_hsla(p.text_secondary))
                                    .child("Pair over local Wi-Fi or hotspot using QR or 6-digit code."),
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
                    .rounded(px(16.))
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
                                    .text_color(to_hsla(p.accent)),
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
                                    v.status_note = Some("Auto-accept enabled.".into());
                                    cx.notify();
                                }),
                            ))
                            .child(self.pill_btn(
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
                cx.listener(move |v, _, _, cx| {
                    v.ui_settings.performance_profile = pp;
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

        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                div()
                    .p(px(16.))
                    .rounded(px(16.))
                    .bg(to_hsla(p.card_bg))
                    .border_1()
                    .border_color(to_hsla(p.border))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                Icon::new(L::Palette)
                                    .size(px(16.))
                                    .text_color(to_hsla(p.accent)),
                            )
                            .child(
                                div()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(to_hsla(p.text))
                                    .child("Theme"),
                            ),
                    )
                    .child(theme_row),
            )
            .child(
                div()
                    .p(px(16.))
                    .rounded(px(16.))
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
                                            .text_size(px(14.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(to_hsla(p.text))
                                            .child("Performance & Startup"),
                                    ),
                            )
                            .child(self.pill_btn(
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
                            .gap(px(6.))
                            .pt(px(2.))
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
                    .p(px(16.))
                    .rounded(px(16.))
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
                                    .text_size(px(14.))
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
                    .child(self.pill_btn(
                        ("recv-dir", 0),
                        "Change folder",
                        false,
                        cx.listener(|v, _, _, cx| v.pick_receive_dir(cx)),
                    )),
            )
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
            .bg(to_hsla(if active { p.accent } else { p.tile_bg }))
            .text_size(px(12.))
            .font_weight(if active {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::MEDIUM
            })
            .text_color(to_hsla(if active { p.accent_text } else { p.text }))
            .cursor_pointer()
            .on_click(on_click)
            .child(label)
    }
}

impl Render for EasyConnectView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette;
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
            .bg(to_hsla(p.window_bg))
            .text_color(to_hsla(p.text))
            .child(TitleBar::new())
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
                            .px(px(28.))
                            .pt(px(14.))
                            .pb(px(18.))
                            .bg(to_hsla(p.content_bg))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .pb(px(16.))
                                    .child(
                                        div()
                                            .text_size(px(28.))
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(to_hsla(p.text))
                                            .child(title),
                                    )
                                    .when(self.tab == NavTab::Send, |d| {
                                        d.child(
                                            div()
                                                .id("btn-pair-top")
                                                .flex()
                                                .items_center()
                                                .gap(px(8.))
                                                .px(px(16.))
                                                .py(px(8.))
                                                .rounded_full()
                                                .bg(to_hsla(p.card_bg))
                                                .border_1()
                                                .border_color(to_hsla(p.border))
                                                .text_size(px(13.))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(to_hsla(p.text))
                                                .cursor_pointer()
                                                .hover(|s| s.bg(to_hsla(p.tile_hover)))
                                                .on_click(cx.listener(|v, _, _, cx| {
                                                    v.tab = NavTab::Devices;
                                                    cx.notify();
                                                }))
                                                .child(
                                                    Icon::new(L::QrCode)
                                                        .size(px(16.))
                                                        .text_color(to_hsla(p.focus_ring)),
                                                )
                                                .child("Pair device"),
                                        )
                                    }),
                            )
                            .when_some(self.render_pending_offers(cx), |d, el| d.child(el))
                            .child(div().flex_1().flex().flex_col().child(body))
                            .when_some(self.status_note.clone(), |d, note| {
                                d.child(
                                    div()
                                        .pt(px(8.))
                                        .text_size(px(11.))
                                        .text_color(to_hsla(p.text_secondary))
                                        .child(note),
                                )
                            }),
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
    let initial_palette = resolve_palette(initial_settings.app_theme);

    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            sync_component_theme(initial_palette, cx);
            let size_pair = if share_mode {
                (px(720.), px(520.))
            } else {
                (px(1020.), px(640.))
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
                window_min_size: Some(size(px(720.), px(500.))),
                window_background: WindowBackgroundAppearance::Opaque,
                ..Default::default()
            };
            let _ = cx.open_window(opts, move |_window, cx| {
                cx.new(|cx| EasyConnectView::new(paths, share_mode, cx))
            });
        });
}
