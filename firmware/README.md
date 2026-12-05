# AgentScreen Ultra firmware

Standalone firmware for GeekMagic SmallTV Ultra / ESP8266, ST7789 240×240.
The host renders all Chinese text and icons. The device streams RGB565 rectangles
directly into display RAM, briefly shows a compiled offline picture, then draws
a standalone digital clock using native display primitives.
It does not mount, format, or write a filesystem. Frames, heartbeats, and brightness
changes do not write flash. A new Wi-Fi network is persisted only after joining it.

Build artifacts are provisioned for the paired device, not public release images.
Deployment and hardware evidence are recorded in `../VALIDATION.md`.
No upload command is included in the build script.

## Build

Install PlatformIO 6.1.19 in a virtual environment and Pillow in the Python used to
run `build.py`. Set `AGENT_SCREEN_PIO` to the virtual environment's `pio` executable
if it is not on PATH, then run `python3 build.py`. The build pins the ESP8266
platform 4.2.1, Arduino core 3.1.2, and TFT_eSPI 2.5.43.
The default `ultra_lowlatency` environment retains the deployed TCP_NODELAY fix;
`--environment ultra` explicitly selects the original transport behavior.

The script reuses or creates `credentials.local.json` with a random 256-bit `key`.
The same key is embedded in `src/auth_key.h`; these files and `dist/` are ignored by
Git. Keep them private: distributing a binary also distributes its provisioned key.
The build uses `../previews/offline.png` when present, otherwise it keeps the
bundled generic `src/offline_frame.h`. A clean clone does not need private previews.
Use `--offline-image /path/to/240x240.png` to supply a different fallback.
`generate_standby_font.py` bakes the shared 5×7 dot-matrix time numerals and
18px MiSans date/weekday into RGB565 RLE glyphs in program flash. The time
glyphs come from `../visuals/dot-matrix.json` under the Dots Engine license;
MiSans retains its own font license. No font filesystem is installed on the device.

`dist/agent-screen-ultra.bin` is the raw OTA application image.
`dist/agent-screen-ultra.bin.gz` is its deterministic gzip wrapper; this is only
usable if the currently installed updater/bootloader supports compressed images.
`dist/manifest.json` records the exact sizes and SHA-256 hashes.

`python3 test_protocol.py` compiles the actual decoder from `src/main.cpp` against
a native display stub. It checks chunk boundaries, malformed/truncated frames,
rectangle bounds and full-refresh requirements, then round-trips six deterministic-image
full/patch encodings without private previews. These checks passed; they do not simulate Wi-Fi, the watchdog
scheduler, authentication, or the physical display.

## HTTP protocol

All mutation endpoints require `X-AgentScreen-Key: <64 lowercase hex characters>`.
The read-only `GET /api/status` does not require a key and does not renew the heartbeat.
HTTP is unencrypted; the key controls writers but does not protect against a LAN
traffic observer. The host reads its key from the local credentials file.

| Request | Behavior |
| --- | --- |
| `GET /api/status` | JSON state including `product`, `v`, `board`, `chip`, dimensions, `online`, `needs_frame`, `brightness`, `frame_id`, `last_frame_id`, heartbeat age, uptime, heap, flash size, sketch size/free space. |
| `POST /api/heartbeat` | Authenticated keepalive; returns state. Optional paired decimal headers `X-AgentScreen-Time` (UTC Unix seconds, 2024–2099) and `X-AgentScreen-UTC-Offset` (seconds, −50400…50400) synchronize the RAM clock. Invalid/incomplete time headers return 400 without renewing the heartbeat. Does not clear `needs_frame`. Send every 5 seconds while the host is available. |
| `POST /api/settings` | JSON `{"brightness":128}`, integer 0–255. Returns actual current brightness in state. Kept in RAM; the host restores its saved setting after reboot. |
| `POST /api/frame` | Multipart form containing field `frame`, filename `frame.rle`, binary ASR2 body. Returns `{"ok":true,"frame_id":N}` only for a complete valid frame. |
| `POST /api/transition` | Authenticated multipart `frame`: ASW1/ASW2/ASW3 full-page data up to 16,384 bytes, or capability-gated ASB1 old/target bundle up to 24,576 bytes. `X-AgentScreen-Transition` is `from-right`, `from-left`, capability-gated `static`, or `shrink-from-right` / `shrink-from-left` for ASB1. Receives and validates the entire page before a 360ms wipe, or an immediate exact repaint for `static`; ACK follows rendering. Invalid/aborted uploads leave the displayed page and `needs_frame` unchanged. |
| `POST /api/standby-weather` | Authenticated multipart field `frame` containing an ASR2 `(0,152,240,88)` panel, at most 12,288 bytes including its header. Decimal uint32 header `X-AgentScreen-Weather-Id` identifies the content. Returns `{"ok":true,"standby_weather_id":N}` after complete validation. Caches RAM only; does not change the foreground frame or heartbeat. |

