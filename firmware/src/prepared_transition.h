#pragma once
#include <stdint.h>
#include <stddef.h>
#include <string.h>
#include <new>

// Borrowed, fully validated ASW image. Payload ownership belongs to the receiver;
// column offsets permit exact target wipes and one-pass source-column scaling.
class PreparedPage {
 public:
  bool validate(const uint8_t *data, size_t length) {
    data_ = data; length_ = length; ready_ = false;
    indexed_ = packed_ = false; paletteCount_ = 0;
    if (length_ < 8 || word(4) != 240 || word(6) != 240)
      return false;
    packed_ = memcmp(data_, "ASW3", 4) == 0;
    indexed_ = packed_ || memcmp(data_, "ASW2", 4) == 0;
    if (!indexed_ && memcmp(data_, "ASW1", 4)) return false;
    size_t at = 8;
    if (indexed_) {
      if (length_ < 10) return false;
      paletteCount_ = word(8);
      if (!paletteCount_ || paletteCount_ > 255 || paletteCount_ * 2u > length_ - 10)
        return false;
      at = 10 + paletteCount_ * 2;
    }
    for (size_t column = 0; column < 240; ++column) {
      if (length_ - at < 2) return false;
      uint16_t bytes = word(at);
      at += 2;
      if (!bytes || (!indexed_ && bytes % 3) || bytes > (indexed_ ? 960 : 720) ||
          bytes > length_ - at) return false;
      offsets_[column] = at;
      uint16_t pixels = 0;
      if (packed_) {
        size_t bit = 0;
        while (pixels < 240) {
          uint8_t run = 0;
          uint16_t color = 0;
          if (!readPackedRun(at, bytes, bit, run, color) || pixels + run > 240) return false;
          pixels += run;
        }
        size_t padding = bytes * 8u - bit;
        uint16_t tail = 0;
        if (padding >= 8 || !readBits(at, bytes, bit, padding, tail) || tail) return false;
      } else {
        for (size_t i = at; i < at + bytes;) {
          uint8_t run = 0;
          uint16_t color = 0;
          if (!readRun(i, at + bytes, run, color)) return false;
          if (!run || pixels + run > 240) return false;
          pixels += run;
        }
      }
      if (pixels != 240) return false;
      at += bytes;
    }
    if (at != length_) return false;
    ready_ = true;
    return true;
  }
  bool ready() const { return ready_; }
  uint16_t background() const {
    size_t at = offsets_[0], end = at + word(at - 2), bit = 0;
    uint8_t run = 0; uint16_t color = 0;
    if (packed_) readPackedRun(at, end - at, bit, run, color);
    else readRun(at, end, run, color);
    return color;
  }
  static uint16_t sample(uint16_t destination, uint16_t size) {
    return uint32_t(2u * destination + 1) * 240u / (2u * size);
  }
  template <typename Display, typename Idle>
  void drawScaled(Display &display, uint16_t size, Idle idle) const {
    if (!ready_ || !size || size > 240) return;
    const uint16_t margin = (240 - size) / 2, fill = background();
    display.startWrite();
    if (margin) {
      display.setAddrWindow(0, 0, margin, 240);
      display.pushColor(fill, uint32_t(margin) * 240);
      display.setAddrWindow(margin + size, 0, margin, 240);
      display.pushColor(fill, uint32_t(margin) * 240);
    }
    for (uint16_t x = 0; x < size; ++x) {
      const uint16_t sourceX = sample(x, size);
      size_t at = offsets_[sourceX], end = at + word(at - 2), bit = 0;
      uint16_t sourceY = 0, destinationY = 0;
      display.setAddrWindow(margin + x, 0, 1, 240);
      if (margin) display.pushColor(fill, margin);
      while (sourceY < 240) {
        uint8_t run = 0; uint16_t color = 0;
        const bool valid = packed_ ? readPackedRun(at, end - at, bit, run, color)
                                  : readRun(at, end, run, color);
        if (!valid) break; // Unreachable after validate; never read past payload.
        sourceY += run;
        // Invert the pixel-center nearest-neighbor inequality once per run:
        // sample(y,size) < sourceY. Constant division avoids per-pixel division.
        const uint16_t endY = (uint32_t(sourceY) * size * 2u + 239u) / 480u;
        const uint16_t count = endY - destinationY;
        destinationY = endY;
        // A whole source run maps to a span, never one SPI call per pixel.
        if (count) display.pushColor(color, count);
      }
      if (margin) display.pushColor(fill, margin);
      if (x % 16 == 15) idle();
    }
    display.endWrite();
  }
 private:
  uint16_t word(size_t at) const { return uint16_t(data_[at]) << 8 | data_[at + 1]; }
  bool readBits(size_t at, size_t bytes, size_t &bit, size_t count, uint16_t &value) const {
    if (count > 16 || bit > bytes * 8u || count > bytes * 8u - bit) return false;
    value = 0;
    while (count--) {
      value = uint16_t(value << 1) | ((data_[at + bit / 8] >> (7 - bit % 8)) & 1);
      ++bit;
    }
    return true;
  }
  bool readPackedRun(size_t at, size_t bytes, size_t &bit, uint8_t &run, uint16_t &color) const {
    uint16_t value = 0;
    if (!readBits(at, bytes, bit, 4, value)) return false;
    if (value == 15) {
      if (!readBits(at, bytes, bit, 8, value) || value < 16 || value > 240) return false;
      run = value;
    } else {
      run = value + 1;
    }
    if (!readBits(at, bytes, bit, 1, value)) return false;
    if (!value) { color = word(10); return true; }
    if (!readBits(at, bytes, bit, 1, value)) return false;
    uint16_t index = 0;
    if (!value) {
      if (!readBits(at, bytes, bit, 4, index)) return false;
      ++index;
    } else {
      if (!readBits(at, bytes, bit, 8, index) || index < 17) return false;
      if (index == 255) return readBits(at, bytes, bit, 16, color);
    }
    if (index >= paletteCount_) return false;
    color = word(10 + size_t(index) * 2);
    return true;
  }
  bool readRun(size_t &at, size_t end, uint8_t &run, uint16_t &color) const {
    if (end - at < (indexed_ ? 2u : 3u)) return false;
    run = data_[at++];
    if (!indexed_) {
      color = word(at); at += 2;
    } else {
      uint8_t index = data_[at++];
      if (index == 255) {
        if (end - at < 2) return false;
        color = word(at); at += 2;
      } else {
        if (index >= paletteCount_) return false;
        color = word(10 + size_t(index) * 2);
      }
    }
    return true;
  }
  static uint16_t highlight(uint16_t color, uint8_t strength) {
    // At most 15/64 of the distance toward white, with a short soft falloff.
    uint16_t r = color >> 11, g = (color >> 5) & 63, b = color & 31;
    r += ((31 - r) * strength + 32) / 64;
    g += ((63 - g) * strength + 32) / 64;
    b += ((31 - b) * strength + 32) / 64;
    return (r << 11) | (g << 5) | b;
  }
 public:
  template <typename Display>
  void drawColumn(Display &display, uint16_t column, uint8_t glow) const {
    size_t at = offsets_[column], end = at + word(at - 2);
    display.setAddrWindow(column, 0, 1, 240);
    if (packed_) {
      size_t bit = 0;
      uint16_t pixels = 0;
      while (pixels < 240) {
        uint16_t color = 0;
        uint8_t run = 0;
        if (!readPackedRun(at, end - at, bit, run, color)) return;
        display.pushColor(glow ? highlight(color, glow) : color, run);
        pixels += run;
      }
      return;
    }
    while (at < end) {
      uint16_t color = 0;
      uint8_t run = 0;
      if (!readRun(at, end, run, color)) return;
      display.pushColor(glow ? highlight(color, glow) : color, run);
    }
  }
 private:
  const uint8_t *data_ = nullptr;
  uint16_t offsets_[240] = {};
  size_t length_ = 0;
  uint16_t paletteCount_ = 0;
  bool ready_ = false, indexed_ = false, packed_ = false;
};

