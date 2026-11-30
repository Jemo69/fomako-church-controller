#![allow(dead_code)]
//! VISCA protocol for FoMaKo PTZ cameras (from User Manual V3.0).
//! Supports:
//! - Sony VISCA-over-IP (UDP port 52381): 8-byte header + VISCA payload
//! - FoMaKo IP-VISCA (TCP port 5678): raw VISCA payload
//!
//! Manual refs: IP Visca port 5678, Sony Visca port 52381, Onvif 2000,
//! user admin / admin, default IP 192.168.5.163.

use std::net::{TcpStream, UdpSocket};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

static SEQ: AtomicU32 = AtomicU32::new(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Protocol {
    SonyUdp,
    IpViscaTcp,
}

impl Protocol {
    pub fn label(self) -> &'static str {
        match self {
            Protocol::SonyUdp => "VISCA-over-IP (UDP 52381)",
            Protocol::IpViscaTcp => "IP-VISCA (TCP 5678)",
        }
    }
    pub fn default_port(self) -> u16 {
        match self {
            Protocol::SonyUdp => 52381,
            Protocol::IpViscaTcp => 5678,
        }
    }
}

/// Clamp camera VISCA address 1..=7 to header nibble.
pub fn addr_byte(address: u8) -> u8 {
    let a = address.clamp(1, 7);
    0x80 | a
}

pub fn hex(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|b| format!("{:02X}", b))
        .collect::<Vec<_>>()
        .join(" ")
}

// ---------------------------------------------------------------- builders

pub fn power(address: u8, on: bool) -> Vec<u8> {
    let a = addr_byte(address);
    vec![a, 0x01, 0x04, 0x00, if on { 0x02 } else { 0x03 }, 0xFF]
}

#[derive(Clone, Copy)]
pub enum PtDir {
    Up,
    Down,
    Left,
    Right,
    UpLeft,
    UpRight,
    DownLeft,
    DownRight,
    Stop,
    Home,
}

pub fn pan_tilt_drive(address: u8, pan_speed: u8, tilt_speed: u8, dir: PtDir) -> Vec<u8> {
    let a = addr_byte(address);
    let vs = pan_speed.clamp(0x01, 0x18);
    let ws = tilt_speed.clamp(0x01, 0x14);
    match dir {
        PtDir::Home => vec![a, 0x01, 0x06, 0x04, 0xFF],
        PtDir::Stop => vec![a, 0x01, 0x06, 0x01, vs, ws, 0x03, 0x03, 0xFF],
        PtDir::Up => vec![a, 0x01, 0x06, 0x01, vs, ws, 0x03, 0x01, 0xFF],
        PtDir::Down => vec![a, 0x01, 0x06, 0x01, vs, ws, 0x03, 0x02, 0xFF],
        PtDir::Left => vec![a, 0x01, 0x06, 0x01, vs, ws, 0x01, 0x03, 0xFF],
        PtDir::Right => vec![a, 0x01, 0x06, 0x01, vs, ws, 0x02, 0x03, 0xFF],
        PtDir::UpLeft => vec![a, 0x01, 0x06, 0x01, vs, ws, 0x01, 0x01, 0xFF],
        PtDir::UpRight => vec![a, 0x01, 0x06, 0x01, vs, ws, 0x02, 0x01, 0xFF],
        PtDir::DownLeft => vec![a, 0x01, 0x06, 0x01, vs, ws, 0x01, 0x02, 0xFF],
        PtDir::DownRight => vec![a, 0x01, 0x06, 0x01, vs, ws, 0x02, 0x02, 0xFF],
    }
}

pub fn pan_tilt_reset(address: u8) -> Vec<u8> {
    vec![addr_byte(address), 0x01, 0x06, 0x05, 0xFF]
}

/// Absolute pan/tilt (manual §5.2): `8x 01 06 02 VV WW 0Y 0Y 0Y 0Y 0Z 0Z 0Z 0Z FF`.
/// Pan and tilt are 16-bit positions as returned by `pan_tilt_pos_inq`.
pub fn pan_tilt_absolute(address: u8, pan_speed: u8, tilt_speed: u8, pan: u16, tilt: u16) -> Vec<u8> {
    let a = addr_byte(address);
    let vv = pan_speed.clamp(0x01, 0x18);
    let ww = tilt_speed.clamp(0x01, 0x14);
    let mut out = vec![a, 0x01, 0x06, 0x02, vv, ww];
    for shift in [12, 8, 4, 0] {
        out.push(((pan >> shift) & 0x0F) as u8);
    }
    for shift in [12, 8, 4, 0] {
        out.push(((tilt >> shift) & 0x0F) as u8);
    }
    out.push(0xFF);
    out
}

/// Pan/tilt position inquiry (manual §5.3): `8x 09 06 12 FF`.
pub fn pan_tilt_pos_inq(address: u8) -> Vec<u8> {
    vec![addr_byte(address), 0x09, 0x06, 0x12, 0xFF]
}

/// Parse a pan/tilt position reply, with or without the Sony 8-byte header.
/// Response: `y0 50 0w 0w 0w 0w 0z 0z 0z 0z FF`.
pub fn parse_pan_tilt_pos(reply: &[u8]) -> Option<(u16, u16)> {
    let payload = if reply.len() >= 8 && reply[..2] == [0x01, 0x00] {
        &reply[8..]
    } else {
        reply
    };
    if payload.len() < 11
        || payload[0] & 0x0F != 0
        || payload[0] < 0x90
        || payload[1] != 0x50
        || payload[10] != 0xFF
    {
        return None;
    }
    let mut pan = 0u16;
    for &b in &payload[2..6] {
        pan = (pan << 4) | (b & 0x0F) as u16;
    }
    let mut tilt = 0u16;
    for &b in &payload[6..10] {
        tilt = (tilt << 4) | (b & 0x0F) as u16;
    }
    Some((pan, tilt))
}

pub fn zoom_stop(address: u8) -> Vec<u8> {
    vec![addr_byte(address), 0x01, 0x04, 0x07, 0x00, 0xFF]
}
pub fn zoom_tele_std(address: u8) -> Vec<u8> {
    vec![addr_byte(address), 0x01, 0x04, 0x07, 0x02, 0xFF]
}
pub fn zoom_wide_std(address: u8) -> Vec<u8> {
    vec![addr_byte(address), 0x01, 0x04, 0x07, 0x03, 0xFF]
}
pub fn zoom_tele_var(address: u8, speed: u8) -> Vec<u8> {
    vec![addr_byte(address), 0x01, 0x04, 0x07, 0x20 | (speed & 0x07), 0xFF]
}
pub fn zoom_wide_var(address: u8, speed: u8) -> Vec<u8> {
    vec![addr_byte(address), 0x01, 0x04, 0x07, 0x30 | (speed & 0x07), 0xFF]
}

pub fn focus_stop(address: u8) -> Vec<u8> {
    vec![addr_byte(address), 0x01, 0x04, 0x08, 0x00, 0xFF]
}
pub fn focus_far(address: u8) -> Vec<u8> {
    vec![addr_byte(address), 0x01, 0x04, 0x08, 0x02, 0xFF]
}
pub fn focus_near(address: u8) -> Vec<u8> {
    vec![addr_byte(address), 0x01, 0x04, 0x08, 0x03, 0xFF]
}
pub fn focus_auto(address: u8) -> Vec<u8> {
    vec![addr_byte(address), 0x01, 0x04, 0x38, 0x02, 0xFF]
}
pub fn focus_manual(address: u8) -> Vec<u8> {
    vec![addr_byte(address), 0x01, 0x04, 0x38, 0x03, 0xFF]
}
pub fn focus_one_push(address: u8) -> Vec<u8> {
    vec![addr_byte(address), 0x01, 0x04, 0x38, 0x04, 0xFF]
}

