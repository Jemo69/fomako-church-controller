//! One-line actions: build VISCA for the selected camera, send async, log.

use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use crate::discover::{self, ScanEvent, ScanHandle};
use crate::follow;
#[cfg(not(target_arch = "wasm32"))]
use crate::follow::{FollowEvent, FollowSpec};
use crate::model::{App, CameraConfig, ImageSettings, ScanState};
use crate::presets::{Preset, PresetCamera};
#[cfg(target_arch = "wasm32")]
use crate::model::ActionReply;
use crate::visca::{self, PtDir};

fn hex_str(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{:02x}", b)).collect()
}

fn relay_proto(app: &App) -> (&'static str, u16) {
    match app.current().protocol {
        crate::model::ProtoSer::SonyUdp => ("sony_udp", 52381),
        crate::model::ProtoSer::Tcp => ("tcp", 5678),
    }
}

fn send(app: &mut App, what: &str, payload: Vec<u8>) {
    if app.follow_on && app.selected == app.follow_follower {
        app.set_status("Follower is driven by cross-camera follow — stop following first.".into());
        return;
    }
    let cam = app.current().clone();
    let hex = visca::hex(&payload);
    if app.use_relay && !app.relay_url.text.trim().is_empty() {
        let relay = app.relay_url.text.trim().to_string();
        let (proto, port) = relay_proto(app);
        let ip = cam.ip.clone();
        let name = cam.name.clone();
        let what = what.to_string();
        let status = format!("{} → {} ({} via relay): {}", name, what, ip, hex);
        #[cfg(not(target_arch = "wasm32"))]
        std::thread::spawn(move || {
            let r = discover::relay_post_visca(&relay, &ip, port, proto, &hex_str(&payload));
            if let Err(e) = r {
                eprintln!("[relay] {} -> {}: {}", what, ip, e);
            }
        });
        #[cfg(target_arch = "wasm32")]
        {
            let hex_payload = hex_str(&payload);
            let slot = app.action_slot.clone();
            let wake = app.action_waker.clone();
            let reply_what = what.clone();
            wasm_bindgen_futures::spawn_local(async move {
                let result = discover::relay_post_visca_async(&relay, &ip, port, proto, &hex_payload).await;
                if let Ok(mut s) = slot.lock() {
                    *s = Some(ActionReply {
                        what: reply_what,
                        result,
                    });
                }
                if let Some(w) = wake {
                    w();
                }
            });
        }
        app.set_status(status);
        return;
    }
    #[cfg(target_arch = "wasm32")]
    {
        app.set_status(format!(
            "{} → {} ({}): browser can't open camera sockets — set a relay URL below",
            cam.name, what, cam.ip
        ));
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let port = cam.protocol.port();
        visca::send_async(cam.ip.clone(), port, cam.protocol.to_protocol(), payload);
        app.set_status(format!("{} → {} ({}): {}", cam.name, what, cam.ip, hex));
    }
}

pub fn drive(app: &mut App, dir: PtDir, label: &str) {
    let cam = app.current().clone();
    let p = visca::pan_tilt_drive(cam.address, app.pan_speed, app.tilt_speed, dir);
    send(app, label, p);
}
pub fn stop(app: &mut App) {
    drive(app, PtDir::Stop, "Stop");
}
pub fn home(app: &mut App) {
    drive(app, PtDir::Home, "Home");
}
pub fn zoom(app: &mut App, tele: bool) {
    let cam = app.current().clone();
    let p = if tele {
        visca::zoom_tele_var(cam.address, app.zoom_speed)
    } else {
        visca::zoom_wide_var(cam.address, app.zoom_speed)
    };
    send(app, if tele { "Zoom In" } else { "Zoom Out" }, p);
}
pub fn zoom_stop(app: &mut App) {
    let a = app.current().address;
    send(app, "Zoom Stop", visca::zoom_stop(a));
}
pub fn focus(app: &mut App, far: bool) {
    let a = app.current().address;
    send(app, if far { "Focus Far" } else { "Focus Near" }, if far { visca::focus_far(a) } else { visca::focus_near(a) });
}
pub fn focus_stop(app: &mut App) {
    let a = app.current().address;
    send(app, "Focus Stop", visca::focus_stop(a));
}
pub fn focus_mode(app: &mut App, mode: u8) {
    let a = app.current().address;
    let (p, l) = match mode {
        0 => (visca::focus_auto(a), "Focus Auto"),
        2 => (visca::focus_one_push(a), "Focus One-Push"),
        _ => (visca::focus_manual(a), "Focus Manual"),
    };
    send(app, l, p);
}
pub fn power(app: &mut App, on: bool) {
    let a = app.current().address;
    send(app, if on { "Power ON" } else { "Standby" }, visca::power(a, on));
}
pub fn preset(app: &mut App, n: u8, op: u8) {
    let a = app.current().address;
    let (p, l) = match op {
        1 => (visca::preset_set(a, n), format!("Preset {} Set", n)),
        2 => (visca::preset_clear(a, n), format!("Preset {} Clear", n)),
        _ => (visca::preset_recall(a, n), format!("Preset {} Recall", n)),
    };
    send(app, &l, p);
}

/// Turn the camera's built-in AI tracking on or off (manual §5.2 "Tracking").
pub fn apply_tracking(app: &mut App) {
    let a = app.current().address;
    let on = app.track_on;
    let area = app.track_area;
    app.track_status = if on {
        if area {
            "Area tracking ON — camera follows movement inside the configured area".to_string()
        } else {
            "Real-time tracking ON — camera follows the selected person".to_string()
        }
    } else {
        "Off — camera aims manually".to_string()
    };
    send(
        app,
        &format!("AI Tracking {}", if on { "ON" } else { "OFF" }),
        visca::tracking(a, on, area),
    );
}

pub fn toggle_tracking(app: &mut App) {
    if app.follow_on && app.selected == app.follow_follower {
        app.set_status("Stop cross-camera follow before changing the follower's tracking.".into());
        return;
    }
    app.track_on = !app.track_on;
    apply_tracking(app);
}

/// Switch mode and turn tracking on (mode only applies while tracking runs).
pub fn set_tracking_mode(app: &mut App, area: bool) {
    if app.follow_on && app.selected == app.follow_follower {
        app.set_status("Stop cross-camera follow before changing the follower's tracking.".into());
        return;
    }
    app.track_area = area;
    app.track_on = true;
    apply_tracking(app);
}

/// Switch to the next person (F4 on the IR remote; not in the VISCA manual,
/// so this only stops and restarts tracking, which makes the camera re-acquire).
pub fn tracking_next_target(app: &mut App) {
    if app.follow_on && app.selected == app.follow_follower {
        app.set_status("Stop cross-camera follow before changing the follower's tracking.".into());
        return;
    }
    if !app.track_on {
        app.set_status("AI Tracking: turn tracking on first".into());
        return;
    }
    let a = app.current().address;
    let area = app.track_area;
    send(app, "AI Tracking re-acquire", visca::tracking(a, false, area));
    send(app, "AI Tracking re-acquire", visca::tracking(a, true, area));
    app.track_status = "Re-acquiring target…".to_string();
}

