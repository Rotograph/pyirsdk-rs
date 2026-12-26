use crate::constants::{
    BroadcastMsg, CameraState, ChatCommandMode, FfbCommandMode, PitCommandMode, ReloadTexturesMode,
    RpyPosMode, RpySrchMode, RpyStateMode, TelemCommandMode, VideoCaptureMode,
};
use crate::error::{Error, Result};

/// Packed Win32 `WPARAM` / `LPARAM` values for `IRSDK_BROADCASTMSG`.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct BroadcastPayload {
    pub wparam: u32,
    pub lparam: u32,
}

impl BroadcastPayload {
    /// Packs `(broadcast_type, var1, var2, var3)` using the exact bit layout of `pyirsdk`:
    /// `wparam = broadcast_type | (var1 << 16)`, `lparam = var2 | (var3 << 16)`.
    pub const fn pack(broadcast_type: BroadcastMsg, var1: i32, var2: i32, var3: i32) -> Self {
        let bt = (broadcast_type as i32 as u32) & 0xFFFF;
        let v1 = (var1 as u32) << 16;
        let v2 = var2 as u32;
        let v3 = (var3 as u32) << 16;
        Self {
            wparam: bt | v1,
            lparam: v2 | v3,
        }
    }

    pub const fn cam_switch_pos(position: i32, group: i32, camera: i32) -> Self {
        Self::pack(
            BroadcastMsg::CamSwitchPos,
            position,
            group & 0xFFFF,
            camera & 0xFFFF,
        )
    }

    pub fn cam_switch_num(car_number: &str, group: i32, camera: i32) -> Result<Self> {
        let padded = pad_car_num(car_number)?;
        Ok(Self::pack(
            BroadcastMsg::CamSwitchNum,
            padded,
            group & 0xFFFF,
            camera & 0xFFFF,
        ))
    }

    pub const fn cam_set_state(camera_state: CameraState) -> Self {
        Self::pack(BroadcastMsg::CamSetState, camera_state.bits() as i32, 0, 0)
    }

    pub const fn replay_set_play_speed(speed: i32, slow_motion: bool) -> Self {
        Self::pack(
            BroadcastMsg::ReplaySetPlaySpeed,
            speed,
            if slow_motion { 1 } else { 0 },
            0,
        )
    }

    pub const fn replay_set_play_position(pos_mode: RpyPosMode, frame_num: i32) -> Self {
        Self::pack(
            BroadcastMsg::ReplaySetPlayPosition,
            pos_mode as i32,
            frame_num,
            0,
        )
    }

    pub const fn replay_search(search_mode: RpySrchMode) -> Self {
        Self::pack(BroadcastMsg::ReplaySearch, search_mode as i32, 0, 0)
    }

    pub const fn replay_set_state(state_mode: RpyStateMode) -> Self {
        Self::pack(BroadcastMsg::ReplaySetState, state_mode as i32, 0, 0)
    }

    pub const fn reload_all_textures() -> Self {
        Self::pack(
            BroadcastMsg::ReloadTextures,
            ReloadTexturesMode::All as i32,
            0,
            0,
        )
    }

    pub const fn reload_texture(car_idx: i32) -> Self {
        Self::pack(
            BroadcastMsg::ReloadTextures,
            ReloadTexturesMode::CarIdx as i32,
            car_idx,
            0,
        )
    }

    pub const fn chat_command(mode: ChatCommandMode) -> Self {
        Self::pack(BroadcastMsg::ChatCommand, mode as i32, 0, 0)
    }

    pub const fn chat_command_macro(macro_num: i32) -> Self {
        Self::pack(
            BroadcastMsg::ChatCommand,
            ChatCommandMode::Macro as i32,
            macro_num,
            0,
        )
    }

    pub const fn pit_command(mode: PitCommandMode, var: i32) -> Self {
        Self::pack(BroadcastMsg::PitCommand, mode as i32, var, 0)
    }

    pub const fn telem_command(mode: TelemCommandMode) -> Self {
        Self::pack(BroadcastMsg::TelemCommand, mode as i32, 0, 0)
    }

    pub fn ffb_command(mode: FfbCommandMode, value: f64) -> Self {
        let fixed = (value * f64::from(1u32 << 16)) as i32;
        Self::pack(BroadcastMsg::FfbCommand, mode as i32, fixed, 0)
    }

    pub const fn replay_search_session_time(session_num: i32, session_time_ms: i32) -> Self {
        Self::pack(
            BroadcastMsg::ReplaySearchSessionTime,
            session_num,
            session_time_ms,
            0,
        )
    }

    pub const fn video_capture(mode: VideoCaptureMode) -> Self {
        Self::pack(BroadcastMsg::VideoCapture, mode as i32, 0, 0)
    }
}

/// Encodes a car number string with leading-zero padding matching `IRSDK._pad_car_num`.
///
/// Examples: `"1"` -> `1`, `"007"` -> `3007`, `"01"` -> `2001`, `"00"` -> `2000`, `"0"` -> `0`.
pub fn pad_car_num(car_number: &str) -> Result<i32> {
    if car_number.is_empty() || !car_number.bytes().all(|b| b.is_ascii_digit()) {
        return Err(Error::InvalidArgument {
            context: "pad_car_num",
            detail: format!("car number must be non-empty ASCII digits: '{car_number}'"),
        });
    }

    let trimmed_leading = car_number.trim_start_matches('0');
    let num_len = car_number.len();
    let mut zero = num_len.saturating_sub(trimmed_leading.len());
    if zero > 0 && num_len == zero {
        zero -= 1;
    }

    let num: i32 = car_number.parse().map_err(|_| Error::InvalidArgument {
        context: "pad_car_num",
        detail: format!("invalid integer car number '{car_number}'"),
    })?;

    if zero > 0 {
        let num_place: i32 = if num > 99 {
            3
        } else if num > 9 {
            2
        } else {
            1
        };
        let zero_i32 = i32::try_from(zero).map_err(|_| Error::InvalidArgument {
            context: "pad_car_num",
            detail: format!("too many leading zeros in '{car_number}'"),
        })?;
        let factor = num_place
            .checked_add(zero_i32)
            .and_then(|s| s.checked_mul(1000))
            .and_then(|s| num.checked_add(s))
            .ok_or_else(|| Error::InvalidArgument {
                context: "pad_car_num",
                detail: format!("overflow padding car number '{car_number}'"),
            })?;
        Ok(factor)
    } else {
        Ok(num)
    }
}