// Presets 0..=254 (remote uses 0..=9)
pub fn preset_set(address: u8, n: u8) -> Vec<u8> {
    vec![addr_byte(address), 0x01, 0x04, 0x3F, 0x01, n, 0xFF]
}
pub fn preset_recall(address: u8, n: u8) -> Vec<u8> {
    vec![addr_byte(address), 0x01, 0x04, 0x3F, 0x02, n, 0xFF]
}
pub fn preset_clear(address: u8, n: u8) -> Vec<u8> {
    // Manual lists Reset 00 pq; hardware "Clear" maps here.
    vec![addr_byte(address), 0x01, 0x04, 0x3F, 0x00, n, 0xFF]
}

// Exposure
pub fn ae_mode(address: u8, mode: u8) -> Vec<u8> {
    vec![addr_byte(address), 0x01, 0x04, 0x39, mode, 0xFF]
}
// mode bytes: 0x00 full auto, 0x03 manual, 0x0A shutter, 0x0B iris, 0x0D bright
pub fn shutter_direct(address: u8, v: u8) -> Vec<u8> {
    let a = addr_byte(address);
    vec![a, 0x01, 0x04, 0x4A, 0x00, 0x00, (v >> 4) & 0x0F, v & 0x0F, 0xFF]
}
pub fn iris_direct(address: u8, v: u8) -> Vec<u8> {
    let a = addr_byte(address);
    vec![a, 0x01, 0x04, 0x4B, 0x00, 0x00, (v >> 4) & 0x0F, v & 0x0F, 0xFF]
}
pub fn gain_limit(address: u8, p: u8) -> Vec<u8> {
    vec![addr_byte(address), 0x01, 0x04, 0x2C, p & 0x0F, 0xFF]
}
pub fn bright_direct(address: u8, v: u8) -> Vec<u8> {
    let a = addr_byte(address);
    vec![a, 0x01, 0x04, 0x4D, 0x00, 0x00, (v >> 4) & 0x0F, v & 0x0F, 0xFF]
}
pub fn expcomp_onoff(address: u8, on: bool) -> Vec<u8> {
    vec![addr_byte(address), 0x01, 0x04, 0x3E, if on { 0x02 } else { 0x03 }, 0xFF]
}
pub fn expcomp_direct(address: u8, v: u8) -> Vec<u8> {
    let a = addr_byte(address);
    vec![a, 0x01, 0x04, 0x4E, 0x00, 0x00, (v >> 4) & 0x0F, v & 0x0F, 0xFF]
}
pub fn backlight(address: u8, on: bool) -> Vec<u8> {
    vec![addr_byte(address), 0x01, 0x04, 0x33, if on { 0x02 } else { 0x03 }, 0xFF]
}
pub fn wdr(address: u8, level: u8) -> Vec<u8> {
    vec![addr_byte(address), 0x01, 0x04, 0x51, 0x00, 0x00, 0x00, level & 0x0F, 0xFF]
}
pub fn nr2d(address: u8, level: u8) -> Vec<u8> {
    vec![addr_byte(address), 0x01, 0x04, 0x53, level & 0x07, 0xFF]
}
pub fn nr3d(address: u8, level: u8) -> Vec<u8> {
    vec![addr_byte(address), 0x01, 0x04, 0x54, level & 0x0F, 0xFF]
}
pub fn flicker(address: u8, mode: u8) -> Vec<u8> {
    vec![addr_byte(address), 0x01, 0x04, 0x23, mode & 0x0F, 0xFF]
}
pub fn gamma(address: u8, p: u8) -> Vec<u8> {
    vec![addr_byte(address), 0x01, 0x04, 0x5B, p & 0x0F, 0xFF]
}
pub fn lowlight(address: u8, on: bool) -> Vec<u8> {
    vec![addr_byte(address), 0x01, 0x04, 0x2D, if on { 0x01 } else { 0x00 }, 0xFF]
}
pub fn aperture(address: u8, v: u8) -> Vec<u8> {
    let a = addr_byte(address);
    vec![a, 0x01, 0x04, 0x42, 0x00, 0x00, (v >> 4) & 0x0F, v & 0x0F, 0xFF]
}
pub fn brightness_direct(address: u8, v: u8) -> Vec<u8> {
    let a = addr_byte(address);
    vec![a, 0x01, 0x04, 0xA1, 0x00, 0x00, (v >> 4) & 0x0F, v & 0x0F, 0xFF]
}
pub fn contrast_direct(address: u8, v: u8) -> Vec<u8> {
    let a = addr_byte(address);
    vec![a, 0x01, 0x04, 0xA2, 0x00, 0x00, (v >> 4) & 0x0F, v & 0x0F, 0xFF]
}
/// Built-in AI tracking (manual §5.2 "Tracking"): 8x 0A 01 32 00 00 0X 0Y FF.
/// X: 0x02 ON, 0x03 OFF. Y: 0x00 real-time tracking, 0x01 area tracking.
/// While tracking is on the camera ignores pan/tilt commands; the operator
/// switches target with F4 on the IR remote (or the person box in the web UI).
pub fn tracking(address: u8, on: bool, area: bool) -> Vec<u8> {
    vec![
        addr_byte(address),
        0x0A,
        0x01,
        0x32,
        0x00,
        0x00,
        if on { 0x02 } else { 0x03 },
        if area { 0x01 } else { 0x00 },
        0xFF,
    ]
}
/// p = 0..=14 (60%..200%)
pub fn saturation(address: u8, p: u8) -> Vec<u8> {
    vec![addr_byte(address), 0x01, 0x04, 0x49, 0x00, 0x00, 0x00, p.min(14) & 0x0F, 0xFF]
}
pub fn wb_mode(address: u8, pq: u8) -> Vec<u8> {
    vec![addr_byte(address), 0x01, 0x04, 0x35, pq, 0xFF]
}
pub fn wb_one_push_trigger(address: u8) -> Vec<u8> {
    vec![addr_byte(address), 0x01, 0x04, 0x10, 0x05, 0xFF]
}
pub fn awb_sensitivity(address: u8, level: u8) -> Vec<u8> {
    vec![addr_byte(address), 0x01, 0x04, 0xA9, level.min(2) & 0x0F, 0xFF]
}
pub fn rgain(address: u8, v: u8) -> Vec<u8> {
    let a = addr_byte(address);
    vec![a, 0x01, 0x04, 0x43, 0x00, 0x00, (v >> 4) & 0x0F, v & 0x0F, 0xFF]
}
pub fn bgain(address: u8, v: u8) -> Vec<u8> {
    let a = addr_byte(address);
    vec![a, 0x01, 0x04, 0x44, 0x00, 0x00, (v >> 4) & 0x0F, v & 0x0F, 0xFF]
}
pub fn flip(address: u8, mode: u8) -> Vec<u8> {
    // 0 off, 1 H, 2 V, 3 HV
    vec![addr_byte(address), 0x01, 0x04, 0xA4, mode & 0x03, 0xFF]
}
pub fn lr_reverse(address: u8, on: bool) -> Vec<u8> {
    vec![addr_byte(address), 0x01, 0x04, 0x61, if on { 0x02 } else { 0x03 }, 0xFF]
}
pub fn picture_flip(address: u8, on: bool) -> Vec<u8> {
    vec![addr_byte(address), 0x01, 0x04, 0x66, if on { 0x02 } else { 0x03 }, 0xFF]
}
pub fn picture_bw(address: u8, on: bool) -> Vec<u8> {
    vec![addr_byte(address), 0x01, 0x04, 0x63, if on { 0x04 } else { 0x00 }, 0xFF]
}
pub fn video_system(address: u8, p: u8) -> Vec<u8> {
    vec![addr_byte(address), 0x01, 0x06, 0x35, 0x00, p & 0x0F, 0xFF]
}
pub fn menu_onoff(address: u8, on: bool) -> Vec<u8> {
    vec![addr_byte(address), 0x01, 0x04, 0x06, 0x06, if on { 0x02 } else { 0x03 }, 0xFF]
}