pub fn apply_ae(app: &mut App) {
    let a = app.current().address;
    send(app, &format!("Exposure {}", app.ae_label()), visca::ae_mode(a, app.ae_byte()));
}
pub fn apply_shutter(app: &mut App) {
    let a = app.current().address;
    send(app, "Shutter", visca::shutter_direct(a, app.shutter));
}
pub fn apply_iris(app: &mut App) {
    let a = app.current().address;
    send(app, "Iris", visca::iris_direct(a, app.iris));
}
pub fn apply_gain_limit(app: &mut App) {
    let a = app.current().address;
    send(app, "Gain Limit", visca::gain_limit(a, app.gain_limit));
}
pub fn apply_bright_lvl(app: &mut App) {
    let a = app.current().address;
    send(app, "Bright Level", visca::bright_direct(a, app.bright_lvl));
}
pub fn apply_expcomp(app: &mut App) {
    let a = app.current().address;
    let on = app.expcomp_on;
    send(app, "ExpComp On/Off", visca::expcomp_onoff(a, on));
    if on {
        let lvl = app.expcomp_lvl;
        send(app, "ExpComp Level", visca::expcomp_direct(a, lvl));
    }
}
pub fn apply_backlight(app: &mut App) {
    let a = app.current().address;
    let on = app.backlight;
    send(app, "Backlight", visca::backlight(a, on));
}
pub fn apply_wdr(app: &mut App) {
    let a = app.current().address;
    send(app, "WDR", visca::wdr(a, app.wdr));
}
pub fn apply_nr2d(app: &mut App) {
    let a = app.current().address;
    send(app, "NR 2D", visca::nr2d(a, app.nr2d));
}
pub fn apply_nr3d(app: &mut App) {
    let a = app.current().address;
    send(app, "NR 3D", visca::nr3d(a, app.nr3d));
}
pub fn apply_flicker(app: &mut App) {
    let a = app.current().address;
    send(app, "Flicker", visca::flicker(a, app.flicker));
}
pub fn apply_gamma(app: &mut App) {
    let a = app.current().address;
    send(app, "Gamma", visca::gamma(a, app.gamma));
}
pub fn apply_lowlight(app: &mut App) {
    let a = app.current().address;
    send(app, "Low-Light", visca::lowlight(a, app.lowlight));
}
pub fn apply_aperture(app: &mut App) {
    let a = app.current().address;
    send(app, "Sharpness/Aperture", visca::aperture(a, app.aperture));
}
pub fn apply_brightness(app: &mut App) {
    let a = app.current().address;
    send(app, "Brightness", visca::brightness_direct(a, app.brightness));
}
pub fn apply_contrast(app: &mut App) {
    let a = app.current().address;
    send(app, "Contrast", visca::contrast_direct(a, app.contrast));
}
pub fn apply_saturation(app: &mut App) {
    let a = app.current().address;
    send(app, "Saturation", visca::saturation(a, app.saturation));
}
pub fn apply_wb(app: &mut App) {
    let a = app.current().address;
    let b = app.wb_byte();
    send(app, &format!("WB {}", app.wb_label()), visca::wb_mode(a, b));
}
pub fn apply_awb_sens(app: &mut App) {
    let a = app.current().address;
    send(app, "AWB Sensitivity", visca::awb_sensitivity(a, app.awb_sens));
}
pub fn apply_r_gain(app: &mut App) {
    let a = app.current().address;
    send(app, "R Gain", visca::rgain(a, app.r_gain));
}
pub fn apply_b_gain(app: &mut App) {
    let a = app.current().address;
    send(app, "B Gain", visca::bgain(a, app.b_gain));
}
pub fn apply_flip(app: &mut App) {
    let a = app.current().address;
    send(app, "Flip", visca::flip(a, app.flip));
}
pub fn apply_bw(app: &mut App) {
    let a = app.current().address;
    send(app, "B/W", visca::picture_bw(a, app.bw));
}

/// Every image payload in dependency order. A preset applies them through one
/// worker so they cannot race each other over UDP/TCP.
fn all_settings_payloads(app: &App) -> Vec<Vec<u8>> {
    let a = app.current().address;
    let mut out = vec![
        visca::ae_mode(a, app.ae_byte()),
        visca::shutter_direct(a, app.shutter),
        visca::iris_direct(a, app.iris),
        visca::gain_limit(a, app.gain_limit),
        visca::bright_direct(a, app.bright_lvl),
        visca::expcomp_onoff(a, app.expcomp_on),
    ];
    if app.expcomp_on {
        out.push(visca::expcomp_direct(a, app.expcomp_lvl));
    }
    out.extend([
        visca::backlight(a, app.backlight),
        visca::wdr(a, app.wdr),
        visca::nr2d(a, app.nr2d),
        visca::nr3d(a, app.nr3d),
        visca::flicker(a, app.flicker),
        visca::gamma(a, app.gamma),
        visca::lowlight(a, app.lowlight),
        visca::aperture(a, app.aperture),
        visca::brightness_direct(a, app.brightness),
        visca::contrast_direct(a, app.contrast),
        visca::saturation(a, app.saturation),
        // WB mode before the gains so Manual is already active for them.
        visca::wb_mode(a, app.wb_byte()),
        visca::awb_sensitivity(a, app.awb_sens),
        visca::rgain(a, app.r_gain),
        visca::bgain(a, app.b_gain),
        visca::flip(a, app.flip),
        visca::picture_bw(a, app.bw),
    ]);
    out
}

/// Send a list of payloads in order from one worker. `send` spawns a thread per
/// command, which is right for a single button press but wrong for a preset:
/// dependent settings must arrive in order.
fn send_sequence(app: &mut App, what: &str, payloads: Vec<Vec<u8>>) {
    if app.follow_on && app.selected == app.follow_follower {
        app.set_status("Follower is driven by cross-camera follow — stop following first.".into());
        return;
    }
    let cam = app.current().clone();
    let count = payloads.len();
    if app.use_relay && !app.relay_url.text.trim().is_empty() {
        let relay = app.relay_url.text.trim().to_string();
        let (proto, port) = relay_proto(app);
        #[cfg(not(target_arch = "wasm32"))]
        {
            let ip = cam.ip.clone();
            let label = what.to_string();
            std::thread::spawn(move || {
                for payload in payloads {
                    if let Err(e) = discover::relay_post_visca(&relay, &ip, port, proto, &hex_str(&payload)) {
                        eprintln!("[relay] {} -> {}: {}", label, ip, e);
                    }
                }
            });
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = (relay, proto, port, payloads);
        }
        app.set_status(format!(
            "{} → {} ({} via relay): {} settings",
            cam.name, what, cam.ip, count
        ));
        return;
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (what, payloads, count);
        app.set_status(format!(
            "{}: browser can't open camera sockets — set a relay URL below",
            cam.name
        ));
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let ip = cam.ip.clone();
        let port = cam.protocol.port();
        let proto = cam.protocol.to_protocol();
        std::thread::spawn(move || {
            for payload in payloads {
                let _ = visca::send_only(&ip, port, proto, &payload);
            }
        });
        app.set_status(format!(
            "{} → {} ({}): {} settings",
            cam.name, what, cam.ip, count
        ));
    }
}

/// Send the complete image-settings set to the selected camera.
pub fn apply_all_settings(app: &mut App) {
    let payloads = all_settings_payloads(app);
    send_sequence(app, "Apply all image settings", payloads);
}

// ---------------------------------------------------------------- read settings (§5.3)

/// A finished background read, handed back to the UI through `App::read_slot`.
#[derive(Clone, Debug)]
pub enum ReadEvent {
    Done {
        gen: u64,
        camera_name: String,
        camera_ip: String,
        values: ImageSettings,
        read: usize,
        refused: Vec<String>,
        offline: Option<String>,
        /// true for the selected camera (apply to the page); false for a Test.
        apply: bool,
    },
}

struct ReadOutcome {
    values: ImageSettings,
    read: usize,
    refused: Vec<String>,
    offline: Option<String>,
}

