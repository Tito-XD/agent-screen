#include <Arduino.h>
#include <ESP8266WiFi.h>
#include <ESP8266WebServer.h>
#include <ESP8266HTTPUpdateServer.h>
#include <TFT_eSPI.h>
#include <ctype.h>
#include <Schedule.h>
#include "deadline_server.h"
#include "offline_frame.h"
#include "auth_key.h"
#include "standby_clock.h"
#include "standby_display.h"
#include "standby_weather.h"
#include "prepared_transition.h"
#include "scroll_display.h"
#ifdef AGENT_SCREEN_LEGACY_RECOVERY
#include "legacy_recovery.h"
static bool legacyAttempted = false, legacyJoining = false;
static const char *legacyResult = "pending";
#endif

// GeekMagic SmallTV Ultra / ESP-12F. No filesystem is mounted or formatted.
static ScrollDisplay<TFT_eSPI> display;
static esp8266webserver::ESP8266WebServerTemplate<DeadlineServer> server(80);
static esp8266httpupdateserver::ESP8266HTTPUpdateServerTemplate<DeadlineServer> updater;
static constexpr uint32_t HEARTBEAT_MS = 20000;
static constexpr uint32_t STANDBY_MS = 60000;
static constexpr uint32_t PIXELS = 240 * 240;
static uint32_t lastHeartbeat = 0, lastFrame = 0, connectStarted = 0;
static bool haveHeartbeat = false, needsFrame = true, offlineDrawn = false;
static StandbyClock standbyClock;
static bool fallbackActive = true, standbyActive = false, clockDrawn = false;
static uint32_t fallbackStarted = 0, clockMinute = 0;
static bool clockWasSynced = false;
static StandbyWeather standbyWeather;
static bool weatherAuthorized = false, weatherFinished = false;
static PreparedTransition preparedTransition;
static bool transitionAuthorized = false, transitionFinished = false;
static bool setupAp = false, connectingNew = false;
static bool hasConnected = false;
static bool restartHttpPending = false;
static WiFiEventHandler stationGotIpHandler;
static bool handlingRequest = false, requestExpired = false;
static uint32_t requestStarted = 0;
static uint32_t frameId = 0;
static uint8_t brightness = 255;
static String pendingSsid, pendingPassword, apName;

struct FrameParser {
  uint8_t header[12], run[4];
  uint8_t headerBytes = 0, runBytes = 0;
  uint32_t pixels = 0, expectedPixels = 0;
  bool valid = false, finished = false, authorized = false, fullScreen = false;
};
static FrameParser frame;

static bool authorizedRequest() {
  if (requestExpired) return false;
  String supplied = server.header("X-AgentScreen-Key");
  if (supplied.length() != 64) return false;
  uint8_t difference = 0;
  for (size_t i = 0; i < 64; ++i) difference |= supplied[i] ^ AUTH_KEY[i];
  return difference == 0;
}

static void unauthorized() {
  server.send(401, "application/json", "{\"error\":\"unauthorized\"}");
}

static void drawOffline() {
  display.startWrite();
  display.setAddrWindow(0, 0, 240, 240);
  for (size_t i = 0; i < OFFLINE_WORDS; i += 2) {
    display.pushColor(pgm_read_word(&OFFLINE_RLE[i + 1]),
                      pgm_read_word(&OFFLINE_RLE[i]));
    if ((i & 255) == 0) yield();
  }
  display.endWrite();
  offlineDrawn = true;
  clockDrawn = false;
  needsFrame = true;
}

static void tickHeartbeat() {
  const uint32_t now = millis();
  standbyClock.tick(now);
  if (haveHeartbeat && uint32_t(now - lastHeartbeat) >= HEARTBEAT_MS) {
    haveHeartbeat = false;
    if (!fallbackActive) {
      fallbackActive = true;
      standbyActive = false;
      fallbackStarted = lastHeartbeat;
    }
    needsFrame = true;
  }
  if (!fallbackActive || setupAp) return;
  if (uint32_t(now - fallbackStarted) >= STANDBY_MS) standbyActive = true;
  if (standbyActive) {
    uint32_t minute = standbyClock.localMinute();
    if (!clockDrawn || clockWasSynced != standbyClock.valid() || clockMinute != minute) {
      drawStandbyDisplay(display, standbyClock.valid(), minute);
      standbyWeather.draw(display);
      clockDrawn = true;
      offlineDrawn = false;
      clockMinute = minute;
      clockWasSynced = standbyClock.valid();
      needsFrame = true;
    }
  } else if (!offlineDrawn) {
    drawOffline();
  }
}

