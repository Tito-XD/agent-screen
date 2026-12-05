//! Bounded playback of an officially exported, preprocessed RGBA pet atlas.
//! This module only reads local PNG/JSON assets; it never accesses BUG Clicker.
use anyhow::{ensure, Result};
use image::{codecs::png::PngDecoder, DynamicImage, ImageDecoder, Limits, RgbaImage};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::VecDeque,
    fs::{self, File},
    io::{Cursor, Read},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
    time::SystemTime,
};

const MAX_ENCODED_BYTES: usize = 8 * 1024 * 1024;
const MAX_MANIFEST_BYTES: usize = 16 * 1024;
const MAX_PIXEL_BYTES: u64 = 6 * 1024 * 1024;
const MAX_AXIS: u32 = 2048;
const MAX_FRAMES: u32 = 120;
// Keep the three library pets plus legacy standby warm during status polling.
const CACHE_ROOTS: usize = 4;

#[derive(Deserialize)]
struct Manifest {
    frame_width: u32,
    frame_height: u32,
    columns: u32,
    frame_ms: u32,
    frames: u32,
    #[serde(default)]
    name: Option<String>,
}

impl Manifest {
    fn dimensions(&self) -> Option<(u32, u32)> {
        if !(1..=240).contains(&self.frame_width)
            || !(1..=240).contains(&self.frame_height)
            || !(1..=16).contains(&self.columns)
            || !(1..=MAX_FRAMES).contains(&self.frames)
            || !(20..=10_000).contains(&self.frame_ms)
            || self.columns > self.frames
            || self.name.as_deref().is_some_and(|name| !valid_name(name))
        {
            return None;
        }
        let width = self.frame_width.checked_mul(self.columns)?;
        let height = self
            .frame_height
            .checked_mul(self.frames.div_ceil(self.columns))?;
        if width > MAX_AXIS
            || height > MAX_AXIS
            || u64::from(width) * u64::from(height) * 4 > MAX_PIXEL_BYTES
        {
            return None;
        }
        Some((width, height))
    }
}

struct Animation {
    frames: Vec<Arc<RgbaImage>>,
    frame_ms: u32,
    revision: String,
    name: Option<String>,
}

impl Animation {
    fn frame(&self, elapsed: f64) -> Arc<RgbaImage> {
        let count = self.frames.len();
        let elapsed = if elapsed.is_finite() && elapsed > 0. {
            elapsed
        } else {
            0.
        };
        let total_ms = self.frame_ms as f64 * count as f64;
        let phase_ms = elapsed.rem_euclid(total_ms / 1000.) * 1000.;
        // The tiny tolerance makes exact 100ms boundaries stable despite
        // binary floating point, without advancing a materially early tick.
        let index = ((phase_ms / self.frame_ms as f64 + 1e-9).floor() as usize).min(count - 1);
        self.frames[index].clone()
    }
}

#[derive(Clone, PartialEq, Eq)]
struct Stamp {
    bytes: u64,
    modified: SystemTime,
}

fn stamp(path: &Path) -> Option<Stamp> {
    let metadata = fs::metadata(path).ok()?;
    metadata.is_file().then_some(Stamp {
        bytes: metadata.len(),
        modified: metadata.modified().ok()?,
    })
}

#[derive(Clone, PartialEq, Eq)]
struct Fingerprint {
    atlas: Option<Stamp>,
    manifest: Option<Stamp>,
}

impl Fingerprint {
    fn read(directory: &Path) -> Self {
        Self {
            atlas: stamp(&directory.join("atlas.png")),
            manifest: stamp(&directory.join("manifest.json")),
        }
    }
}

struct Cached {
    directory: PathBuf,
    fingerprint: Fingerprint,
    animation: Option<Arc<Animation>>,
}

#[derive(Default)]
struct Cache {
    entries: VecDeque<Cached>,
}

impl Cache {
    fn get(&mut self, root: &Path) -> Option<Arc<Animation>> {
        if let Some(directory) = selected_id(root).and_then(|id| collection_directory(root, &id)) {
            if let Some(asset) = self.get_directory(&directory) {
                return Some(asset);
            }
        }
        self.get_directory(&root.join("pets/standby"))
    }