/// Read every Image-page setting from one camera. `base` keeps the fields a
/// firmware refuses, so an unsupported inquiry never clears a usable value.
fn read_camera(cam: &CameraConfig, base: ImageSettings) -> ReadOutcome {
    let port = cam.protocol.port();
    let proto = cam.protocol.to_protocol();
    // Probe with the position inquiry the follow loop already trusts: one
    // round trip tells us "offline" before 23 inquiries each wait for silence.
    if visca::query_quick(&cam.ip, port, proto, &visca::pan_tilt_pos_inq(cam.address)).is_err() {
        return ReadOutcome {
            values: base,
            read: 0,
            refused: Vec::new(),
            offline: Some(format!(
                "{} ({}) did not answer — check power, IP and the protocol choice (Test on Cameras).",
                cam.name, cam.ip
            )),
        };
    }
    let mut values = base;
    let mut read = 0;
    let mut refused = Vec::new();
    for (index, spec) in visca::IMAGE_INQUIRIES.iter().enumerate() {
        match visca::query_quick(&cam.ip, port, proto, &(spec.command)(cam.address)) {
            Ok(reply) => match (spec.parse)(&reply) {
                Some(raw) if values.apply_read_value(index, raw) => read += 1,
                _ => refused.push(spec.name.to_string()),
            },
            Err(_) => refused.push(spec.name.to_string()),
        }
    }
    ReadOutcome {
        values,
        read,
        refused,
        offline: None,
    }
}

fn read_summary(cam_name: &str, read: usize, refused: &[String]) -> String {
    let mut msg = format!(
        "Read {} setting{} from {}",
        read,
        if read == 1 { "" } else { "s" },
        cam_name
    );
    if !refused.is_empty() {
        msg.push_str(&format!(" — camera refused: {}", refused.join(", ")));
    }
    msg
}

/// Start a background read of the selected camera. The UI never waits on a
/// socket: the result arrives through `read_slot` and `poll_read` applies it.
pub fn read_settings(app: &mut App) {
    #[cfg(target_arch = "wasm32")]
    {
        app.image_read_status =
            "Reading settings needs the desktop app (browsers cannot open camera sockets).".to_string();
        app.set_status(app.image_read_status.clone());
        return;
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        if app.read_busy {
            app.set_status(format!("Already reading {} — one moment.", app.current().name));
            return;
        }
        let cam = app.current().clone();
        let base = ImageSettings::capture(app);
        app.read_gen.fetch_add(1, Ordering::SeqCst);
        let gen = app.read_gen.load(Ordering::SeqCst);
        app.read_busy = true;
        app.image_read_status = format!("Reading settings from {}…", cam.name);
        app.set_status(format!("Reading settings from {} ({})…", cam.name, cam.ip));
        let slot = app.read_slot.clone();
        let wake = app.read_waker.clone();
        std::thread::spawn(move || {
            let outcome = read_camera(&cam, base);
            if let Ok(mut events) = slot.lock() {
                events.push(ReadEvent::Done {
                    gen,
                    camera_name: cam.name.clone(),
                    camera_ip: cam.ip.clone(),
                    values: outcome.values,
                    read: outcome.read,
                    refused: outcome.refused,
                    offline: outcome.offline,
                    apply: true,
                });
            }
            if let Some(w) = wake {
                w();
            }
        });
    }
}

/// Cameras page Test: send Stop, then read the picture, all in the background.
pub fn test_camera(app: &mut App, index: usize) {
    if app.follow_on && index == app.follow_follower {
        app.set_status("Stop cross-camera follow before testing the follower.".into());
        return;
    }
    if app.read_busy {
        app.set_status(format!("Already reading {} — one moment.", app.current().name));
        return;
    }
    let Some(cam) = app.cameras.get(index).cloned() else {
        return;
    };
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (cam, index);
        app.set_status("Test needs the desktop app (browsers cannot open camera sockets).".into());
        return;
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let base = ImageSettings::capture(app);
        let apply = index == app.selected;
        app.read_gen.fetch_add(1, Ordering::SeqCst);
        let gen = app.read_gen.load(Ordering::SeqCst);
        app.read_busy = true;
        app.set_status(format!(
            "Testing {} ({}): Stop, then reading settings…",
            cam.name, cam.ip
        ));
        let slot = app.read_slot.clone();
        let wake = app.read_waker.clone();
        std::thread::spawn(move || {
            let stop = visca::pan_tilt_drive(cam.address, 8, 8, PtDir::Stop);
            let _ = visca::send_blocking(
                &cam.ip,
                cam.protocol.port(),
                cam.protocol.to_protocol(),
                &stop,
            );
            let outcome = read_camera(&cam, base);
            if let Ok(mut events) = slot.lock() {
                events.push(ReadEvent::Done {
                    gen,
                    camera_name: cam.name.clone(),
                    camera_ip: cam.ip.clone(),
                    values: outcome.values,
                    read: outcome.read,
                    refused: outcome.refused,
                    offline: outcome.offline,
                    apply,
                });
            }
            if let Some(w) = wake {
                w();
            }
        });
    }
}

/// Called from the app poll: start a pending read, then apply finished ones.
pub fn poll_read(app: &mut App) -> bool {
    let mut changed = false;
    if app.read_pending && !app.read_busy {
        app.read_pending = false;
        read_settings(app);
        changed = true;
    }
    let events = app
        .read_slot
        .lock()
        .map(|mut slot| std::mem::take(&mut *slot))
        .unwrap_or_default();
    if events.is_empty() {
        return changed;
    }
    let gen = app.read_gen.load(Ordering::SeqCst);
    for event in events {
        let ReadEvent::Done {
            gen: event_gen,
            camera_name,
            camera_ip,
            values,
            read,
            refused,
            offline,
            apply,
        } = event;
        // Clear the latch before the generation check so a stale event can
        // never leave the button stuck on "Reading…".
        app.read_busy = false;
        if event_gen != gen {
            continue;
        }
        if apply && camera_ip != app.current().ip {
            // The operator switched cameras while the read was in flight.
            app.read_pending = true;
            changed = true;
            continue;
        }
        let summary = match offline {
            Some(error) => error,
            None => {
                let read_line = read_summary(&camera_name, read, &refused);
                if apply {
                    read_line
                } else {
                    format!("Test OK: {}", read_line)
                }
            }
        };
        if apply {
            values.apply(app);
            sync_picture_sliders(app);
            app.image_read_status = summary.clone();
        }
        app.set_status(summary);
        changed = true;
    }
    changed
}

// ---------------------------------------------------------------- saved image presets

pub fn save_preset(app: &mut App) {
    let typed = app.preset_name.text.trim().to_string();
    let name = if typed.is_empty() {
        format!("{} look {}", app.current().name, app.presets.len() + 1)
    } else {
        typed
    };
    let camera = if app.preset_all_cameras {
        None
    } else {
        Some(PresetCamera {
            name: app.current().name.clone(),
            ip: app.current().ip.clone(),
        })
    };
    app.presets
        .push(Preset::new(name.clone(), camera, ImageSettings::capture(app)));
    app.preset_name = rune::TextEdit::new("");
    app.save_presets();
    let count = app.presets.len();
    app.preset_status = format!(
        "Saved \"{}\" — {} preset{}",
        name,
        count,
        if count == 1 { "" } else { "s" }
    );
    app.set_status(app.preset_status.clone());
}

pub fn apply_preset(app: &mut App, index: usize) {
    let Some(preset) = app.presets.get(index).cloned() else {
        app.preset_status = "That preset is gone — refresh the list".to_string();
        return;
    };
    preset.settings.apply(app);
    sync_picture_sliders(app);
    apply_all_settings(app);
    let msg = format!("Applied preset \"{}\" to {}", preset.name, app.current().name);
    app.preset_status = msg.clone();
    app.set_status(msg);
}

