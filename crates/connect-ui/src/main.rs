//! EasyConnect — standalone native GPU desktop client (GPUI + EasySpace themes).
//! Zero runtime dependency on EasySpace, zero cloud/account requirement, zero idle polling.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod ipc_client;
mod model;
mod theme_bridge;

use std::path::PathBuf;

use connect_theme::{BackdropPref, Palette, ThemeContract, ThemePref};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::model::{
    ActiveTransferRow, AgentSnapshot, NavTab, SelectedSummary, TransferTracker, format_bytes,
    os_label, state_label,
};
use crate::theme_bridge::{to_hsla, window_background};

struct EasyConnectView {
    tab: NavTab,
    contract: ThemeContract,
    system_dark: bool,
    easyspace_accent: Option<u32>,
    palette: Palette,
    snapshot: AgentSnapshot,
    selected_peer: Option<String>,
    selected_files: SelectedSummary,
    tracker: TransferTracker,
    status_note: Option<String>,
    busy: bool,
    share_mode: bool,
}

impl EasyConnectView {
    fn new(initial_paths: Vec<PathBuf>, share_mode: bool, cx: &mut Context<Self>) -> Self {
        let mut contract = ThemeContract::default();
        let mut easyspace_accent = None;
        if contract.follow_easyspace
            && let Some(es) = connect_theme::read_easyspace_appearance()
        {
            if let Some(t) = es.theme {
                contract.pref = t;
            }
            if let Some(b) = es.backdrop {
                contract.backdrop = b;
            }
            if let Some(op) = es.opacity {
                contract.opacity = op;
            }
            easyspace_accent = es.accent_rgb;
        }
        let system_dark = true;
        let palette = contract.resolve(system_dark, easyspace_accent);
        let mut view = Self {
            tab: NavTab::Send,
            contract,
            system_dark,
            easyspace_accent,
            palette,
            snapshot: AgentSnapshot::default(),
            selected_peer: None,
            selected_files: SelectedSummary::from_paths(initial_paths),
            tracker: TransferTracker::default(),
            status_note: None,
            busy: false,
            share_mode,
        };
        view.refresh_agent(cx);
        view
    }

