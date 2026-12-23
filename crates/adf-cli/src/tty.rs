//! Questions on the real terminal. Secrets are read with echo off and only
//! from /dev/tty, so a script or an AI agent cannot answer in your place by
//! accident.

use crate::error::{fail, usage, Code, Res};
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::os::fd::AsRawFd;
use zeroize::Zeroizing;

pub struct Tty {
    out: File,
    input: BufReader<File>,
}

struct EchoOff {
    fd: i32,
    old: libc::termios,
}

impl EchoOff {
    fn new(fd: i32) -> Res<EchoOff> {
        // SAFETY: `t` is a plain C struct that tcgetattr fills in.
        unsafe {
            let mut t: libc::termios = std::mem::zeroed();
            if libc::tcgetattr(fd, &mut t) != 0 {
                return fail(Code::General, "cannot hide input on this terminal");
            }
            let old = t;
            // ISIG off: Ctrl-C arrives as a character, so echo is always restored.
            t.c_lflag &= !(libc::ECHO | libc::ISIG);
            if libc::tcsetattr(fd, libc::TCSAFLUSH, &t) != 0 {
                return fail(Code::General, "cannot hide input on this terminal");
            }
            Ok(EchoOff { fd, old })
        }
    }
}

impl Drop for EchoOff {
    fn drop(&mut self) {
        // SAFETY: restores the settings read in `new` on the same descriptor.
        unsafe {
            libc::tcsetattr(self.fd, libc::TCSAFLUSH, &self.old);
        }
    }
}

impl Tty {
    pub fn open(what: &str) -> Res<Tty> {
        let tty = OpenOptions::new().read(true).write(true).open("/dev/tty");
        // SAFETY: isatty only inspects the descriptor.
        let interactive = unsafe { libc::isatty(0) == 1 };
        match tty {
            Ok(f) if interactive => Ok(Tty { out: f.try_clone()?, input: BufReader::new(f) }),
            _ => usage(format!("`adf {what}` asks for secrets, so run it yourself in a terminal")),
        }
    }

    pub fn say(&mut self, s: &str) {
        let _ = writeln!(self.out, "{s}");
    }

    pub fn ask(&mut self, q: &str, default: &str) -> Res<String> {
        let hint = if default.is_empty() { String::new() } else { format!(" [{default}]") };
        write!(self.out, "{q}{hint}: ")?;
        let mut s = String::new();
        if self.input.read_line(&mut s)? == 0 {
            return fail(Code::General, "cancelled");
        }
        let s = s.trim();
        Ok(if s.is_empty() { default } else { s }.to_string())
    }

    pub fn secret(&mut self, q: &str) -> Res<Zeroizing<String>> {
        write!(self.out, "{q}: ")?;
        let mut s = Zeroizing::new(String::with_capacity(4096));
        let got = {
            let _quiet = EchoOff::new(self.input.get_ref().as_raw_fd())?;
            self.input.read_line(&mut s)
        };
        writeln!(self.out)?;
        if got? == 0 || s.contains('\u{3}') {
            return fail(Code::General, "cancelled");
        }
        Ok(Zeroizing::new(s.trim().to_string()))
    }
}