An ASR2 file has a 12-byte header: ASCII `ASR2`, then four **big-endian uint16**
values `x, y, width, height`. The body repeats big-endian uint16 pairs
`run_length, RGB565_color`. Runs follow row-major order and must sum exactly to
`width * height`. Run lengths must be nonzero; rectangles must fit within 240×240.
The maximum full-frame run length is 57,600. RGB565 uses red bits 15–11, green
bits 10–5, blue bits 4–0.

Prepared transitions are advertised by `transition_supported`,
`transition_formats`, `transition_max_bytes`, and `transition_duration_ms` in
status and heartbeat responses. The 360ms `ease-out-cubic` wipe starts quickly
and slows into its final position. The current production host sends only one
plain ASW wipe: `from-right` moves left between tasks, and `from-left` moves
right when returning to standby. It does not send shrink bundles or static exit
frames, regardless of firmware capabilities.

The optional experimental protocol remains available for offline fixtures:
`device_shrink_supported: true`,
`device_shrink_max_bytes` (at most 24576), and `transition_exit: "device-shrink"` permit
an ASB1 bundle sent with `shrink-from-right` or `shrink-from-left`.

ASB1 begins with ASCII `ASB1`, then two big-endian uint16 lengths: old page and
target page. The exact old ASW payload follows, then the exact target ASW payload;
each is independently bounded to 16KB and fully validated. The receiver reads
the 8-byte header before allocating the exact bundle size, keeps a 6KB free-heap
reserve, and rejects allocation failure before changing any displayed pixel.
A shrink cannot start from an unconfirmed/offline/clock page. Invalid bundles
retain the previous frame and metadata.

The receive-time limit is returned as `device_shrink_max_bytes` in an explicit
503 `transition_memory` response, and retained in later status/heartbeat replies;
`last_bundle_limit_bytes` reports that sample. These fields describe the retained
experimental endpoint; the production host does not negotiate bundle capacity.
Rejected transitions and uncertain ACKs require complete-frame recovery.

Once both pages are cached, the device performs up to six centered nearest-pixel
scale frames over a nominal 220ms ease-in, finishing at 204×204 (85%), then plays
the existing wipe from the cached target. Missed frame deadlines are skipped;
the last scale and final target are always drawn. No additional HTTP payload is
read during playback. `last_exit_ms`, `last_exit_frames`, and `last_wipe_ms` report
actual device timing, not a guaranteed panel frame rate. Two column indexes and
direct run-to-span mapping avoid a full RGB565 framebuffer. SPI writes are
still sequential: this is not synchronized double buffering.

The offline ASB1 fixture encoder retains lossless-first old-page encoding, then
128/64/32/16-color fallbacks with an exact target. Production playback uses a
single lossless target only. An oversized target uses the ordinary frame path.
Uncertain ACKs force full-frame recovery and a 30-second transition cooldown.

`prepared_static_supported: true` retains `X-AgentScreen-Transition: static` for
an immediate validated ASW repaint. This capability and the legacy
`transition_exit: "host-scale"` hint do not enable exit frames in the current host.
All ASW formats begin with their four-byte ASCII
magic and big-endian uint16 width/height (240, 240). They contain 240 independent
columns in left-to-right order; every column starts with a big-endian uint16 byte
length and must decode to exactly 240 top-to-bottom pixels. In ASW1 a run is
`uint8 length, uint16be RGB565`. ASW2 adds `uint16be palette_count` (1–255) and
that many RGB565 colors before the columns; a run is `uint8 length, uint8 index`.
Index 255 is an escape followed by a literal RGB565 color. Other indices must be
in the palette. All runs are nonzero. No trailing bytes are accepted.

ASW3 has the same palette header as ASW2, followed by independently bit-packed
columns. Bits are most significant first. A four-bit run value 0–14 means 1–15
pixels; value 15 is followed by an eight-bit length 16–240. The color then uses
prefix `0` for palette index 0, `10` plus four bits for indices 1–16 (encoded as
index minus one), or `11` plus eight bits for indices 17–254. Index 255 after
`11` escapes to a literal 16-bit RGB565 color. Every palette index must exist.
After exactly 240 pixels, only fewer than eight zero padding bits are permitted.
This fixed prefix code reduces common colors without a decoding table or an
additional framebuffer, allowing the tested sky scene to fit the same 16 KB.