// ---------------------------------------------------------------- inquiries (§5.3)
//
// Every inquiry is `8x 09 04 pp FF`; the camera answers `y0 50 … FF` where
// y = camera address + 8 (manual note under §5.3: 【y】=【x + 8】). A camera that
// does not implement an inquiry simply stays silent — callers must treat a
// missing reply as "unsupported", never as a fatal error.

fn inquiry(address: u8, cmd: u8) -> Vec<u8> {
    vec![addr_byte(address), 0x09, 0x04, cmd, 0xFF]
}

/// Exposure mode. Packet `8x 09 04 39 FF`; reply `y0 50 0m FF` where
/// m = 00 full auto, 03 manual, 0A shutter priority, 0B iris priority, 0D bright.
pub fn inq_ae_mode(address: u8) -> Vec<u8> {
    inquiry(address, 0x39)
}
/// Shutter position. Packet `8x 09 04 4A FF`; reply `y0 50 00 00 0p 0q FF`.
pub fn inq_shutter(address: u8) -> Vec<u8> {
    inquiry(address, 0x4A)
}
/// Iris position. Packet `8x 09 04 4B FF`; reply `y0 50 00 00 0p 0q FF`.
pub fn inq_iris(address: u8) -> Vec<u8> {
    inquiry(address, 0x4B)
}
/// Gain limit. Packet `8x 09 04 2C FF`; reply `y0 50 0p FF` (p = gain position).
pub fn inq_gain_limit(address: u8) -> Vec<u8> {
    inquiry(address, 0x2C)
}
/// Bright position. Packet `8x 09 04 4D FF`; reply `y0 50 00 00 0p 0q FF`.
pub fn inq_bright(address: u8) -> Vec<u8> {
    inquiry(address, 0x4D)
}
/// Exposure compensation mode. Packet `8x 09 04 3E FF`; reply `y0 50 02 FF` on,
/// `y0 50 03 FF` off.
pub fn inq_expcomp_mode(address: u8) -> Vec<u8> {
    inquiry(address, 0x3E)
}
/// Exposure compensation level. Packet `8x 09 04 4E FF`; reply `y0 50 00 00 0p 0q FF`.
pub fn inq_expcomp_level(address: u8) -> Vec<u8> {
    inquiry(address, 0x4E)
}
/// Backlight compensation. Packet `8x 09 04 33 FF`; reply `y0 50 02 FF` on,
/// `y0 50 03 FF` off.
pub fn inq_backlight(address: u8) -> Vec<u8> {
    inquiry(address, 0x33)
}
/// WDR strength. Packet `8x 09 04 51 FF`; reply `y0 50 0p FF`.
pub fn inq_wdr(address: u8) -> Vec<u8> {
    inquiry(address, 0x51)
}
/// 2D noise reduction level. Packet `8x 09 04 53 FF`; reply `y0 50 0p FF`.
pub fn inq_nr2d(address: u8) -> Vec<u8> {
    inquiry(address, 0x53)
}
/// 3D noise reduction level. Packet `8x 09 04 54 FF`; reply `y0 50 0p FF`.
pub fn inq_nr3d(address: u8) -> Vec<u8> {
    inquiry(address, 0x54)
}
/// Flicker reduction. Packet `8x 09 04 55 FF` (§5.3; the *set* command uses 23);
/// reply `y0 50 0p FF` with p = 0 off, 1 50 Hz, 2 60 Hz.
pub fn inq_flicker(address: u8) -> Vec<u8> {
    inquiry(address, 0x55)
}
/// Gamma. Packet `8x 09 04 5B FF`; reply `y0 50 0p FF`.
pub fn inq_gamma(address: u8) -> Vec<u8> {
    inquiry(address, 0x5B)
}
/// Low-light mode. Packet `8x 09 04 2D FF`; reply `y0 50 00 FF` off, `y0 50 01 FF` on.
pub fn inq_lowlight(address: u8) -> Vec<u8> {
    inquiry(address, 0x2D)
}
/// Aperture / sharpness. Packet `8x 09 04 42 FF`; reply `y0 50 00 00 0p 0q FF`.
pub fn inq_aperture(address: u8) -> Vec<u8> {
    inquiry(address, 0x42)
}
/// Brightness. Packet `8x 09 04 A1 FF`; reply `y0 50 00 00 0p 0q FF`.
pub fn inq_brightness(address: u8) -> Vec<u8> {
    inquiry(address, 0xA1)
}
/// Contrast. Packet `8x 09 04 A2 FF`; reply `y0 50 00 00 0p 0q FF`.
pub fn inq_contrast(address: u8) -> Vec<u8> {
    inquiry(address, 0xA2)
}
/// Colour saturation. Packet `8x 09 04 49 FF`; reply `y0 50 00 00 00 0p FF`.
pub fn inq_saturation(address: u8) -> Vec<u8> {
    inquiry(address, 0x49)
}
/// White-balance mode. Packet `8x 09 04 35 FF`; reply `y0 50 pq FF` with the
/// same pq codes the WB set command takes (00 auto … 0B 7000K).
pub fn inq_wb_mode(address: u8) -> Vec<u8> {
    inquiry(address, 0x35)
}
/// Red gain. Packet `8x 09 04 43 FF`; reply `y0 50 00 00 0p 0q FF` (some
/// firmware answers the shorter `y0 50 0p FF` form with one byte).
pub fn inq_rgain(address: u8) -> Vec<u8> {
    inquiry(address, 0x43)
}
/// Blue gain. Packet `8x 09 04 44 FF`; reply `y0 50 00 00 0p 0q FF`.
pub fn inq_bgain(address: u8) -> Vec<u8> {
    inquiry(address, 0x44)
}
/// Image flip. Packet `8x 09 04 A4 FF`; reply `y0 50 0p FF` with p = 0 off,
/// 1 horizontal, 2 vertical, 3 horizontal + vertical.
pub fn inq_flip(address: u8) -> Vec<u8> {
    inquiry(address, 0xA4)
}
/// Picture effect / black-and-white. Packet `8x 09 04 63 FF`; reply
/// `y0 50 00 FF` colour, `y0 50 04 FF` B&W.
pub fn inq_bw(address: u8) -> Vec<u8> {
    inquiry(address, 0x63)
}

/// Strip an optional 8-byte Sony VISCA-over-IP header from a reply.
pub fn reply_body(reply: &[u8]) -> &[u8] {
    if reply.len() >= 8 && reply[..2] == [0x01, 0x00] {
        &reply[8..]
    } else {
        reply
    }
}

/// Validate the `y0 50 … FF` inquiry envelope and return the data bytes
/// between the completion byte and the terminator.
pub fn reply_data(reply: &[u8]) -> Option<&[u8]> {
    let body = reply_body(reply);
    let ok = body.len() >= 3
        && body[0] >= 0x90
        && body[0] & 0x0F == 0
        && body[1] == 0x50
        && body[body.len() - 1] == 0xFF;
    ok.then(|| &body[2..body.len() - 1])
}

/// `y0 50 0p FF` — one-nibble value.
pub fn parse_inq_level(reply: &[u8]) -> Option<u8> {
    let data = reply_data(reply)?;
    (data.len() == 1 && data[0] & 0xF0 == 0).then_some(data[0] & 0x0F)
}

/// `y0 50 00 00 00 0p FF` — the value is the last nibble before `FF`
/// (colour saturation, and the WDR/NR variants that pad to four bytes).
pub fn parse_inq_tail(reply: &[u8]) -> Option<u8> {
    let data = reply_data(reply)?;
    (!data.is_empty() && data.iter().all(|b| b & 0xF0 == 0))
        .then(|| data[data.len() - 1] & 0x0F)
}

/// `y0 50 00 00 0p 0q FF` — two-byte direct value encoded as four nibbles.
pub fn parse_inq_word(reply: &[u8]) -> Option<u8> {
    let data = reply_data(reply)?;
    (data.len() == 4 && data.iter().all(|b| b & 0xF0 == 0))
        .then(|| ((data[2] & 0x0F) << 4) | (data[3] & 0x0F))
}

