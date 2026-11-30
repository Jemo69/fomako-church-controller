//! The complete image-settings set, shared by the desktop app and the Android
//! JNI bridge. Nothing here depends on Rune or on the UI state struct.

use serde::{Deserialize, Serialize};

/// The complete image-settings set — everything the Image page writes and the
/// §5.3 inquiries read back. Used for saved presets and for a camera read, so
/// there is one shape for "the picture" instead of two parallel lists.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ImageSettings {
    pub ae_mode: u8,
    pub shutter: u8,
    pub iris: u8,
    pub gain_limit: u8,
    pub bright_lvl: u8,
    pub expcomp_on: bool,
    pub expcomp_lvl: u8,
    pub backlight: bool,
    pub wdr: u8,
    pub nr2d: u8,
    pub nr3d: u8,
    pub flicker: u8,
    pub gamma: u8,
    pub lowlight: bool,
    pub aperture: u8,
    pub brightness: u8,
    pub contrast: u8,
    pub saturation: u8,
    pub wb_mode: u8,
    pub awb_sens: u8,
    pub r_gain: u8,
    pub b_gain: u8,
    pub flip: u8,
    pub bw: bool,
}

impl Default for ImageSettings {
    fn default() -> Self {
        ImageSettings {
            ae_mode: 0,
            shutter: 10,
            iris: 8,
            gain_limit: 8,
            bright_lvl: 8,
            expcomp_on: false,
            expcomp_lvl: 7,
            backlight: false,
            wdr: 0,
            nr2d: 3,
            nr3d: 5,
            flicker: 0,
            gamma: 2,
            lowlight: false,
            aperture: 8,
            brightness: 7,
            contrast: 7,
            saturation: 4,
            wb_mode: 0,
            awb_sens: 1,
            r_gain: 32,
            b_gain: 32,
            flip: 0,
            bw: false,
        }
    }
}


impl ImageSettings {
    /// Turn one raw §5.3 reply value into the corresponding field.
    /// Indexes match `visca::IMAGE_INQUIRIES`; false means "not this setting".
    pub fn apply_read_value(&mut self, index: usize, raw: u8) -> bool {
        match index {
            0 => {
                self.ae_mode = match raw {
                    0x00 => 0,
                    0x03 => 1,
                    0x0A => 2,
                    0x0B => 3,
                    0x0D => 4,
                    _ => return false,
                }
            }
            1 => self.shutter = raw.min(20),
            2 => self.iris = raw.min(20),
            3 => self.gain_limit = raw.min(15),
            4 => self.bright_lvl = raw.min(23),
            5 => self.expcomp_on = raw != 0,
            6 => self.expcomp_lvl = raw,
            7 => self.backlight = raw != 0,
            8 => self.wdr = raw.min(7),
            9 => self.nr2d = raw.min(7),
            10 => self.nr3d = raw.min(8),
            11 => self.flicker = raw.min(2),
            12 => self.gamma = raw.min(4),
            13 => self.lowlight = raw != 0,
            14 => self.aperture = raw.min(15),
            15 => self.brightness = raw.min(14),
            16 => self.contrast = raw.min(14),
            17 => self.saturation = raw.min(14),
            18 => self.wb_mode = raw.min(11),
            19 => self.r_gain = raw,
            20 => self.b_gain = raw,
            21 => self.flip = raw.min(3),
            22 => self.bw = raw != 0,
            _ => return false,
        }
        true
    }
}