The host picks the smaller lossless target representation supported by the device.
The cache (16KB for one page, up to 24KB for a shrink bundle) exists only during
upload/playback and is released before ACK; the displayed page remains in panel
RAM while the new page arrives. Playback uses
a five-pixel restrained highlight at the reveal edge and restores exact target
pixels behind it. It is a software transition, not display scan synchronization.
`ScrollDisplay` remains as the stream adapter, initialized at origin zero.
Prepared playback never changes the scroll origin or writes hidden GRAM rows;
there is no vertical displacement and no second framebuffer. All frame, patch,
clock and weather writes still use the same coordinates. Runtime drawing uses the adapter's
`setAddrWindow`/`pushColor`/`fillScreen`, rather than inherited drawing primitives
that bypass this mapping. Boot setup text resets the origin before clearing.
Large complex scenes that exceed the bound use ordinary ASR2 updates. First
frames and reconnect recovery also use full ASR2. A failed transition forces the
next full frame and a 30-second transition cooldown; an uncertain ACK is never
retried as another wipe. Turning animation off disables wipes.

`python3 test_prepared_transition.py` exercises actual upload callbacks and
the C++ renderer with chunking, malformed packets, allocation failure, both
directions, final-pixel equality, local timing, 42 consecutive prepared pages
without scroll/hidden-row mutation, full/partial/clock/weather updates, and memory release. These checks
do not establish a physical panel frame rate.

On boot, after timeout, or after a rejected/interrupted frame, `needs_frame` is
true. Send a full `(0,0,240,240)` frame before sending patches. `last_frame_id`
is a device-assigned uint32 counter, incremented only when a valid frame completes.
It resets on reboot; compare `uptime_ms` as well. The host should serialize frames,
check acknowledgements, and retry a full frame after any uncertain delivery.

The device marks the host offline 20 seconds after its last accepted heartbeat or
frame. A recurrent 100ms deadline also aborts an interrupted multipart connection,
so a sleeping computer cannot leave the synchronous HTTP parser stalled forever.
The precompiled offline picture is then rendered without a host request. At 60
seconds after the last accepted heartbeat/frame (or boot without any host), it
switches to a native round-dot HH:MM clock with a MiSans date and weekday. The authenticated host syncs local wall time on
each heartbeat; the ESP advances it independently during host sleep or Wi-Fi loss,
including across `millis()` rollover. It redraws only when the minute changes.
The bottom panel holds host-rendered MiSans city, temperature, condition, daily
high/low and observation timestamp. The Rust worker evaluates it every 15 seconds,
reuses its render/encoding while the weather revision is unchanged, and uploads
only missing/changed content. Cache failures retry at most every 30 seconds and
do not stop foreground frames. Old firmware without the capability is skipped.
The timestamp remains visible during an outage; cached weather is not live weather.
Disabling weather uploads an empty panel. The one bounded RLE cache consumes
12 KB of RAM. A failed authorized replacement clears the cache until retry;
malformed geometry, runs, oversized payloads and unauthorized uploads are rejected.

No NTP service, filesystem, framebuffer, or flash writes are needed. Power loss
discards the time sample: until another sync the clock shows `--:--`, never an
invented time. A long outage retains the last supplied timezone offset, so a DST
change requires a new host sync.

Returning heartbeats preserve the fallback display and `needs_frame` until a
valid full-screen frame completes. The setup AP keeps its connection instructions.
Status also reports `clock_supported`, `clock_synced`, `standby_timeout_ms`, and
`display_mode` (`host`, `offline`, `clock`, or `setup`) for diagnostics. Weather
capability and cache state are exposed as `standby_weather_supported`,
`standby_weather_cached`, and `standby_weather_id` (null without a valid panel).
`python3 test_standby_clock.py` exercises the native clock and fallback lifecycle.
`python3 test_standby_weather.py` exercises the real weather upload callbacks and
cache bounds. Add `--panel path.png --preview /tmp/standby.png` to render the
actual native clock plus an actual host weather panel locally.

This is
a software deadline with up to one scheduler interval plus display transfer time,
not a real-time hardware interrupt. No frame buffer is retained: a malformed frame
can partly change the display before rejection, which is why a full refresh is required.

## Wi-Fi and maintenance

