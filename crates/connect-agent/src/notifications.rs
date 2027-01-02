//! Native Windows 10/11 interactive toast notifications for EasyConnect.
//!
//! Features:
//! - Automatic per-user AUMID registration (`HKCU\Software\Classes\AppUserModelId\EasySystem.EasyConnect`)
//!   so toasts work reliably even in portable/dev builds without an MSIX package or Start Menu shortcut.
//! - Interactive foreground action buttons (`Accept` / `Decline` for incoming transfers,
//!   `Open Folder` for received files, `Open EasyConnect` for status/clipboard).
//! - Live toast registry (`LIVE`) so WinRT `Activated` event handlers remain alive until clicked or replaced.
//! - Strict XML escaping (including quotes and control characters) for untrusted peer/file names.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, Once};

use windows::Data::Xml::Dom::XmlDocument;
use windows::Foundation::TypedEventHandler;
use windows::UI::Notifications::{
    NotificationSetting, ToastActivatedEventArgs, ToastNotification, ToastNotificationManager,
};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_WRITE, REG_OPTION_NON_VOLATILE, REG_SZ, RegCloseKey,
    RegCreateKeyExW, RegSetValueExW,
};
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize};
use windows::core::{HSTRING, IInspectable, Interface, PCWSTR};

pub(crate) const APP_ID: &str = "EasySystem.EasyConnect";
const GROUP: &str = "easyconnect";

static REGISTER_ONCE: Once = Once::new();
static LIVE: Mutex<Option<HashMap<String, ToastNotification>>> = Mutex::new(None);

#[derive(Clone, Debug)]
struct ToastButton {
    label: String,
    argument: String,
}

#[derive(Clone, Debug)]
struct ToastSpec {
    tag: String,
    title: String,
    lines: Vec<String>,
    launch: String,
    buttons: Vec<ToastButton>,
    stays: bool,
}

fn wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn find_icon_path() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    [
        dir.join("easyconnect.png"),
        dir.join("easyconnect.ico"),
        dir.join("assests").join("easyconnect.png"),
        dir.join("..").join("..").join("assests").join("easyconnect.png"),
    ]
    .into_iter()
    .find(|p| p.is_file())
}

fn find_ui_exe() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    [
        dir.join("easyconnect-ui.exe"),
        dir.join("..").join("easyconnect-ui.exe"),
    ]
    .into_iter()
    .find(|p| p.is_file())
}

fn launch_ui() {
    if let Some(ui) = find_ui_exe() {
        let _ = std::process::Command::new(ui).spawn();
    }
}

fn open_folder(dir: &Path) {
    let _ = std::process::Command::new("explorer.exe").arg(dir).spawn();
}

/// Ensures `HKCU\Software\Classes\AppUserModelId\EasySystem.EasyConnect` is registered
/// so Windows Action Center displays our toasts with the EasyConnect display name and icon.
pub(crate) fn ensure_aumid_registered() {
    REGISTER_ONCE.call_once(|| {
        let subkey = wide_null(&format!(r"Software\Classes\AppUserModelId\{APP_ID}"));
        let mut hkey = HKEY::default();
        let status = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(subkey.as_ptr()),
                Some(0),
                PCWSTR::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_WRITE,
                None,
                &mut hkey,
                None,
            )
        };
        if status.is_err() {
            tracing::debug!("Could not register EasyConnect AUMID: {status:?}");
            return;
        }
        let set_sz = |name: &str, val: &str| {
            let k = wide_null(name);
            let v = wide_null(val);
            let bytes = unsafe {
                std::slice::from_raw_parts(v.as_ptr() as *const u8, v.len() * 2)
            };
            let _ = unsafe { RegSetValueExW(hkey, PCWSTR(k.as_ptr()), Some(0), REG_SZ, Some(bytes)) };
        };
        set_sz("DisplayName", "EasyConnect");
        if let Some(icon) = find_icon_path() {
            set_sz("IconUri", &icon.to_string_lossy());
        }
        let _ = unsafe { RegCloseKey(hkey) };
    });
}