static void jsonState() {
  String out = F("{\"product\":\"AgentScreen\",\"v\":1,\"board\":\"geekmagic-ultra\",\"chip\":\"esp8266\",\"width\":240,\"height\":240,\"heartbeat_timeout_ms\":20000,\"online\":");
  out += haveHeartbeat ? F("true") : F("false");
  out += F(",\"needs_frame\":"); out += needsFrame ? F("true") : F("false");
  out += F(",\"transition_supported\":true,\"prepared_static_supported\":true,\"transition_max_bytes\":16384,\"transition_duration_ms\":360,\"transition_exit\":\"device-shrink\",\"transition_exit_ms\":220,\"device_shrink_supported\":true,\"transition_easing\":\"ease-out-cubic\",\"transition_formats\":[\"ASW1\",\"ASW2\",\"ASW3\"]");
  out += F(",\"device_shrink_max_bytes\":"); out += preparedTransition.deviceShrinkMaxBytes();
  out += F(",\"last_bundle_limit_bytes\":"); out += preparedTransition.lastBundleLimitBytes();
  out += F(",\"last_exit_ms\":"); out += preparedTransition.exitMillis();
  out += F(",\"last_exit_frames\":"); out += preparedTransition.exitFrames();
  out += F(",\"last_wipe_ms\":"); out += preparedTransition.wipeMillis();
  out += F(",\"clock_supported\":true,\"standby_timeout_ms\":60000,\"clock_synced\":");
  out += standbyClock.valid() ? F("true") : F("false");
  out += F(",\"standby_weather_supported\":true,\"standby_weather_cached\":");
  out += standbyWeather.ready() ? F("true") : F("false");
  out += F(",\"standby_weather_id\":");
  out += standbyWeather.ready() ? String(standbyWeather.id()) : String("null");
  out += F(",\"display_mode\":\"");
  out += setupAp ? "setup" : clockDrawn ? "clock" : offlineDrawn ? "offline" : "host";
  out += '"';
  out += F(",\"uptime_ms\":"); out += millis();
  out += F(",\"heap\":"); out += ESP.getFreeHeap();
  out += F(",\"heap_max_block\":"); out += ESP.getMaxFreeBlockSize();
  out += F(",\"sketch_size\":"); out += ESP.getSketchSize();
  out += F(",\"sketch_free\":"); out += ESP.getFreeSketchSpace();
  out += F(",\"last_frame_ms\":"); out += lastFrame;
  out += F(",\"frame_id\":"); out += frameId;
  out += F(",\"last_frame_id\":"); out += frameId;
  out += F(",\"brightness\":"); out += brightness;
  out += F(",\"heartbeat_age_ms\":");
  out += haveHeartbeat ? String(uint32_t(millis() - lastHeartbeat)) : String("null");
  out += F(",\"auth_required\":true");
#ifdef AGENT_SCREEN_LEGACY_RECOVERY
  out += F(",\"legacy_recovery\":\""); out += legacyResult; out += '"';
#endif
  out += F(",\"flash_size\":"); out += ESP.getFlashChipRealSize();
  out += '}';
  server.send(200, "application/json", out);
}

// ASR2 + big-endian x,y,width,height, then (run length, RGB565) pairs.
// Multipart upload chunks are consumed incrementally; no 115 KB framebuffer.
static void consumeFrame(const uint8_t *bytes, size_t count) {
  for (size_t i = 0; i < count; ++i) {
    if (frame.headerBytes < 12) {
      frame.header[frame.headerBytes++] = bytes[i];
      if (frame.headerBytes == 12) {
        uint16_t x = uint16_t(frame.header[4]) << 8 | frame.header[5];
        uint16_t y = uint16_t(frame.header[6]) << 8 | frame.header[7];
        uint16_t w = uint16_t(frame.header[8]) << 8 | frame.header[9];
        uint16_t h = uint16_t(frame.header[10]) << 8 | frame.header[11];
        frame.fullScreen = x == 0 && y == 0 && w == 240 && h == 240;
        frame.expectedPixels = uint32_t(w) * h;
        frame.valid = memcmp(frame.header, "ASR2", 4) == 0 && w && h &&
          uint32_t(x) + w <= 240 && uint32_t(y) + h <= 240 &&
          (!needsFrame || frame.fullScreen);
        if (frame.valid) display.setAddrWindow(x, y, w, h);
      }
      continue;
    }
    if (!frame.valid) continue;
    frame.run[frame.runBytes++] = bytes[i];
    if (frame.runBytes != 4) continue;
    frame.runBytes = 0;
    uint16_t length = uint16_t(frame.run[0]) << 8 | frame.run[1];
    uint16_t color = uint16_t(frame.run[2]) << 8 | frame.run[3];
    if (!length || frame.pixels + length > frame.expectedPixels) {
      frame.valid = false;
      continue;
    }
    display.pushColor(color, length);
    frame.pixels += length;
  }
}

