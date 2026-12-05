#pragma once
#include <ArduinoJson.h>
#include <cstring>

// Exact old GeekMagic schema verified in its settings.js: a=SSID, p=password.
inline bool extractLegacyCredentials(JsonVariantConst config,
                                     char (&ssid)[33], char (&password)[65]) {
  if (!config.is<JsonObjectConst>() || !config["a"].is<const char *>() ||
      !config["p"].is<const char *>()) return false;
  JsonString a = config["a"].as<JsonString>();
  JsonString p = config["p"].as<JsonString>();
  if (!a.size() || a.size() > 32 || p.size() > 64 ||
      std::strlen(a.c_str()) != a.size() || std::strlen(p.c_str()) != p.size()) return false;
  std::memcpy(ssid, a.c_str(), a.size() + 1);
  std::memcpy(password, p.c_str(), p.size() + 1);
  return true;
}
