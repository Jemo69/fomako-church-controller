# Dogfood

## 2026-11-30 — camera settings read-back + saved image presets

Build: debug binary at the branch head; captures via `boaz` on DISPLAY :99, same 1280x800 window.

| Surface | Score | Evidence |
|---|---|---|
| Image page — read from camera | 10/10 | `shots/image-read.png` (fake VISCA camera answers 21 inquiries; mode/shutter/iris/gain/bright/WDR visibly change, refused rows named); `shots/image-read-offline.png` (offline camera reports "did not answer" in ~1 s without freezing) |
| Image page — saved presets | 10/10 | `shots/image-presets-card.png` (filtered list, scope toggle, name box); `shots/image-preset-applied.png` (Apply changes flicker 50 Hz and names the preset in status). Live save/reorder/delete changed `fomako-presets.json` and kept a `.bak`. |
| Cameras page — Test reads settings | 9/10 | Stop + read now run on one background worker; covered by the shared read path, `cargo test` and the cross-target checks, but no fresh capture of the Test status (boaz swallowed the first tab click in the capture run). |
| Android — read row + presets | 9/10 | `nativeReadSettings` + `:app:compileDebugKotlin` pass and the aarch64 JNI target checks clean. No emulator capture, so the Android pixels and TalkBack order are unverified. |

Overall (minimum): **9/10 — run FAILS the strict 10/10 gate until the two gaps above are captured.**

### Bug class

State that silently keeps a stale or default value after a read/apply. Sibling sites fixed this session: Android read applied a stale camera's result (now IP-guarded), Android presets invented `expcomp_on=false`/`awb_sens=1` (now tracked), desktop reorder moved hidden rows (now moves within the visible list), and the preset apply raced 23 threads (now one ordered worker).

### Creative test

Pointed the app at a loopback fake VISCA camera that answers `8x 09 06 12 FF` and all 23 §5.3 inquiries, so the full launch read could be observed end to end, including a firmware that refuses two inquiries. The earlier offline run is the control.

### Gap list

- Firmware variations not testable without the real cameras: the exact reply length/padding for WDR, NR, saturation and R/B gain, and whether a particular build answers every §5.3 inquiry. Parsers accept both the one-byte and padded forms where the manual is ambiguous; refused rows are reported, never fatal.
- Android visual/TalkBack evidence: no emulator run in this session.
- Cameras Test visual capture: not captured; behaviour is the same background read as the Image page.
- Browser build cannot open camera sockets, so Read says it needs the desktop app; presets stay in memory and say so instead of surfacing a filesystem error.