pub fn rename_preset(app: &mut App, index: usize) {
    let name = app.preset_name.text.trim().to_string();
    if name.is_empty() {
        app.preset_status = "Type the new name in the preset name box first".to_string();
        return;
    }
    match app.presets.get_mut(index) {
        Some(preset) => preset.name = name.clone(),
        None => {
            app.preset_status = "That preset is gone — refresh the list".to_string();
            return;
        }
    }
    app.preset_name = rune::TextEdit::new("");
    app.save_presets();
    app.preset_status = format!("Renamed preset to \"{}\"", name);
    app.set_status(app.preset_status.clone());
}

pub fn delete_preset(app: &mut App, index: usize) {
    if index >= app.presets.len() {
        return;
    }
    let removed = app.presets.remove(index);
    app.save_presets();
    app.preset_status = format!("Deleted preset \"{}\"", removed.name);
    app.set_status(app.preset_status.clone());
}

/// Move a preset up (`delta < 0`) or down in the saved order.
pub fn move_preset(app: &mut App, index: usize, delta: i32) {
    // Move within the rows the card actually shows, so hidden presets from
    // other cameras are never leapt over.
    let visible = app.presets_for_selected();
    let Some(position) = visible.iter().position(|i| *i == index) else {
        return;
    };
    let target_position = position as i32 + delta;
    if target_position < 0 || target_position as usize >= visible.len() {
        return;
    }
    let target = visible[target_position as usize];
    app.presets.swap(index, target);
    app.save_presets();
    let name = app.presets[target].name.clone();
    app.preset_status = format!("Moved \"{}\" to position {}", name, target_position + 1);
    app.set_status(app.preset_status.clone());
}

/// Start (or stop) a LAN scan for cameras.
/// Native: raw sockets. With relay set: via relay (also works on web/phones).
/// Needs `tx` to schedule the poll loop that drains results.
pub fn start_scan(app: &mut App, tx: &mut rune::Tx) {
    // Stop a running scan.
    if let Some(scan) = app.scan.as_ref() {
        if scan.running {
            scan.handle.abort.store(true, Ordering::SeqCst);
            if let Some(scan) = app.scan.as_mut() {
                scan.message = "Stopping scan…".to_string();
            }
            tx.wake_after(std::time::Duration::from_millis(100));
            return;
        }
    }
    let raw = app.scan_prefix.text.trim().replace('/', " ");
    let mut prefix = raw.split_whitespace().next().unwrap_or("").to_string();
    // Accept "192.168.1.0" too, but never mangle a bare "x.y.0" subnet.
    {
        let parts: Vec<&str> = prefix.split('.').collect();
        if parts.len() == 4 && parts[3] == "0" {
            prefix = parts[..3].join(".");
        }
    }
    if crate::discover::prefix_of(&format!("{}.1", prefix)).is_none() {
        app.set_status("Scan: enter subnet as 3 numbers, e.g. 192.168.1".into());
        return;
    }
    let relay = if app.use_relay && !app.relay_url.text.trim().is_empty() {
        Some(app.relay_url.text.trim().to_string())
    } else {
        None
    };
    #[cfg(target_arch = "wasm32")]
    if relay.is_none() {
        app.set_status(
            "Scan: browsers can't probe the network — set a relay URL (see below) and scan via relay."
                .into(),
        );
        return;
    }
    let queue: Arc<Mutex<Vec<ScanEvent>>> = Arc::new(Mutex::new(vec![]));
    let handle = Arc::new(ScanHandle {
        done: AtomicBool::new(false),
        abort: AtomicBool::new(false),
        checked: AtomicUsize::new(0),
        total: AtomicUsize::new(254),
    });
    // Rendered before any worker reports.
    handle.total.store(254, Ordering::SeqCst);
    app.scan = Some(ScanState {
        running: true,
        via_relay: relay.is_some(),
        prefix: prefix.clone(),
        done: 0,
        total: 254,
        results: vec![],
        message: if relay.is_some() {
            format!("Scanning {}.1-254 via relay…", prefix)
        } else {
            format!("Scanning {}.1-254…", prefix)
        },
        queue: queue.clone(),
        handle: handle.clone(),
    });
    app.push_log(format!("Scan started on {}.0/24", prefix));
    if let Some(relay) = relay {
        #[cfg(not(target_arch = "wasm32"))]
        std::thread::spawn(move || {
            match discover::relay_get_scan(&relay, &prefix) {
                Ok(found) => {
                    if let Ok(mut q) = queue.lock() {
                        for f in found {
                            q.push(ScanEvent::Found(f));
                        }
                    }
                }
                Err(e) => eprintln!("[relay scan] {}", e),
            }
            handle.checked.store(handle.total.load(Ordering::SeqCst), Ordering::SeqCst);
            handle.done.store(true, Ordering::SeqCst);
        });
        #[cfg(target_arch = "wasm32")]
        wasm_bindgen_futures::spawn_local(async move {
            match discover::relay_get_scan_async(&relay, &prefix).await {
                Ok(found) => {
                    if let Ok(mut q) = queue.lock() {
                        for f in found {
                            q.push(ScanEvent::Found(f));
                        }
                    }
                }
                Err(e) => eprintln!("[relay scan] {}", e),
            }
            handle.checked.store(handle.total.load(Ordering::SeqCst), Ordering::SeqCst);
            handle.done.store(true, Ordering::SeqCst);
        });
    } else {
        #[cfg(not(target_arch = "wasm32"))]
        std::thread::spawn(move || {
            discover::scan_subnet(&prefix, queue, handle);
        });
    }
    tx.wake_after(std::time::Duration::from_millis(100));
}

/// Map photo-style -100..+100 controls to the camera's documented ranges.
/// Saturation 4 is 100%; 7 would incorrectly apply 130% at the neutral position.
pub fn picture_edit_targets(bright: i32, contrast: i32, sat: i32, sharp: i32) -> (u8, u8, u8, u8) {
    let b = ((7.0 + bright as f32 * 0.07).round() as i32).clamp(0, 14) as u8;
    let c = ((7.0 + contrast as f32 * 0.07).round() as i32).clamp(0, 14) as u8;
    let s = ((4.0 + sat as f32 * 0.10).round() as i32).clamp(0, 14) as u8;
    let ap = ((8.0 + sharp as f32 * 0.07).round() as i32).clamp(0, 15) as u8;
    (b, c, s, ap)
}

/// Apply picture-edit sliders to the real camera image pipeline.
pub fn apply_picture_edit(app: &mut App) {    let (b, c, s, ap) = picture_edit_targets(app.pic_bright, app.pic_contrast, app.pic_sat, app.pic_sharp);
    app.brightness = b;
    app.contrast = c;
    app.saturation = s;
    app.aperture = ap;
    let a = app.current().address;
    send(app, &format!("Picture Brightness {}", b), visca::brightness_direct(a, b));
    send(app, &format!("Picture Contrast {}", c), visca::contrast_direct(a, c));
    send(app, &format!("Picture Saturation {}", s), visca::saturation(a, s));
    send(app, &format!("Picture Sharpness {}", ap), visca::aperture(a, ap));
}

