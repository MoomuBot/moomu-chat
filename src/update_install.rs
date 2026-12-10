//! Installs an update the updater has downloaded and checked.
//!
//! On Windows, cargo-packager-updater saves the installer under a random name in the temp folder
//! and starts it through a hidden PowerShell window. A program that quietly starts PowerShell to
//! run a freshly downloaded, oddly named .exe is exactly what antivirus programs look for, so
//! Windows Defender flagged updates as threats. Here the installer gets a plain name in its own
//! folder and starts directly, with the same arguments the updater would pass.

use cargo_packager_updater::Update;

/// File names start with this, like the release files: `Moomu-Chat_0.19.1_x64-setup.exe`.
#[cfg(windows)]
const FILE_PREFIX: &str = "Moomu-Chat";

/// Installs `bytes`, the verified installer for `update`. On Windows this starts the installer,
/// which closes the app and opens the new version, and this process exits.
pub fn install(update: &Update, bytes: Vec<u8>) -> Result<(), String> {
    #[cfg(windows)]
    {
        windows::install(update, bytes)
    }
    #[cfg(not(windows))]
    {
        update.install(bytes).map_err(|e| e.to_string())
    }
}

/// Downloads, checks and installs `update`.
pub fn download_and_install(update: &Update) -> Result<(), String> {
    let bytes = update.download().map_err(|e| e.to_string())?;
    install(update, bytes)
}

#[cfg(windows)]
mod windows {
    use super::{file_safe, FILE_PREFIX};
    use cargo_packager_updater::{Update, WindowsUpdateInstallMode};
    use std::{fs, path::PathBuf, process::Command};

    /// Windows refuses to start a program that asks for administrator rights this way.
    const ERROR_ELEVATION_REQUIRED: i32 = 740;

    pub fn install(update: &Update, bytes: Vec<u8>) -> Result<(), String> {
        let path = save(&update.version, &bytes).map_err(|e| format!("could not save the installer: {e}"))?;
        let args = WindowsUpdateInstallMode::Passive.nsis_args();
        match Command::new(&path).args(args).spawn() {
            Ok(_) => std::process::exit(0),
            // Installers are per user and never ask for this, but an old install might. The
            // updater's own way can raise the prompt; it exits when the installer starts.
            Err(e) if e.raw_os_error() == Some(ERROR_ELEVATION_REQUIRED) => update.install(bytes).map_err(|e| e.to_string()),
            Err(e) => Err(format!("could not start the installer: {e}")),
        }
    }

    /// Saves the installer as `%TEMP%\Moomu Chat update\Moomu-Chat_<version>_x64-setup.exe`,
    /// after clearing out installers left from earlier updates.
    fn save(version: &str, bytes: &[u8]) -> std::io::Result<PathBuf> {
        let dir = std::env::temp_dir().join(format!("{} update", FILE_PREFIX.replace('-', " ")));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir)?;
        let path = dir.join(format!("{FILE_PREFIX}_{}_x64-setup.exe", file_safe(version)));
        fs::write(&path, bytes)?;
        Ok(path)
    }
}

/// The version as announced by the release, kept to characters that are safe in a file name.
#[cfg_attr(not(windows), allow(dead_code))]
fn file_safe(version: &str) -> String {
    let safe: String = version.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+')).collect();
    let safe = safe.trim_matches('.').to_string();
    if safe.is_empty() {
        "new".into()
    } else {
        safe
    }
}

#[cfg(test)]
mod tests {
    use super::file_safe;

    #[test]
    fn versions_become_plain_file_names() {
        assert_eq!(file_safe("0.19.1"), "0.19.1");
        assert_eq!(file_safe("1.0.0-beta.2+build"), "1.0.0-beta.2+build");
        assert_eq!(file_safe("..\\..\\evil"), "evil");
        assert_eq!(file_safe("../"), "new");
    }
}
