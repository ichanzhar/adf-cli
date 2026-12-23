//! The system keychain, through the command that comes with the system:
//! `/usr/bin/security` on macOS, `/usr/bin/secret-tool` (libsecret) on Linux.
//!
//! This is how the GitHub CLI stores its token on macOS. It needs no extra
//! crates and no code signing. The price: any program running as the same
//! user can ask the same command for the key.
//!
//! The key goes in through standard input, never as an argument, because
//! arguments are visible to other users in the process list.

use crate::error::{fail, Code, Fail, Res};
use crate::vault::{decode, encode, random, Key};
use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

// Tests must never touch the key of an installed adf.
const SERVICE: &str = if cfg!(test) { "adf-cli-test" } else { "adf-cli" };
const ACCOUNT: &str = "token-encryption-key";
const LIMIT: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, PartialEq)]
enum Tool {
    Security,
    SecretTool,
}

impl Tool {
    fn path(self) -> String {
        #[cfg(feature = "test-server")]
        if let Ok(p) = std::env::var("ADF_TEST_KEYCHAIN") {
            return p;
        }
        // Full paths, so a program earlier in PATH is never used.
        match self {
            Tool::Security => "/usr/bin/security",
            Tool::SecretTool => "/usr/bin/secret-tool",
        }
        .into()
    }
}

fn tool() -> Tool {
    #[cfg(feature = "test-server")]
    if std::env::var("ADF_TEST_KEYCHAIN").is_ok_and(|p| p.ends_with("security")) {
        return Tool::Security;
    }
    if cfg!(target_os = "macos") { Tool::Security } else { Tool::SecretTool }
}

struct Answer {
    ok: bool,
    out: Zeroizing<String>,
    err: String,
}

fn run(args: &[&str], input: &str) -> Res<Answer> {
    let path = tool().path();
    let child = Command::new(&path).args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn();
    let mut child = match child {
        Ok(c) => c,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let hint = if tool() == Tool::SecretTool { " (on Debian and Ubuntu: apt install libsecret-tools)" } else { "" };
            return fail(Code::Auth, format!("{path} is not installed{hint}"));
        }
        Err(e) => return fail(Code::Auth, format!("cannot run {path}: {e}")),
    };
    if let Some(mut i) = child.stdin.take() {
        // The command may exit without reading; its status tells the story.
        let _ = i.write_all(input.as_bytes());
    }
    // A keychain prompt that nobody answers must not block forever.
    let end = Instant::now() + LIMIT;
    let status = loop {
        match child.try_wait()? {
            Some(s) => break s,
            None if Instant::now() > end => {
                let _ = child.kill();
                let _ = child.wait();
                return fail(Code::Auth, "the system keychain did not answer within 60 seconds. Is it waiting for a password on your screen?");
            }
            None => std::thread::sleep(Duration::from_millis(10)),
        }
    };
    // Both answers are far smaller than a pipe buffer, so reading them after
    // the exit is safe.
    let (mut out, mut err) = (Zeroizing::new(String::with_capacity(256)), String::new());
    if let Some(mut s) = child.stdout.take() {
        let _ = s.read_to_string(&mut out);
    }
    if let Some(mut s) = child.stderr.take() {
        let _ = s.read_to_string(&mut err);
    }
    Ok(Answer { ok: status.success(), out, err: err.trim().replace('\n', " ") })
}

pub fn create() -> Res<Key> {
    let key: Key = Zeroizing::new(random::<32>());
    let text = Zeroizing::new(encode(key.as_ref()));
    // Delete first: an item made by another program keeps its old owner.
    forget()?;
    let a = match tool() {
        // Base64 needs no quoting in the `security -i` command line.
        Tool::Security => run(&["-i"], &Zeroizing::new(format!("add-generic-password -U -s {SERVICE} -a {ACCOUNT} -w {}\n", text.as_str())))?,
        Tool::SecretTool => run(&["store", "--label=adf-cli token encryption key", "service", SERVICE, "account", ACCOUNT], &text)?,
    };
    // `security -i` can report success for a command that failed, so read the
    // key back instead of trusting the status.
    match load() {
        Ok(back) if back == key => Ok(key),
        _ if !a.err.is_empty() => fail(Code::Auth, format!("the system keychain did not save the key: {}", a.err)),
        Err(e) => Err(e),
        Ok(_) => fail(Code::Auth, "the system keychain did not save the key"),
    }
}

pub fn load() -> Res<Key> {
    let a = match tool() {
        Tool::Security => run(&["find-generic-password", "-s", SERVICE, "-a", ACCOUNT, "-w"], "")?,
        Tool::SecretTool => run(&["lookup", "service", SERVICE, "account", ACCOUNT], "")?,
    };
    if !a.ok || a.out.trim().is_empty() {
        let missing = a.err.is_empty() || a.err.contains("could not be found");
        return fail(
            Code::Auth,
            if missing {
                "the key is not in the system keychain. The user must run `adf configure` in their own terminal.".to_string()
            } else {
                format!("the system keychain did not give the key: {}. It may be locked, or this session may have no access to it.", a.err.trim_end_matches('.'))
            },
        );
    }
    let bytes = decode(a.out.trim()).map(Zeroizing::new);
    match bytes.and_then(|b| <[u8; 32]>::try_from(b.as_slice()).ok()) {
        Some(k) => Ok(Zeroizing::new(k)),
        None => fail(Code::Auth, "the key in the system keychain is damaged. The user must run `adf configure` in their own terminal."),
    }
}

pub fn forget() -> Res<()> {
    let a = match tool() {
        Tool::Security => run(&["delete-generic-password", "-s", SERVICE, "-a", ACCOUNT], "")?,
        Tool::SecretTool => run(&["clear", "service", SERVICE, "account", ACCOUNT], "")?,
    };
    if a.ok || a.err.is_empty() || a.err.contains("could not be found") {
        Ok(())
    } else {
        Err(Fail { code: Code::Auth, msg: format!("the system keychain refused to delete the old key: {}", a.err) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Needs an unlocked keychain, so it runs only on request (CI does):
    /// cargo test -p adf-cli --bin adf -- --ignored real_keychain
    #[test]
    #[ignore = "uses the real system keychain"]
    fn real_keychain() {
        let first = create().map_err(|e| e.msg).unwrap();
        assert!(load().is_ok_and(|k| k == first));
        let second = create().map_err(|e| e.msg).unwrap();
        assert!(first != second && load().is_ok_and(|k| k == second), "a new key replaces the old one");
        forget().map_err(|e| e.msg).unwrap();
        assert!(load().unwrap_err().msg.contains("not in the system keychain"));
        forget().map_err(|e| e.msg).expect("deleting twice is fine");
    }
}