    fn get_directory(&mut self, directory: &Path) -> Option<Arc<Animation>> {
        let fingerprint = Fingerprint::read(directory);
        if let Some(index) = self
            .entries
            .iter()
            .position(|entry| entry.directory == directory)
        {
            let cached = self.entries.remove(index).unwrap();
            if cached.fingerprint == fingerprint {
                let animation = cached.animation.clone();
                self.entries.push_back(cached);
                return animation;
            }
        }
        let animation = load(directory, &fingerprint).map(Arc::new);
        self.entries.push_back(Cached {
            directory: directory.into(),
            fingerprint,
            animation: animation.clone(),
        });
        while self.entries.len() > CACHE_ROOTS {
            self.entries.pop_front();
        }
        animation
    }
}

fn read_bounded(path: &Path, limit: usize) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    File::open(path)
        .ok()?
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() <= limit).then_some(bytes)
}

fn load(directory: &Path, fingerprint: &Fingerprint) -> Option<Animation> {
    if fingerprint.atlas.as_ref()?.bytes > MAX_ENCODED_BYTES as u64
        || fingerprint.manifest.as_ref()?.bytes > MAX_MANIFEST_BYTES as u64
    {
        return None;
    }
    let manifest_bytes = read_bounded(&directory.join("manifest.json"), MAX_MANIFEST_BYTES)?;
    let manifest: Manifest = serde_json::from_slice(&manifest_bytes).ok()?;
    let dimensions = manifest.dimensions()?;
    let atlas_bytes = read_bounded(&directory.join("atlas.png"), MAX_ENCODED_BYTES)?;
    let mut decoder = PngDecoder::new(Cursor::new(&atlas_bytes)).ok()?;
    if decoder.dimensions() != dimensions || decoder.total_bytes() > MAX_PIXEL_BYTES {
        return None;
    }
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_AXIS);
    limits.max_image_height = Some(MAX_AXIS);
    limits.max_alloc = Some(MAX_PIXEL_BYTES);
    decoder.set_limits(limits).ok()?;
    let atlas = DynamicImage::from_decoder(decoder).ok()?.into_rgba8();
    let frames = (0..manifest.frames)
        .map(|index| {
            Arc::new(
                image::imageops::crop_imm(
                    &atlas,
                    index % manifest.columns * manifest.frame_width,
                    index / manifest.columns * manifest.frame_height,
                    manifest.frame_width,
                    manifest.frame_height,
                )
                .to_image(),
            )
        })
        .collect();
    let mut digest = Sha256::new();
    digest.update(&manifest_bytes);
    digest.update(&atlas_bytes);
    Some(Animation {
        frames,
        frame_ms: manifest.frame_ms,
        revision: hex::encode(digest.finalize()),
        name: manifest.name,
    })
}

fn cache() -> &'static Mutex<Cache> {
    static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(Cache::default()))
}

fn animation(root: &Path) -> Option<Arc<Animation>> {
    cache()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .get(root)
}

