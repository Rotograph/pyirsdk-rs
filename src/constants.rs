//! iRacing SDK constants, bitflags, and enumerations.
//!
//! Transcribed from `upstream/pyirsdk/irsdk.py`.

/// Upstream `pyirsdk` version this port matches.
pub const VERSION: &str = "1.3.8";

/// Local HTTP endpoint returning the simulator's running status.
pub const SIM_STATUS_URL: &str = "http://127.0.0.1:32034/get_sim_status?object=simStatus";

/// Named Windows event signaled when new telemetry data is written.
pub const DATA_VALID_EVENT_NAME: &str = "Local\\IRSDKDataValidEvent";

/// Named Windows file mapping containing the shared telemetry buffer.
pub const MEM_MAP_FILE: &str = "Local\\IRSDKMemMapFileName";

/// Size of the shared memory mapping in bytes (1164 KiB).
pub const MEM_MAP_FILE_SIZE: usize = 1164 * 1024;

/// Registered Windows message name for broadcast commands.
pub const BROADCAST_MSG_NAME: &str = "IRSDK_BROADCASTMSG";

/// Maximum number of telemetry variable buffers in the header.
pub const MAX_BUFS: usize = 4;

/// Size of the base IRSDK header in bytes (excluding `VarBuf` array).
pub const HEADER_BASE_SIZE: usize = 48;

/// Size of a single `VarBuf` entry in bytes.
pub const VAR_BUFFER_SIZE: usize = 16;

/// Total size of the IRSDK header in bytes (`48 + 4 * 16`).
pub const HEADER_SIZE: usize = 112;

/// Byte offset of the disk sub-header inside an `.ibt` file.
pub const DISK_SUB_HEADER_OFFSET: usize = 112;

/// Size of the disk sub-header in bytes.
pub const DISK_SUB_HEADER_SIZE: usize = 32;

/// Size of a single `VarHeader` entry in bytes.
pub const VAR_HEADER_SIZE: usize = 144;

