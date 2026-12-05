# Legacy Wi-Fi recovery candidate

`python3 build_recovery.py` builds environment `ultra_recovery` into separate
`dist/recovery-ultra.bin`, `.bin.gz` and `recovery-manifest.json`. It asserts that
the original deployed image, gzip and `manifest.json` remain byte-identical.
The existing private authentication key is reused. No upload is performed.

This variant uses the 4MB/3MB linker layout: old filesystem starts at physical
`0x100000`, size `0x2FA000`. After the SDK connection has failed for 30 seconds,
it opens the existing setup AP and tries the old LittleFS once. It reads only
`/config.json`, checks a maximum 4KB file size, parses JSON fields **a (SSID)** and
**p (password)**, and attempts that connection. These exact field names come from
the previously captured GeekMagic `settings.js`. A successful join is persisted
to the SDK Wi-Fi sectors, which are outside the filesystem. A failure leaves the
AP available. Existing frame/heartbeat/brightness features remain included.

The dedicated `ReadOnlyLegacyFS` instance disables auto-format and replaces its
LittleFS **prog and erase callbacks** with unconditional `LFS_ERR_IO` returns.
No repair, file write or format operation through this instance can reach the
physical flash driver. Only the file's read mode is used. No old network name or
password is logged or returned by HTTP. The status endpoint adds only a
`legacy_recovery` result (`pending`, `mount_failed`, `config_invalid`, `joining`,
`join_failed`, `connected`, or `wrong_layout`).

The old capacity exactly matches a full LittleFS partition and the manufacturer's
Ultra binary contains LittleFS implementation symbols. SPIFFS is deliberately not
attempted by this candidate. If the old format differs or is damaged beyond a
read-only mount, it reports failure and continues serving the setup AP.

## OTA staging prerequisite

The currently deployed 359,152-byte image uses Arduino 3.1.2 HTTPUpdateServer,
which calls `Update.begin(maxSketchSpace)`, not `Update.begin(fileSize)`.
Its staging start therefore equals `align_up(current_sketch_size,4096)+4096`,
or `0x59000` for this image. The recovery builder refuses a candidate whose
rounded upload would reach beyond the old filesystem start at `0x100000`.
For the current candidate, the exclusive erased end is `0xBA000`, below the old
filesystem by `0x46000` bytes. The raw upload field remains `firmware`; the new
authenticated updater uses HTTP Basic user `agent-screen`, password equal to the
private key. This argument applies to this exact deployed updater and layout;
it does not establish safe staging for a different updater.

## Validation

`python3 test_recovery.py` compiles the actual pinned LittleFS C implementation
with an in-memory flash fixture and the **same refusal callbacks used by the
firmware**. It validates file reading, rejects attempted directory creation and
formatting, verifies byte-identical flash after all rejected operations and
damaged/empty-image mounts, and tests the real credential parser for wrong keys,
types, bounds and embedded NULs. These checks passed. The candidate has not been
run on hardware by its author; actual old filesystem readability and network
credentials remain unknown until the chosen recovery runs.

Primary sources:

- [Arduino HTTPUpdateServer sizing](https://github.com/esp8266/Arduino/blob/3.1.2/libraries/ESP8266HTTPUpdateServer/src/ESP8266HTTPUpdateServer-impl.h#L109)
- [Updater staging placement](https://github.com/esp8266/Arduino/blob/3.1.2/cores/esp8266/Updater.cpp#L107)
- [LittleFS configurable flash callbacks](https://github.com/esp8266/Arduino/blob/3.1.2/libraries/LittleFS/src/LittleFS.h#L50)
- [4MB/3MB flash layout](https://github.com/esp8266/Arduino/blob/3.1.2/tools/sdk/ld/eagle.flash.4m3m.ld)