    fn apply_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.palette = self.contract.resolve(self.system_dark, self.easyspace_accent);
        let bg = window_background(
            self.contract.backdrop,
            self.contract.reduced_transparency,
            self.palette,
        );
        window.set_background_appearance(bg);
        cx.notify();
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
                if v.selected_peer.is_none()
                    && let Some(first) = snap.peers.first()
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
        self.status_note = Some("Queueing transfer...".into());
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
                        v.status_note = Some("Transfer queued. Check Activity for progress.".into());
                        v.tab = NavTab::Activity;
                        v.refresh_agent(cx);
                    }
                    Ok(_) => {
                        v.selected_files = SelectedSummary::from_paths(Vec::new());
                        v.status_note = Some("Transfer queued. Check Activity for progress.".into());
                        v.tab = NavTab::Activity;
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
        match ipc_client::spawn_agent_listener() {
            Ok(()) => {
                self.status_note = Some("Starting background agent...".into());
                cx.spawn(async move |this, cx| {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(600))
                        .await;
                    let _ = this.update(cx, |v, cx| {
                        v.refresh_agent(cx);
                    });
                })
                .detach();
            }
            Err(e) => self.status_note = Some(e),
        }
        cx.notify();
    }

    fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette;
        let mut rail = div()
            .w(px(168.))
            .h_full()
            .flex()
            .flex_col()
            .justify_between()
            .bg(to_hsla(p.sidebar_bg))
            .border_r_1()
            .border_color(to_hsla(p.divider))
            .p(px(12.));

        let mut nav = div().flex().flex_col().gap(px(4.));
        nav = nav.child(
            div()
                .px(px(10.))
                .pb(px(14.))
                .text_size(px(15.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(to_hsla(p.text))
                .child("EasyConnect"),
        );

        for &t in NavTab::ALL {
            let active = self.tab == t;
            let btn = div()
                .id(("nav", t as usize))
                .px(px(10.))
                .py(px(8.))
                .rounded(px(8.))
                .cursor_pointer()
                .text_size(px(13.))
                .text_color(to_hsla(if active { p.text } else { p.text_secondary }))
                .when(active, |d| {
                    d.bg(to_hsla(p.selection))
                        .border_1()
                        .border_color(to_hsla(p.selection_border))
                        .font_weight(FontWeight::MEDIUM)
                })
                .hover(|s| s.bg(to_hsla(p.hover)))
                .on_click(cx.listener(move |v, _, _, cx| {
                    v.tab = t;
                    cx.notify();
                }))
                .child(t.label());
            nav = nav.child(btn);
        }

        let agent_dot_color = if self.snapshot.online {
            p.success
        } else {
            p.warning
        };
        let footer = div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .pt(px(10.))
            .border_t_1()
            .border_color(to_hsla(p.divider))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .px(px(6.))
                    .child(
                        div()
                            .w(px(7.))
                            .h(px(7.))
                            .rounded_full()
                            .bg(to_hsla(agent_dot_color)),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(to_hsla(p.text_secondary))
                            .child(if self.snapshot.online {
                                "Agent active"
                            } else {
                                "Agent offline"
                            }),
                    ),
            )
            .child(
                div()
                    .id("btn-refresh")
                    .px(px(10.))
                    .py(px(6.))
                    .rounded(px(7.))
                    .border_1()
                    .border_color(to_hsla(p.border))
                    .text_size(px(12.))
                    .text_color(to_hsla(p.text))
                    .cursor_pointer()
                    .hover(|s| s.bg(to_hsla(p.hover)))
                    .on_click(cx.listener(|v, _, _, cx| {
                        v.refresh_agent(cx);
                    }))
                    .child(if self.busy { "Refreshing..." } else { "Refresh" }),
            );

        rail = rail.child(nav).child(footer);
        rail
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
                .p(px(12.))
                .mb(px(12.))
                .rounded(px(self.contract.corner_radius))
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
                                .px(px(12.))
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
        let radius = px(self.contract.corner_radius);
        let mut root = div().flex().flex_col().gap(px(14.));

        if !self.snapshot.online {
            root = root.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .p(px(12.))
                    .rounded(radius)
                    .bg(to_hsla(p.card_bg))
                    .border_1()
                    .border_color(to_hsla(p.warning))
                    .child(
                        div()
                            .text_size(px(13.))
                            .text_color(to_hsla(p.text))
                            .child("Background agent is offline. Start it to discover devices and receive files."),
                    )
                    .child(
                        div()
                            .id("btn-start-agent")
                            .px(px(12.))
                            .py(px(6.))
                            .rounded(px(8.))
                            .bg(to_hsla(p.accent))
                            .text_size(px(12.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(to_hsla(p.accent_text))
                            .cursor_pointer()
                            .on_click(cx.listener(|v, _, _, cx| v.start_agent(cx)))
                            .child("Start Agent"),
                    ),
            );
        }

        // Nearby / paired devices
        let mut peer_row = div().flex().flex_wrap().gap(px(10.));
        if self.snapshot.peers.is_empty() {
            peer_row = peer_row.child(
                div()
                    .w_full()
                    .p(px(16.))
                    .rounded(radius)
                    .bg(to_hsla(p.card_bg))
                    .border_1()
                    .border_color(to_hsla(p.border))
                    .text_size(px(13.))
                    .text_color(to_hsla(p.text_secondary))
                    .child("No paired devices yet. Open Devices to pair over local Wi-Fi or hotspot — no internet or account required."),
            );
        } else {
            for (idx, peer) in self.snapshot.peers.iter().enumerate() {
                let id_str = peer.id.to_string();
                let selected = self.selected_peer.as_deref() == Some(id_str.as_str());
                let state_text = if !peer.trusted {
                    "Revoked"
                } else if peer.online {
                    "Paired · Connected"
                } else if peer.last_addr.is_some() {
                    "Paired · Ready"
                } else {
                    "Paired · Offline"
                };
                let card = div()
                    .id(("peer", idx))
                    .min_w(px(180.))
                    .p(px(14.))
                    .rounded(radius)
                    .bg(to_hsla(if selected { p.selection } else { p.card_bg }))
                    .border_1()
                    .border_color(to_hsla(if selected {
                        p.selection_border
                    } else {
                        p.border
                    }))
                    .cursor_pointer()
                    .hover(|s| s.bg(to_hsla(p.tile_hover)))
                    .on_click(cx.listener(move |v, _, _, cx| {
                        v.selected_peer = Some(id_str.clone());
                        cx.notify();
                    }))
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .text_size(px(14.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(to_hsla(p.text))
                            .child(peer.name.clone()),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(to_hsla(p.text_secondary))
                            .child(format!("{} · {state_text}", os_label(peer.os))),
                    );
                peer_row = peer_row.child(card);
            }
        }

        root = root
            .child(
                div()
                    .text_size(px(13.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(to_hsla(p.text_secondary))
                    .child("Devices"),
            )
            .child(peer_row);

        // File picker card
        let drop_card = div()
            .w_full()
            .p(px(24.))
            .rounded(radius)
            .bg(to_hsla(p.card_bg))
            .border_1()
            .border_color(to_hsla(p.border))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(12.))
            .child(
                div()
                    .text_size(px(14.))
                    .text_color(to_hsla(p.text))
                    .child(if self.selected_files.is_empty() {
                        "Choose files or a folder to send".to_string()
                    } else if self.selected_files.size_known {
                        format!(
                            "{} item(s) selected · {}",
                            self.selected_files.paths.len(),
                            format_bytes(self.selected_files.total_bytes)
                        )
                    } else {
                        format!("{} item(s) selected", self.selected_files.paths.len())
                    }),
            )
            .child(
                div()
                    .flex()
                    .gap(px(10.))
                    .child(
                        div()
                            .id("btn-pick-files")
                            .px(px(14.))
                            .py(px(8.))
                            .rounded(px(8.))
                            .border_1()
                            .border_color(to_hsla(p.border))
                            .text_size(px(13.))
                            .text_color(to_hsla(p.text))
                            .cursor_pointer()
                            .hover(|s| s.bg(to_hsla(p.hover)))
                            .on_click(cx.listener(|v, _, _, cx| v.pick_files(false, cx)))
                            .child("Choose files"),
                    )
                    .child(
                        div()
                            .id("btn-pick-folder")
                            .px(px(14.))
                            .py(px(8.))
                            .rounded(px(8.))
                            .border_1()
                            .border_color(to_hsla(p.border))
                            .text_size(px(13.))
                            .text_color(to_hsla(p.text))
                            .cursor_pointer()
                            .hover(|s| s.bg(to_hsla(p.hover)))
                            .on_click(cx.listener(|v, _, _, cx| v.pick_files(true, cx)))
                            .child("Choose folder"),
                    )
                    .when(!self.selected_files.is_empty(), |d| {
                        d.child(
                            div()
                                .id("btn-clear-files")
                                .px(px(14.))
                                .py(px(8.))
                                .rounded(px(8.))
                                .text_size(px(13.))
                                .text_color(to_hsla(p.text_secondary))
                                .cursor_pointer()
                                .hover(|s| s.bg(to_hsla(p.hover)))
                                .on_click(cx.listener(|v, _, _, cx| {
                                    v.selected_files = SelectedSummary::from_paths(Vec::new());
                                    cx.notify();
                                }))
                                .child("Clear"),
                        )
                    }),
            );
        root = root.child(drop_card);

        // Primary action naming actual target
        let target_name = self
            .selected_peer
            .as_deref()
            .and_then(|id| {
                self.snapshot
                    .peers
                    .iter()
                    .find(|p| p.id.to_string() == id)
            })
            .map(|p| p.name.clone())
            .unwrap_or_else(|| "device".into());
        let can_send = self.snapshot.online
            && self.selected_peer.is_some()
            && !self.selected_files.is_empty()
            && !self.busy;

        root = root.child(
            div()
                .flex()
                .items_center()
                .justify_end()
                .child(
                    div()
                        .id("btn-send-primary")
                        .px(px(18.))
                        .py(px(9.))
                        .rounded(px(8.))
                        .bg(to_hsla(if can_send { p.accent } else { p.disabled }))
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
                        .child(format!("Send to {target_name}")),
                ),
        );
        root
    }

    fn render_activity(&self) -> impl IntoElement {
        let p = self.palette;
        let radius = px(self.contract.corner_radius);
        let mut list = div().flex().flex_col().gap(px(8.));
        let active_rows = self.tracker.active();
        for row in &active_rows {
            list = list.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .p(px(12.))
                    .rounded(radius)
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
                                    .font_weight(FontWeight::MEDIUM)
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
                            .text_size(px(12.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(to_hsla(p.accent))
                            .child(state_label(&row.state)),
                    ),
            );
        }
        if active_rows.is_empty() && self.snapshot.history.is_empty() {
            list = list.child(
                div()
                    .p(px(16.))
                    .rounded(radius)
                    .bg(to_hsla(p.card_bg))
                    .border_1()
                    .border_color(to_hsla(p.border))
                    .text_size(px(13.))
                    .text_color(to_hsla(p.text_secondary))
                    .child("No transfers yet."),
            );
        } else {
            for item in &self.snapshot.history {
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
                                .flex_col()
                                .gap(px(2.))
                                .child(
                                    div()
                                        .text_size(px(13.))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(to_hsla(p.text))
                                        .child(format!(
                                            "{} · {} item(s) · {}",
                                            item.direction,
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
                        )
                        .child(
                            div()
                                .text_size(px(12.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(to_hsla(status_color))
                                .child(if item.status == "ok" {
                                    "Completed"
                                } else {
                                    &item.status
                                }
                                .to_string()),
                        ),
                );
            }
        }
        list
    }

    fn render_devices(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette;
        let radius = px(self.contract.corner_radius);
        let mut col = div().flex().flex_col().gap(px(10.));
        if self.snapshot.peers.is_empty() {
            col = col.child(
                div()
                    .p(px(16.))
                    .rounded(radius)
                    .bg(to_hsla(p.card_bg))
                    .border_1()
                    .border_color(to_hsla(p.border))
                    .text_size(px(13.))
                    .text_color(to_hsla(p.text_secondary))
                    .child("No trusted peers yet. Use QR pairing between devices on the same Wi-Fi or hotspot."),
            );
        }
        for (idx, peer) in self.snapshot.peers.iter().enumerate() {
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
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(6.))
                            .child(
                                div()
                                    .id(("allow", idx))
                                    .px(px(10.))
                                    .py(px(5.))
                                    .rounded(px(7.))
                                    .border_1()
                                    .border_color(to_hsla(p.border))
                                    .text_size(px(11.))
                                    .text_color(to_hsla(p.text))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(to_hsla(p.hover)))
                                    .on_click(cx.listener(move |v, _, _, cx| {
                                        let id = id_allow.clone();
                                        let t = cx.background_executor().spawn(async move {
                                            ipc_client::set_receive_permission(id, true)
                                        });
                                        cx.spawn(async move |this, cx| {
                                            let _ = t.await;
                                            let _ = this.update(cx, |v, cx| v.refresh_agent(cx));
                                        })
                                        .detach();
                                        v.status_note = Some("Auto-receive enabled for peer.".into());
                                        cx.notify();
                                    }))
                                    .child("Auto-receive"),
                            )
                            .child(
                                div()
                                    .id(("prompt", idx))
                                    .px(px(10.))
                                    .py(px(5.))
                                    .rounded(px(7.))
                                    .border_1()
                                    .border_color(to_hsla(p.border))
                                    .text_size(px(11.))
                                    .text_color(to_hsla(p.text))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(to_hsla(p.hover)))
                                    .on_click(cx.listener(move |v, _, _, cx| {
                                        let id = id_prompt.clone();
                                        let t = cx.background_executor().spawn(async move {
                                            ipc_client::set_receive_permission(id, false)
                                        });
                                        cx.spawn(async move |this, cx| {
                                            let _ = t.await;
                                            let _ = this.update(cx, |v, cx| v.refresh_agent(cx));
                                        })
                                        .detach();
                                        v.status_note = Some("Receive permission set to Prompt.".into());
                                        cx.notify();
                                    }))
                                    .child("Prompt"),
                            )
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
                                        v.status_note = Some("Peer revoked.".into());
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
        let radius = px(self.contract.corner_radius);

        let mut theme_grid = div().flex().flex_wrap().gap(px(8.));
        for (idx, &pref) in ThemePref::ALL.iter().enumerate() {
            let active = self.contract.pref == pref;
            theme_grid = theme_grid.child(
                div()
                    .id(("theme", idx))
                    .px(px(12.))
                    .py(px(7.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(to_hsla(if active { p.accent } else { p.border }))
                    .bg(to_hsla(if active { p.selection } else { p.card_bg }))
                    .text_size(px(12.))
                    .text_color(to_hsla(p.text))
                    .cursor_pointer()
                    .on_click(cx.listener(move |v, _, window, cx| {
                        v.contract.follow_easyspace = false;
                        v.contract.pref = pref;
                        v.apply_theme(window, cx);
                    }))
                    .child(pref.label()),
            );
        }

        let mut backdrop_grid = div().flex().flex_wrap().gap(px(8.));
        for (idx, &bd) in BackdropPref::ALL.iter().enumerate() {
            let active = self.contract.backdrop == bd;
            backdrop_grid = backdrop_grid.child(
                div()
                    .id(("backdrop", idx))
                    .px(px(12.))
                    .py(px(7.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(to_hsla(if active { p.accent } else { p.border }))
                    .bg(to_hsla(if active { p.selection } else { p.card_bg }))
                    .text_size(px(12.))
                    .text_color(to_hsla(p.text))
                    .cursor_pointer()
                    .on_click(cx.listener(move |v, _, window, cx| {
                        v.contract.backdrop = bd;
                        v.apply_theme(window, cx);
                    }))
                    .child(bd.label()),
            );
        }

        div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .child(
                div()
                    .p(px(14.))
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
                            .child("Appearance (all 8 EasySpace themes)"),
                    )
                    .child(theme_grid)
                    .child(
                        div()
                            .pt(px(6.))
                            .text_size(px(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(to_hsla(p.text))
                            .child("Backdrop material (all 6 options)"),
                    )
                    .child(backdrop_grid),
            )
            .child(
                div()
                    .p(px(14.))
                    .rounded(radius)
                    .bg(to_hsla(p.card_bg))
                    .border_1()
                    .border_color(to_hsla(p.border))
                    .flex()
                    .flex_wrap()
                    .gap(px(8.))
                    .child(self.toggle_chip(
                        "toggle-rt",
                        "Reduced transparency",
                        self.contract.reduced_transparency,
                        cx.listener(|v, _, window, cx| {
                            v.contract.reduced_transparency = !v.contract.reduced_transparency;
                            v.apply_theme(window, cx);
                        }),
                    ))
                    .child(self.toggle_chip(
                        "toggle-hc",
                        "High contrast",
                        self.contract.high_contrast,
                        cx.listener(|v, _, window, cx| {
                            v.contract.high_contrast = !v.contract.high_contrast;
                            v.apply_theme(window, cx);
                        }),
                    ))
                    .child(self.toggle_chip(
                        "toggle-rm",
                        "Reduced motion",
                        self.contract.reduced_motion,
                        cx.listener(|v, _, _, cx| {
                            v.contract.reduced_motion = !v.contract.reduced_motion;
                            cx.notify();
                        }),
                    )),
            )
    }

    fn toggle_chip(
        &self,
        id: &'static str,
        label: &'static str,
        on: bool,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> impl IntoElement {
        let p = self.palette;
        div()
            .id(id)
            .px(px(12.))
            .py(px(7.))
            .rounded(px(8.))
            .border_1()
            .border_color(to_hsla(if on { p.accent } else { p.border }))
            .bg(to_hsla(if on { p.selection } else { p.tile_bg }))
            .text_size(px(12.))
            .text_color(to_hsla(p.text))
            .cursor_pointer()
            .on_click(on_click)
            .child(if on {
                format!("{label}: On")
            } else {
                format!("{label}: Off")
            })
    }
}

impl Render for EasyConnectView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette;
        let heading = if self.share_mode && self.tab == NavTab::Send {
            "Share with EasyConnect"
        } else {
            self.tab.label()
        };
        let body: AnyElement = match self.tab {
            NavTab::Send => self.render_send(cx).into_any_element(),
            NavTab::Activity => self.render_activity().into_any_element(),
            NavTab::Devices => self.render_devices(cx).into_any_element(),
            NavTab::Settings => self.render_settings(cx).into_any_element(),
        };

        div()
            .size_full()
            .flex()
            .bg(to_hsla(p.window_bg))
            .text_color(to_hsla(p.text))
            .child(self.render_sidebar(cx))
            .child(
                div()
                    .flex_1()
                    .h_full()
                    .flex()
                    .flex_col()
                    .p(px(20.))
                    .bg(to_hsla(p.content_bg))
                    .child(
                        div()
                            .pb(px(14.))
                            .text_size(px(20.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(to_hsla(p.text))
                            .child(heading),
                    )
                    .when_some(self.render_pending_offers(cx), |d, el| d.child(el))
                    .child(div().flex_1().child(body))
                    .when_some(self.status_note.clone(), |d, note| {
                        d.child(
                            div()
                                .pt(px(10.))
                                .text_size(px(12.))
                                .text_color(to_hsla(p.text_secondary))
                                .child(note),
                        )
                    }),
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

    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .run(move |cx| {
            let size_pair = if share_mode {
                (px(620.), px(460.))
            } else {
                (px(860.), px(560.))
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
                window_min_size: Some(size(px(560.), px(400.))),
                window_background: WindowBackgroundAppearance::MicaBackdrop,
                ..Default::default()
            };
            let _ = cx.open_window(opts, move |_window, cx| {
                cx.new(|cx| EasyConnectView::new(paths, share_mode, cx))
            });
        });
}
