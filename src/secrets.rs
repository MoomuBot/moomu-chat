//! Moomu Chat keeps its Moomu sign-in in the operating system's credential store. Moomu keeps
//! the Kick, Twitch and YouTube sign-ins and lends them; none is kept here.
//!
//! The app was called Sylva Chat and kept its sign-ins under `app.sylva.chat`. The first time
//! an entry is read and only the old name has it, it moves over: written under the new name,
//! then removed from the old, so signing out later can't bring an old sign-in back.

const SERVICE: &str = "app.moomu.chat";
/// Where Sylva Chat kept the same entries.
const LEGACY_SERVICE: &str = "app.sylva.chat";
/// Where older versions kept their own Twitch sign-in.
const TWITCH: &str = "twitch-tokens";
/// Use the same credential entry that Control signs out of. A second, stale
/// entry must not keep a borrowed session alive when Control disconnects.
const DESKTOP_SERVICE: &str = "app.pine.desktop";

fn entry(service: &str, name: &str) -> Result<keyring::Entry, String> {
    keyring::Entry::new(service, name).map_err(|e| format!("credential store unavailable: {e}"))
}

fn read_raw(service: &str, name: &str) -> Result<Option<String>, String> {
    match entry(service, name)?.get_password() {
        Ok(v) => Ok(Some(v)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(e) => Err(format!("could not read saved credentials: {e}")),
    }
}

fn delete(service: &str, name: &str) -> Result<(), String> {
    match entry(service, name)?.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(e) => Err(format!("could not remove saved credentials: {e}")),
    }
}

/// Our entry `name`, moving it over from Sylva Chat's store when only that one has it. A store
/// that can't be written still hands back the old value, so the sign-in keeps working.
fn read(name: &str) -> Result<Option<String>, String> {
    if let Some(v) = read_raw(SERVICE, name)? {
        return Ok(Some(v));
    }
    let Ok(Some(old)) = read_raw(LEGACY_SERVICE, name) else { return Ok(None) };
    match entry(SERVICE, name).and_then(|e| e.set_password(&old).map_err(|e| e.to_string())) {
        Ok(()) => {
            if let Err(e) = delete(LEGACY_SERVICE, name) {
                log::warn!("moved {name} to {SERVICE} but could not remove it from {LEGACY_SERVICE}: {e}");
            }
        }
        Err(e) => log::warn!("could not move {name} to {SERVICE}: {e}"),
    }
    Ok(Some(old))
}

/// Writes our entry `name`. An older copy under Sylva Chat's name goes, so it can't come back.
fn write(name: &str, value: &str) -> Result<(), String> {
    entry(SERVICE, name)?.set_password(value).map_err(|e| format!("could not save credentials: {e}"))?;
    let _ = delete(LEGACY_SERVICE, name);
    Ok(())
}

/// Removes our entry `name` under both names.
fn remove(name: &str) -> Result<(), String> {
    let legacy = delete(LEGACY_SERVICE, name);
    delete(SERVICE, name).and(legacy)
}

/// Sign-ins that versions before Moomu kept the platforms made on this computer. Moomu Chat
/// now uses only the sign-ins Moomu lends.
const OLD_SIGN_INS: [&str; 3] = [TWITCH, "kick-tokens", "youtube-tokens"];

/// Removes the sign-ins older versions made on this computer, under both names, so a platform
/// that ended one can't warn about it again. The Moomu sign-in stays. Quiet: an entry that can't
/// be removed is only logged, and is never read again.
pub fn forget_old_sign_ins() {
    for name in OLD_SIGN_INS {
        if let Err(e) = remove(name) {
            log::warn!("{name}: {e}");
        }
    }
}

/// Moomu Chat's own Moomu sign-in.
const MOOMU: &str = "moomu-token";
/// Where Moomu Control keeps its Moomu sign-in (its name from before the rename).
const DESKTOP_MOOMU: &str = "sylva-token";

/// Where a Moomu sign-in came from.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MoomuSource {
    Chat,
    Control,
}

/// The Moomu token to use: Moomu Chat's own, or else Moomu Control's on this computer. Signing
/// out here leaves an empty entry, so Moomu Control's sign-in isn't picked up again.
pub fn load_moomu() -> Result<Option<(String, MoomuSource)>, String> {
    match read(MOOMU)? {
        Some(t) if t.is_empty() => return Ok(None),
        Some(t) => return Ok(Some((t, MoomuSource::Chat))),
        None => {}
    }
    Ok(read_raw(DESKTOP_SERVICE, DESKTOP_MOOMU)?.filter(|t| !t.is_empty()).map(|t| (t, MoomuSource::Control)))
}

pub fn save_moomu(token: &str) -> Result<(), String> {
    write(MOOMU, token)
}

/// Signs out of Moomu here. Moomu Control's own sign-in stays as it is.
pub fn clear_moomu() -> Result<(), String> {
    write(MOOMU, "")
}
