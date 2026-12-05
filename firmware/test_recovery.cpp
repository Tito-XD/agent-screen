#include <cassert>
#include <cstring>
#include <iostream>
#include <string>
#include <vector>
extern "C" {
#include "lfs.h"
}
#include "src/read_only_lfs.h"
#include "src/legacy_credentials.h"

static std::vector<uint8_t> flash(0x2FA000, 0xff);
static int readFlash(const lfs_config *c, lfs_block_t b, lfs_off_t off, void *out, lfs_size_t n) {
  size_t pos = size_t(b) * c->block_size + off;
  assert(pos + n <= flash.size()); std::memcpy(out, flash.data() + pos, n); return 0;
}
static int seedProgram(const lfs_config *c, lfs_block_t b, lfs_off_t off, const void *data, lfs_size_t n) {
  size_t pos = size_t(b) * c->block_size + off;
  assert(pos + n <= flash.size()); std::memcpy(flash.data() + pos, data, n); return 0;
}
static int seedErase(const lfs_config *c, lfs_block_t b) {
  std::memset(flash.data() + size_t(b) * c->block_size, 0xff, c->block_size); return 0;
}
static int syncFlash(const lfs_config *) { return 0; }

static bool parse(const std::string &data) {
  StaticJsonDocument<384> doc;
  char ssid[33] = {}, password[65] = {};
  return !deserializeJson(doc, data) && extractLegacyCredentials(doc.as<JsonVariantConst>(), ssid, password);
}

int main() {
  lfs_config config{};
  config.read = readFlash; config.prog = seedProgram; config.erase = seedErase; config.sync = syncFlash;
  config.read_size = 64; config.prog_size = 64; config.block_size = 8192;
  config.block_count = flash.size() / config.block_size; config.block_cycles = 16;
  config.cache_size = 64; config.lookahead_size = 64;
  lfs_t fs{}; lfs_file_t file{};
  assert(lfs_format(&fs, &config) == 0); assert(lfs_mount(&fs, &config) == 0);
  assert(lfs_file_open(&fs, &file, "/config.json", LFS_O_WRONLY | LFS_O_CREAT) == 0);
  const char json[] = "{\"a\":\"fixture-wifi\",\"p\":\"fixture-password\"}";
  assert(lfs_file_write(&fs, &file, json, sizeof(json) - 1) == sizeof(json) - 1);
  assert(lfs_file_close(&fs, &file) == 0); assert(lfs_unmount(&fs) == 0);
  auto original = flash;

  configureLegacyReadOnly(config);  // Exact production callback wiring.
  assert(config.prog == rejectLegacyProgram && config.erase == rejectLegacyErase);
  assert(lfs_mount(&fs, &config) == 0);
  assert(lfs_file_open(&fs, &file, "/config.json", LFS_O_RDONLY) == 0);
  char output[128] = {};
  assert(lfs_file_read(&fs, &file, output, sizeof(output)) == sizeof(json) - 1);
  assert(parse(output)); assert(lfs_file_close(&fs, &file) == 0);
  assert(flash == original);
  assert(lfs_mkdir(&fs, "/forbidden") < 0); assert(flash == original);
  assert(lfs_unmount(&fs) == 0);
  assert(lfs_format(&fs, &config) < 0); assert(flash == original);

  // Damaged/empty source images cannot trigger formatting or silent repair.
  std::fill(flash.begin(), flash.begin() + 128, 0);
  std::fill(flash.begin() + 8192, flash.begin() + 8192 + 128, 0);
  auto damaged = flash;
  int mounted = lfs_mount(&fs, &config);
  if (!mounted) lfs_unmount(&fs);
  assert(flash == damaged);
  std::fill(flash.begin(), flash.end(), 0xff); auto empty = flash;
  assert(lfs_mount(&fs, &config) < 0); assert(flash == empty);

  assert(parse("{\"a\":\"wifi\",\"p\":\"\"}"));
  assert(!parse("{\"a\":\"wifi\",\"b\":\"wrong-key\"}"));
  assert(!parse("{\"a\":3,\"p\":\"pw\"}"));
  assert(!parse("{\"a\":\"wifi\",\"p\":null}"));
  assert(!parse("{\"a\":\"\",\"p\":\"pw\"}"));
  assert(!parse("{\"a\":\"a\\u0000b\",\"p\":\"pw\"}"));
  assert(!parse("{\"a\":\"" + std::string(33, 'a') + "\",\"p\":\"pw\"}"));
  assert(!parse("{\"a\":\"wifi\",\"p\":\"" + std::string(65, 'p') + "\"}"));
  assert(parse("{\"a\":\"" + std::string(32, 'a') + "\",\"p\":\"" + std::string(64, 'b') + "\"}"));
  std::cout << "Recovery: real LittleFS read passed; mutation/format blocked; damaged/empty images unchanged; credential schema tests passed\n";
}
