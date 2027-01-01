//! Per-user Windows Explorer context-menu integration (`"Send with EasyConnect"`).
//! Writes ONLY under `HKCU\Software\Classes\*\shell\EasyConnectSend` (zero admin, zero HKLM).

#[cfg(target_os = "windows")]
mod imp {
    use winreg::RegKey;
    use winreg::enums::HKEY_CURRENT_USER;

    const VERB_PATH: &str = r"Software\Classes\*\shell\EasyConnectSend";
    const CMD_PATH: &str = r"Software\Classes\*\shell\EasyConnectSend\command";

    pub fn is_registered() -> bool {
        RegKey::predef(HKEY_CURRENT_USER)
            .open_subkey(CMD_PATH)
            .is_ok()
    }

    pub fn register_current_user() -> Result<(), String> {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let exe_str = exe.to_string_lossy();
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let (verb, _) = hkcu.create_subkey(VERB_PATH).map_err(|e| e.to_string())?;
        verb.set_value("", &"Send with EasyConnect")
            .map_err(|e| e.to_string())?;
        verb.set_value("Icon", &format!("\"{exe_str}\",0"))
            .map_err(|e| e.to_string())?;
        let (cmd, _) = hkcu.create_subkey(CMD_PATH).map_err(|e| e.to_string())?;
        cmd.set_value("", &format!("\"{exe_str}\" --share \"%1\""))
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn unregister_current_user() -> Result<(), String> {
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        if hkcu.open_subkey(VERB_PATH).is_ok() {
            hkcu.delete_subkey_all(VERB_PATH)
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }
}

#[cfg(not(target_os = "windows"))]
mod imp {
    pub fn is_registered() -> bool {
        false
    }
    pub fn register_current_user() -> Result<(), String> {
        Err("Explorer integration is Windows-only".into())
    }
    pub fn unregister_current_user() -> Result<(), String> {
        Ok(())
    }
}

pub use imp::{is_registered, register_current_user, unregister_current_user};