/// Safe XML escaping (text + attribute values) dropping invalid XML 1.0 control chars.
pub(crate) fn escape_xml(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            '\t' => out.push(c),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

pub(crate) fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

fn build_xml(spec: &ToastSpec) -> String {
    let mut xml = String::with_capacity(256);
    xml.push_str(&format!(r#"<toast launch="{}""#, escape_xml(&spec.launch)));
    if spec.stays {
        xml.push_str(r#" scenario="reminder""#);
    }
    xml.push_str(r#"><visual><binding template="ToastGeneric">"#);
    xml.push_str(&format!("<text>{}</text>", escape_xml(&spec.title)));
    for line in spec.lines.iter().take(2) {
        xml.push_str(&format!("<text>{}</text>", escape_xml(line)));
    }
    xml.push_str("</binding></visual>");
    if !spec.buttons.is_empty() {
        xml.push_str("<actions>");
        for btn in spec.buttons.iter().take(5) {
            xml.push_str(&format!(
                r#"<action content="{}" arguments="{}" activationType="foreground"/>"#,
                escape_xml(&btn.label),
                escape_xml(&btn.argument),
            ));
        }
        xml.push_str("</actions>");
    }
    xml.push_str("</toast>");
    xml
}

fn post_toast(
    spec: &ToastSpec,
    on_activate: impl Fn(String) + Send + Sync + 'static,
) {
    ensure_aumid_registered();

    fn inner(
        spec: &ToastSpec,
        on_activate: impl Fn(String) + Send + Sync + 'static,
    ) -> windows::core::Result<()> {
        let notifier = ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(APP_ID))?;
        if notifier.Setting()? != NotificationSetting::Enabled {
            tracing::debug!("Windows notifications disabled for {APP_ID}");
            return Ok(());
        }
        let doc = XmlDocument::new()?;
        doc.LoadXml(&HSTRING::from(build_xml(spec)))?;
        let toast = ToastNotification::CreateToastNotification(&doc)?;
        let tag_h = HSTRING::from(spec.tag.as_str());
        let group_h = HSTRING::from(GROUP);
        let _ = toast.SetTag(&tag_h);
        let _ = toast.SetGroup(&group_h);
        toast.Activated(&TypedEventHandler::<ToastNotification, IInspectable>::new(
            move |_, args| {
                if let Some(args) = args.as_ref()
                    && let Ok(args) = args.cast::<ToastActivatedEventArgs>()
                    && let Ok(arg) = args.Arguments()
                {
                    on_activate(arg.to_string());
                }
                Ok(())
            },
        ))?;
        notifier.Show(&toast)?;
        LIVE.lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_or_insert_with(HashMap::new)
            .insert(spec.tag.clone(), toast);
        Ok(())
    }

    // Worker threads may not have an initialized WinRT apartment.
    let result = unsafe {
        match RoInitialize(RO_INIT_MULTITHREADED) {
            Ok(()) => {
                let res = inner(spec, on_activate);
                RoUninitialize();
                res
            }
            // RPC_E_CHANGED_MODE (0x80010106) means the thread already has an STA apartment.
            Err(err) if err.code().0 as u32 == 0x80010106 => inner(spec, on_activate),
            Err(err) => Err(err),
        }
    };
    if let Err(error) = result {
        tracing::debug!("Windows notification unavailable: {error}");
    }
}

/// Removes a previously posted toast by tag (e.g. once an incoming offer is answered or expires).
pub(crate) fn remove(tag: &str) {
    if let Some(live) = LIVE.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        live.remove(tag);
    }
    if let Ok(history) = ToastNotificationManager::History() {
        let _ = history.RemoveGroupedTagWithId(
            &HSTRING::from(tag),
            &HSTRING::from(GROUP),
            &HSTRING::from(APP_ID),
        );
    }
}

/// General status/result toast (e.g. outgoing send completed or failed).
pub(crate) fn show(title: &str, message: &str) {
    let spec = ToastSpec {
        tag: "status".into(),
        title: title.into(),
        lines: vec![message.into()],
        launch: "open-app".into(),
        buttons: vec![ToastButton {
            label: "Open EasyConnect".into(),
            argument: "open-app".into(),
        }],
        stays: false,
    };
    post_toast(&spec, |arg| {
        if arg == "open-app" {
            launch_ui();
        }
    });
}

/// Interactive incoming transfer request with Accept / Decline buttons wired directly into consent.
pub(crate) fn show_incoming_offer(
    offer_id: &str,
    peer_name: &str,
    item_count: usize,
    total_bytes: u64,
    on_decision: impl Fn(bool) + Send + Sync + 'static,
) {
    let tag = format!("offer-{offer_id}");
    let details = format!(
        "{item_count} item{} · {}",
        if item_count == 1 { "" } else { "s" },
        format_bytes(total_bytes)
    );
    let spec = ToastSpec {
        tag: tag.clone(),
        title: format!("Incoming files from {peer_name}"),
        lines: vec![details, "Accept to save or decline to reject.".into()],
        launch: "open-app".into(),
        buttons: vec![
            ToastButton {
                label: "Accept".into(),
                argument: format!("accept:{offer_id}"),
            },
            ToastButton {
                label: "Decline".into(),
                argument: format!("decline:{offer_id}"),
            },
        ],
        stays: true,
    };
    let accept_arg = format!("accept:{offer_id}");
    let decline_arg = format!("decline:{offer_id}");
    post_toast(&spec, move |arg| {
        if arg == accept_arg {
            on_decision(true);
            remove(&tag);
        } else if arg == decline_arg {
            on_decision(false);
            remove(&tag);
        } else {
            launch_ui();
        }
    });
}

/// Completed incoming transfer toast with a one-click "Open Folder" action.
pub(crate) fn show_received(
    peer_name: &str,
    item_count: usize,
    total_bytes: u64,
    save_dir: PathBuf,
) {
    let summary = format!(
        "{item_count} item{} ({}) saved from {peer_name}",
        if item_count == 1 { "" } else { "s" },
        format_bytes(total_bytes)
    );
    let spec = ToastSpec {
        tag: "received".into(),
        title: "Files received".into(),
        lines: vec![summary],
        launch: "open-folder".into(),
        buttons: vec![
            ToastButton {
                label: "Open Folder".into(),
                argument: "open-folder".into(),
            },
            ToastButton {
                label: "Open EasyConnect".into(),
                argument: "open-app".into(),
            },
        ],
        stays: false,
    };
    post_toast(&spec, move |arg| {
        if arg == "open-folder" {
            open_folder(&save_dir);
        } else {
            launch_ui();
        }
    });
}

/// EasyClip clipboard arrival alert (parity with Android).
pub(crate) fn show_clipboard(peer_name: &str, preview: &str) {
    let snippet: String = preview.trim().chars().take(90).collect();
    let spec = ToastSpec {
        tag: "clipboard".into(),
        title: format!("Clipboard from {peer_name}"),
        lines: vec![if snippet.is_empty() {
            "New clipboard text received. Open EasyConnect to copy.".into()
        } else {
            snippet
        }],
        launch: "open-app".into(),
        buttons: vec![ToastButton {
            label: "Open EasyConnect".into(),
            argument: "open-app".into(),
        }],
        stays: false,
    };
    post_toast(&spec, |_| launch_ui());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_untrusted_peer_and_file_names() {
        let evil = r#"Phone"/><action content="bad" arguments="x"/><text>"#;
        let spec = ToastSpec {
            tag: "t".into(),
            title: evil.into(),
            lines: vec!["a & b <c>".into(), "it's\u{0}ok".into()],
            launch: "open-app".into(),
            buttons: vec![
                ToastButton {
                    label: "Accept".into(),
                    argument: "accept:1".into(),
                },
                ToastButton {
                    label: "Decline".into(),
                    argument: "decline:1".into(),
                },
            ],
            stays: true,
        };
        let xml = build_xml(&spec);
        assert_eq!(xml.matches("<action ").count(), 2);
        assert!(xml.contains("scenario=\"reminder\""));
        assert!(xml.contains("a &amp; b &lt;c&gt;"));
        assert!(xml.contains("it&apos;sok"));
        assert!(!xml.contains('\u{0}'));
        // Validate with Windows XML parser
        let doc = XmlDocument::new().unwrap();
        doc.LoadXml(&HSTRING::from(xml)).unwrap();
    }

    #[test]
    fn formats_byte_sizes() {
        assert_eq!(format_bytes(500), "500 B");
        assert_eq!(format_bytes(2048), "2 KB");
        assert_eq!(format_bytes(18_400_000), "17.5 MB");
    }
}
