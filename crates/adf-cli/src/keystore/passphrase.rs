//! Linux without a desktop keyring, or `configure --passphrase`: passphrase,
//! PBKDF2, and the kernel keyring with a time limit.

use crate::error::{fail, Code, Res};
use crate::tty::Tty;
use crate::vault::{self, decode, derive, encode, random, Key, ITERATIONS};
use serde_json::{json, Value};
use std::ffi::CStr;
use zeroize::Zeroizing;

const NAME: &CStr = c"adf-cli:key";
const TYPE: &CStr = c"user";
const USER_KEYRING: libc::c_long = -4;
// keyctl(2) operations, from linux/keyctl.h.
const REVOKE: libc::c_long = 3;
const SETPERM: libc::c_long = 5;
const UNLINK: libc::c_long = 9;
const SEARCH: libc::c_long = 10;
const READ: libc::c_long = 11;
const SET_TIMEOUT: libc::c_long = 15;
// Everything for the holder; view, read and search for the same user, which is
// needed in sessions that are not linked to the user keyring (cron, some ssh).
const PERM: libc::c_long = 0x3f0b_0000;

pub fn create(tty: &mut Tty) -> Res<(Key, Value)> {
    tty.say("\nChoose a passphrase. It encrypts the tokens and is never saved.\nYou will type it once per working day, for `adf unlock`.");
    let pass = loop {
        let a = tty.secret("Passphrase (12 characters or more)")?;
        if a.chars().count() < 12 {
            tty.say("Too short.");
            continue;
        }
        if *a == *tty.secret("Repeat it")? {
            break a;
        }
        tty.say("They differ, try again.");
    };
    let salt = random::<16>();
    let key = derive(&pass, &salt, ITERATIONS)?;
    remember(&key, 8)?;
    Ok((key, json!({"store": "passphrase", "kdf": "PBKDF2-HMAC-SHA256", "iterations": ITERATIONS, "salt": encode(&salt)})))
}

fn from_passphrase(settings: &Value, pass: &vault::Secret) -> Res<Key> {
    let salt = settings["salt"].as_str().and_then(decode).filter(|s| s.len() >= 16);
    let n = settings["iterations"].as_u64().and_then(|n| u32::try_from(n).ok());
    match (salt, n) {
        (Some(s), Some(n)) => derive(pass, &s, n),
        _ => fail(Code::Auth, "the key settings in the config are damaged; run `adf configure`"),
    }
}

/// Add the key to the user keyring and set when the kernel forgets it.
fn remember(key: &Key, hours: usize) -> Res<()> {
    let secs = (hours * 3600) as libc::c_long;
    // SAFETY: the pointers are valid for the call and the length matches.
    unsafe {
        let id = libc::syscall(libc::SYS_add_key, TYPE.as_ptr(), NAME.as_ptr(), key.as_ptr(), key.len(), USER_KEYRING);
        if id < 0 {
            return fail(Code::Auth, format!("the kernel keyring is not available: {}", std::io::Error::last_os_error()));
        }
        if libc::syscall(libc::SYS_keyctl, SET_TIMEOUT, id, secs) < 0 || libc::syscall(libc::SYS_keyctl, SETPERM, id, PERM) < 0 {
            let e = std::io::Error::last_os_error();
            libc::syscall(libc::SYS_keyctl, REVOKE, id);
            return fail(Code::Auth, format!("cannot set a time limit on the key: {e}"));
        }
    }
    Ok(())
}

fn find() -> Option<libc::c_long> {
    // SAFETY: only passes valid C strings.
    let id = unsafe { libc::syscall(libc::SYS_keyctl, SEARCH, USER_KEYRING, TYPE.as_ptr(), NAME.as_ptr(), 0 as libc::c_long) };
    (id > 0).then_some(id)
}

pub fn load() -> Res<Key> {
    let mut key = Key::default();
    if let Some(id) = find() {
        // SAFETY: the buffer is 32 bytes long and we pass that length.
        let n = unsafe { libc::syscall(libc::SYS_keyctl, READ, id, key.as_mut_ptr(), key.len()) };
        if n == 32 {
            return Ok(key);
        }
    }
    fail(Code::Auth, "adf is locked. The user must run `adf unlock` in their own terminal.")
}

pub fn unlock(settings: &Value, hours: usize, check: &dyn Fn(&Key) -> Res<()>) -> Res<String> {
    if !(1..=24).contains(&hours) {
        return fail(Code::Usage, "--hours must be from 1 to 24");
    }
    let mut tty = Tty::open("unlock")?;
    let pass: Zeroizing<String> = tty.secret("Passphrase")?;
    let key = from_passphrase(settings, &pass)?;
    if check(&key).is_err() {
        return fail(Code::Auth, "wrong passphrase");
    }
    remember(&key, hours)?;
    Ok(format!("unlocked for {hours} hours"))
}

pub fn lock() -> Res<String> {
    match find() {
        None => Ok("already locked".into()),
        Some(id) => {
            // SAFETY: plain integer arguments.
            let r = unsafe { libc::syscall(libc::SYS_keyctl, UNLINK, id, USER_KEYRING) };
            if r < 0 {
                return fail(Code::General, format!("cannot remove the key: {}", std::io::Error::last_os_error()));
            }
            Ok("locked".into())
        }
    }
}