/// `y0 50 pq FF` — plain byte value (exposure mode, white-balance mode).
pub fn parse_inq_byte(reply: &[u8]) -> Option<u8> {
    let data = reply_data(reply)?;
    (data.len() == 1).then_some(data[0])
}

/// `y0 50 02 FF` on / `y0 50 03 FF` off.
pub fn parse_inq_onoff(reply: &[u8]) -> Option<u8> {
    let data = reply_data(reply)?;
    if data.len() != 1 {
        return None;
    }
    match data[0] {
        0x02 => Some(1),
        0x03 => Some(0),
        _ => None,
    }
}

/// `y0 50 01 FF` on / `y0 50 00 FF` off (low-light).
pub fn parse_inq_switch(reply: &[u8]) -> Option<u8> {
    let data = reply_data(reply)?;
    if data.len() != 1 {
        return None;
    }
    match data[0] {
        0x01 => Some(1),
        0x00 => Some(0),
        _ => None,
    }
}

/// `y0 50 04 FF` B&W / `y0 50 00 FF` colour (picture effect).
pub fn parse_inq_bw(reply: &[u8]) -> Option<u8> {
    let data = reply_data(reply)?;
    if data.len() != 1 {
        return None;
    }
    match data[0] {
        0x04 => Some(1),
        0x00 => Some(0),
        _ => None,
    }
}

/// Red gain answers both the normal `y0 50 00 00 0p 0q FF` form and the short
/// `y0 50 0p FF` form the manual's §5.3 table prints.
pub fn parse_inq_gain(reply: &[u8]) -> Option<u8> {
    parse_inq_word(reply).or_else(|| parse_inq_byte(reply))
}

/// One inquiry the app reads from the Image page: name, packet builder and
/// reply parser. Parsers return the raw protocol value (see each builder above).
#[derive(Clone, Copy)]
pub struct InquirySpec {
    pub name: &'static str,
    pub command: fn(u8) -> Vec<u8>,
    pub parse: fn(&[u8]) -> Option<u8>,
}

pub const IMAGE_INQUIRIES: &[InquirySpec] = &[
    InquirySpec { name: "exposure mode", command: inq_ae_mode, parse: parse_inq_byte },
    InquirySpec { name: "shutter", command: inq_shutter, parse: parse_inq_word },
    InquirySpec { name: "iris", command: inq_iris, parse: parse_inq_word },
    InquirySpec { name: "gain limit", command: inq_gain_limit, parse: parse_inq_tail },
    InquirySpec { name: "bright level", command: inq_bright, parse: parse_inq_word },
    InquirySpec { name: "expcomp on/off", command: inq_expcomp_mode, parse: parse_inq_onoff },
    InquirySpec { name: "expcomp level", command: inq_expcomp_level, parse: parse_inq_word },
    InquirySpec { name: "backlight", command: inq_backlight, parse: parse_inq_onoff },
    InquirySpec { name: "WDR", command: inq_wdr, parse: parse_inq_tail },
    InquirySpec { name: "NR 2D", command: inq_nr2d, parse: parse_inq_tail },
    InquirySpec { name: "NR 3D", command: inq_nr3d, parse: parse_inq_tail },
    InquirySpec { name: "flicker", command: inq_flicker, parse: parse_inq_tail },
    InquirySpec { name: "gamma", command: inq_gamma, parse: parse_inq_tail },
    InquirySpec { name: "low-light", command: inq_lowlight, parse: parse_inq_switch },
    InquirySpec { name: "aperture", command: inq_aperture, parse: parse_inq_word },
    InquirySpec { name: "brightness", command: inq_brightness, parse: parse_inq_word },
    InquirySpec { name: "contrast", command: inq_contrast, parse: parse_inq_word },
    InquirySpec { name: "saturation", command: inq_saturation, parse: parse_inq_tail },
    InquirySpec { name: "WB mode", command: inq_wb_mode, parse: parse_inq_byte },
    InquirySpec { name: "R gain", command: inq_rgain, parse: parse_inq_gain },
    InquirySpec { name: "B gain", command: inq_bgain, parse: parse_inq_gain },
    InquirySpec { name: "flip", command: inq_flip, parse: parse_inq_tail },
    InquirySpec { name: "B/W", command: inq_bw, parse: parse_inq_bw },
];

pub fn named_command(op: &str, addr: u8, a: i32, b: i32, c: i32) -> Option<Vec<u8>> {
    let a_u8 = a.clamp(0, 255) as u8;
    let b_u8 = b.clamp(0, 255) as u8;
    Some(match op {
        "power" => power(addr, a != 0),
        "pt_drive" => pan_tilt_drive(addr, a_u8, b_u8, dir_from_code(c)),
        "zoom_tele" => zoom_tele_var(addr, a_u8),
        "zoom_wide" => zoom_wide_var(addr, a_u8),
        "zoom_stop" => zoom_stop(addr),
        "focus_far" => focus_far(addr),
        "focus_near" => focus_near(addr),
        "focus_stop" => focus_stop(addr),
        "focus_auto" => focus_auto(addr),
        "focus_manual" => focus_manual(addr),
        "focus_one_push" => focus_one_push(addr),
        "preset_recall" => preset_recall(addr, a_u8),
        "preset_set" => preset_set(addr, a_u8),
        "preset_clear" => preset_clear(addr, a_u8),
        "ae_mode" => ae_mode(addr, a_u8),
        "shutter" => shutter_direct(addr, a_u8),
        "iris" => iris_direct(addr, a_u8),
        "gain_limit" => gain_limit(addr, a_u8),
        "bright" => bright_direct(addr, a_u8),
        "expcomp_onoff" => expcomp_onoff(addr, a != 0),
        "expcomp" => expcomp_direct(addr, a_u8),
        "backlight" => backlight(addr, a != 0),
        "wdr" => wdr(addr, a_u8),
        "nr2d" => nr2d(addr, a_u8),
        "nr3d" => nr3d(addr, a_u8),
        "flicker" => flicker(addr, a_u8),
        "gamma" => gamma(addr, a_u8),
        "lowlight" => lowlight(addr, a != 0),
        "aperture" => aperture(addr, a_u8),
        "brightness" => brightness_direct(addr, a_u8),
        "contrast" => contrast_direct(addr, a_u8),
        "saturation" => saturation(addr, a_u8),
        "wb_mode" => wb_mode(addr, a_u8),
        "wb_one_push" => wb_one_push_trigger(addr),
        "awb_sens" => awb_sensitivity(addr, a_u8),
        "rgain" => rgain(addr, a_u8),
        "bgain" => bgain(addr, a_u8),
        "flip" => flip(addr, a_u8),
        "bw" => picture_bw(addr, a != 0),
        "tracking" => tracking(addr, a != 0, b != 0),
        _ => return None,
    })
}

/// Direction codes used by the Android JNI bridge.
pub fn dir_from_code(code: i32) -> PtDir {
    match code {
        0 => PtDir::Up,
        1 => PtDir::Down,
        2 => PtDir::Left,
        3 => PtDir::Right,
        4 => PtDir::UpLeft,
        5 => PtDir::UpRight,
        6 => PtDir::DownLeft,
        7 => PtDir::DownRight,
        8 => PtDir::Home,
        _ => PtDir::Stop,
    }
}

// ---------------------------------------------------------------- transport

/// Sony VISCA-over-IP header: 01 00 LL LL SS SS SS SS + payload
pub fn sony_encapsulate(payload: &[u8], seq: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity(8 + payload.len());
    out.push(0x01);
    out.push(0x00);
    let len = payload.len() as u16;
    out.push((len >> 8) as u8);
    out.push((len & 0xFF) as u8);
    out.push(((seq >> 24) & 0xFF) as u8);
    out.push(((seq >> 16) & 0xFF) as u8);
    out.push(((seq >> 8) & 0xFF) as u8);
    out.push((seq & 0xFF) as u8);
    out.extend_from_slice(payload);
    out
}