macro_rules! define_bitflags {
    (
        $(#[$meta:meta])*
        pub struct $name:ident {
            $(
                $(#[$flag_meta:meta])*
                pub const $flag:ident = $value:expr;
            )*
        }
    ) => {
        $(#[$meta])*
        #[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Default)]
        pub struct $name(u32);

        impl $name {
            /// Empty bitset with no flags set.
            pub const EMPTY: Self = Self(0);

            $(
                $(#[$flag_meta])*
                pub const $flag: Self = Self($value);
            )*

            /// Constructs a value retaining all bits, including any unknown bits.
            #[inline]
            pub const fn from_bits_retain(bits: u32) -> Self {
                Self(bits)
            }

            /// Returns the raw underlying `u32` representation.
            #[inline]
            pub const fn bits(self) -> u32 {
                self.0
            }

            /// Returns `true` if no bits are set.
            #[inline]
            pub const fn is_empty(self) -> bool {
                self.0 == 0
            }

            /// Returns `true` if every bit set in `other` is also set in `self`.
            #[inline]
            pub const fn contains(self, other: Self) -> bool {
                (self.0 & other.0) == other.0
            }

            /// Returns `true` if any bit set in `other` is also set in `self`.
            #[inline]
            pub const fn intersects(self, other: Self) -> bool {
                (self.0 & other.0) != 0
            }
        }

        impl std::ops::BitOr for $name {
            type Output = Self;

            #[inline]
            fn bitor(self, rhs: Self) -> Self {
                Self(self.0 | rhs.0)
            }
        }

        impl std::ops::BitAnd for $name {
            type Output = Self;

            #[inline]
            fn bitand(self, rhs: Self) -> Self {
                Self(self.0 & rhs.0)
            }
        }

        impl std::ops::BitXor for $name {
            type Output = Self;

            #[inline]
            fn bitxor(self, rhs: Self) -> Self {
                Self(self.0 ^ rhs.0)
            }
        }

        impl std::ops::Not for $name {
            type Output = Self;

            #[inline]
            fn not(self) -> Self {
                Self(!self.0)
            }
        }

        impl std::ops::BitOrAssign for $name {
            #[inline]
            fn bitor_assign(&mut self, rhs: Self) {
                self.0 |= rhs.0;
            }
        }

        impl std::ops::BitAndAssign for $name {
            #[inline]
            fn bitand_assign(&mut self, rhs: Self) {
                self.0 &= rhs.0;
            }
        }

        impl std::ops::BitXorAssign for $name {
            #[inline]
            fn bitxor_assign(&mut self, rhs: Self) {
                self.0 ^= rhs.0;
            }
        }
    };
}

macro_rules! define_enum {
    (
        $(#[$meta:meta])*
        pub enum $name:ident {
            $(
                $(#[$var_meta:meta])*
                $variant:ident = $value:expr,
            )*
        }
    ) => {
        $(#[$meta])*
        #[repr(i32)]
        #[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
        pub enum $name {
            $(
                $(#[$var_meta])*
                $variant = $value,
            )*
        }

        impl $name {
            /// Converts a raw `i32` value into the matching variant, or `None` if unknown.
            #[inline]
            pub const fn from_raw(value: i32) -> Option<Self> {
                $(
                    if value == Self::$variant as i32 {
                        return Some(Self::$variant);
                    }
                )*
                None
            }

            /// Returns the raw `i32` discriminant value.
            #[inline]
            pub const fn as_raw(self) -> i32 {
                self as i32
            }
        }

        impl TryFrom<i32> for $name {
            type Error = i32;

            #[inline]
            fn try_from(value: i32) -> Result<Self, Self::Error> {
                Self::from_raw(value).ok_or(value)
            }
        }
    };
}

define_bitflags! {
    /// Connection status bitfield stored in the shared memory header.
    pub struct StatusField {
        pub const STATUS_CONNECTED = 1;
    }
}

define_bitflags! {
    /// Engine warning bitfield.
    pub struct EngineWarnings {
        pub const WATER_TEMP_WARNING = 0x0001;
        pub const FUEL_PRESSURE_WARNING = 0x0002;
        pub const OIL_PRESSURE_WARNING = 0x0004;
        pub const ENGINE_STALLED = 0x0008;
        pub const PIT_SPEED_LIMITER = 0x0010;
        pub const REV_LIMITER_ACTIVE = 0x0020;
        pub const OIL_TEMP_WARNING = 0x0040;
        /// Car needs mandatory repairs.
        pub const MAND_REP_NEEDED = 0x0080;
        /// Car needs optional repairs.
        pub const OPT_REP_NEEDED = 0x0100;
    }
}

define_bitflags! {
    /// Session flags, driver black flags, and start light flags.
    pub struct Flags {
        // Global flags
        pub const CHECKERED = 0x0001;
        pub const WHITE = 0x0002;
        pub const GREEN = 0x0004;
        pub const YELLOW = 0x0008;
        pub const RED = 0x0010;
        pub const BLUE = 0x0020;
        pub const DEBRIS = 0x0040;
        pub const CROSSED = 0x0080;
        pub const YELLOW_WAVING = 0x0100;
        pub const ONE_LAP_TO_GREEN = 0x0200;
        pub const GREEN_HELD = 0x0400;
        pub const TEN_TO_GO = 0x0800;
        pub const FIVE_TO_GO = 0x1000;
        pub const RANDOM_WAVING = 0x2000;
        pub const CAUTION = 0x4000;
        pub const CAUTION_WAVING = 0x8000;

        // Driver black flags
        pub const BLACK = 0x01_0000;
        pub const DISQUALIFY = 0x02_0000;
        /// Car is allowed service (not a flag). Matches upstream spelling.
        pub const SERVICIBLE = 0x04_0000;
        pub const FURLED = 0x08_0000;
        /// Meatball: car has a dangerous mechanical problem that needs repairing.
        pub const REPAIR = 0x10_0000;
        /// Driver disqualified with scoring invalidated. Also sets `DISQUALIFY`.
        pub const DQ_SCORING_INVALID = 0x20_0000;

        // Start lights
        pub const START_HIDDEN = 0x1000_0000;
        pub const START_READY = 0x2000_0000;
        pub const START_SET = 0x4000_0000;
        pub const START_GO = 0x8000_0000;
    }
}

impl Flags {
    /// Alias for [`Flags::SERVICIBLE`] with standard English spelling.
    pub const SERVICEABLE: Self = Self::SERVICIBLE;
}

define_bitflags! {
    /// Camera state bitfield.
    pub struct CameraState {
        /// Camera tool can only be activated if viewing the session screen (out of car).
        pub const IS_SESSION_SCREEN = 0x0001;
        /// Scenic camera is active (no focus car).
        pub const IS_SCENIC_ACTIVE = 0x0002;
        pub const CAM_TOOL_ACTIVE = 0x0004;
        pub const UI_HIDDEN = 0x0008;
        pub const USE_AUTO_SHOT_SELECTION = 0x0010;
        pub const USE_TEMPORARY_EDITS = 0x0020;
        pub const USE_KEY_ACCELERATION = 0x0040;
        pub const USE_KEY10X_ACCELERATION = 0x0080;
        pub const USE_MOUSE_AIM_MODE = 0x0100;
    }
}

define_bitflags! {
    /// Pit service request flags.
    pub struct PitSvFlags {
        pub const LF_TIRE_CHANGE = 0x01;
        pub const RF_TIRE_CHANGE = 0x02;
        pub const LR_TIRE_CHANGE = 0x04;
        pub const RR_TIRE_CHANGE = 0x08;
        pub const FUEL_FILL = 0x10;
        pub const WINDSHIELD_TEAROFF = 0x20;
        pub const FAST_REPAIR = 0x40;
    }
}

define_bitflags! {
    /// Pace car flags.
    pub struct PaceFlags {
        pub const END_OF_LINE = 0x0001;
        pub const FREE_PASS = 0x0002;
        pub const WAVED_AROUND = 0x0004;
    }
}

define_bitflags! {
    /// Incident report (low byte) and penalty (high byte) flags.
    pub struct IncidentFlags {
        // First byte: incident report flag (only one used at a time)
        pub const REP_NO_REPORT = 0x0000;
        /// "Loss of Control (2x)"
        pub const REP_OUT_OF_CONTROL = 0x0001;
        /// "Off Track (1x)"
        pub const REP_OFF_TRACK = 0x0002;
        /// Not currently sent.
        pub const REP_OFF_TRACK_ONGOING = 0x0003;
        /// "Contact (0x)"
        pub const REP_CONTACT_WITH_WORLD = 0x0004;
        /// "Contact (2x)"
        pub const REP_COLLISION_WITH_WORLD = 0x0005;
        /// Not currently sent.
        pub const REP_COLLISION_WITH_WORLD_ONGOING = 0x0006;
        /// "Car Contact (0x)"
        pub const REP_CONTACT_WITH_CAR = 0x0007;
        /// "Car Contact (4x)"
        pub const REP_COLLISION_WITH_CAR = 0x0008;

        // Second byte: incident penalty (only one used at a time)
        pub const PEN_NO_REPORT = 0x0000;
        pub const PEN_ZERO_X = 0x0100;
        pub const PEN_ONE_X = 0x0200;
        pub const PEN_TWO_X = 0x0300;
        pub const PEN_FOUR_X = 0x0400;
    }
}

impl IncidentFlags {
    /// Mask selecting the incident report byte (low byte).
    pub const REP_MASK: u32 = 0x00FF;

    /// Mask selecting the incident penalty byte (high byte).
    pub const PEN_MASK: u32 = 0xFF00;

    /// Returns only the incident report portion of the flags.
    #[inline]
    pub const fn report(self) -> Self {
        Self(self.0 & Self::REP_MASK)
    }

    /// Returns only the incident penalty portion of the flags.
    #[inline]
    pub const fn penalty(self) -> Self {
        Self(self.0 & Self::PEN_MASK)
    }
}

define_enum! {
    /// Car location relative to the track.
    pub enum TrkLoc {
        NotInWorld = -1,
        OffTrack = 0,
        InPitStall = 1,
        ApproachingPits = 2,
        OnTrack = 3,
    }
}

define_enum! {
    /// Track surface material.
    pub enum TrkSurf {
        NotInWorld = -1,
        Undefined = 0,
        Asphalt1 = 1,
        Asphalt2 = 2,
        Asphalt3 = 3,
        Asphalt4 = 4,
        Concrete1 = 5,
        Concrete2 = 6,
        RacingDirt1 = 7,
        RacingDirt2 = 8,
        Paint1 = 9,
        Paint2 = 10,
        Rumble1 = 11,
        Rumble2 = 12,
        Rumble3 = 13,
        Rumble4 = 14,
        Grass1 = 15,
        Grass2 = 16,
        Grass3 = 17,
        Grass4 = 18,
        Dirt1 = 19,
        Dirt2 = 20,
        Dirt3 = 21,
        Dirt4 = 22,
        Sand = 23,
        Gravel1 = 24,
        Gravel2 = 25,
        Grasscrete = 26,
        Astroturf = 27,
    }
}

define_enum! {
    /// Current session state.
    pub enum SessionState {
        Invalid = 0,
        GetInCar = 1,
        Warmup = 2,
        ParadeLaps = 3,
        Racing = 4,
        Checkered = 5,
        CoolDown = 6,
    }
}

define_enum! {
    /// Broadcast command message identifiers.
    pub enum BroadcastMsg {
        CamSwitchPos = 0,
        CamSwitchNum = 1,
        CamSetState = 2,
        ReplaySetPlaySpeed = 3,
        ReplaySetPlayPosition = 4,
        ReplaySearch = 5,
        ReplaySetState = 6,
        ReloadTextures = 7,
        ChatCommand = 8,
        PitCommand = 9,
        TelemCommand = 10,
        FfbCommand = 11,
        ReplaySearchSessionTime = 12,
        VideoCapture = 13,
    }
}

define_enum! {
    /// Sub-commands for [`BroadcastMsg::ChatCommand`].
    pub enum ChatCommandMode {
        /// Launch chat macro 1-15.
        Macro = 0,
        /// Open a new chat window.
        BeginChat = 1,
        /// Reply to last private chat.
        Reply = 2,
        /// Close chat window.
        Cancel = 3,
    }
}

define_enum! {
    /// Sub-commands for [`BroadcastMsg::PitCommand`].
    pub enum PitCommandMode {
        /// Clear all pit checkboxes.
        Clear = 0,
        /// Clean the windshield using one tear-off.
        Ws = 1,
        /// Add fuel (liters, or `0` to use existing amount).
        Fuel = 2,
        /// Change left front tire (pressure in kPa, or `0` for existing).
        Lf = 3,
        /// Change right front tire.
        Rf = 4,
        /// Change left rear tire.
        Lr = 5,
        /// Change right rear tire.
        Rr = 6,
        /// Clear tire pit checkboxes.
        ClearTires = 7,
        /// Request a fast repair.
        Fr = 8,
        /// Uncheck clean windshield.
        ClearWs = 9,
        /// Uncheck fast repair.
        ClearFr = 10,
        /// Uncheck add fuel.
        ClearFuel = 11,
        /// Change tire compound.
        Tc = 12,
    }
}

define_enum! {
    /// Sub-commands for [`BroadcastMsg::TelemCommand`].
    pub enum TelemCommandMode {
        Stop = 0,
        Start = 1,
        Restart = 2,
    }
}

define_enum! {
    /// Sub-commands for [`BroadcastMsg::ReplaySetState`].
    pub enum RpyStateMode {
        EraseTape = 0,
    }
}

define_enum! {
    /// Sub-commands for [`BroadcastMsg::ReloadTextures`].
    pub enum ReloadTexturesMode {
        All = 0,
        CarIdx = 1,
    }
}

define_enum! {
    /// Sub-commands for [`BroadcastMsg::ReplaySearch`].
    pub enum RpySrchMode {
        ToStart = 0,
        ToEnd = 1,
        PrevSession = 2,
        NextSession = 3,
        PrevLap = 4,
        NextLap = 5,
        PrevFrame = 6,
        NextFrame = 7,
        PrevIncident = 8,
        NextIncident = 9,
    }
}

define_enum! {
    /// Sub-commands for [`BroadcastMsg::ReplaySetPlayPosition`].
    pub enum RpyPosMode {
        Begin = 0,
        Current = 1,
        End = 2,
    }
}

define_enum! {
    /// Special camera target modes.
    pub enum CsMode {
        AtIncident = -3,
        AtLeader = -2,
        AtExciting = -1,
    }
}

define_enum! {
    /// Status of the active pit service.
    pub enum PitSvStatus {
        None = 0,
        InProgress = 1,
        Complete = 2,
        TooFarLeft = 100,
        TooFarRight = 101,
        TooFarForward = 102,
        TooFarBack = 103,
        BadAngle = 104,
        CantFixThat = 105,
    }
}

define_enum! {
    /// Pace car mode.
    pub enum PaceMode {
        SingleFileStart = 0,
        DoubleFileStart = 1,
        SingleFileRestart = 2,
        DoubleFileRestart = 3,
        NotPacing = 4,
    }
}

define_enum! {
    /// Spotter left/right car proximity indicator.
    pub enum CarLeftRight {
        Off = 0,
        Clear = 1,
        CarLeft = 2,
        CarRight = 3,
        CarLeftRight = 4,
        TwoCarsLeft = 5,
        TwoCarsRight = 6,
    }
}

define_enum! {
    /// Sub-commands for [`BroadcastMsg::FfbCommand`].
    pub enum FfbCommandMode {
        /// Set maximum force when mapping steering torque to DirectInput (Nm).
        MaxForce = 0,
    }
}

define_enum! {
    /// Sub-commands for [`BroadcastMsg::VideoCapture`].
    pub enum VideoCaptureMode {
        TriggerScreenShot = 0,
        StartVideoCapture = 1,
        EndVideoCapture = 2,
        ToggleVideoCapture = 3,
        ShowVideoTimer = 4,
        HideVideoTimer = 5,
    }
}

define_enum! {
    /// Track wetness level.
    pub enum TrackWetness {
        Unknown = 0,
        Dry = 1,
        MostlyDry = 2,
        VeryLightlyWet = 3,
        LightlyWet = 4,
        ModeratelyWet = 5,
        VeryWet = 6,
        ExtremelyWet = 7,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bitflags_bitwise_ops_and_predicates() {
        let mut flags = Flags::EMPTY;
        assert!(flags.is_empty());
        assert_eq!(flags.bits(), 0);

        flags |= Flags::GREEN | Flags::SERVICEABLE;
        assert!(!flags.is_empty());
        assert!(flags.contains(Flags::GREEN));
        assert!(flags.contains(Flags::SERVICIBLE));
        assert!(flags.intersects(Flags::GREEN | Flags::YELLOW));
        assert!(!flags.intersects(Flags::RED));

        let masked = flags & Flags::GREEN;
        assert_eq!(masked, Flags::GREEN);

        flags ^= Flags::GREEN;
        assert_eq!(flags, Flags::SERVICEABLE);

        flags &= Flags::YELLOW;
        assert!(flags.is_empty());

        let inverted = !Flags::EMPTY;
        assert_eq!(inverted.bits(), u32::MAX);

        let retained = Flags::from_bits_retain(0xDEAD_BEEF);
        assert_eq!(retained.bits(), 0xDEAD_BEEF);
    }

    #[test]
    fn incident_flags_masking() {
        let inc = IncidentFlags::REP_COLLISION_WITH_CAR | IncidentFlags::PEN_FOUR_X;
        assert_eq!(inc.bits(), 0x0408);
        assert_eq!(IncidentFlags::REP_MASK, 0x00FF);
        assert_eq!(IncidentFlags::PEN_MASK, 0xFF00);
        assert_eq!(inc.report(), IncidentFlags::REP_COLLISION_WITH_CAR);
        assert_eq!(inc.penalty(), IncidentFlags::PEN_FOUR_X);
    }

    #[test]
    fn enum_roundtrip_and_unknown() {
        assert_eq!(TrkLoc::from_raw(-1), Some(TrkLoc::NotInWorld));
        assert_eq!(TrkLoc::ApproachingPits.as_raw(), 2);
        assert_eq!(TrkLoc::try_from(3), Ok(TrkLoc::OnTrack));
        assert_eq!(TrkLoc::from_raw(99), None);
        assert_eq!(TrkLoc::try_from(99), Err(99));

        assert_eq!(TrkSurf::from_raw(-1), Some(TrkSurf::NotInWorld));
        assert_eq!(TrkSurf::from_raw(27), Some(TrkSurf::Astroturf));
        assert_eq!(TrkSurf::from_raw(28), None);

        assert_eq!(CsMode::from_raw(-3), Some(CsMode::AtIncident));
        assert_eq!(CsMode::AtLeader.as_raw(), -2);
        assert_eq!(CsMode::AtExciting.as_raw(), -1);
        assert_eq!(CsMode::try_from(0), Err(0));

        assert_eq!(PitSvStatus::from_raw(2), Some(PitSvStatus::Complete));
        assert_eq!(PitSvStatus::from_raw(100), Some(PitSvStatus::TooFarLeft));
        assert_eq!(PitSvStatus::from_raw(105), Some(PitSvStatus::CantFixThat));
        assert_eq!(PitSvStatus::from_raw(50), None);

        assert_eq!(BroadcastMsg::from_raw(0), Some(BroadcastMsg::CamSwitchPos));
        assert_eq!(BroadcastMsg::from_raw(13), Some(BroadcastMsg::VideoCapture));
        assert_eq!(BroadcastMsg::from_raw(14), None);

        assert_eq!(TrackWetness::from_raw(0), Some(TrackWetness::Unknown));
        assert_eq!(TrackWetness::from_raw(7), Some(TrackWetness::ExtremelyWet));
        assert_eq!(TrackWetness::from_raw(8), None);
    }

    #[test]
    fn header_size_constants_consistent() {
        assert_eq!(HEADER_BASE_SIZE + MAX_BUFS * VAR_BUFFER_SIZE, HEADER_SIZE);
        assert_eq!(DISK_SUB_HEADER_OFFSET, HEADER_SIZE);
        assert_eq!(DISK_SUB_HEADER_SIZE, 32);
        assert_eq!(VAR_HEADER_SIZE, 144);
    }
}