/// Adopt a reference picture: measure its look and remember it as the target.
pub fn set_look_reference(app: &mut App, label: String, bytes: Vec<u8>) {
    match crate::look::analyze_bytes(&bytes) {
        Ok(stats) => {
            if let Some(cache) = app.preview_cache.as_ref() {
                app.look_image = Some(cache.load(bytes.clone()));
            }
            app.look_bytes = Some(bytes.into());
            app.look_target = Some(stats);
            app.look_label = label;
            app.look_auto = false;
            app.look_steps_left = 0;
            app.look_next_at = 0.0;
            // The current live frame predates this reference; ask for a fresh one.
            app.look_step_seq = app.look_seq;
            app.look_status = format!("Reference — {}", crate::look::describe(&stats));
            app.set_status(format!("Copy style: picture loaded — {}", app.look_label.clone()));
        }
        Err(e) => app.set_status(format!("Copy style: {e}")),
    }
}

/// Keep the Picture Edit sliders in step with values the matcher wrote.
fn sync_picture_sliders(app: &mut App) {
    app.pic_bright = (((app.brightness as f32 - 7.0) / 0.07).round() as i32).clamp(-100, 100);
    app.pic_contrast = (((app.contrast as f32 - 7.0) / 0.07).round() as i32).clamp(-100, 100);
    app.pic_sat = (((app.saturation as f32 - 4.0) / 0.10).round() as i32).clamp(-100, 100);
    app.pic_sharp = (((app.aperture as f32 - 8.0) / 0.07).round() as i32).clamp(-100, 100);
}

/// One closed-loop step toward the reference look. True when settings moved.
pub fn match_look(app: &mut App) -> bool {
    let Some(target) = app.look_target else {
        app.set_status("Copy style: load a picture first".into());
        return false;
    };
    let next = match app.look_live {
        Some(live) => crate::look::nudge(&target, &live, look_settings(app)).0,
        None => crate::look::estimate(&target),
    };
    let gains = if app.look_color {
        Some(match app.look_live {
            Some(live) => {
                let (r, b, _) = crate::look::nudge_color(target.warmth, live.warmth, app.r_gain, app.b_gain);
                (r, b)
            }
            None => crate::look::estimate_gains(&target),
        })
    } else {
        None
    };
    let parts = apply_look_settings(app, next, gains);
    app.look_status = if parts.is_empty() {
        "Live picture already matches the reference".to_string()
    } else {
        format!("Adjusted {}", parts.join(", "))
    };
    !parts.is_empty()
}

/// How long a “Copy style” run takes: one step per live frame, paced so the
/// camera's own exposure has time to settle before the next measurement.
const LOOK_MATCH_STEPS: u8 = 8;
const LOOK_STEP_SECS: f64 = 0.8;
/// How long a pass waits for a new frame before giving up and saying so.
const LOOK_STALL_SECS: f64 = 10.0;

/// Camera picture values the matcher drives, so it can tell what changed.
fn look_settings(app: &App) -> crate::look::Settings {
    crate::look::Settings {
        brightness: app.brightness,
        contrast: app.contrast,
        saturation: app.saturation,
        aperture: app.aperture,
    }
}

/// Write `next` to the selected camera, sending only what differs, plus colour
/// when `gains` is given (that switches WB to Manual). Returns what moved.
fn apply_look_settings(app: &mut App, next: crate::look::Settings, gains: Option<(u8, u8)>) -> Vec<String> {
    let a = app.current().address;
    let cur = look_settings(app);
    let mut parts: Vec<String> = Vec::new();
    if next.brightness != cur.brightness {
        app.brightness = next.brightness;
        send(app, "Copy style brightness", visca::brightness_direct(a, next.brightness));
        parts.push(format!("brightness {}->{}", cur.brightness, next.brightness));
    }
    if next.contrast != cur.contrast {
        app.contrast = next.contrast;
        send(app, "Copy style contrast", visca::contrast_direct(a, next.contrast));
        parts.push(format!("contrast {}->{}", cur.contrast, next.contrast));
    }
    if next.saturation != cur.saturation {
        app.saturation = next.saturation;
        send(app, "Copy style saturation", visca::saturation(a, next.saturation));
        parts.push(format!("saturation {}->{}", cur.saturation, next.saturation));
    }
    if next.aperture != cur.aperture {
        app.aperture = next.aperture;
        send(app, "Copy style sharpness", visca::aperture(a, next.aperture));
        parts.push(format!("sharpness {}->{}", cur.aperture, next.aperture));
    }
    if let Some((r, b)) = gains {
        let (old_r, old_b) = (app.r_gain, app.b_gain);
        if app.wb_mode != 5 {
            app.wb_mode = 5;
            send(app, "Copy style WB Manual", visca::wb_mode(a, 5));
            parts.push("WB manual".to_string());
        }
        if r != old_r {
            app.r_gain = r;
            send(app, "Copy style R gain", visca::rgain(a, r));
            parts.push(format!("R gain {}->{}", old_r, r));
        }
        if b != old_b {
            app.b_gain = b;
            send(app, "Copy style B gain", visca::bgain(a, b));
            parts.push(format!("B gain {}->{}", old_b, b));
        }
    }
    sync_picture_sliders(app);
    parts
}

/// “Copy style”: apply the reference picture's look to the live picture.
///
/// With a live frame it runs a short closed loop (estimate, then refine every
/// ~0.8 s) so the camera's own exposure can settle between steps. Without one
/// it falls back to the reference's own values, so the button always does
/// something instead of saying “waiting for a live frame”.
pub fn start_look_match(app: &mut App) {
    let Some(target) = app.look_target else {
        app.set_status("Copy style: load a picture first".into());
        return;
    };
    app.look_auto = false;
    // Step one is the estimate, so the picture changes right away; the closed
    // loop below then corrects for how this camera's firmware actually renders.
    let gains = app.look_color.then(|| crate::look::estimate_gains(&target));
    let parts = apply_look_settings(app, crate::look::estimate(&target), gains);
    let what = if parts.is_empty() {
        "already matched".to_string()
    } else {
        parts.join(", ")
    };
    // Without a running preview there is nothing to measure, so the estimate is
    // the whole job — same as the Android card.
    let live = app.preview_on && app.look_live.is_some();
    if !live {
        app.look_steps_left = 0;
        app.look_status = format!("Applied the reference's own values ({})", what);
        let next = if cfg!(target_arch = "wasm32") {
            "the browser applies it once — it has no live frame to measure"
        } else if app.preview_on {
            "waiting for the first preview frame — press Copy style again to refine"
        } else {
            "start the preview, then press Copy style again to refine"
        };
        app.set_status(format!(
            "Copy style: applied {} — {}{}",
            app.look_label,
            next,
            if app.look_color {
                " (WB is now Manual)"
            } else {
                ""
            }
        ));
        return;
    }
    app.look_steps_left = LOOK_MATCH_STEPS;
    // The estimate just changed the camera, so the frame we already have is
    // stale: the first refine step must wait for a newer one.
    app.look_step_seq = app.look_seq;
    app.look_next_at = 0.0;
    app.look_status = format!("Matching 0/{} … ({what})", LOOK_MATCH_STEPS);
    app.set_status(format!(
        "Copy style: {} — {} refine steps over about {:.0}s",
        app.look_label,
        LOOK_MATCH_STEPS,
        LOOK_MATCH_STEPS as f64 * LOOK_STEP_SECS
    ));
}

pub fn toggle_look_auto(app: &mut App) {
    if app.look_auto {
        app.look_auto = false;
        app.set_status("Auto match OFF — camera settings stay where they are".into());
        return;
    }
    if app.look_target.is_none() {
        app.set_status("Auto match: load a reference picture first".into());
        return;
    }
    app.look_auto = true;
    app.look_steps_left = 0;
    app.look_next_at = 0.0;
    app.set_status("Auto match ON — the app keeps tuning brightness, contrast, saturation and sharpness".into());
}

