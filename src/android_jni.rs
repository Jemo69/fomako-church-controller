//! Android JNI bridge exposing FoMaKo VISCA builders, socket transport, and
//! LAN camera discovery (`src/visca.rs`, `src/discover.rs`) to the Kotlin app.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use jni::EnvUnowned;
use jni::errors::ThrowRuntimeExAndDefault;
use jni::objects::{JByteArray, JClass, JString};
use jni::sys::{jboolean, jint};
use serde::Serialize;

use crate::discover::{self, ScanEvent, ScanHandle};
use crate::visca::{self, Protocol};

#[derive(Serialize)]
struct SendReply {
    ok: bool,
    msg: String,
    error: String,
    hex: String,
}

#[derive(Serialize)]
struct ScanItem {
    ip: String,
    detail: String,
    tcp5678: bool,
    udp52381: bool,
    onvif: bool,
}

fn build_visca_packet(op: &str, addr: u8, a: i32, b: i32, c: i32) -> Vec<u8> {
    visca::named_command(op, addr, a, b, c).unwrap_or_default()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_fomako_controller_RustBridge_nativeBuildVisca<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    op: JString<'caller>,
    addr: jint,
    a: jint,
    b: jint,
    c: jint,
) -> JByteArray<'caller> {
    unowned_env
        .with_env(|env| -> Result<JByteArray<'caller>, jni::errors::Error> {
            let op_str = op.try_to_string(env)?;
            let pkt = build_visca_packet(&op_str, addr.clamp(1, 7) as u8, a, b, c);
            env.byte_array_from_slice(&pkt)
        })
        .resolve::<ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_fomako_controller_RustBridge_nativeSendVisca<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    ip: JString<'caller>,
    port: jint,
    is_tcp: jboolean,
    payload: JByteArray<'caller>,
) -> JString<'caller> {
    unowned_env
        .with_env(|env| -> Result<JString<'caller>, jni::errors::Error> {
            let ip_str = ip.try_to_string(env)?;
            let bytes = env.convert_byte_array(&payload)?;
            let proto = if is_tcp {
                Protocol::IpViscaTcp
            } else {
                Protocol::SonyUdp
            };
            let hex = visca::hex(&bytes);
            let reply = match visca::send_blocking(&ip_str, port.clamp(1, 65535) as u16, proto, &bytes) {
                Ok(msg) => SendReply {
                    ok: true,
                    msg,
                    error: String::new(),
                    hex,
                },
                Err(error) => SendReply {
                    ok: false,
                    msg: String::new(),
                    error,
                    hex,
                },
            };
            let json = serde_json::to_string(&reply).unwrap_or_else(|_| {
                "{\"ok\":false,\"msg\":\"\",\"error\":\"serialize failed\",\"hex\":\"\"}".into()
            });
            JString::from_str(env, json)
        })
        .resolve::<ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_fomako_controller_RustBridge_nativeDetectPrefix<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
) -> JString<'caller> {
    unowned_env
        .with_env(|env| -> Result<JString<'caller>, jni::errors::Error> {
            JString::from_str(env, discover::detect_prefix())
        })
        .resolve::<ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_fomako_controller_RustBridge_nativeScanSubnet<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    prefix: JString<'caller>,
) -> JString<'caller> {
    unowned_env
        .with_env(|env| -> Result<JString<'caller>, jni::errors::Error> {
            let prefix_str = prefix.try_to_string(env)?;
            let queue = Arc::new(Mutex::new(Vec::new()));
            let handle = Arc::new(ScanHandle::default());
            discover::scan_subnet(&prefix_str, queue.clone(), handle);

            let events = queue
                .lock()
                .map(|mut q| std::mem::take(&mut *q))
                .unwrap_or_default();
            let mut merged: Vec<ScanItem> = Vec::new();
            for ev in events {
                let ScanEvent::Found(f) = ev;
                if let Some(existing) = merged.iter_mut().find(|item| item.ip == f.ip) {
                    existing.tcp5678 |= f.tcp5678;
                    existing.udp52381 |= f.udp52381;
                    existing.onvif |= f.onvif;
                    if existing.detail.is_empty() || f.onvif {
                        existing.detail = f.detail();
                    }
                } else {
                    merged.push(ScanItem {
                        ip: f.ip.clone(),
                        detail: f.detail(),
                        tcp5678: f.tcp5678,
                        udp52381: f.udp52381,
                        onvif: f.onvif,
                    });
                }
            }
            merged.sort_by(|a, b| {
                let parse = |s: &str| -> [u8; 4] {
                    let mut p = s.split('.').filter_map(|x| x.parse::<u8>().ok());
                    [
                        p.next().unwrap_or(0),
                        p.next().unwrap_or(0),
                        p.next().unwrap_or(0),
                        p.next().unwrap_or(0),
                    ]
                };
                parse(&a.ip).cmp(&parse(&b.ip))
            });
            let _ = Ordering::SeqCst;
            let json = serde_json::to_string(&merged).unwrap_or_else(|_| "[]".into());
            JString::from_str(env, json)
        })
        .resolve::<ThrowRuntimeExAndDefault>()
}

