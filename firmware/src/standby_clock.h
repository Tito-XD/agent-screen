#pragma once
#include <stdint.h>
#include <stddef.h>

// RAM-only holdover: advance on every loop, including across millis() rollover.
// A power cycle needs a fresh authenticated host time; never invent wall time.
class StandbyClock {
 public:
  void tick(uint32_t now) {
    uint32_t elapsed = now - sampledAt;
    sampledAt = now;
    if (!synced) return;
    uint64_t total = uint64_t(remainderMs) + elapsed;
    epoch += total / 1000;
    remainderMs = total % 1000;
  }

  bool sync(const char *seconds, const char *offset, uint32_t now) {
    int64_t utc = 0, zone = 0;
    if (!decimal(seconds, utc) || !decimal(offset, zone) ||
        utc < 1704067200LL || utc > 4102444799LL ||
        zone < -50400 || zone > 50400) return false;
    epoch = utc;
    utcOffset = zone;
    sampledAt = now;
    remainderMs = 0;
    synced = true;
    return true;
  }

  bool valid() const { return synced; }
  uint32_t localMinute() const { return uint32_t((epoch + utcOffset) / 60); }

 private:
  static bool decimal(const char *text, int64_t &value) {
    if (!text || !*text) return false;
    bool negative = *text == '-';
    if (negative) ++text;
    size_t count = 0;
    value = 0;
    for (; *text; ++text) {
      if (*text < '0' || *text > '9' || ++count > 10) return false;
      value = value * 10 + (*text - '0');
    }
    if (!count) return false;
    if (negative) value = -value;
    return true;
  }
  bool synced = false;
  uint32_t sampledAt = 0, remainderMs = 0;
  int64_t epoch = 0;
  int32_t utcOffset = 0;
};