static void uploadFrame() {
  HTTPUpload &upload = server.upload();
  if (upload.status == UPLOAD_FILE_START) {
    frame = FrameParser{};
    frame.authorized = authorizedRequest();
    if (frame.authorized) {
      // A rejected partial upload may have touched the fallback display.
      clockDrawn = false; offlineDrawn = false;
      display.startWrite();
    }
  } else if (upload.status == UPLOAD_FILE_WRITE) {
    if (frame.authorized) consumeFrame(upload.buf, upload.currentSize);
    yield();
  } else if (upload.status == UPLOAD_FILE_END) {
    if (frame.authorized) display.endWrite();
    frame.finished = true;
    frame.valid = frame.authorized && frame.valid && frame.headerBytes == 12 &&
      !frame.runBytes && frame.pixels == frame.expectedPixels;
  } else if (upload.status == UPLOAD_FILE_ABORTED) {
    if (frame.authorized) display.endWrite();
    frame.valid = false;
    frame.finished = false;
    needsFrame = true;
  }
}

static void uploadStandbyWeather() {
  HTTPUpload &upload = server.upload();
  if (upload.status == UPLOAD_FILE_START) {
    uint32_t id = 0;
    weatherFinished = false;
    weatherAuthorized = authorizedRequest() &&
      standbyWeatherId(server.header("X-AgentScreen-Weather-Id").c_str(), id);
    if (weatherAuthorized) {
      standbyWeather.begin(id);
      clockDrawn = false;
    }
  } else if (upload.status == UPLOAD_FILE_WRITE) {
    if (weatherAuthorized) standbyWeather.consume(upload.buf, upload.currentSize);
    yield();
  } else if (upload.status == UPLOAD_FILE_END) {
    weatherFinished = weatherAuthorized && standbyWeather.finish();
    if (weatherAuthorized) clockDrawn = false;
  } else if (upload.status == UPLOAD_FILE_ABORTED) {
    if (weatherAuthorized) standbyWeather.abort();
    weatherFinished = false;
    if (weatherAuthorized) clockDrawn = false;
  }
}

static void uploadPreparedTransition() {
  HTTPUpload &upload = server.upload();
  if (upload.status == UPLOAD_FILE_START) {
    preparedTransition.abort();
    transitionFinished = false;
    transitionAuthorized = authorizedRequest() && upload.name == "frame";
    if (transitionAuthorized)
      preparedTransition.begin(server.header("X-AgentScreen-Transition").c_str());
  } else if (upload.status == UPLOAD_FILE_WRITE) {
    if (transitionAuthorized) preparedTransition.consume(upload.buf, upload.currentSize,
      ESP.getFreeHeap(), ESP.getMaxFreeBlockSize());
    yield();
  } else if (upload.status == UPLOAD_FILE_END) {
    transitionFinished = transitionAuthorized && preparedTransition.finish();
  } else if (upload.status == UPLOAD_FILE_ABORTED) {
    preparedTransition.abort();
    transitionFinished = false;
  }
}

static void startSetupAp() {
  if (setupAp) return;
  WiFi.mode(WIFI_AP_STA);
  apName = "AgentScreen-" + String(ESP.getChipId(), HEX);
  WiFi.softAP(apName.c_str(), "agent-screen");
  setupAp = true;
  server.begin();
  display.resetScroll(); // TFT_eSPI setup text uses its unshifted coordinates.
  display.fillScreen(TFT_BLACK);
  display.setTextColor(TFT_WHITE, TFT_BLACK);
  display.setTextSize(2);
  display.setCursor(12, 32); display.println("Connect Wi-Fi");
  display.setTextSize(1);
  display.setCursor(12, 76); display.println(apName);
  display.setCursor(12, 98); display.println("Password: agent-screen");
  display.setCursor(12, 128); display.println("http://192.168.4.1");
  needsFrame = true;
  offlineDrawn = false;
  clockDrawn = false;
}

static void setupPage() {
  if (!server.authenticate("agent-screen", AUTH_KEY)) {
    server.requestAuthentication(); return;
  }
  server.send(200, "text/html; charset=utf-8", F(
    "<!doctype html><meta charset=utf-8><meta name=viewport content='width=device-width'>"
    "<title>AgentScreen</title><h1>连接 Wi-Fi</h1>"
    "<form method=post action=/wifi><label>网络名称 <input name=ssid maxlength=32 required></label><p>"
    "<label>密码 <input name=password type=password maxlength=64></label><p><button>连接</button></form>"));
}

