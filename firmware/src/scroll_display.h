#pragma once
#include <stdint.h>

// ST7789, rotation 0: the visible 240 rows are a window into 320 GRAM rows.
// Keep the hardware scroll origin after an exit animation and translate every
// streamed window. This avoids a second framebuffer and a visible scroll reset.
// TFT_eSPI's setAddrWindow is an unclipped GRAM write; its text primitives are
// used only by setup screens, after resetScroll().
template <typename Panel>
class ScrollDisplay : public Panel {
 public:
  void initializeScroll() {
    Panel::startWrite();
    Panel::writecommand(0x33); // VSCRDEF: TFA=0, VSA=320, BFA=0. Sum must be 320.
    const uint8_t definition[] = {0, 0, 1, 64, 0, 0};
    for (uint8_t byte : definition)
      Panel::writedata(byte);
    Panel::endWrite();
    resetScroll();
  }
  uint16_t scrollOrigin() const { return origin_; }
  void resetScroll() { setOrigin(0); }

  void setAddrWindow(int32_t x, int32_t y, int32_t width, int32_t height) {
    segmentPixels_ = 0;
    rowsRemaining_ = 0;
    if (x < 0 || y < 0 || width <= 0 || height <= 0 ||
        x > 239 || y > 239 || width > 240 - x || height > 240 - y) return;
    x_ = x; y_ = y; width_ = width; rowsRemaining_ = height;
    nextSegment();
  }
  void pushColor(uint16_t color, uint32_t count) {
    while (count) {
      if (!segmentPixels_) {
        if (!rowsRemaining_) return;
        nextSegment();
      }
      uint32_t part = count < segmentPixels_ ? count : segmentPixels_;
      Panel::pushColor(color, part);
      segmentPixels_ -= part;
      count -= part;
    }
  }
  void fillScreen(uint32_t color) {
    Panel::startWrite();
    setAddrWindow(0, 0, 240, 240);
    pushColor(uint16_t(color), 240u * 240u);
    Panel::endWrite();
  }

  // Fill only currently hidden GRAM rows before changing the scroll pointer.
  // At most 80 rows are hidden; no visible pixels change during preparation.
  void prepareSink(uint16_t distance, uint16_t background) {
    if (!distance || distance > 80) return;
    uint16_t row = (origin_ + 320 - distance) % 320;
    Panel::startWrite();
    while (distance) {
      uint16_t rows = distance < 320 - row ? distance : 320 - row;
      Panel::setAddrWindow(0, row, 240, rows);
      Panel::pushColor(background, uint32_t(rows) * 240);
      distance -= rows;
      row = 0;
    }
    Panel::endWrite();
  }
  void scrollDownBy(uint16_t distance) {
    if (distance) setOrigin((origin_ + 320 - distance % 320) % 320);
  }

 private:
  void setOrigin(uint16_t origin) {
    origin_ = origin;
    segmentPixels_ = 0; rowsRemaining_ = 0;
    Panel::startWrite();
    Panel::writecommand(0x37); // VSCSAD: absolute first displayed GRAM row.
    Panel::writedata(origin >> 8);
    Panel::writedata(origin & 255);
    Panel::endWrite();
  }
  void nextSegment() {
    uint16_t physical = (origin_ + y_) % 320;
    uint16_t rows = rowsRemaining_ < 320 - physical ? rowsRemaining_ : 320 - physical;
    Panel::setAddrWindow(x_, physical, width_, rows);
    y_ += rows;
    rowsRemaining_ -= rows;
    segmentPixels_ = uint32_t(width_) * rows;
  }
  uint32_t segmentPixels_ = 0;
  uint16_t origin_ = 0, x_ = 0, y_ = 0, width_ = 0, rowsRemaining_ = 0;
};
