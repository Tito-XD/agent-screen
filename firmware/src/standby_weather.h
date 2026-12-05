#pragma once
#include <stdint.h>
#include <stddef.h>
#include <string.h>

// One bounded compressed panel in RAM. Never modifies the host's visible frame
// during upload, and never writes weather (or credentials) to flash.
class StandbyWeather {
 public:
  static constexpr size_t CAPACITY = 12288;
  void begin(uint32_t id) {
    ready_ = false;
    valid_ = true;
    length_ = 0;
    id_ = id;
  }
  void consume(const uint8_t *bytes, size_t count) {
    if (!valid_) return;
    if (count > CAPACITY - length_) { valid_ = false; return; }
    memcpy(data_ + length_, bytes, count);
    length_ += count;
  }
  bool finish() {
    ready_ = false;
    if (!valid_ || length_ < 16 || (length_ - 12) % 4 ||
        memcmp(data_, "ASR2", 4) || word(4) != 0 || word(6) != 152 ||
        word(8) != 240 || word(10) != 88) return false;
    uint32_t pixels = 0;
    for (size_t i = 12; i < length_; i += 4) {
      uint16_t count = word(i);
      if (!count || pixels + count > 240 * 88) return false;
      pixels += count;
    }
    ready_ = pixels == 240 * 88;
    return ready_;
  }
  void abort() { valid_ = false; ready_ = false; }
  bool ready() const { return ready_; }
  uint32_t id() const { return id_; }

  template <typename Display>
  void draw(Display &display) const {
    if (!ready_) return;
    display.startWrite();
    display.setAddrWindow(0, 152, 240, 88);
    for (size_t i = 12; i < length_; i += 4)
      display.pushColor(word(i + 2), word(i));
    display.endWrite();
  }

 private:
  uint16_t word(size_t at) const { return uint16_t(data_[at]) << 8 | data_[at + 1]; }
  uint8_t data_[CAPACITY];
  size_t length_ = 0;
  uint32_t id_ = 0;
  bool valid_ = false, ready_ = false;
};

inline bool standbyWeatherId(const char *text, uint32_t &result) {
  if (!text || !*text) return false;
  uint64_t value = 0;
  size_t length = 0;
  for (; *text; ++text) {
    if (*text < '0' || *text > '9' || ++length > 10) return false;
    value = value * 10 + (*text - '0');
    if (value > UINT32_MAX) return false;
  }
  result = uint32_t(value);
  return true;
}