void setup() {
  Serial.begin(115200);
#if defined(AGENT_SCREEN_TCP_NODELAY) && AGENT_SCREEN_TCP_NODELAY
  // New HTTP clients inherit this after every listener/AP restart.
  WiFiClient::setDefaultNoDelay(true);
#endif
  pinMode(5, OUTPUT); digitalWrite(5, HIGH); // Active-low backlight.
  display.init(); display.setRotation(0); display.invertDisplay(true);
  display.initializeScroll();
  drawOffline();
  analogWriteRange(255); analogWriteFreq(1000);
  analogWrite(5, 255 - brightness);

  // Retain the existing SDK configuration. Never erase Wi-Fi or format LittleFS.
  // Keep the handler alive. Do not restart a server inside its Wi-Fi callback
  // while a request may still be sending a response.
  stationGotIpHandler = WiFi.onStationModeGotIP([](const WiFiEventStationModeGotIP &) {
    restartHttpPending = true;
  });
  WiFi.persistent(false);
  WiFi.mode(WIFI_STA);
  WiFi.setAutoReconnect(true);
  WiFi.setSleepMode(WIFI_NONE_SLEEP);
  WiFi.begin();
  connectStarted = millis();

  server.on("/", HTTP_GET, setupPage);
  server.on("/api/status", HTTP_GET, jsonState);
  server.on("/api/transition", HTTP_POST, [] {
    if (!authorizedRequest()) { preparedTransition.abort(); unauthorized(); return; }
    if (!transitionFinished || !preparedTransition.ready()) {
      bool memory = preparedTransition.allocationFailed();
      preparedTransition.abort();
      if (memory) {
        server.send(503, "application/json", "{\"error\":\"transition_memory\",\"device_shrink_max_bytes\":" +
                    String(preparedTransition.lastBundleLimitBytes()) + "}");
      } else server.send(400, "application/json", "{\"error\":\"invalid_transition\"}");
      return;
    }
    if (preparedTransition.isBundle() &&
        (needsFrame || fallbackActive || standbyActive || clockDrawn || offlineDrawn || setupAp)) {
      preparedTransition.abort(); transitionFinished = false;
      server.send(409, "application/json", "{\"error\":\"transition_source_stale\"}");
      return;
    }
    // No network reads occur during playback. Renew both deadlines before the
    // local animation, so a valid slow upload cannot expire mid-transition.
    lastHeartbeat = requestStarted = millis(); haveHeartbeat = true;
    preparedTransition.play(display, [] { return millis(); }, [] { yield(); });
    preparedTransition.abort(); transitionFinished = false;
    lastFrame = lastHeartbeat = millis();
    haveHeartbeat = true; needsFrame = false; offlineDrawn = false;
    fallbackActive = false; standbyActive = false; clockDrawn = false;
    ++frameId;
    server.send(200, "application/json", "{\"ok\":true,\"frame_id\":" + String(frameId) + "}");
  }, uploadPreparedTransition);
  server.on("/api/heartbeat", HTTP_POST, [] {
    if (!authorizedRequest()) { unauthorized(); return; }
    String seconds = server.header("X-AgentScreen-Time");
    String offset = server.header("X-AgentScreen-UTC-Offset");
    if ((seconds.length() || offset.length()) &&
        !standbyClock.sync(seconds.c_str(), offset.c_str(), millis())) {
      server.send(400, "application/json", "{\"error\":\"invalid_clock\"}"); return;
    }
    lastHeartbeat = millis(); haveHeartbeat = true; jsonState();
  });
  server.on("/api/settings", HTTP_POST, [] {
    if (!authorizedRequest()) { unauthorized(); return; }
    String body = server.arg("plain");
    int value = -1, consumed = 0;
    int parsed = sscanf(body.c_str(), " { \"brightness\" : %d } %n", &value, &consumed);
    bool valid = body.length() <= 64 && parsed == 1 && consumed > 0 && value >= 0 && value <= 255;
    for (size_t i = consumed; valid && i < body.length(); ++i) valid = isspace(body[i]);
    if (!valid) {
      server.send(400, "application/json", "{\"error\":\"invalid_brightness\"}"); return;
    }
    brightness = value;
    analogWrite(5, 255 - brightness);
    jsonState();
  });
  server.on("/api/standby-weather", HTTP_POST, [] {
    if (!authorizedRequest()) { unauthorized(); return; }
    if (!weatherFinished) {
      server.send(400, "application/json", "{\"error\":\"invalid_standby_weather\"}"); return;
    }
    weatherFinished = false;
    server.send(200, "application/json", "{\"ok\":true,\"standby_weather_id\":" +
                String(standbyWeather.id()) + "}");
  }, uploadStandbyWeather);
  server.on("/api/frame", HTTP_POST, [] {
    if (!authorizedRequest()) { unauthorized(); return; }
    if (!frame.finished || !frame.valid) {
      frame.finished = false;
      needsFrame = true;
      server.send(400, "application/json", "{\"error\":\"invalid_frame\"}");
      return;
    }
    lastFrame = lastHeartbeat = millis();
    haveHeartbeat = true; needsFrame = false; offlineDrawn = false;
    fallbackActive = false; standbyActive = false; clockDrawn = false;
    frame.finished = false;
    ++frameId;
    server.send(200, "application/json", "{\"ok\":true,\"frame_id\":" + String(frameId) + "}");
  }, uploadFrame);
  server.on("/wifi", HTTP_POST, [] {
    if (!authorizedRequest() && !server.authenticate("agent-screen", AUTH_KEY)) {
      unauthorized(); return;
    }
    if (!server.hasArg("ssid") || !server.arg("ssid").length()) {
      server.send(400, "text/plain", "SSID required"); return;
    }
    pendingSsid = server.arg("ssid"); pendingPassword = server.arg("password");
    WiFi.persistent(false);
    WiFi.begin(pendingSsid.c_str(), pendingPassword.c_str());
    connectStarted = millis(); connectingNew = true;
    server.send(200, "text/html; charset=utf-8", "连接中。成功后设备会显示网络地址。");
  });
  server.collectHeaders("X-AgentScreen-Key", "X-AgentScreen-Time", "X-AgentScreen-UTC-Offset",
                        "X-AgentScreen-Weather-Id", "X-AgentScreen-Transition");
  updater.setup(&server, "/update", "agent-screen", AUTH_KEY);
  server.begin();
  schedule_recurrent_function_us([] {
    if (handlingRequest &&
        ((haveHeartbeat && uint32_t(millis() - lastHeartbeat) >= HEARTBEAT_MS) ||
         uint32_t(millis() - requestStarted) >= 15000)) {
      requestExpired = true;
      frame.valid = false;
      server.client().abortImmediately();
    }
    return true;
  }, 100000);
}