fn camera_error(body: &[u8]) -> Option<String> {
    for frame in body.split(|&b| b == 0xFF) {
        if frame.len() >= 2
            && frame[0] >= 0x90
            && frame[0] & 0x0F == 0
            && frame[1] & 0xF0 == 0x60
        {
            return Some(format!("camera error ({})", hex(frame)));
        }
    }
    None
}

fn send_sony_udp(ip: &str, port: u16, payload: &[u8]) -> Result<String, String> {
    let seq = SEQ.fetch_add(1, Ordering::SeqCst);
    let packet = sony_encapsulate(payload, seq);
    let local = if ip.contains(':') { "[::]:0" } else { "0.0.0.0:0" };
    let sock = UdpSocket::bind(local).map_err(|e| format!("udp bind: {e}"))?;
    sock.set_read_timeout(Some(Duration::from_millis(400)))
        .map_err(|e| format!("timeout: {e}"))?;
    sock.set_write_timeout(Some(Duration::from_millis(800)))
        .map_err(|e| format!("timeout: {e}"))?;
    let target = format!("{}:{}", ip, port);
    sock.send_to(&packet, &target)
        .map_err(|e| format!("send {}: {e}", target))?;
    // Best-effort read of ACK/completion; ignore timeout (camera still moves).
    let mut buf = [0u8; 64];
    match sock.recv_from(&mut buf) {
        Ok((n, _)) => {
            let reply = if n >= 8 && buf[..2] == [0x01, 0x00] {
                &buf[8..n]
            } else {
                &buf[..n]
            };
            if reply.len() >= 3 && reply[0] == 0x90 && reply[1] == 0x41 {
                return Err(format!("camera rejected command ({})", hex(reply)));
            }
            Ok(format!("sent {}B seq={} ack {}B", packet.len(), seq, n))
        }
        Err(_) => Ok(format!("sent {}B seq={} (no ACK)", packet.len(), seq)),
    }
}

fn send_tcp(ip: &str, port: u16, payload: &[u8]) -> Result<String, String> {
    let target = format!("{}:{}", ip, port);
    let sock_addr = resolve(&target)?;
    let mut stream = TcpStream::connect_timeout(&sock_addr, Duration::from_millis(1200))
        .map_err(|e| format!("tcp {}: {e}", target))?;
    stream
        .set_write_timeout(Some(Duration::from_millis(800)))
        .map_err(|e| format!("timeout: {e}"))?;
    use std::io::Write;
    stream
        .write_all(payload)
        .map_err(|e| format!("write: {e}"))?;
    Ok(format!("sent {}B tcp {}", payload.len(), target))
}

/// Fire-and-forget from UI thread.
pub fn send_async(ip: String, port: u16, protocol: Protocol, payload: Vec<u8>) {
    std::thread::spawn(move || {
        let r = match protocol {
            Protocol::SonyUdp => send_sony_udp(&ip, port, &payload),
            Protocol::IpViscaTcp => send_tcp(&ip, port, &payload),
        };
        if let Err(e) = r {
            eprintln!("[visca] {} -> {}:{} failed: {}", hex(&payload), ip, port, e);
        }
    });
}

pub fn send_blocking(ip: &str, port: u16, protocol: Protocol, payload: &[u8]) -> Result<String, String> {
    match protocol {
        Protocol::SonyUdp => send_sony_udp(ip, port, payload),
        Protocol::IpViscaTcp => send_tcp(ip, port, payload),
    }
}

