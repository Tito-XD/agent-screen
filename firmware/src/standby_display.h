#pragma once
#include <stdint.h>
#include <stdio.h>
#include <time.h>
#include "standby_font.h"

static constexpr uint16_t STANDBY_BACKGROUND = 0x0881; // RGB #0E100F, quantized to RGB565.

static uint16_t standbyNextCodepoint(const char *&text) {
  uint8_t first = uint8_t(*text++);
  if (first < 0x80) return first;
  if ((first & 0xE0) == 0xC0) {
    uint16_t code = (first & 0x1F) << 6;
    return code | (uint8_t(*text++) & 0x3F);
  }
  uint16_t code = (first & 0x0F) << 12;
  code |= (uint8_t(*text++) & 0x3F) << 6;
  return code | (uint8_t(*text++) & 0x3F);
}

static const uint16_t *standbyGlyph(const StandbyFont &font, uint16_t code) {
  for (uint16_t i = 0; i < font.count; ++i) {
    if (standbyRead16(&font.glyphs[i][0]) == code) return font.glyphs[i];
  }
  return nullptr;
}

static int standbyTextWidth(const StandbyFont &font, const char *text, int tracking = 0) {
  int width = 0, count = 0;
  while (*text) {
    const uint16_t *glyph = standbyGlyph(font, standbyNextCodepoint(text));
    if (glyph) { width += standbyRead16(glyph + 7); ++count; }
  }
  return width + (count ? (count - 1) * tracking : 0);
}

template <typename Display>
static void drawStandbyText(Display &display, const StandbyFont &font, const char *text,
                            int x, int y, int tracking = 0) {
  while (*text) {
    const uint16_t *glyph = standbyGlyph(font, standbyNextCodepoint(text));
    if (!glyph) continue;
    uint16_t offset = standbyRead16(glyph + 1), words = standbyRead16(glyph + 2);
    if (words) {
      display.setAddrWindow(x + standbyRead16(glyph + 3), y + standbyRead16(glyph + 4),
                            standbyRead16(glyph + 5), standbyRead16(glyph + 6));
      for (uint16_t i = 0; i < words; i += 2) {
        display.pushColor(standbyRead16(font.data + offset + i + 1),
                          standbyRead16(font.data + offset + i));
      }
    }
    x += standbyRead16(glyph + 7) + tracking;
  }
}

static bool standbyFormatDate(uint32_t localMinute, char *text, size_t size) {
  time_t localSeconds = time_t(localMinute) * 60;
  struct tm date;
  if (!gmtime_r(&localSeconds, &date)) return false;
  static const char *const weekdays[] = {"日", "一", "二", "三", "四", "五", "六"};
  snprintf(text, size, "%d月%d日 周%s", date.tm_mon + 1, date.tm_mday, weekdays[date.tm_wday]);
  return true;
}

// Glyphs stream from flash into display RAM. No framebuffer or font filesystem.
// y=152..239 is reserved for the separately cached host-rendered weather panel.
template <typename Display>
void drawStandbyDisplay(Display &display, bool synced, uint32_t localMinute) {
  display.fillScreen(STANDBY_BACKGROUND);
  display.startWrite();
  if (synced) {
    char date[40];
    if (standbyFormatDate(localMinute, date, sizeof(date))) {
      int width = standbyTextWidth(STANDBY_DATE, date);
      drawStandbyText(display, STANDBY_DATE, date, (240 - width) / 2, 26);
    }
  }
  char time[6] = "--:--";
  if (synced) snprintf(time, sizeof(time), "%02u:%02u", unsigned(localMinute / 60 % 24),
                        unsigned(localMinute % 60));
  // Preserve the 72px MiSans shapes; tighter letter spacing keeps all times <=208px.
  int width = standbyTextWidth(STANDBY_TIME, time, -3);
  drawStandbyText(display, STANDBY_TIME, time, (240 - width) / 2, 68, -3);
  display.setAddrWindow(18, 151, 204, 1);
  display.pushColor(0x31C6, 204);
  display.endWrite();
}