The first boot uses existing ESP SDK Wi-Fi credentials with `WiFi.begin()` and
`WiFi.persistent(false)`. No flash erase is performed. If it cannot join within
30 seconds, it starts `AgentScreen-<chipid>`, WPA2 password `agent-screen`, at
`192.168.4.1`. The setup page and `/wifi` form require HTTP Basic username
`agent-screen`, password equal to the private key. On an established connection,
a later Wi-Fi outage does not replace the offline picture with setup instructions.

`/update` is an Arduino HTTP updater protected by the same Basic credentials.
Only firmware OTA is intended; no filesystem image is needed or produced.

## Hardware and migration evidence

- [Ultra-tested primary implementation](https://github.com/bvweerd/geekmagic-tv-esp8266/blob/main/platformio.ini)
  specifies ST7789, MOSI GPIO13, clock GPIO14, DC GPIO0, reset GPIO2,
  backlight GPIO5, no CS, and SPI 40MHz. This firmware follows that mapping.
- That project's [display initialization](https://github.com/bvweerd/geekmagic-tv-esp8266/blob/main/src/display.cpp)
  explicitly uses rotation 0, inversion enabled and active-low GPIO5 backlight;
  this firmware follows all three settings.
- [Independent ESP8266 board implementation](https://github.com/giovi321/smalltv-mod/blob/main/src/board_esp8266.h)
  confirms the Ultra ESP-12F / ST7789 wiring and active-low backlight. Its CS15
  convention differs; the Ultra-tested source above explicitly uses no CS.
- The device's previously captured 790-byte updater page exactly matches the
  [manufacturer's Ultra V9.0.24 firmware](https://github.com/GeekMagicClock/smalltv-ultra/blob/main/Ultra-V9.0.24/FW-Smalltv-Ultra-V9.0.24.bin).
  That establishes a strong model-family fingerprint, not live chip-ID or app-size readback.
- The measured filesystem capacity 3,121,152 bytes matches Arduino's
  [4MB/3MB linker layout](https://github.com/esp8266/Arduino/blob/3.1.2/tools/sdk/ld/eagle.flash.4m3m.ld),
  with filesystem start at physical flash offset 0x100000. Its free filesystem
  bytes are unrelated to available OTA staging space.
- The [Arduino updater](https://github.com/esp8266/Arduino/blob/3.1.2/libraries/ESP8266HTTPUpdateServer/src/ESP8266HTTPUpdateServer-impl.h)
  allows approximately `0x100000 - align_up(old_app_size,4096) - 4096` bytes of
  staging space in that layout. The published 503,472-byte Ultra app leaves
  540,672 bytes by that formula. This is a model estimate, not the live old app size.
- This firmware uses the 4MB/2MB linker layout, leaving more staging space for
  future updates, while SDK Wi-Fi sectors remain at the same end-of-flash addresses.
  It never mounts the former filesystem, so no font/partition migration is required.
- Our raw image's first eight bytes match the manufacturer's Ultra image
  (`e902024080f41040`: ESP8266, DIO, 4MB, 40MHz). The generated image uses current
  Arduino eboot and is an OTA app, not a complete erased-flash dump.
- [Compressed OTA documentation](https://arduino-esp8266.readthedocs.io/en/latest/ota_updates/readme.html#compression)
  says gzip support depends on the running old updater and bootloader. Prefer the
  smaller raw candidate if the updater accepts its size; the exact installed
  updater/bootloader revision has not been read out.

The standard updater checks available space and image structure; it cannot verify
the display wiring or preserve remote access if Wi-Fi startup fails. No native USB
serial device is available on this unit. A recovery requiring the ROM bootloader
would need the physical 3.3V UART pads, common ground, GPIO0 held low during reset,
and an adequate 3.3V power source. Firmware operation, brightness polarity,
orientation, Wi-Fi retention and the 20-second transition require real-device
verification after an explicitly chosen migration.

## Why the official Glance image is not used here

The official installed Glance 0.2.15 app explicitly maps `smalltv` to
`GeekMagic SmallTV Ultra`, and its signed 1.0.21 package verifies locally. However,
it requires a 4MB/2MB layout and `/cjk32.bin`; no validated stock-to-Glance first-OTA
font/filesystem provisioning route was found. The extracted raw 2,026,128-byte
font asset is not a filesystem image. Its encrypted pairing/snapshot protocol
also differs from this project's simple host-rendered transport.
The official source remains [Glance](https://glance.hnew.city/zh-CN/) and its
[signed smalltv package](https://glance.hnew.city/releases/stable/firmware/glance-smalltv-1.0.21.glup).
