//! Pure Rust port of `kutu/pyirsdk` for reading iRacing live telemetry (Windows shared memory)
//! and offline `.ibt` telemetry files (cross-platform).
//!
//! All portable parsing, binary layout decoding, YAML session-info parsing, constants/bitflags,
//! and `.ibt` file reading are enforced `#[forbid(unsafe_code)]`. On Windows, the live-sim
//! shared-memory, event, and window-message FFI layer is strictly isolated inside `win32`.
//!
//! ```no_run
//! use pyirsdk::{Ibt, Result};
//!
//! fn main() -> Result<()> {
//!     let ibt = Ibt::open("telemetry.ibt")?;
//!     let _speed = ibt.get_latest("Speed")?;
//!     let _weekend = ibt.session_info("WeekendInfo")?;
//!     Ok(())
//! }
//! ```

#[forbid(unsafe_code)]
pub mod broadcast;
#[forbid(unsafe_code)]
pub mod constants;
#[forbid(unsafe_code)]
pub mod error;
#[forbid(unsafe_code)]
pub mod header;
#[forbid(unsafe_code)]
pub mod ibt;
#[forbid(unsafe_code)]
pub mod irsdk;
#[forbid(unsafe_code)]
pub mod value;
#[forbid(unsafe_code)]
pub mod yaml_parser;

#[cfg(windows)]
pub(crate) mod win32;

pub use broadcast::{BroadcastPayload, pad_car_num};
pub use constants::{
    BROADCAST_MSG_NAME, BroadcastMsg, CameraState, CarLeftRight, ChatCommandMode, CsMode,
    DATA_VALID_EVENT_NAME, DISK_SUB_HEADER_OFFSET, DISK_SUB_HEADER_SIZE, EngineWarnings,
    FfbCommandMode, Flags, HEADER_BASE_SIZE, HEADER_SIZE, IncidentFlags, MAX_BUFS, MEM_MAP_FILE,
    MEM_MAP_FILE_SIZE, PaceFlags, PaceMode, PitCommandMode, PitSvFlags, PitSvStatus,
    ReloadTexturesMode, RpyPosMode, RpySrchMode, RpyStateMode, SIM_STATUS_URL, SessionState,
    StatusField, TelemCommandMode, TrackWetness, TrkLoc, TrkSurf, VAR_BUFFER_SIZE, VAR_HEADER_SIZE,
    VERSION, VideoCaptureMode,
};
pub use error::{Error, Result};
pub use header::{DiskSubHeader, Header, VarBuffer, VarHeader};
pub use ibt::Ibt;
pub use irsdk::IrSdk;
pub use value::{VarType, VarValue};
pub use yaml_parser::YamlValue;
