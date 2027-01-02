use windows::Data::Xml::Dom::XmlDocument;
use windows::UI::Notifications::{ToastNotification, ToastNotificationManager};
use windows::core::HSTRING;

pub(crate) fn show(title: &str, message: &str) {
    fn escape(value: &str) -> String {
        value
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    }

    fn post(title: &str, message: &str) -> windows::core::Result<()> {
        let document = XmlDocument::new()?;
        document.LoadXml(&HSTRING::from(format!(
            r#"<toast activationType="protocol" launch="easyconnect:"><visual><binding template="ToastGeneric"><text>{}</text><text>{}</text></binding></visual></toast>"#,
            escape(title),
            escape(message),
        )))?;
        let toast = ToastNotification::CreateToastNotification(&document)?;
        ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(
            "EasySystem.EasyConnect",
        ))?
        .Show(&toast)
    }

    // The agent's workers can run on threads without a WinRT apartment.
    use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize};
    let result = unsafe {
        RoInitialize(RO_INIT_MULTITHREADED).map(|()| {
            let result = post(title, message);
            RoUninitialize();
            result
        })
    }
    .and_then(|result| result);
    if let Err(error) = result {
        tracing::debug!("Windows notification unavailable: {error}");
    }
}
