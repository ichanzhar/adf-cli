//! One error type: a message for the reader and a stable exit code.

#[derive(Clone, Copy, Debug, PartialEq)]
#[repr(u8)]
pub enum Code {
    General = 1,
    Usage = 2,
    Auth = 3,
    NotFound = 4,
    Conflict = 5,
    RateLimit = 6,
    Network = 7,
    Rejected = 8,
}

#[derive(Debug)]
pub struct Fail {
    pub code: Code,
    pub msg: String,
}

pub type Res<T> = Result<T, Fail>;

pub fn fail<T>(code: Code, msg: impl Into<String>) -> Res<T> {
    Err(Fail { code, msg: msg.into() })
}

pub fn usage<T>(msg: impl Into<String>) -> Res<T> {
    fail(Code::Usage, msg)
}

/// Plain string errors from `adf-core` are about content that cannot be used.
impl From<String> for Fail {
    fn from(msg: String) -> Self {
        Fail { code: Code::Rejected, msg }
    }
}

impl From<std::io::Error> for Fail {
    fn from(e: std::io::Error) -> Self {
        Fail { code: Code::General, msg: e.to_string() }
    }
}