/// Send a command and wait briefly for an ACK/completion. `90 41` is a normal
/// ACK (not a rejection); `90 6x` is the only error that is reported.
pub fn send_only(ip: &str, port: u16, protocol: Protocol, payload: &[u8]) -> Result<(), String> {
    fn check(body: &[u8]) -> Result<(), String> {
        match camera_error(body) {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }
    match protocol {
        Protocol::SonyUdp => {
            let seq = SEQ.fetch_add(1, Ordering::SeqCst);
            let packet = sony_encapsulate(payload, seq);
            let local = if ip.contains(':') { "[::]:0" } else { "0.0.0.0:0" };
            let sock = UdpSocket::bind(local).map_err(|e| format!("udp bind: {e}"))?;
            sock.set_write_timeout(Some(Duration::from_millis(800)))
                .map_err(|e| format!("timeout: {e}"))?;
            sock.set_read_timeout(Some(Duration::from_millis(120)))
                .map_err(|e| format!("timeout: {e}"))?;
            let target = format!("{}:{}", ip, port);
            sock.send_to(&packet, &target)
                .map_err(|e| format!("send {}: {e}", target))?;
            let mut buf = [0u8; 128];
            if let Ok((n, _)) = sock.recv_from(&mut buf) {
                let reply = &buf[..n];
                let body = if reply.len() >= 8 && reply[..2] == [0x01, 0x00] { &reply[8..] } else { reply };
                check(body)?;
            }
            Ok(())
        }
        Protocol::IpViscaTcp => {
            use std::io::{Read, Write};
            let target = format!("{}:{}", ip, port);
            let mut stream = TcpStream::connect_timeout(
                &resolve(&target)?,
                Duration::from_millis(1200),
            )
            .map_err(|e| format!("tcp {}: {e}", target))?;
            stream
                .set_write_timeout(Some(Duration::from_millis(800)))
                .map_err(|e| format!("timeout: {e}"))?;
            stream
                .set_read_timeout(Some(Duration::from_millis(120)))
                .map_err(|e| format!("timeout: {e}"))?;
            stream
                .write_all(payload)
                .map_err(|e| format!("write: {e}"))?;
            let mut buf = [0u8; 128];
            if let Ok(n) = stream.read(&mut buf) {
                check(&buf[..n])?;
            }
            Ok(())
        }
    }
}

fn ack_ok(body: &[u8]) -> bool {
    body.len() >= 2
        && body[0] >= 0x90
        && body[0] & 0x0F == 0
        && matches!(body[1] & 0xF0, 0x40 | 0x50)
}

/// Send a command and require an ACK/completion. Used where silence must not
/// be mistaken for success (e.g. turning a follower's AI tracking off).
pub fn send_ack(ip: &str, port: u16, protocol: Protocol, payload: &[u8]) -> Result<(), String> {
    match protocol {
        Protocol::SonyUdp => {
            let seq = SEQ.fetch_add(1, Ordering::SeqCst);
            let packet = sony_encapsulate(payload, seq);
            let local = if ip.contains(':') { "[::]:0" } else { "0.0.0.0:0" };
            let sock = UdpSocket::bind(local).map_err(|e| format!("udp bind: {e}"))?;
            sock.set_read_timeout(Some(Duration::from_millis(250)))
                .map_err(|e| format!("timeout: {e}"))?;
            sock.set_write_timeout(Some(Duration::from_millis(800)))
                .map_err(|e| format!("timeout: {e}"))?;
            let target = format!("{}:{}", ip, port);
            sock.send_to(&packet, &target)
                .map_err(|e| format!("send {}: {e}", target))?;
            let mut buf = [0u8; 128];
            let (n, _) = sock
                .recv_from(&mut buf)
                .map_err(|_| "camera did not acknowledge".to_string())?;
            let reply = &buf[..n];
            let body = if reply.len() >= 8 && reply[..2] == [0x01, 0x00] {
                &reply[8..]
            } else {
                reply
            };
            if let Some(error) = camera_error(body) {
                return Err(error);
            }
            if ack_ok(body) {
                Ok(())
            } else {
                Err("camera did not acknowledge".to_string())
            }
        }
        Protocol::IpViscaTcp => {
            use std::io::{Read, Write};
            let target = format!("{}:{}", ip, port);
            let mut stream = TcpStream::connect_timeout(&resolve(&target)?, Duration::from_millis(1200))
                .map_err(|e| format!("tcp {}: {e}", target))?;
            stream
                .set_read_timeout(Some(Duration::from_millis(600)))
                .map_err(|e| format!("timeout: {e}"))?;
            stream
                .set_write_timeout(Some(Duration::from_millis(800)))
                .map_err(|e| format!("timeout: {e}"))?;
            stream
                .write_all(payload)
                .map_err(|e| format!("write: {e}"))?;
            let mut buf = [0u8; 128];
            let n = stream
                .read(&mut buf)
                .map_err(|_| "camera did not acknowledge".to_string())?;
            let body = &buf[..n];
            if let Some(error) = camera_error(body) {
                return Err(error);
            }
            if ack_ok(body) {
                Ok(())
            } else {
                Err("camera did not acknowledge".to_string())
            }
        }
    }
}

/// Send an inquiry and return its first position/completion reply payload.
pub fn query_blocking(ip: &str, port: u16, protocol: Protocol, payload: &[u8]) -> Result<Vec<u8>, String> {
    query_with(
        ip,
        port,
        protocol,
        payload,
        Duration::from_millis(250),
        6,
        Duration::from_millis(700),
    )
}

/// Tighter-budget inquiry used when reading a whole page of settings in a row.
/// One unanswered inquiry costs milliseconds, so an offline camera fails fast
/// and a firmware that rejects a command does not stall the read.
pub fn query_quick(ip: &str, port: u16, protocol: Protocol, payload: &[u8]) -> Result<Vec<u8>, String> {
    query_with(
        ip,
        port,
        protocol,
        payload,
        Duration::from_millis(180),
        2,
        Duration::from_millis(400),
    )
}

fn query_with(
    ip: &str,
    port: u16,
    protocol: Protocol,
    payload: &[u8],
    udp_read: Duration,
    udp_tries: usize,
    tcp_budget: Duration,
) -> Result<Vec<u8>, String> {
    match protocol {
        Protocol::SonyUdp => {
            let seq = SEQ.fetch_add(1, Ordering::SeqCst);
            let packet = sony_encapsulate(payload, seq);
            let local = if ip.contains(':') { "[::]:0" } else { "0.0.0.0:0" };
            let sock = UdpSocket::bind(local).map_err(|e| format!("udp bind: {e}"))?;
            sock.set_read_timeout(Some(udp_read))
                .map_err(|e| format!("timeout: {e}"))?;
            sock.set_write_timeout(Some(Duration::from_millis(800)))
                .map_err(|e| format!("timeout: {e}"))?;
            let target = format!("{}:{}", ip, port);
            sock.send_to(&packet, &target)
                .map_err(|e| format!("send {}: {e}", target))?;
            let mut buf = [0u8; 128];
            for _ in 0..udp_tries {
                match sock.recv_from(&mut buf) {
                    Ok((n, _)) => {
                        let reply = &buf[..n];
                        let body = if reply.len() >= 8 && reply[..2] == [0x01, 0x00] {
                            let reply_seq =
                                u32::from_be_bytes([reply[4], reply[5], reply[6], reply[7]]);
                            if reply_seq != seq {
                                continue;
                            }
                            &reply[8..]
                        } else {
                            reply
                        };
                        if let Some(error) = camera_error(body) {
                            return Err(error);
                        }
                        if body.len() >= 2 && body[0] >= 0x90 && body[0] & 0x0F == 0 && body[1] == 0x50 {
                            return Ok(reply.to_vec());
                        }
                        // 90 41 is ACK; keep reading for the 90 50 reply.
                    }
                    Err(_) => break,
                }
            }
            Err("no reply".to_string())
        }
        Protocol::IpViscaTcp => {
            use std::io::{Read, Write};
            let target = format!("{}:{}", ip, port);
            let mut stream = TcpStream::connect_timeout(
                &resolve(&target)?,
                Duration::from_millis(1200),
            )
            .map_err(|e| format!("tcp {}: {e}", target))?;
            stream
                .set_read_timeout(Some(Duration::from_millis(600)))
                .map_err(|e| format!("timeout: {e}"))?;
            stream
                .set_write_timeout(Some(Duration::from_millis(800)))
                .map_err(|e| format!("timeout: {e}"))?;
            stream
                .write_all(payload)
                .map_err(|e| format!("write: {e}"))?;
            let mut pending = Vec::new();
            let mut buf = [0u8; 128];
            let deadline = std::time::Instant::now() + tcp_budget;
            loop {
                if std::time::Instant::now() > deadline {
                    break;
                }
                match stream.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        pending.extend_from_slice(&buf[..n]);
                        while let Some(end) = pending.iter().position(|&b| b == 0xFF) {
                            let frame: Vec<u8> = pending.drain(..=end).collect();
                            let body = if frame.len() >= 8 && frame[..2] == [0x01, 0x00] {
                                &frame[8..]
                            } else {
                                &frame[..]
                            };
                            if let Some(error) = camera_error(body) {
                                return Err(error);
                            }
                            if body.len() >= 2 && body[0] >= 0x90 && body[0] & 0x0F == 0 && body[1] == 0x50 {
                                return Ok(frame);
                            }
                        }
                    }
                    Err(_) => break,
                }
            }
            Err("no reply".to_string())
        }
    }
}

