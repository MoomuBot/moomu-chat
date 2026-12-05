//! Moomu Chat was called Sylva Chat. Before the window opens, this carries an older copy's
//! settings over and, on macOS, gives the app in Applications its new name. Sign-ins move in
//! `secrets`. Nothing here may stop the app from opening: every step that fails is logged and
//! skipped.

/// The id this app goes by: the folder its settings are kept in, the window's app id.
pub const APP_ID: &str = "app.moomu.chat";
/// Sylva Chat's id, where an older copy kept its settings.
const LEGACY_APP_ID: &str = "app.sylva.chat";

/// Copies Sylva Chat's saved settings, pins and window size into Moomu Chat's folder, the first
/// time only: once Moomu Chat has saved anything, the old folder is left alone. The old folder
/// stays as it was, so going back to an older copy still finds its settings.
pub fn carry_settings_over() {
    let (Some(new), Some(old)) = (eframe::storage_dir(APP_ID), eframe::storage_dir(LEGACY_APP_ID)) else { return };
    if new == old || new.join("app.ron").exists() || !old.join("app.ron").is_file() {
        return;
    }
    if let Err(e) = copy_dir(&old, &new) {
        log::warn!("could not copy settings from {}: {e}", old.display());
    }
}

fn copy_dir(from: &std::path::Path, to: &std::path::Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for item in std::fs::read_dir(from)? {
        let item = item?;
        let dest = to.join(item.file_name());
        if item.file_type()?.is_file() && !dest.exists() {
            std::fs::copy(item.path(), dest)?;
        }
    }
    Ok(())
}

/// On macOS an update replaces what is inside the app but keeps its name in Applications, so a
/// copy installed as Sylva Chat would still be called that there. Renames it to Moomu Chat and
/// opens it again from the new name. True when the renamed copy is opening and this one should
/// quit.
#[cfg(target_os = "macos")]
pub fn rename_app_bundle() -> bool {
    use std::path::Path;
    let Ok(exe) = std::env::current_exe() else { return false };
    let Some(bundle) = exe.parent().and_then(Path::parent).and_then(Path::parent) else { return false };
    if bundle.file_name().and_then(|n| n.to_str()) != Some("Sylva Chat.app") {
        return false;
    }
    let target = bundle.with_file_name("Moomu Chat.app");
    if target.exists() {
        return false;
    }
    if let Err(e) = std::fs::rename(bundle, &target) {
        // Read only, or running from a quarantined copy: keep the old name.
        log::warn!("could not rename {} to Moomu Chat: {e}", bundle.display());
        return false;
    }
    match std::process::Command::new("open").arg("-n").arg(&target).spawn() {
        Ok(_) => true,
        Err(e) => {
            log::warn!("could not open the renamed app: {e}");
            let _ = std::fs::rename(&target, bundle);
            false
        }
    }
}

#[cfg(not(target_os = "macos"))]
pub fn rename_app_bundle() -> bool {
    false
}

#[cfg(test)]
mod tests {
    #[test]
    fn copies_once_and_keeps_the_old_folder() {
        let base = std::env::temp_dir().join(format!("moomu-legacy-{}", std::process::id()));
        let (old, new) = (base.join("old"), base.join("new"));
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(old.join("app.ron"), "old").unwrap();
        super::copy_dir(&old, &new).unwrap();
        assert_eq!(std::fs::read_to_string(new.join("app.ron")).unwrap(), "old");
        assert!(old.join("app.ron").exists());
        // A file Moomu Chat already has is never overwritten.
        std::fs::write(new.join("app.ron"), "new").unwrap();
        super::copy_dir(&old, &new).unwrap();
        assert_eq!(std::fs::read_to_string(new.join("app.ron")).unwrap(), "new");
        let _ = std::fs::remove_dir_all(&base);
    }
}