// Legacy ASW packets retain their 16 KiB contract. ASB1 has an 8-byte header
// followed by old+target ASW packets in one exact allocation (no second cache).
class PreparedTransition {
 public:
  static constexpr size_t CAPACITY = 16384;
  static constexpr size_t BUNDLE_CAPACITY = 24576;
  static constexpr size_t HEAP_RESERVE = 6144;
  static constexpr size_t ALLOCATION_MARGIN = 32;
  static constexpr uint32_t DURATION_MS = 360;
  static constexpr uint32_t EXIT_MS = 220;
  PreparedTransition() = default;
  ~PreparedTransition() { abort(); }
  PreparedTransition(const PreparedTransition &) = delete;
  PreparedTransition &operator=(const PreparedTransition &) = delete;

  bool begin(const char *direction) {
    abort();
    if (!direction) return false;
    bundle_ = strcmp(direction, "shrink-from-right") == 0 || strcmp(direction, "shrink-from-left") == 0;
    if (!bundle_ && strcmp(direction, "from-right") && strcmp(direction, "from-left") &&
        strcmp(direction, "static")) return false;
    fromRight_ = strcmp(direction, "from-right") == 0 || strcmp(direction, "shrink-from-right") == 0;
    static_ = strcmp(direction, "static") == 0;
    active_ = true;
    if (bundle_) return true;
    capacity_ = CAPACITY;
    data_ = new (std::nothrow) uint8_t[capacity_];
    if (!data_) return reject(true);
    return true;
  }
  void consume(const uint8_t *bytes, size_t count, size_t freeHeap = SIZE_MAX,
               size_t maxBlock = SIZE_MAX) {
    if (!active_ || ready_) return;
    if (bundle_ && headerBytes_ < sizeof(header_)) {
      while (count && headerBytes_ < sizeof(header_)) {
        header_[headerBytes_++] = *bytes++; --count;
      }
      if (headerBytes_ < sizeof(header_)) return;
      sourceLength_ = uint16_t(header_[4]) << 8 | header_[5];
      const size_t targetLength = uint16_t(header_[6]) << 8 | header_[7];
      if (memcmp(header_, "ASB1", 4) || sourceLength_ < 8 || sourceLength_ > CAPACITY ||
          targetLength < 8 || targetLength > CAPACITY || sourceLength_ > BUNDLE_CAPACITY - sizeof(header_) - targetLength) {
        reject(false); return;
      }
      capacity_ = sourceLength_ + targetLength;
      // Called from the upload WRITE callback, after the HTTPUpload buffer and
      // headers exist. A status-page heap sample cannot safely admit a bundle.
      size_t available = 0;
      if (freeHeap >= HEAP_RESERVE + ALLOCATION_MARGIN && maxBlock >= ALLOCATION_MARGIN) {
        available = freeHeap - HEAP_RESERVE - ALLOCATION_MARGIN;
        const size_t contiguous = maxBlock - ALLOCATION_MARGIN;
        if (contiguous < available) available = contiguous;
      }
      bundleLimitSampled_ = true;
      // Include the eight wire-header bytes, which live outside the allocation.
      // Less than two minimal ASW headers cannot admit any legal bundle.
      lastBundleLimitBytes_ = available < 16 ? 0 :
        available >= BUNDLE_CAPACITY - sizeof(header_) ? BUNDLE_CAPACITY : available + sizeof(header_);
      if (capacity_ > available) { reject(true); return; }
      data_ = new (std::nothrow) uint8_t[capacity_];
      if (!data_) {
        // A failed allocation disproves the theoretical contiguous-block sample.
        lastBundleLimitBytes_ = 0;
        reject(true); return;
      }
    }
    if (!data_ || count > capacity_ - length_) { reject(false); return; }
    memcpy(data_ + length_, bytes, count); length_ += count;
  }
  bool finish() {
    if (!active_ || !data_) return false;
    if (bundle_) {
      if (length_ != capacity_ || !source_.validate(data_, sourceLength_) ||
          !target_.validate(data_ + sourceLength_, length_ - sourceLength_)) return reject(false);
    } else if (!target_.validate(data_, length_)) return reject(false);
    ready_ = true;
    return true;
  }
  void abort() {
    delete[] data_; data_ = nullptr;
    length_ = capacity_ = sourceLength_ = 0; headerBytes_ = 0;
    active_ = ready_ = allocationFailed_ = bundle_ = static_ = false;
    // Metrics survive release so status can report completed device work.
  }
  bool ready() const { return ready_; }
  bool allocated() const { return data_ != nullptr; }
  bool allocationFailed() const { return allocationFailed_; }
  bool isBundle() const { return bundle_; }
  uint32_t lastBundleLimitBytes() const { return lastBundleLimitBytes_; }
  uint32_t deviceShrinkMaxBytes() const {
    return bundleLimitSampled_ ? lastBundleLimitBytes_ : BUNDLE_CAPACITY;
  }
  uint32_t exitMillis() const { return exitMillis_; }
  uint8_t exitFrames() const { return exitFrames_; }
  uint32_t wipeMillis() const { return wipeMillis_; }
  static uint16_t scaledSize(uint8_t frame) {
    if (frame > 6) frame = 6;
    // Quadratic ease-in, even dimensions keep opposing margins identical.
    return 240 - ((uint16_t(frame) * frame + 1) / 2) * 2;
  }
  static uint16_t revealedColumns(uint32_t elapsed) {
    if (elapsed >= DURATION_MS) return 240;
    const uint64_t duration = DURATION_MS, remaining = DURATION_MS - elapsed;
    const uint64_t cube = duration * duration * duration;
    return 240 * (cube - remaining * remaining * remaining) / cube;
  }
  template <typename Display, typename Clock, typename Idle>
  void play(Display &display, Clock clock, Idle idle) {
    if (!ready_) return;
    exitMillis_ = wipeMillis_ = 0; exitFrames_ = 0;
    if (static_) {
      display.startWrite();
      for (uint16_t column = 0; column < 240; ++column) {
        target_.drawColumn(display, column, 0);
        if (column % 16 == 15) idle();
      }
      display.endWrite();
      return;
    }
    if (bundle_) {
      const uint32_t started = clock();
      uint8_t painted = 0;
      while (painted < 6) {
        const uint32_t elapsed = uint32_t(clock() - started);
        const uint8_t due = elapsed >= EXIT_MS ? 6 : 1 + elapsed * 5 / EXIT_MS;
        if (due <= painted) { idle(); continue; }
        source_.drawScaled(display, scaledSize(due), idle);
        painted = due; ++exitFrames_;
        // Slow rendering skips stale intermediate sizes. The final 204px page
        // is always drawn once, and its drawing time belongs to exitMillis.
      }
      exitMillis_ = uint32_t(clock() - started);
    }
    const uint32_t started = clock();
    uint32_t paintedAt = 0;
    uint16_t revealed = 0;
    while (revealed < 240) {
      const uint32_t elapsed = uint32_t(clock() - started);
      if (elapsed < DURATION_MS && elapsed - paintedAt < 8) { idle(); continue; }
      paintedAt = elapsed;
      const uint16_t target = revealedColumns(elapsed);
      display.startWrite();
      while (revealed < target) {
        target_.drawColumn(display, fromRight_ ? 239 - revealed : revealed, 0);
        ++revealed;
      }
      for (uint16_t edge = 0; edge < 5 && revealed + edge < 240; ++edge) {
        const uint16_t column = fromRight_ ? 239 - revealed - edge : revealed + edge;
        target_.drawColumn(display, column, uint8_t((5 - edge) * 3));
      }
      display.endWrite(); idle();
    }
    wipeMillis_ = uint32_t(clock() - started);
  }
 private:
  bool reject(bool memory) { abort(); allocationFailed_ = memory; return false; }
  uint8_t *data_ = nullptr;
  PreparedPage source_, target_;
  size_t length_ = 0, capacity_ = 0, sourceLength_ = 0;
  uint8_t header_[8] = {}, headerBytes_ = 0;
  uint32_t exitMillis_ = 0, wipeMillis_ = 0, lastBundleLimitBytes_ = 0;
  uint8_t exitFrames_ = 0;
  bool active_ = false, ready_ = false, fromRight_ = true, allocationFailed_ = false;
  bool bundle_ = false, static_ = false, bundleLimitSampled_ = false;
};