fn resolve(target: &str) -> Result<std::net::SocketAddr, String> {
    use std::net::ToSocketAddrs;
    target
        .to_socket_addrs()
        .map_err(|e| format!("bad address {}: {}", target, e))?
        .next()
        .ok_or_else(|| format!("bad address {}", target))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn headers_look_right() {
        let p = pan_tilt_drive(1, 12, 12, PtDir::Up);
        assert_eq!(p, vec![0x81, 0x01, 0x06, 0x01, 12, 12, 0x03, 0x01, 0xFF]);
        let enc = sony_encapsulate(&p, 1);
        assert_eq!(&enc[0..4], &[0x01, 0x00, 0x00, 0x09]);
        assert_eq!(&enc[8..], &p[..]);
    }
    #[test]
    fn presets() {
        assert_eq!(preset_set(1, 5), vec![0x81, 0x01, 0x04, 0x3F, 0x01, 0x05, 0xFF]);
        assert_eq!(preset_recall(1, 5), vec![0x81, 0x01, 0x04, 0x3F, 0x02, 0x05, 0xFF]);
    }

    #[test]
    fn tracking_commands_match_the_manual() {
        assert_eq!(
            tracking(1, true, false),
            vec![0x81, 0x0A, 0x01, 0x32, 0x00, 0x00, 0x02, 0x00, 0xFF]
        );
        assert_eq!(
            tracking(2, true, true),
            vec![0x82, 0x0A, 0x01, 0x32, 0x00, 0x00, 0x02, 0x01, 0xFF]
        );
        assert_eq!(
            tracking(1, false, false),
            vec![0x81, 0x0A, 0x01, 0x32, 0x00, 0x00, 0x03, 0x00, 0xFF]
        );
        assert_eq!(
            named_command("tracking", 1, 1, 1, 0),
            Some(vec![0x81, 0x0A, 0x01, 0x32, 0x00, 0x00, 0x02, 0x01, 0xFF])
        );
    }

    #[test]
    fn absolute_position_and_inquiry_match_the_manual() {
        assert_eq!(
            pan_tilt_absolute(1, 12, 0x20, 0x1234, 0x0ABC),
            vec![
                0x81, 0x01, 0x06, 0x02, 12, 0x14, // pan stays 12; tilt clamps to 0x14
                0x01, 0x02, 0x03, 0x04, 0x00, 0x0A, 0x0B, 0x0C, 0xFF
            ]
        );
        assert_eq!(pan_tilt_pos_inq(2), vec![0x82, 0x09, 0x06, 0x12, 0xFF]);
    }

    #[test]
    fn parses_position_replies_with_and_without_sony_header() {
        let raw = [0x90, 0x50, 0x01, 0x02, 0x03, 0x04, 0x00, 0x0A, 0x0B, 0x0C, 0xFF];
        assert_eq!(parse_pan_tilt_pos(&raw), Some((0x1234, 0x0ABC)));
        let mut framed = sony_encapsulate(&raw, 7);
        assert_eq!(parse_pan_tilt_pos(&framed), Some((0x1234, 0x0ABC)));
        framed[9] = 0x41;
        assert_eq!(parse_pan_tilt_pos(&framed), None);
    }

    #[test]
    fn inquiry_accepts_a_non_first_camera_address() {
        let camera = UdpSocket::bind("127.0.0.1:0").expect("bind fake camera");
        let port = camera.local_addr().unwrap().port();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut packet = [0u8; 128];
            let (n, source) = camera.recv_from(&mut packet).expect("receive inquiry");
            let seq = u32::from_be_bytes([packet[4], packet[5], packet[6], packet[7]]);
            let _ = tx.send(packet[..n].to_vec());
            let reply = sony_encapsulate(
                &[0xA0, 0x50, 0x01, 0x02, 0x03, 0x04, 0x00, 0x0A, 0x0B, 0x0C, 0xFF],
                seq,
            );
            camera.send_to(&reply, source).unwrap();
        });
        let bytes = query_blocking("127.0.0.1", port, Protocol::SonyUdp, &pan_tilt_pos_inq(2))
            .expect("camera 2 reply");
        let sent = rx
            .recv_timeout(Duration::from_secs(1))
            .expect("captured request");
        assert_eq!(&sent[8..], &[0x82, 0x09, 0x06, 0x12, 0xFF]);
        assert_eq!(parse_pan_tilt_pos(&bytes), Some((0x1234, 0x0ABC)));
    }

    #[test]
    fn tcp_inquiry_skips_ack_and_handles_split_frames() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind fake camera");
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut packet = [0u8; 128];
            let _ = stream.read(&mut packet).unwrap();
            stream.write_all(&[0x90, 0x41, 0xFF]).unwrap();
            stream.write_all(&[0x90, 0x50, 0x01, 0x02]).unwrap();
            stream
                .write_all(&[0x03, 0x04, 0x00, 0x0A, 0x0B, 0x0C, 0xFF])
                .unwrap();
        });
        let bytes = query_blocking("127.0.0.1", port, Protocol::IpViscaTcp, &pan_tilt_pos_inq(1))
            .expect("TCP position reply");
        assert_eq!(parse_pan_tilt_pos(&bytes), Some((0x1234, 0x0ABC)));
    }

    #[test]
    fn inquiry_reads_past_ack_to_position_reply() {
        let camera = UdpSocket::bind("127.0.0.1:0").expect("bind fake camera");
        let port = camera.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let mut packet = [0u8; 128];
            let (n, source) = camera.recv_from(&mut packet).expect("receive inquiry");
            let seq = u32::from_be_bytes([packet[4], packet[5], packet[6], packet[7]]);
            let ack = sony_encapsulate(&[0x90, 0x41, 0xFF], seq);
            let reply = sony_encapsulate(
                &[0x90, 0x50, 0x01, 0x02, 0x03, 0x04, 0x00, 0x0A, 0x0B, 0x0C, 0xFF],
                seq,
            );
            camera.send_to(&ack, source).unwrap();
            camera.send_to(&reply, source).unwrap();
        });
        let bytes = query_blocking("127.0.0.1", port, Protocol::SonyUdp, &pan_tilt_pos_inq(1))
            .expect("position reply");
        assert_eq!(parse_pan_tilt_pos(&bytes), Some((0x1234, 0x0ABC)));
    }

    #[test]
    fn send_ack_requires_an_acknowledgement() {
        let camera = UdpSocket::bind("127.0.0.1:0").expect("bind fake camera");
        let port = camera.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let mut packet = [0u8; 128];
            let (_, source) = camera.recv_from(&mut packet).expect("receive command");
            camera.send_to(&[0x01, 0x00, 0x00, 0x03, 0, 0, 0, 1, 0x90, 0x41, 0xFF], source).unwrap();
        });
        assert!(send_ack("127.0.0.1", port, Protocol::SonyUdp, &power(1, true)).is_ok());

        let camera = UdpSocket::bind("127.0.0.1:0").expect("bind fake camera");
        let port = camera.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let mut packet = [0u8; 128];
            let (_, source) = camera.recv_from(&mut packet).expect("receive command");
            camera.send_to(&[0x01, 0x00, 0x00, 0x03, 0, 0, 0, 1, 0x90, 0x60, 0x02, 0xFF], source).unwrap();
        });
        assert!(send_ack("127.0.0.1", port, Protocol::SonyUdp, &power(1, true))
            .unwrap_err()
            .contains("camera error"));

        let camera = UdpSocket::bind("127.0.0.1:0").expect("bind fake camera");
        let port = camera.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let mut packet = [0u8; 128];
            let _ = camera.recv_from(&mut packet).expect("receive command");
        });
        assert!(send_ack("127.0.0.1", port, Protocol::SonyUdp, &power(1, true))
            .unwrap_err()
            .contains("did not acknowledge"));
    }

    #[test]
    fn inquiry_ignores_a_wrong_sequence_and_accepts_the_match() {
        let camera = UdpSocket::bind("127.0.0.1:0").expect("bind fake camera");
        let port = camera.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let mut packet = [0u8; 128];
            let (n, source) = camera.recv_from(&mut packet).expect("receive inquiry");
            let seq = u32::from_be_bytes([packet[4], packet[5], packet[6], packet[7]]);
            let body = [0x90, 0x50, 0x01, 0x02, 0x03, 0x04, 0x00, 0x0A, 0x0B, 0x0C, 0xFF];
            camera.send_to(&sony_encapsulate(&body, seq.wrapping_add(1)), source).unwrap();
            camera.send_to(&sony_encapsulate(&body, seq), source).unwrap();
        });
        let bytes = query_blocking("127.0.0.1", port, Protocol::SonyUdp, &pan_tilt_pos_inq(1))
            .expect("matching reply");
        assert_eq!(parse_pan_tilt_pos(&bytes), Some((0x1234, 0x0ABC)));
    }

    #[test]
    fn inquiry_rejects_a_wrong_sequence_only() {
        let camera = UdpSocket::bind("127.0.0.1:0").expect("bind fake camera");
        let port = camera.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let mut packet = [0u8; 128];
            let (n, source) = camera.recv_from(&mut packet).expect("receive inquiry");
            let seq = u32::from_be_bytes([packet[4], packet[5], packet[6], packet[7]]);
            let body = [0x90, 0x50, 0x01, 0x02, 0x03, 0x04, 0x00, 0x0A, 0x0B, 0x0C, 0xFF];
            camera.send_to(&sony_encapsulate(&body, seq.wrapping_add(1)), source).unwrap();
        });
        assert!(query_blocking("127.0.0.1", port, Protocol::SonyUdp, &pan_tilt_pos_inq(1)).is_err());
    }

    #[test]
    fn send_only_reports_a_camera_error() {
        let camera = UdpSocket::bind("127.0.0.1:0").expect("bind fake camera");
        let port = camera.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let mut packet = [0u8; 128];
            let (_, source) = camera.recv_from(&mut packet).expect("receive command");
            camera
                .send_to(&[0x01, 0x00, 0x00, 0x03, 0, 0, 0, 1, 0x90, 0x60, 0x02, 0xFF], source)
                .unwrap();
        });
        let error = send_only("127.0.0.1", port, Protocol::SonyUdp, &power(1, true)).unwrap_err();
        assert!(error.contains("camera error"), "{error}");
    }

    #[test]
    fn send_only_reports_a_tcp_camera_error() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind fake camera");
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut packet = [0u8; 128];
            let _ = stream.read(&mut packet).unwrap();
            stream.write_all(&[0x90, 0x60, 0x02, 0xFF]).unwrap();
        });
        let error = send_only("127.0.0.1", port, Protocol::IpViscaTcp, &power(1, true)).unwrap_err();
        assert!(error.contains("camera error"), "{error}");
    }

    #[test]
    fn camera_error_ack_is_not_reported_as_success() {
        let camera = UdpSocket::bind("127.0.0.1:0").expect("bind fake camera");
        let port = camera.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let mut packet = [0u8; 128];
            let (_, source) = camera.recv_from(&mut packet).expect("receive command");
            camera
                .send_to(&[0x01, 0x00, 0x00, 0x03, 0, 0, 0, 1, 0x90, 0x41, 0xFF], source)
                .unwrap();
        });
        let result = send_blocking("127.0.0.1", port, Protocol::SonyUdp, &power(1, true));
        assert!(result.unwrap_err().contains("camera rejected command"));
    }

    #[test]
    fn android_image_and_picture_commands_match_the_manual() {
        let cases = [
            ("ae_mode", 0x00, vec![0x81, 0x01, 0x04, 0x39, 0x00, 0xFF]),
            ("shutter", 0x10, vec![0x81, 0x01, 0x04, 0x4A, 0x00, 0x00, 0x01, 0x00, 0xFF]),
            ("iris", 0x08, vec![0x81, 0x01, 0x04, 0x4B, 0x00, 0x00, 0x00, 0x08, 0xFF]),
            ("gain_limit", 0x08, vec![0x81, 0x01, 0x04, 0x2C, 0x08, 0xFF]),
            ("bright", 0x08, vec![0x81, 0x01, 0x04, 0x4D, 0x00, 0x00, 0x00, 0x08, 0xFF]),
            ("backlight", 0x01, vec![0x81, 0x01, 0x04, 0x33, 0x02, 0xFF]),
            ("wdr", 0x03, vec![0x81, 0x01, 0x04, 0x51, 0x00, 0x00, 0x00, 0x03, 0xFF]),
            ("nr2d", 0x03, vec![0x81, 0x01, 0x04, 0x53, 0x03, 0xFF]),
            ("nr3d", 0x05, vec![0x81, 0x01, 0x04, 0x54, 0x05, 0xFF]),
            ("aperture", 0x08, vec![0x81, 0x01, 0x04, 0x42, 0x00, 0x00, 0x00, 0x08, 0xFF]),
            ("brightness", 0x07, vec![0x81, 0x01, 0x04, 0xA1, 0x00, 0x00, 0x00, 0x07, 0xFF]),
            ("contrast", 0x07, vec![0x81, 0x01, 0x04, 0xA2, 0x00, 0x00, 0x00, 0x07, 0xFF]),
            ("saturation", 0x04, vec![0x81, 0x01, 0x04, 0x49, 0x00, 0x00, 0x00, 0x04, 0xFF]),
            ("flip", 0x03, vec![0x81, 0x01, 0x04, 0xA4, 0x03, 0xFF]),
            ("bw", 0x01, vec![0x81, 0x01, 0x04, 0x63, 0x04, 0xFF]),
        ];
        for (op, value, expected) in cases {
            assert_eq!(named_command(op, 1, value, 0, 0), Some(expected), "{op}");
        }
        assert_eq!(named_command("not-a-command", 1, 0, 0, 0), None);
    }

    #[test]
    fn image_inquiry_packets_match_manual_section_5_3() {
        let cases = [
            (inq_ae_mode(1), 0x39),
            (inq_shutter(1), 0x4A),
            (inq_iris(1), 0x4B),
            (inq_gain_limit(1), 0x2C),
            (inq_bright(1), 0x4D),
            (inq_expcomp_mode(1), 0x3E),
            (inq_expcomp_level(1), 0x4E),
            (inq_backlight(1), 0x33),
            (inq_wdr(1), 0x51),
            (inq_nr2d(1), 0x53),
            (inq_nr3d(1), 0x54),
            (inq_flicker(1), 0x55),
            (inq_gamma(1), 0x5B),
            (inq_lowlight(1), 0x2D),
            (inq_aperture(1), 0x42),
            (inq_brightness(1), 0xA1),
            (inq_contrast(1), 0xA2),
            (inq_saturation(1), 0x49),
            (inq_wb_mode(1), 0x35),
            (inq_rgain(1), 0x43),
            (inq_bgain(1), 0x44),
            (inq_flip(1), 0xA4),
            (inq_bw(1), 0x63),
        ];
        assert_eq!(cases.len(), IMAGE_INQUIRIES.len());
        for (packet, cmd) in cases {
            assert_eq!(packet, vec![0x81, 0x09, 0x04, cmd, 0xFF]);
        }
        // Inquiries use the camera address in the header nibble.
        assert_eq!(inq_ae_mode(3), vec![0x83, 0x09, 0x04, 0x39, 0xFF]);
    }

    #[test]
    fn image_inquiry_replies_parse_back_for_every_setting() {
        // Raw data bytes between `y0 50` and `FF`, plus the value the app expects.
        let replies: &[(u8, &[u8])] = &[
            (0x03, &[0x03]),                         // AE manual
            (0x10, &[0x00, 0x00, 0x01, 0x00]),       // shutter
            (0x08, &[0x00, 0x00, 0x00, 0x08]),       // iris
            (0x0C, &[0x0C]),                         // gain limit
            (0x14, &[0x00, 0x00, 0x01, 0x04]),       // bright
            (0x01, &[0x02]),                         // expcomp on
            (0x0A, &[0x00, 0x00, 0x00, 0x0A]),       // expcomp level
            (0x00, &[0x03]),                         // backlight off
            (0x05, &[0x05]),                         // WDR
            (0x03, &[0x03]),                         // NR 2D
            (0x06, &[0x06]),                         // NR 3D
            (0x02, &[0x02]),                         // flicker 60 Hz
            (0x02, &[0x02]),                         // gamma
            (0x01, &[0x01]),                         // low-light on
            (0x0F, &[0x00, 0x00, 0x00, 0x0F]),       // aperture
            (0x0E, &[0x00, 0x00, 0x00, 0x0E]),       // brightness
            (0x0B, &[0x00, 0x00, 0x00, 0x0B]),       // contrast
            (0x0C, &[0x00, 0x00, 0x00, 0x0C]),       // saturation
            (0x05, &[0x05]),                         // WB manual
            (0x20, &[0x00, 0x00, 0x02, 0x00]),       // R gain
            (0x21, &[0x00, 0x00, 0x02, 0x01]),       // B gain
            (0x03, &[0x03]),                         // flip HV
            (0x01, &[0x04]),                         // B&W
        ];
        assert_eq!(replies.len(), IMAGE_INQUIRIES.len());
        for (spec, (expected, data)) in IMAGE_INQUIRIES.iter().zip(replies) {
            let mut raw = vec![0x90, 0x50];
            raw.extend_from_slice(data);
            raw.push(0xFF);
            assert_eq!((spec.parse)(&raw), Some(*expected), "{} raw", spec.name);
            let framed = sony_encapsulate(&raw, 11);
            assert_eq!((spec.parse)(&framed), Some(*expected), "{} framed", spec.name);
        }
        // The manual prints the short R-gain form on some firmware.
        assert_eq!(parse_inq_gain(&[0x90, 0x50, 0x0B, 0xFF]), Some(0x0B));
    }

    #[test]
    fn an_unanswered_or_malformed_inquiry_is_unsupported_not_an_error() {
        assert_eq!(parse_inq_level(&[]), None);
        assert_eq!(parse_inq_word(&[0x90, 0x41, 0xFF]), None);
        assert_eq!(parse_inq_byte(&[0x90, 0x50, 0x00]), None);
        assert_eq!(parse_inq_onoff(&[0x90, 0x50, 0x01, 0xFF]), None);
        assert_eq!(reply_data(&[0xA0, 0x50, 0x03, 0xFF]), Some(&[0x03][..]));
    }
}