/// Load a picture from disk (the looks folder buttons or the path field).
#[cfg(not(target_arch = "wasm32"))]
pub fn load_look_file(app: &mut App, path: &str) {
    let label = std::path::Path::new(path)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string());
    match std::fs::read(path) {
        Ok(bytes) => set_look_reference(app, label, bytes),
        Err(e) => app.set_status(format!("Copy style: {path}: {e}")),
    }
}

/// Browser build: pictures are fetched from the relay that serves the page, so
/// a phone can copy a style from the PC's `looks/` folder.
#[cfg(target_arch = "wasm32")]
pub fn load_look_file(app: &mut App, path: &str) {
    let slot = app.look_slot.clone();
    let wake = app.look_waker.clone();
    let label = path.rsplit('/').next().unwrap_or(path).to_string();
    let base = looks_base(app);
    let url = if path.starts_with("http://") || path.starts_with("https://") {
        path.to_string()
    } else if path.starts_with('/') {
        format!("{base}{path}")
    } else {
        format!(
            "{base}/looks/{}",
            encode_segment(path.trim_start_matches("looks/"))
        )
    };
    app.set_status(format!("Copy style: loading {label}…"));
    wasm_bindgen_futures::spawn_local(async move {
        let ev = match crate::discover::relay_get_bytes_async(&url).await {
            Ok(bytes) => crate::look::LookFetch::Loaded { label, bytes },
            Err(e) => crate::look::LookFetch::Failed(format!("{url}: {e}")),
        };
        push_look_event(&slot, &wake, ev);
    });
}

#[cfg(target_arch = "wasm32")]
fn push_look_event(
    slot: &Arc<Mutex<Vec<crate::look::LookFetch>>>,
    wake: &Option<rune::Waker>,
    ev: crate::look::LookFetch,
) {
    if let Ok(mut q) = slot.lock() {
        q.push(ev);
    }
    if let Some(w) = wake {
        w();
    }
}

