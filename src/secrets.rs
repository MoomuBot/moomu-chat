//! Moomu Chat keeps its Twitch sign-in in the operating system's credential store, apart from
//! Moomu Control's, because it asks Twitch for chat and moderation permissions.
//!
//! The app was called Sylva Chat and kept its sign-ins under `app.sylva.chat`. The first time
//! an entry is read and only the old name has it, it moves over: written under the new name,
//! then removed from the old, so signing out later can't bring an old sign-in back.

use crate::twitch::TwitchTokens;

const SERVICE: &str = "app.moomu.chat";
/// Where Sylva Chat kept the same entries.
const LEGACY_SERVICE: &str = "app.sylva.chat";
const TWITCH: &str = "twitch-tokens";
/// Moomu Control's stores, newest first, read only to suggest the Client ID it already uses.
const DESKTOP_SERVICES: [&str; 2] = ["app.moomu.control", "app.pine.desktop"];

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

pub fn load_twitch() -> Result<Option<TwitchTokens>, String> {
    Ok(read(TWITCH)?.and_then(|s| serde_json::from_str(&s).ok()))
}

pub fn save_twitch(t: &TwitchTokens) -> Result<(), String> {
    let s = serde_json::to_string(t).map_err(|e| e.to_string())?;
    write(TWITCH, &s)
}

pub fn clear_twitch() -> Result<(), String> {
    remove(TWITCH)
}

/// A Kick or YouTube sign-in, with the app it was made with, by service: "kick" or "youtube".
pub fn load_platform(service: &str) -> Result<Option<crate::oauth::Tokens>, String> {
    Ok(read(&format!("{service}-tokens"))?.and_then(|s| serde_json::from_str(&s).ok()))
}

pub fn save_platform(service: &str, t: &crate::oauth::Tokens) -> Result<(), String> {
    let s = serde_json::to_string(t).map_err(|e| e.to_string())?;
    write(&format!("{service}-tokens"), &s)
}

/// Forgets the sign-in but keeps the app's Client ID and secret, so signing in again needs
/// nothing typed.
pub fn clear_platform(service: &str, keep_app: Option<&crate::oauth::Tokens>) -> Result<(), String> {
    match keep_app {
        Some(t) => {
            save_platform(service, &crate::oauth::Tokens { client_id: t.client_id.clone(), client_secret: t.client_secret.clone(), ..Default::default() })
        }
        None => remove(&format!("{service}-tokens")),
    }
}

/// The Client ID Moomu Control signed in to Twitch with, if it has one.
pub fn desktop_client_id() -> Option<String> {
    DESKTOP_SERVICES.iter().find_map(|svc| {
        let s = read_raw(svc, TWITCH).ok()??;
        let t: TwitchTokens = serde_json::from_str(&s).ok()?;
        Some(t.client_id).filter(|c| !c.is_empty())
    })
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
    Ok(DESKTOP_SERVICES.iter().find_map(|svc| read_raw(svc, DESKTOP_MOOMU).ok().flatten().filter(|t| !t.is_empty())).map(|t| (t, MoomuSource::Control)))
}

pub fn save_moomu(token: &str) -> Result<(), String> {
    write(MOOMU, token)
}

/// Signs out of Moomu here. Moomu Control's own sign-in stays as it is.
pub fn clear_moomu() -> Result<(), String> {
    write(MOOMU, "")
}