fn valid_id(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

fn valid_name(name: &str) -> bool {
    !name.trim().is_empty() && name.chars().count() <= 80 && !name.chars().any(char::is_control)
}

fn selected_id(root: &Path) -> Option<String> {
    let bytes = read_bounded(&root.join("runtime/pet-selection.json"), 4096)?;
    let selection: Value = serde_json::from_slice(&bytes).ok()?;
    let id = selection["id"].as_str()?;
    valid_id(id).then(|| id.to_owned())
}

// Collection entries and their asset files must be real local paths. In
// particular, an id or symlink must never escape into another user directory.
fn collection_directory(root: &Path, id: &str) -> Option<PathBuf> {
    if !valid_id(id) {
        return None;
    }
    let pets = root.join("pets");
    let collection = pets.join("collection");
    let directory = collection.join(id);
    for path in [&pets, &collection, &directory] {
        if !fs::symlink_metadata(path).ok()?.file_type().is_dir() {
            return None;
        }
    }
    for name in ["atlas.png", "manifest.json"] {
        if !fs::symlink_metadata(directory.join(name))
            .ok()?
            .file_type()
            .is_file()
        {
            return None;
        }
    }
    Some(directory)
}

/// The selectable library and its effective selection. Legacy standby playback
/// has a null selection because it does not identify a collection entry.
pub fn catalog(root: &Path) -> Value {
    let requested = selected_id(root);
    let mut ids: Vec<_> = fs::read_dir(root.join("pets/collection"))
        .into_iter()
        .flatten()
        .filter_map(|entry| entry.ok())
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|id| valid_id(id))
        .collect();
    ids.sort();
    let mut selected = None;
    let mut items = Vec::new();
    let mut cache = cache()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    for id in ids {
        let Some(directory) = collection_directory(root, &id) else {
            continue;
        };
        let Some(asset) = cache.get_directory(&directory) else {
            continue;
        };
        if requested.as_deref() == Some(&id) {
            selected = Some(id.clone());
        }
        let mut item = json!({"id":id,"name":asset.name.as_deref().unwrap_or(&id)});
        let preview = directory.join("preview.png");
        if fs::symlink_metadata(&preview).ok().is_some_and(|metadata| {
            metadata.file_type().is_file() && metadata.len() <= MAX_ENCODED_BYTES as u64
        }) {
            if let (Ok(path), Ok(parent)) = (preview.canonicalize(), directory.canonicalize()) {
                if path.parent() == Some(parent.as_path()) {
                    item["preview_path"] = json!(path);
                }
            }
        }
        items.push(item);
    }
    json!({"selected":selected,"items":items})
}

/// Validate before changing the pointer; failed selections leave it untouched.
/// This writes only the atomic runtime selection, never copies or alters assets.
pub fn select(root: &Path, id: &str) -> Result<Value> {
    ensure!(valid_id(id), "桌宠标识无效");
    let directory = collection_directory(root, id)
        .ok_or_else(|| anyhow::anyhow!("桌宠素材不存在或路径无效"))?;
    // Validate the current bytes even if an earlier rendering is cached.
    ensure!(
        load(&directory, &Fingerprint::read(&directory)).is_some(),
        "桌宠素材无效或过大"
    );
    crate::common::write_json(root.join("runtime/pet-selection.json"), &json!({"id":id}))?;
    Ok(catalog(root))
}

/// Whether the selected local pet asset is valid. Unchanged assets are decoded once;
/// missing or invalid assets also retain a negative cache entry until replaced.
pub fn available(root: &Path) -> bool {
    animation(root).is_some()
}

/// Stable content identity for page transitions; never includes animation time.
pub fn revision(root: &Path) -> Option<String> {
    animation(root).map(|asset| asset.revision.clone())
}

