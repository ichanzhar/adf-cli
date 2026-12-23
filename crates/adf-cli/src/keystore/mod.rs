//! Where the AES key lives.
//!
//! - `keychain` (default): a random key in the login keychain of the system,
//!   reached through the system's own command, the same way the GitHub CLI
//!   does it. No signing certificate and nothing to unlock.
//! - `passphrase` (Linux): used when there is no keychain, or on request.
//!   `adf unlock` keeps the key in kernel memory for a few hours. Unlike the
//!   GitHub CLI, adf never falls back to a plain text file.

use crate::error::{fail, usage, Code, Res};
use crate::tty::Tty;
use crate::vault::Key;
use serde_json::{json, Value};

mod keychain;
#[cfg(target_os = "linux")]
mod passphrase;
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
compile_error!("adf supports macOS and Linux");

/// Create the key. Returns it with the public settings to save in the config.
pub fn create(tty: &mut Tty, want_passphrase: bool) -> Res<(Key, Value)> {
    #[cfg(target_os = "linux")]
    {
        if !want_passphrase {
            match keychain::create() {
                Ok(k) => return Ok((k, json!({"store": "keychain"}))),
                Err(e) => tty.say(&format!("\nNo usable keychain here: {}", e.msg)),
            }
        }
        let made = passphrase::create(tty)?;
        // Leave no unused key behind.
        let _ = keychain::forget();
        Ok(made)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = tty;
        if want_passphrase {
            return usage("--passphrase works on Linux only; macOS always has the Keychain");
        }
        Ok((keychain::create()?, json!({"store": "keychain"})))
    }
}

pub fn load(settings: &Value) -> Res<Key> {
    #[cfg(feature = "test-server")]
    if let Ok(k) = std::env::var("ADF_TEST_KEY") {
        let mut key = Key::default();
        key.iter_mut().zip(k.bytes()).for_each(|(a, b)| *a = b);
        return Ok(key);
    }
    match settings["store"].as_str() {
        Some("keychain") => keychain::load(),
        #[cfg(target_os = "linux")]
        Some("passphrase") => passphrase::load(),
        _ => fail(Code::Auth, "the key settings in the config are not usable here. The user must run `adf configure` in their own terminal."),
    }
}

/// `check` tells whether a key opens the saved tokens.
#[cfg_attr(not(target_os = "linux"), allow(unused_variables))]
pub fn unlock(settings: &Value, hours: usize, check: &dyn Fn(&Key) -> Res<()>) -> Res<String> {
    #[cfg(target_os = "linux")]
    if settings["store"] == "passphrase" {
        return passphrase::unlock(settings, hours, check);
    }
    usage("nothing to unlock: the key is in the system keychain")
}

pub fn lock(settings: &Value) -> Res<String> {
    #[cfg(target_os = "linux")]
    if settings["store"] == "passphrase" {
        return passphrase::lock();
    }
    let _ = settings;
    usage("nothing to lock: the key is in the system keychain, which locks with your session")
}

/// Delete the key for good.
pub fn forget(settings: &Value) -> Res<()> {
    #[cfg(target_os = "linux")]
    if settings["store"] == "passphrase" {
        return passphrase::lock().map(|_| ());
    }
    if settings["store"] == "keychain" { keychain::forget() } else { Ok(()) }
}

/// For `adf status`.
pub fn describe(settings: &Value) -> &'static str {
    match settings["store"].as_str() {
        Some("keychain") if cfg!(target_os = "macos") => "macOS Keychain",
        Some("keychain") => "desktop keyring (Secret Service)",
        Some("passphrase") => "passphrase",
        _ => "none",
    }
}
