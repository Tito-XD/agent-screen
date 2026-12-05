#pragma once

// lfs types must be included by the caller. These callbacks never access flash.
inline int rejectLegacyProgram(const lfs_config *, lfs_block_t,
                               lfs_off_t, const void *, lfs_size_t) {
  return LFS_ERR_IO;
}
inline int rejectLegacyErase(const lfs_config *, lfs_block_t) {
  return LFS_ERR_IO;
}
inline void configureLegacyReadOnly(lfs_config &config) {
  config.prog = rejectLegacyProgram;
  config.erase = rejectLegacyErase;
}
