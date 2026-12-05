#pragma once
#include <LittleFS.h>
#include "legacy_credentials.h"
#include "read_only_lfs.h"

// Both metadata repairs and explicit writes are physically blocked at the HAL.
// This private instance is never exposed through an HTTP file endpoint.
class ReadOnlyLegacyFS final : public littlefs_impl::LittleFSImpl {
 public:
  ReadOnlyLegacyFS() : LittleFSImpl(FS_PHYS_ADDR, FS_PHYS_SIZE,
                                   FS_PHYS_PAGE, FS_PHYS_BLOCK, 1) {
    configureLegacyReadOnly(_lfs_cfg);
  }
};

static bool readLegacyWifi(String &ssid, String &password, const char *&result) {
  if (FS_PHYS_ADDR != 0x100000 || FS_PHYS_SIZE != 0x2FA000) {
    result = "wrong_layout"; return false;
  }
  FS legacy(FSImplPtr(new ReadOnlyLegacyFS()));
  LittleFSConfig config;
  config.setAutoFormat(false);
  if (!legacy.setConfig(config) || !legacy.begin()) {
    result = "mount_failed"; return false;
  }
  File file = legacy.open("/config.json", "r");
  bool valid = false;
  if (file && file.size() > 0 && file.size() <= 4096) {
    StaticJsonDocument<96> filter;
    filter["a"] = true; filter["p"] = true;
    StaticJsonDocument<384> document;
    auto error = deserializeJson(document, file, DeserializationOption::Filter(filter));
    char savedSsid[33] = {}, savedPassword[65] = {};
    if (!error && extractLegacyCredentials(document.as<JsonVariantConst>(), savedSsid, savedPassword)) {
      ssid = savedSsid; password = savedPassword; valid = true;
    }
    // Do not retain an extra stack copy after copying into connection state.
    volatile char *wipe = savedPassword;
    for (size_t i = 0; i < sizeof(savedPassword); ++i) wipe[i] = 0;
  }
  file.close();
  legacy.end();
  result = valid ? "joining" : "config_invalid";
  return valid;
}