void loop() {
  if (restartHttpPending) {
    restartHttpPending = false;
    server.begin();
  }
  tickHeartbeat();
  requestStarted = millis(); requestExpired = false; handlingRequest = true;
  server.handleClient();
  handlingRequest = false;
  // The multipart parser is synchronous. Also release after a socket/parser
  // failure that returned without an upload-aborted callback.
  preparedTransition.abort(); transitionFinished = false; transitionAuthorized = false;
  tickHeartbeat();
  if (WiFi.status() == WL_CONNECTED) {
    hasConnected = true;
    if (connectingNew) {
      // Save only a successfully joined network; keep passwords out of responses/logs.
      WiFi.persistent(true);
      WiFi.begin(pendingSsid.c_str(), pendingPassword.c_str());
      WiFi.persistent(false);
      pendingPassword = String(); pendingSsid = String(); connectingNew = false;
#ifdef AGENT_SCREEN_LEGACY_RECOVERY
      if (legacyJoining) { legacyJoining = false; legacyResult = "connected"; }
#endif
    }
    if (setupAp) {
      display.resetScroll();
      display.fillScreen(TFT_BLACK); display.setCursor(12, 88);
      display.setTextColor(TFT_WHITE); display.setTextSize(2);
      display.println(WiFi.localIP().toString());
      WiFi.softAPdisconnect(true); WiFi.mode(WIFI_STA); setupAp = false;
      server.begin();
      needsFrame = true; offlineDrawn = false;
      clockDrawn = false;
    }
  } else if (!hasConnected && uint32_t(millis() - connectStarted) >= 30000) {
    startSetupAp();
#ifdef AGENT_SCREEN_LEGACY_RECOVERY
    if (!legacyAttempted) {
      legacyAttempted = true;
      if (readLegacyWifi(pendingSsid, pendingPassword, legacyResult)) {
        WiFi.persistent(false);
        WiFi.begin(pendingSsid.c_str(), pendingPassword.c_str());
        connectStarted = millis(); connectingNew = true; legacyJoining = true;
      }
    } else if (legacyJoining) {
      legacyResult = "join_failed";
    }
#endif
  }
  yield();
}