/// Percent-encode one URL path segment: a picture called `Sunday #1.jpg` must
/// survive the trip to the relay intact.
#[cfg(target_arch = "wasm32")]
fn encode_segment(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for b in name.bytes() {
        let keep = b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~');
        if keep {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The relay that serves this page, or "" for same-origin (the normal case).
#[cfg(target_arch = "wasm32")]
fn looks_base(app: &App) -> String {
    crate::discover::relay_base(&app.relay_url.text)
}

/// Desktop: rescan every `looks/` folder the app can see.
#[cfg(not(target_arch = "wasm32"))]
pub fn refresh_look_files(app: &mut App) {
    app.look_files = crate::look::all_pictures();
    let listed: Vec<String> = crate::look::look_dirs()
        .iter()
        .map(|d| d.display().to_string())
        .collect();
    app.set_status(format!(
        "Copy style: {} picture(s) in {}{}",
        app.look_files.len(),
        listed.join(" + "),
        if app.look_files.is_empty() {
            " — drop image files there and press Refresh"
        } else {
            ""
        }
    ));
}

/// Browser: ask the relay which pictures it has in its `looks/` folder.
#[cfg(target_arch = "wasm32")]
pub fn refresh_look_files(app: &mut App) {
    let slot = app.look_slot.clone();
    let wake = app.look_waker.clone();
    let url = format!("{}/api/looks", looks_base(app));
    app.set_status("Copy style: looking for pictures on the relay…".into());
    wasm_bindgen_futures::spawn_local(async move {
        let ev = match crate::discover::relay_get_text_async(&url).await {
            Ok(body) => match serde_json::from_str::<Vec<String>>(&body) {
                Ok(names) => crate::look::LookFetch::Listed(names),
                Err(e) => crate::look::LookFetch::Failed(format!("looks list: {e}")),
            },
            Err(e) => crate::look::LookFetch::Failed(format!("{url}: {e}")),
        };
        push_look_event(&slot, &wake, ev);
    });
}

pub fn clear_look(app: &mut App) {
    app.look_target = None;
    app.look_live = None;
    app.look_label.clear();
    app.look_image = None;
    app.look_bytes = None;
    app.look_auto = false;
    app.look_steps_left = 0;
    app.look_next_at = 0.0;
    app.look_step_seq = app.look_seq;
    app.look_status = "Load a picture and the app copies its look onto the live picture".to_string();
    app.set_status("Copy style: reference cleared (camera unchanged)".into());
}

/// Browser only: pick up picture list/fetch results started by the buttons.
#[cfg(target_arch = "wasm32")]
fn drain_look_fetches(app: &mut App) -> bool {
    let events = app
        .look_slot
        .lock()
        .map(|mut q| std::mem::take(&mut *q))
        .unwrap_or_default();
    if events.is_empty() {
        return false;
    }
    for ev in events {
        match ev {
            crate::look::LookFetch::Listed(names) => {
                let n = names.len();
                app.look_files = names;
                let hint = if n == 0 {
                    " — copy images into looks/ next to the relay, then Refresh"
                } else {
                    " — tap one to copy its style"
                };
                app.set_status(format!("Copy style: {n} picture(s) in the relay's looks folder{hint}"));
            }
            crate::look::LookFetch::Loaded { label, bytes } => set_look_reference(app, label, bytes),
            crate::look::LookFetch::Failed(e) => app.set_status(format!("Copy style: {e}")),
        }
    }
    true
}

/// Called from the app poll: runs a “Copy style” pass, or keeps Auto match going.
pub fn poll_look(app: &mut App, clock: f64) -> bool {
    #[cfg(target_arch = "wasm32")]
    let mut changed = drain_look_fetches(app);
    #[cfg(not(target_arch = "wasm32"))]
    let mut changed = false;

    if app.look_target.is_none() || clock < app.look_next_at {
        return changed;
    }
    if app.look_auto {
        if !look_is_live(app) {
            app.look_next_at = clock + 1.0;
            let msg = "Auto match: waiting for a live frame".to_string();
            if app.look_status != msg {
                app.look_status = msg;
                changed = true;
            }
            return changed;
        }
        // No new frame since the last nudge: the stream stalled, so repeating
        // the same measurement would just walk the picture into a rail.
        if app.look_seq <= app.look_step_seq {
            app.look_next_at = clock + 1.0;
            let msg = "Auto match: waiting for a new frame".to_string();
            if app.look_status != msg {
                app.look_status = msg;
                changed = true;
            }
            return changed;
        }
        app.look_next_at = clock + 2.5;
        match_look(app);
        app.look_step_seq = app.look_seq;
        return true;
    }
    if app.look_steps_left == 0 {
        return changed;
    }
    // The estimate was just sent; give the camera a beat to render it before
    // the first measurement, exactly like the gap between the later steps.
    if app.look_steps_left == LOOK_MATCH_STEPS && app.look_next_at <= 0.0 {
        app.look_next_at = clock + LOOK_STEP_SECS;
        return changed;
    }
    if !look_is_live(app) {
        let msg = "Copy style: waiting for the preview to resume".to_string();
        if app.look_status != msg {
            app.look_status = msg;
            changed = true;
        }
        return changed;
    }
    // A step compares against a frame newer than the last settings write, so a
    // frozen or slow stream can never burn the budget on stale measurements.
    if app.look_seq <= app.look_step_seq {
        if clock > app.look_next_at + LOOK_STALL_SECS {
            app.look_steps_left = 0;
            app.look_status = "Copy style stopped — the preview stopped sending frames".to_string();
            app.set_status("Copy style: the preview stopped sending frames, so the pass ended".into());
            changed = true;
        }
        return changed;
    }
    match_look(app);
    app.look_step_seq = app.look_seq;
    app.look_steps_left -= 1;
    if app.look_steps_left == 0 {
        let line = format!("Copy style finished — {}", app.look_status);
        app.set_status(line);
    } else {
        app.look_status = format!(
            "Matching {}/{} … {}",
            LOOK_MATCH_STEPS - app.look_steps_left,
            LOOK_MATCH_STEPS,
            app.look_status
        );
        app.look_next_at = clock + LOOK_STEP_SECS;
    }
    true
}

/// Is there a preview that can actually deliver a fresh frame to measure?
fn look_is_live(app: &App) -> bool {
    app.preview_on && app.look_live.is_some()
}

// ---------------------------------------------------------------- cross-camera follow

fn follow_pair(app: &App) -> Option<(usize, usize)> {
    if app.cameras.len() < 2 {
        return None;
    }
    let l = app.follow_leader.min(app.cameras.len() - 1);
    let f = app.follow_follower.min(app.cameras.len() - 1);
    (l != f && app.cameras[l].ip != app.cameras[f].ip).then_some((l, f))
}

pub fn follow_stop(app: &mut App) {
    app.follow_gen.fetch_add(1, Ordering::SeqCst);
    if let Ok(mut slot) = app.follow_slot.lock() {
        slot.clear();
    }
    if app.follow_on {
        app.follow_status = "Stopped — leader aim is no longer sent to the follower.".to_string();
        if app.selected == app.follow_follower {
            app.track_on = false;
            app.track_status = "Off — camera aims manually".to_string();
        }
    }
    app.follow_on = false;
}

pub fn follow_toggle(app: &mut App) {
    if app.follow_on {
        follow_stop(app);
    } else {
        follow_start(app);
    }
}

fn follow_start(app: &mut App) {
    let Some((l, f)) = follow_pair(app) else {
        app.follow_status = "Pick two different cameras (different IPs) first.".to_string();
        return;
    };
    if !app.follow_ready {
        app.follow_status =
            "Calibrate both cameras on one shared landmark first (Start uses the saved offset).".to_string();
        return;
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (l, f);
        app.follow_status = "Cross-camera follow needs the desktop app (camera sockets).".to_string();
        return;
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        if app.selected == f && app.track_on {
            app.track_on = false;
            app.track_status = "Off — driven by cross-camera follow".to_string();
        }
        let leader = app.cameras[l].clone();
        let follower = app.cameras[f].clone();
        let spec = FollowSpec {
            leader: leader.clone(),
            follower: follower.clone(),
            pan_offset: app.follow_pan_offset,
            tilt_offset: app.follow_tilt_offset,
            pan_speed: app.pan_speed,
            tilt_speed: app.tilt_speed,
        };
        app.follow_gen.fetch_add(1, Ordering::SeqCst);
        let gen = app.follow_gen.load(Ordering::SeqCst);
        follow::start(
            spec,
            gen,
            app.follow_gen.clone(),
            app.follow_slot.clone(),
            app.follow_waker.clone(),
        );
        app.follow_on = true;
        app.follow_status = follow::following_note(&leader.name, &follower.name);
        if let Err(error) = follow::save_pair(
            &app.cameras,
            l,
            f,
            app.follow_pan_offset,
            app.follow_tilt_offset,
        ) {
            app.push_log(format!("Follow offset not saved: {}", error));
        }
    }
}

/// Point both cameras at one landmark first, then calibrate.
pub fn follow_calibrate(app: &mut App) {
    follow_stop(app);
    let Some((l, f)) = follow_pair(app) else {
        app.follow_status = "Pick two different cameras (different IPs) first.".to_string();
        return;
    };
    app.follow_ready = false;
    app.follow_status = "Calibrating — keep both cameras on the shared landmark…".to_string();
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (l, f);
        app.follow_status = "Cross-camera follow needs the desktop app (camera sockets).".to_string();
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        if app.selected == f && app.track_on {
            app.track_on = false;
            app.track_status = "Off — driven by cross-camera follow".to_string();
        }
        let leader = app.cameras[l].clone();
        let follower = app.cameras[f].clone();
        let slot = app.follow_slot.clone();
        let wake = app.follow_waker.clone();
        let gen = app.follow_gen.load(Ordering::SeqCst);
        // Two camera round-trips can take seconds on an unreachable TCP camera;
        // keep the UI thread free and report through the follow slot.
        std::thread::spawn(move || {
            let event = match follow::calibrate(&leader, &follower) {
                Ok((pan, tilt)) => FollowEvent::Calibrated { gen, pan, tilt },
                Err(msg) => FollowEvent::CalibrationError { gen, msg },
            };
            if let Ok(mut s) = slot.lock() {
                s.push(event);
            }
            if let Some(w) = wake {
                w();
            }
        });
    }
}

pub fn follow_adjust(app: &mut App, pan_delta: i32, tilt_delta: i32) {
    if !app.follow_ready {
        app.follow_status =
            "Calibrate both cameras on one shared landmark before nudging the offset.".to_string();
        return;
    }
    let was_running = app.follow_on;
    app.follow_pan_offset = (app.follow_pan_offset + pan_delta).clamp(follow::OFFSET_MIN, follow::OFFSET_MAX);
    app.follow_tilt_offset = (app.follow_tilt_offset + tilt_delta).clamp(follow::OFFSET_MIN, follow::OFFSET_MAX);
    if was_running {
        // Restart the loop so the new offset takes effect now.
        follow_stop(app);
        follow_start(app);
    } else {
        app.follow_status = format!(
            "Offset pan {:+}, tilt {:+} steps — fine-tune while following.",
            app.follow_pan_offset, app.follow_tilt_offset
        );
        if let Some((l, f)) = follow_pair(app) {
            if let Err(error) = follow::save_pair(
                &app.cameras,
                l,
                f,
                app.follow_pan_offset,
                app.follow_tilt_offset,
            ) {
                app.push_log(format!("Follow offset not saved: {}", error));
            }
        }
    }
}

#[cfg(target_arch = "wasm32")]
pub fn poll_action_replies(app: &mut App) -> bool {
    let reply = app
        .action_slot
        .lock()
        .map(|mut slot| slot.take())
        .unwrap_or(None);
    let Some(reply) = reply else {
        return false;
    };
    match reply.result {
        Ok(msg) => app.set_status(format!("{}: {}", reply.what, msg)),
        Err(error) => app.set_status(format!("{} FAILED: {}", reply.what, error)),
    }
    true
}

#[cfg(test)]
mod tests {
    use super::picture_edit_targets;

    #[test]
    fn neutral_picture_edit_is_actually_neutral() {
        assert_eq!(picture_edit_targets(0, 0, 0, 0), (7, 7, 4, 8));
    }

    #[test]
    fn picture_edit_clamps_to_camera_ranges() {
        assert_eq!(picture_edit_targets(-100, -100, -100, -100), (0, 0, 0, 1));
        assert_eq!(picture_edit_targets(100, 100, 100, 100), (14, 14, 14, 15));
    }

    #[test]
    fn reference_picture_is_measured_and_disarms_auto_match() {
        let mut app = crate::model::App::new();
        let img = image::RgbImage::from_fn(24, 24, |_, _| image::Rgb([12, 200, 40]));
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgb8(img)
            .write_to(&mut bytes, image::ImageFormat::Png)
            .expect("encode png");
        super::set_look_reference(&mut app, "green.png".into(), bytes.into_inner());
        let stats = app.look_target.expect("reference measured");
        assert!(stats.saturation > 0.5, "{}", stats.saturation);
        assert!(stats.warmth < 0.0);
        assert!(!app.look_auto, "a new reference does not start auto match");
        assert_eq!(app.look_label, "green.png");
    }

    fn app_with_reference() -> crate::model::App {
        let mut app = crate::model::App::new();
        // Dark, flat picture: the copy must move brightness and contrast down.
        let img = image::RgbImage::from_fn(24, 24, |_, _| image::Rgb([20, 20, 20]));
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgb8(img)
            .write_to(&mut bytes, image::ImageFormat::Png)
            .expect("encode png");
        super::set_look_reference(&mut app, "dark.png".into(), bytes.into_inner());
        app
    }

    #[test]
    fn copy_style_without_a_live_frame_still_applies_the_reference() {
        let mut app = app_with_reference();
        app.look_live = None;
        let before = (app.brightness, app.contrast);
        super::start_look_match(&mut app);
        assert_eq!(app.look_steps_left, 0, "nothing left to refine without frames");
        assert!(
            (app.brightness, app.contrast) != before,
            "the picture should have changed: {:?}",
            (app.brightness, app.contrast)
        );
        assert!(app.brightness < 7, "dark reference should lower brightness");
        assert!(app.look_status.contains("Applied"), "{}", app.look_status);
    }

    #[test]
    fn copy_style_with_a_live_frame_refines_in_paced_steps() {
        let mut app = app_with_reference();
        app.look_live = app.look_target;
        app.look_seq = 1;
        super::start_look_match(&mut app);
        assert_eq!(app.look_steps_left, super::LOOK_MATCH_STEPS);
        // The frame we already had is older than the estimate, so nothing runs
        // until a newer frame arrives…
        app.look_seq = 2;
        assert!(!super::poll_look(&mut app, 10.0), "the first tick only arms the settle delay");
        assert_eq!(app.look_steps_left, super::LOOK_MATCH_STEPS);
        // …and then one step per settle interval.
        assert!(super::poll_look(&mut app, 10.0 + super::LOOK_STEP_SECS));
        let after_first = app.look_steps_left;
        assert_eq!(after_first, super::LOOK_MATCH_STEPS - 1);
        app.look_seq = 3;
        assert!(
            !super::poll_look(&mut app, 10.1 + super::LOOK_STEP_SECS),
            "the second step waits for its interval"
        );
        // A step only spends when there is a fresh frame to measure.
        app.look_live = None;
        app.look_seq = 9;
        super::poll_look(&mut app, 100.0);
        assert_eq!(app.look_steps_left, after_first);
    }

    #[test]
    fn copy_style_ignores_a_frozen_preview() {
        let mut app = app_with_reference();
        app.look_live = app.look_target;
        app.look_seq = 5;
        super::start_look_match(&mut app);
        let after_estimate = (app.brightness, app.contrast, app.saturation, app.aperture);
        // Same frame forever: the budget must not be spent on one measurement.
        let mut clock = 10.0;
        for _ in 0..6 {
            super::poll_look(&mut app, clock);
            clock += 1.0;
        }
        assert_eq!(app.look_steps_left, super::LOOK_MATCH_STEPS);
        assert_eq!(
            (app.brightness, app.contrast, app.saturation, app.aperture),
            after_estimate,
            "a frozen stream changes nothing"
        );
        // …and after ~10 s without a frame the pass gives up and says so.
        for _ in 0..15 {
            super::poll_look(&mut app, clock);
            clock += 1.0;
        }
        assert_eq!(app.look_steps_left, 0);
        assert!(
            app.look_status.contains("stopped sending frames"),
            "{}",
            app.look_status
        );
    }

    #[test]
    fn copy_style_stops_when_the_preview_is_paused() {
        let mut app = app_with_reference();
        app.look_live = app.look_target;
        app.look_seq = 1;
        super::start_look_match(&mut app);
        app.preview_on = false;
        app.look_seq = 2;
        super::poll_look(&mut app, 20.0); // arms the settle delay
        super::poll_look(&mut app, 21.0); // now reports the wait
        assert_eq!(app.look_steps_left, super::LOOK_MATCH_STEPS);
        assert!(app.look_status.contains("waiting for the preview"), "{}", app.look_status);
    }

    /// Drive the loop with a new frame and a settled interval until it finishes.
    fn run_copy_style(app: &mut crate::model::App) -> f64 {
        let mut clock = 10.0;
        let mut seq = app.look_seq + 1;
        for _ in 0..40 {
            if app.look_steps_left == 0 {
                break;
            }
            app.look_seq = seq;
            super::poll_look(app, clock);
            clock += super::LOOK_STEP_SECS + 0.01;
            seq += 1;
        }
        clock
    }

    #[test]
    fn copy_style_finishes_and_reports_one_status_line() {
        let mut app = app_with_reference();
        app.look_live = app.look_target;
        app.look_seq = 1;
        super::start_look_match(&mut app);
        run_copy_style(&mut app);
        assert_eq!(app.look_steps_left, 0);
        assert!(app.status.starts_with("Copy style finished"), "{}", app.status);
    }

    #[test]
    fn auto_match_does_not_repeat_an_unchanged_measurement() {
        let mut app = app_with_reference();
        app.look_live = Some(crate::look::Stats { luma: 0.02, ..app.look_target.unwrap() });
        app.look_seq = 7;
        app.look_color = false;
        super::toggle_look_auto(&mut app);
        // Pretend the last nudge already used frame 7, so the next poll has
        // nothing new to measure.
        app.look_step_seq = app.look_seq;
        let before = (app.brightness, app.contrast, app.saturation, app.aperture);
        // Frames stopped, so Auto match must not keep nudging the same reading.
        for i in 0..10 {
            super::poll_look(&mut app, 10.0 + i as f64 * 3.0);
        }
        assert_eq!(
            (app.brightness, app.contrast, app.saturation, app.aperture),
            before,
            "no change without a new frame"
        );
        assert!(app.look_status.contains("new frame"), "{}", app.look_status);
        // A fresh frame lets it nudge again.
        app.look_seq = 8;
        assert!(super::poll_look(&mut app, 100.0));
    }

    #[test]
    fn colour_copy_switches_wb_to_manual_and_trims_gains() {
        let mut app = app_with_reference();
        app.look_color = true;
        app.look_live = None;
        super::start_look_match(&mut app);
        assert_eq!(app.wb_mode, 5, "colour copy owns white balance");
        let target = app.look_target.expect("reference");
        let (r, b) = crate::look::estimate_gains(&target);
        assert_eq!((app.r_gain, app.b_gain), (r, b), "both gains are actually sent");
    }

    #[test]
    fn copy_style_walks_toward_a_brighter_reference_frame_by_frame() {
        let mut app = app_with_reference();
        // Live picture is much darker than the reference, one nudge at a time.
        app.look_live = Some(crate::look::Stats { luma: 0.02, ..app.look_target.unwrap() });
        app.look_seq = 1;
        app.brightness = 0;
        app.contrast = 0;
        let target = app.look_target.expect("reference");
        let expected = crate::look::estimate(&target);
        super::start_look_match(&mut app);
        assert_eq!(app.brightness, expected.brightness, "the estimate lands first");
        run_copy_style(&mut app);
        // The loop must have walked past the one-shot estimate toward the
        // brighter reference, and stayed inside the camera's range.
        assert!(
            app.brightness > expected.brightness,
            "walked {} -> {} (estimate {})",
            expected.brightness,
            app.brightness,
            expected.brightness
        );
        assert!(app.brightness <= 14 && app.contrast <= 14);
        assert_eq!(app.look_steps_left, 0);
    }
}
