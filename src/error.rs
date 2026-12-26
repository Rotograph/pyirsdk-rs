use std::fmt;

/// Result alias for `pyirsdk` operations.
pub type Result<T> = std::result::Result<T, Error>;

/// Errors produced while parsing iRacing binary telemetry, `.ibt` files, YAML session info,
/// broadcast arguments, or (on Windows) communicating with the live simulator.
#[derive(Debug)]
pub enum Error {
    Io(std::io::Error),
    TruncatedData {
        context: &'static str,
        needed: usize,
        available: usize,
    },
    InvalidHeader {
        detail: String,
    },
    InvalidVarType(i32),
    InvalidVarHeader {
        name: String,
        detail: String,
    },
    OutOfBounds {
        context: &'static str,
        offset: usize,
        len: usize,
        available: usize,
    },
    InvalidArgument {
        context: &'static str,
        detail: String,
    },
    YamlParse(String),
    TornRead {
        attempts: usize,
    },
    NotInitialized,
    #[cfg(windows)]
    Win32 {
        api: &'static str,
        code: u32,
    },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(err) => write!(f, "I/O error: {err}"),
            Self::TruncatedData {
                context,
                needed,
                available,
            } => write!(
                f,
                "truncated data while reading {context}: needed {needed} bytes, only {available} available"
            ),
            Self::InvalidHeader { detail } => write!(f, "invalid header: {detail}"),
            Self::InvalidVarType(raw) => write!(f, "invalid variable type code: {raw}"),
            Self::InvalidVarHeader { name, detail } => {
                write!(f, "invalid variable header '{name}': {detail}")
            }
            Self::OutOfBounds {
                context,
                offset,
                len,
                available,
            } => write!(
                f,
                "out-of-bounds access in {context}: range {offset}..{} exceeds available {available} bytes",
                offset.saturating_add(*len)
            ),
            Self::InvalidArgument { context, detail } => {
                write!(f, "invalid argument in {context}: {detail}")
            }
            Self::YamlParse(detail) => write!(f, "YAML session info parse error: {detail}"),
            Self::TornRead { attempts } => {
                write!(
                    f,
                    "shared-memory torn read did not stabilize after {attempts} attempts"
                )
            }
            Self::NotInitialized => write!(f, "IRSDK session is not initialized"),
            #[cfg(windows)]
            Self::Win32 { api, code } => {
                write!(f, "Windows API call '{api}' failed with error code {code}")
            }
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(err) => Some(err),
            _ => None,
        }
    }
}

impl From<std::io::Error> for Error {
    fn from(err: std::io::Error) -> Self {
        Self::Io(err)
    }
}