/// Select the current frame from monotonic elapsed seconds, without queuing
/// skipped frames. Pass zero when animation is disabled. No files are modified.
pub fn frame(root: &Path, elapsed: f64) -> Option<Arc<RgbaImage>> {
    animation(root).map(|asset| asset.frame(elapsed))
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;
    use serde_json::{json, Value};

    fn manifest() -> Value {
        json!({"frame_width":2,"frame_height":2,"columns":2,"frame_ms":100,"frames":3})
    }

    fn fixture(root: &Path) {
        let directory = root.join("pets/standby");
        fs::create_dir_all(&directory).unwrap();
        let atlas = RgbaImage::from_fn(4, 4, |x, y| {
            let cell = x / 2 + (y / 2) * 2;
            Rgba([
                cell as u8 * 50,
                x as u8,
                y as u8,
                if x % 2 == 0 { 0 } else { 127 },
            ])
        });
        atlas.save(directory.join("atlas.png")).unwrap();
        fs::write(
            directory.join("manifest.json"),
            serde_json::to_vec(&manifest()).unwrap(),
        )
        .unwrap();
    }

    fn collection_fixture(root: &Path, id: &str, name: &str, color: u8) -> PathBuf {
        let directory = root.join("pets/collection").join(id);
        fs::create_dir_all(&directory).unwrap();
        RgbaImage::from_pixel(2, 2, Rgba([color, 0, 0, 255]))
            .save(directory.join("atlas.png"))
            .unwrap();
        crate::common::write_json(
            directory.join("manifest.json"),
            &json!({
                "frame_width":2,"frame_height":2,"columns":1,"frame_ms":100,
                "frames":1,"name":name
            }),
        )
        .unwrap();
        directory
    }

    #[test]
    fn collection_selection_updates_rendering_without_copying_assets_or_settings() {
        let root = tempfile::tempdir().unwrap();
        fixture(root.path());
        let original = collection_fixture(root.path(), "original", "头头", 11);
        collection_fixture(root.path(), "nocard", "Nocard", 22);
        RgbaImage::new(240, 240)
            .save(original.join("preview.png"))
            .unwrap();
        let before = catalog(root.path());
        assert!(before["selected"].is_null());
        assert_eq!(before["items"].as_array().unwrap().len(), 2);
        let row = before["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["id"] == "original")
            .unwrap();
        assert_eq!(row["name"], "头头");
        assert_eq!(
            Path::new(row["preview_path"].as_str().unwrap()),
            original.join("preview.png").canonicalize().unwrap()
        );
        assert_eq!(row.as_object().unwrap().len(), 3);
        let legacy = revision(root.path()).unwrap();
        let selected = select(root.path(), "original").unwrap();
        assert_eq!(selected["selected"], "original");
        assert_eq!(frame(root.path(), 0.).unwrap().get_pixel(0, 0)[0], 11);
        let original_revision = revision(root.path()).unwrap();
        assert_ne!(legacy, original_revision);
        assert_eq!(select(root.path(), "nocard").unwrap()["selected"], "nocard");
        assert_eq!(frame(root.path(), 0.).unwrap().get_pixel(0, 0)[0], 22);
        assert_ne!(revision(root.path()).unwrap(), original_revision);
        assert_eq!(
            crate::common::read_json(root.path().join("runtime/pet-selection.json")),
            json!({"id":"nocard"})
        );
        assert_eq!(
            fs::read_dir(root.path().join("runtime")).unwrap().count(),
            1
        );
        assert!(original.join("atlas.png").is_file());
    }

    #[test]
    fn failed_selection_preserves_pointer_and_hides_invalid_library_assets() {
        let root = tempfile::tempdir().unwrap();
        collection_fixture(root.path(), "original", "头头", 11);
        select(root.path(), "original").unwrap();
        let pointer = root.path().join("runtime/pet-selection.json");
        let before = fs::read(&pointer).unwrap();
        let broken = collection_fixture(root.path(), "broken", "Broken", 22);
        fs::write(broken.join("atlas.png"), b"invalid PNG").unwrap();
        let huge = collection_fixture(root.path(), "huge", "Huge", 22);
        File::create(huge.join("atlas.png"))
            .unwrap()
            .set_len(MAX_ENCODED_BYTES as u64 + 1)
            .unwrap();
        collection_fixture(root.path(), "bad-name", "bad\nname", 22);
        for id in [
            "",
            "../standby",
            "/tmp/pet",
            "one/two",
            "..",
            "missing",
            "broken",
            "huge",
            "bad-name",
        ] {
            assert!(select(root.path(), id).is_err(), "{id}");
            assert_eq!(fs::read(&pointer).unwrap(), before);
        }
        let rows = catalog(root.path());
        assert_eq!(rows["selected"], "original");
        assert_eq!(rows["items"], json!([{"id":"original","name":"头头"}]));
    }

    #[test]
    fn missing_or_invalid_selection_falls_back_to_legacy_and_recovers() {
        let root = tempfile::tempdir().unwrap();
        fixture(root.path());
        let legacy = revision(root.path()).unwrap();
        let directory = collection_fixture(root.path(), "nocard", "Nocard", 22);
        select(root.path(), "nocard").unwrap();
        fs::remove_file(directory.join("atlas.png")).unwrap();
        assert_eq!(revision(root.path()).unwrap(), legacy);
        assert!(catalog(root.path())["selected"].is_null());
        collection_fixture(root.path(), "nocard", "Nocard", 22);
        assert_ne!(revision(root.path()).unwrap(), legacy);
        for bytes in [
            b"not json".as_slice(),
            br#"{"id":"../escape"}"#.as_slice(),
            br#"{"id":"missing"}"#.as_slice(),
        ] {
            fs::write(root.path().join("runtime/pet-selection.json"), bytes).unwrap();
            assert_eq!(revision(root.path()).unwrap(), legacy);
            assert!(catalog(root.path())["selected"].is_null());
        }
    }

    #[test]
    fn collection_rejects_symlink_entries_files_and_preview_escape() {
        use std::os::unix::fs::symlink;
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let directory = collection_fixture(root.path(), "original", "头头", 11);
        let external = collection_fixture(outside.path(), "external", "External", 22);
        symlink(&external, root.path().join("pets/collection/linked")).unwrap();
        symlink(external.join("atlas.png"), directory.join("preview.png")).unwrap();
        assert!(select(root.path(), "linked").is_err());
        let rows = catalog(root.path());
        assert_eq!(rows["items"], json!([{"id":"original","name":"头头"}]));
        fs::remove_file(directory.join("atlas.png")).unwrap();
        symlink(external.join("atlas.png"), directory.join("atlas.png")).unwrap();
        assert!(select(root.path(), "original").is_err());
        assert_eq!(catalog(root.path())["items"], json!([]));
    }

    #[test]
    fn cache_distinguishes_directories_with_identical_file_stamps() {
        let root = tempfile::tempdir().unwrap();
        let first = collection_fixture(root.path(), "first", "First", 11);
        let second = collection_fixture(root.path(), "second", "Other", 11);
        let fixed = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        for directory in [&first, &second] {
            for name in ["atlas.png", "manifest.json"] {
                File::open(directory.join(name))
                    .unwrap()
                    .set_times(fs::FileTimes::new().set_modified(fixed))
                    .unwrap();
            }
        }
        assert!(Fingerprint::read(&first) == Fingerprint::read(&second));
        let mut cache = Cache::default();
        let one = cache.get_directory(&first).unwrap();
        let two = cache.get_directory(&second).unwrap();
        assert_eq!(one.name.as_deref(), Some("First"));
        assert_eq!(two.name.as_deref(), Some("Other"));
        assert_ne!(one.revision, two.revision);
        assert!(Arc::ptr_eq(&one, &cache.get_directory(&first).unwrap()));
    }

    #[test]
    fn frames_preserve_alpha_row_order_and_loop_without_a_backlog() {
        let root = tempfile::tempdir().unwrap();
        fixture(root.path());
        let asset = Cache::default().get(root.path()).unwrap();
        for (at, color) in [
            (0., 0),
            (0.099, 0),
            (0.1, 50),
            (0.2, 100),
            (0.3, 0),
            (3.2, 100),
            (3.1, 50),
        ] {
            let frame = asset.frame(at);
            assert_eq!(frame.dimensions(), (2, 2));
            assert_eq!(frame.get_pixel(0, 0)[0], color);
            assert_eq!(frame.get_pixel(0, 0)[3], 0);
            assert_eq!(frame.get_pixel(1, 0)[3], 127);
        }
        for at in [-1., f64::NAN, f64::INFINITY] {
            assert_eq!(asset.frame(at).get_pixel(0, 0)[0], 0);
        }
        assert!(asset.frame(f64::MAX).width() == 2);
        assert!(Arc::ptr_eq(&asset.frame(0.1), &asset.frame(0.199)));
    }

    #[test]
    fn confirmed_export_layout_fits_and_frame_fifty_loops_at_five_seconds() {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("pets/standby");
        fs::create_dir_all(&directory).unwrap();
        let atlas = RgbaImage::from_fn(1600, 750, |x, y| {
            Rgba([(x / 160 + (y / 150) * 10) as u8, 0, 0, 128])
        });
        atlas.save(directory.join("atlas.png")).unwrap();
        fs::write(
            directory.join("manifest.json"),
            br#"{"frame_width":160,"frame_height":150,"columns":10,"frame_ms":100,"frames":50}"#,
        )
        .unwrap();
        let asset = Cache::default().get(root.path()).unwrap();
        assert_eq!(asset.frame(4.9).dimensions(), (160, 150));
        assert_eq!(asset.frame(4.9).get_pixel(0, 0).0, [49, 0, 0, 128]);
        assert_eq!(asset.frame(5.).get_pixel(0, 0)[0], 0);
        assert_eq!(
            asset.frames.iter().map(|f| f.as_raw().len()).sum::<usize>(),
            4_800_000
        );
    }

    #[test]
    fn cache_reuses_content_invalidates_replacements_and_bounds_roots() {
        let root = tempfile::tempdir().unwrap();
        fixture(root.path());
        let mut cache = Cache::default();
        let first = cache.get(root.path()).unwrap();
        assert!(Arc::ptr_eq(&first, &cache.get(root.path()).unwrap()));
        let mut updated = manifest();
        updated["frame_ms"] = json!(1000);
        fs::write(
            root.path().join("pets/standby/manifest.json"),
            serde_json::to_vec(&updated).unwrap(),
        )
        .unwrap();
        let changed = cache.get(root.path()).unwrap();
        assert_ne!(first.revision, changed.revision);
        assert_eq!(changed.frame(0.2).get_pixel(0, 0)[0], 0);
        fs::remove_file(root.path().join("pets/standby/atlas.png")).unwrap();
        assert!(cache.get(root.path()).is_none());
        for i in 0..4 {
            assert!(cache
                .get(&root.path().join(format!("absent-{i}")))
                .is_none());
        }
        assert_eq!(cache.entries.len(), CACHE_ROOTS);
    }

    #[test]
    fn missing_or_bad_assets_fall_back_and_recover_after_replacement() {
        let root = tempfile::tempdir().unwrap();
        let mut cache = Cache::default();
        assert!(cache.get(root.path()).is_none());
        fixture(root.path());
        assert!(cache.get(root.path()).is_some());
        let directory = root.path().join("pets/standby");
        for contents in [b"not json".as_slice(), b"{}".as_slice()] {
            fs::write(directory.join("manifest.json"), contents).unwrap();
            assert!(cache.get(root.path()).is_none());
            assert!(cache.get(root.path()).is_none());
        }
        fixture(root.path());
        fs::write(directory.join("atlas.png"), b"not a PNG").unwrap();
        assert!(cache.get(root.path()).is_none());
        fixture(root.path());
        assert!(available(root.path()));
        assert!(frame(root.path(), 0.).is_some());
        assert!(revision(root.path()).is_some());
    }

    #[test]
    fn malformed_dimensions_counts_and_delays_are_rejected_before_decoding() {
        for (field, value) in [
            ("frame_width", json!(0)),
            ("frame_height", json!(241)),
            ("columns", json!(0)),
            ("columns", json!(17)),
            ("frames", json!(0)),
            ("frames", json!(121)),
            ("frame_ms", json!(0)),
            ("frame_ms", json!(10001)),
            ("frame_ms", json!("100")),
            ("frames", json!(-1)),
        ] {
            let mut value_map = manifest();
            value_map[field] = value;
            let invalid = serde_json::from_value::<Manifest>(value_map)
                .ok()
                .and_then(|m| m.dimensions());
            assert!(invalid.is_none(), "{field}");
        }
        for value in [
            json!({"frame_width":240,"frame_height":240,"columns":16,"frame_ms":100,"frames":120}),
            json!({"frame_width":200,"frame_height":200,"columns":8,"frame_ms":100,"frames":48}),
        ] {
            assert!(serde_json::from_value::<Manifest>(value)
                .unwrap()
                .dimensions()
                .is_none());
        }
        let root = tempfile::tempdir().unwrap();
        fixture(root.path());
        RgbaImage::new(3, 4)
            .save(root.path().join("pets/standby/atlas.png"))
            .unwrap();
        assert!(Cache::default().get(root.path()).is_none());
    }

    #[test]
    fn encoded_file_budgets_reject_oversized_assets() {
        let root = tempfile::tempdir().unwrap();
        fixture(root.path());
        let directory = root.path().join("pets/standby");
        File::create(directory.join("atlas.png"))
            .unwrap()
            .set_len(MAX_ENCODED_BYTES as u64 + 1)
            .unwrap();
        assert!(Cache::default().get(root.path()).is_none());
        fixture(root.path());
        File::create(directory.join("manifest.json"))
            .unwrap()
            .set_len(MAX_MANIFEST_BYTES as u64 + 1)
            .unwrap();
        assert!(Cache::default().get(root.path()).is_none());
    }
}