// ---------------------------------------------------------------- image read (§5.3)

#[derive(Serialize, Default)]
struct ReadValues {
    ae_mode: u8,
    shutter: u8,
    iris: u8,
    gain_limit: u8,
    bright_lvl: u8,
    expcomp_on: bool,
    expcomp_lvl: u8,
    backlight: bool,
    wdr: u8,
    nr2d: u8,
    nr3d: u8,
    flicker: u8,
    gamma: u8,
    lowlight: bool,
    aperture: u8,
    brightness: u8,
    contrast: u8,
    saturation: u8,
    wb_mode: u8,
    r_gain: u8,
    b_gain: u8,
    flip: u8,
    bw: bool,
}

#[derive(Serialize)]
struct ReadReply {
    ok: bool,
    error: String,
    read: usize,
    refused: Vec<String>,
    values: ReadValues,
}

fn apply_read_value(values: &mut ReadValues, index: usize, raw: u8) -> bool {
    match index {
        0 => {
            values.ae_mode = match raw {
                0x00 => 0,
                0x03 => 1,
                0x0A => 2,
                0x0B => 3,
                0x0D => 4,
                _ => return false,
            }
        }
        1 => values.shutter = raw.min(20),
        2 => values.iris = raw.min(20),
        3 => values.gain_limit = raw.min(15),
        4 => values.bright_lvl = raw.min(23),
        5 => values.expcomp_on = raw != 0,
        6 => values.expcomp_lvl = raw,
        7 => values.backlight = raw != 0,
        8 => values.wdr = raw.min(7),
        9 => values.nr2d = raw.min(7),
        10 => values.nr3d = raw.min(8),
        11 => values.flicker = raw.min(2),
        12 => values.gamma = raw.min(4),
        13 => values.lowlight = raw != 0,
        14 => values.aperture = raw.min(15),
        15 => values.brightness = raw.min(14),
        16 => values.contrast = raw.min(14),
        17 => values.saturation = raw.min(14),
        18 => values.wb_mode = raw.min(11),
        19 => values.r_gain = raw,
        20 => values.b_gain = raw,
        21 => values.flip = raw.min(3),
        22 => values.bw = raw != 0,
        _ => return false,
    }
    true
}

fn read_camera_values(ip: &str, port: u16, proto: Protocol, address: u8) -> ReadReply {
    let mut values = ReadValues {
        shutter: 10,
        iris: 8,
        gain_limit: 8,
        bright_lvl: 8,
        expcomp_lvl: 7,
        nr2d: 3,
        nr3d: 5,
        gamma: 2,
        aperture: 8,
        brightness: 7,
        contrast: 7,
        saturation: 4,
        r_gain: 32,
        b_gain: 32,
        ..ReadValues::default()
    };
    if visca::query_quick(ip, port, proto, &visca::pan_tilt_pos_inq(address)).is_err() {
        return ReadReply {
            ok: false,
            error: "camera did not answer — check power, IP and the protocol".into(),
            read: 0,
            refused: Vec::new(),
            values,
        };
    }
    let mut read = 0;
    let mut refused = Vec::new();
    for (index, spec) in visca::IMAGE_INQUIRIES.iter().enumerate() {
        match visca::query_quick(ip, port, proto, &(spec.command)(address)) {
            Ok(reply) => match (spec.parse)(&reply) {
                Some(raw) if apply_read_value(&mut values, index, raw) => read += 1,
                _ => refused.push(spec.name.to_string()),
            },
            Err(_) => refused.push(spec.name.to_string()),
        }
    }
    ReadReply {
        ok: true,
        error: String::new(),
        read,
        refused,
        values,
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_fomako_controller_RustBridge_nativeReadSettings<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    ip: JString<'caller>,
    port: jint,
    is_tcp: jboolean,
    address: jint,
) -> JString<'caller> {
    unowned_env
        .with_env(|env| -> Result<JString<'caller>, jni::errors::Error> {
            let ip_str = ip.try_to_string(env)?;
            let proto = if is_tcp {
                Protocol::IpViscaTcp
            } else {
                Protocol::SonyUdp
            };
            let reply = read_camera_values(
                &ip_str,
                port.clamp(1, 65535) as u16,
                proto,
                address.clamp(1, 7) as u8,
            );
            let json = serde_json::to_string(&reply).unwrap_or_else(|_| {
                "{\"ok\":false,\"error\":\"serialize failed\",\"read\":0,\"refused\":[]}".into()
            });
            JString::from_str(env, json)
        })
        .resolve::<ThrowRuntimeExAndDefault>()
}
