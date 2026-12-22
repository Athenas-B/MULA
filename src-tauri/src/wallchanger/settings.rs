//! Wall Changer configuration (`settings.json`, edited by the user) and runtime state
//! (`state.json`, written only by the wallpaper service). They are separate types and files, so
//! saving settings can never roll back queue positions, statistics or the image cache.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::util::{JsonFormat, JsonStore};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub enum RotationMode {
    #[default]
    Random,
    Sequence,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub enum PictureSizeHandling {
    #[default]
    Allow,
    Avoid,
    UseOnlyAsLastResort,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub enum ScalingMode {
    #[default]
    Fill,
    FitInsideScreen,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub enum PictureNameOverlayTextMode {
    #[default]
    FileNameWithoutExtension,
    FileName,
    FolderAndFileName,
    FullPath,
}

/// Which Wallhaven content ratings a source asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Purity {
    #[serde(default)]
    pub sfw: bool,
    #[serde(default)]
    pub sketchy: bool,
    #[serde(default)]
    pub nsfw: bool,
}

impl Default for Purity {
    fn default() -> Self {
        Self { sfw: true, sketchy: true, nsfw: false }
    }
}

impl Purity {
    /// Wallhaven's `purity` query parameter, e.g. `"110"`.
    pub fn as_param(&self) -> String {
        [self.sfw, self.sketchy, self.nsfw].iter().map(|on| if *on { '1' } else { '0' }).collect()
    }

    /// Reads the old `"110"`-style purity string; anything else than three `0`/`1` flags was
    /// treated as the default.
    fn from_legacy(flags: &str) -> Self {
        let flags = flags.trim().as_bytes();
        match flags {
            [sfw, sketchy, nsfw] if flags.iter().all(|f| matches!(f, b'0' | b'1')) => {
                Self { sfw: *sfw == b'1', sketchy: *sketchy == b'1', nsfw: *nsfw == b'1' }
            }
            _ => Self::default(),
        }
    }

    /// At least one rating must be selected; fall back to SFW.
    fn normalized(self) -> Self {
        if self.sfw || self.sketchy || self.nsfw {
            self
        } else {
            Self { sfw: true, ..self }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SourceKind {
    /// A local folder of images.
    Folder {
        #[serde(default = "default_true")]
        include_subfolders: bool,
    },
    /// A Wallhaven search page or `/api/v1/search` URL.
    Wallhaven {
        /// Result pages to fetch; 0 means all of them.
        #[serde(default = "default_wallhaven_page_limit")]
        page_limit: i32,
        #[serde(default)]
        purity: Purity,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "serde_json::Value")]
pub struct Source {
    pub path: String,
    pub enabled: bool,
    pub level: i32,
    #[serde(flatten)]
    pub kind: SourceKind,
}

/// Sources with a `kind` are read as [`TaggedSource`]; sources without one were written before
/// sources were tagged and are read as [`LegacySource`]. Saving always writes the tagged form.
impl TryFrom<serde_json::Value> for Source {
    type Error = serde_json::Error;

    fn try_from(value: serde_json::Value) -> Result<Self, Self::Error> {
        if value.get("kind").is_some() {
            serde_json::from_value::<TaggedSource>(value).map(Into::into)
        } else {
            serde_json::from_value::<LegacySource>(value).map(Into::into)
        }
    }
}

/// The stored form of [`Source`].
#[derive(Deserialize)]
struct TaggedSource {
    #[serde(default)]
    path: String,
    #[serde(default = "default_true")]
    enabled: bool,
    #[serde(default = "default_level")]
    level: i32,
    #[serde(flatten)]
    kind: SourceKind,
}

impl From<TaggedSource> for Source {
    fn from(s: TaggedSource) -> Self {
        Self { path: s.path, enabled: s.enabled, level: s.level, kind: s.kind }
    }
}

/// A source as stored before sources were tagged by `kind`: every source had every option, and
/// a wallhaven.cc http(s) URL made it a Wallhaven source.
#[derive(Deserialize)]
struct LegacySource {
    #[serde(default)]
    path: String,
    #[serde(default = "default_true")]
    enabled: bool,
    #[serde(default = "default_true")]
    include_subfolders: bool,
    #[serde(default = "default_level")]
    level: i32,
    #[serde(default = "default_wallhaven_page_limit")]
    wallhaven_page_limit: i32,
    /// Three `0`/`1` flags for SFW, sketchy and NSFW, e.g. `"110"`.
    #[serde(default)]
    wallhaven_purity: String,
}

impl From<LegacySource> for Source {
    fn from(s: LegacySource) -> Self {
        let lower = s.path.trim().to_lowercase();
        let is_wallhaven = (lower.starts_with("http://") || lower.starts_with("https://")) && lower.contains("wallhaven.cc");
        let kind = if is_wallhaven {
            SourceKind::Wallhaven { page_limit: s.wallhaven_page_limit, purity: Purity::from_legacy(&s.wallhaven_purity) }
        } else {
            SourceKind::Folder { include_subfolders: s.include_subfolders }
        };
        Self { path: s.path, enabled: s.enabled, level: s.level, kind }
    }
}

#[cfg(test)]
impl Source {
    pub fn folder(path: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            enabled: true,
            level: default_level(),
            kind: SourceKind::Folder { include_subfolders: true },
        }
    }

    pub fn wallhaven(url: impl Into<String>) -> Self {
        Self {
            path: url.into(),
            enabled: true,
            level: default_level(),
            kind: SourceKind::Wallhaven { page_limit: default_wallhaven_page_limit(), purity: Purity::default() },
        }
    }
}

/// User-editable configuration, stored in `settings.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    #[serde(default)]
    pub source_folders: Vec<Source>,
    #[serde(default)]
    pub use_random_source_order: bool,
    #[serde(default = "default_interval")]
    pub interval_minutes: i32,
    #[serde(default)]
    pub rotation_mode: RotationMode,
    #[serde(default = "default_max_level")]
    pub maximum_source_level: i32,
    #[serde(default = "default_true")]
    pub use_separate_monitor_queues: bool,
    #[serde(default)]
    pub keep_image_in_single_monitor_queue: bool,
    #[serde(default)]
    pub too_small_picture_handling: PictureSizeHandling,
    #[serde(default)]
    pub too_large_picture_handling: PictureSizeHandling,
    #[serde(default)]
    pub scaling_mode: ScalingMode,
    #[serde(default = "default_black")]
    pub background_color_argb: i32,
    #[serde(default)]
    pub show_picture_name_overlay: bool,
    #[serde(default)]
    pub picture_name_overlay_text_mode: PictureNameOverlayTextMode,
    #[serde(default = "default_font_size")]
    pub picture_name_overlay_font_size: i32,
    #[serde(default = "default_white")]
    pub picture_name_overlay_text_color_argb: i32,
    #[serde(default)]
    pub picture_name_overlay_offset_x: i32,
    #[serde(default)]
    pub picture_name_overlay_offset_y: i32,
    #[serde(default = "default_true")]
    pub picture_name_overlay_use_backdrop: bool,
    #[serde(default = "default_true")]
    pub disable_windows_slideshow_when_running: bool,
    #[serde(default)]
    pub change_on_start: bool,
    #[serde(default)]
    pub change_one_monitor_per_interval: bool,
    #[serde(default = "default_true")]
    pub enable_wallpaper_fade_transition: bool,
    #[serde(default = "default_fade_duration")]
    pub wallpaper_fade_duration_ms: i32,
    #[serde(default = "default_fade_steps")]
    pub wallpaper_fade_steps: i32,
    #[serde(default = "default_true")]
    pub show_wallpaper_change_notifications: bool,
    /// Sent to Wallhaven when non-empty (required for NSFW results).
    #[serde(default)]
    pub wallhaven_api_key: String,
    /// Only in files written while the API key had its own on/off switch: `Some(false)` means a
    /// stored key was switched off. [`normalize`] applies it once, on load; it is never written.
    #[serde(default, skip_serializing)]
    pub(super) use_wallhaven_api_key: Option<bool>,
}

impl Default for Settings {
    fn default() -> Self {
        // Deserializing "{}" applies every per-field `#[serde(default = "...")]`.
        serde_json::from_str("{}").expect("all settings fields have defaults")
    }
}

/// Where a queue's rotation is. The queue itself (which images, in what order) is rebuilt from
/// the sources every time, so only the place in it is remembered.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct QueueState {
    #[serde(default)]
    pub queue_key: String,
    /// The image shown last; Sequence mode continues with the one after it.
    #[serde(default)]
    pub last_image_path: String,
    /// Where that image was in the queue: the place to continue from if it is gone.
    #[serde(default)]
    pub last_index: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ImageCacheEntry {
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub length: i64,
    /// Last modification time, in seconds since the Unix epoch.
    #[serde(default)]
    pub modified_secs: i64,
    #[serde(default)]
    pub width: i32,
    #[serde(default)]
    pub height: i32,
}

/// State the wallpaper service maintains, stored in `state.json`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RuntimeState {
    #[serde(default)]
    pub next_monitor_change_index: i32,
    #[serde(default)]
    pub queue_states: Vec<QueueState>,
    /// How often each image was shown, by path (kept for a history view; nothing reads it yet).
    #[serde(default)]
    pub show_counts: std::collections::BTreeMap<String, u64>,
}

fn default_true() -> bool { true }
fn default_level() -> i32 { 5 }
fn default_interval() -> i32 { 30 }
fn default_max_level() -> i32 { 10 }
fn default_wallhaven_page_limit() -> i32 { 1 }
fn default_black() -> i32 { 0xFF000000u32 as i32 }
fn default_white() -> i32 { 0xFFFFFFFFu32 as i32 }
fn default_font_size() -> i32 { 28 }
fn default_fade_duration() -> i32 { 600 }
fn default_fade_steps() -> i32 { 12 }

static SETTINGS: JsonStore<Settings> = JsonStore::new("wallchanger/settings.json", JsonFormat::Pretty, normalize);
/// Compact: the show counts hold one entry per image shown so far.
static STATE: JsonStore<RuntimeState> = JsonStore::new("wallchanger/state.json", JsonFormat::Compact, |_| {});
/// The sizes of the images in the sources, so files aren't opened again on every scan. Kept
/// apart from the state: it is large (one entry per image) and only changes when files do.
static IMAGE_CACHE: JsonStore<Vec<ImageCacheEntry>> = JsonStore::new("wallchanger/image_cache.json", JsonFormat::Compact, |_| {});
static SERVICE: JsonStore<ServiceFlag> = JsonStore::new("wallchanger/service.json", JsonFormat::Pretty, |_| {});

/// Bumped on every settings change (while the store is locked), so the UI can ignore responses
/// and events that are older than what it already shows.
static REVISION: AtomicU64 = AtomicU64::new(0);

/// Settings together with the revision they belong to.
#[derive(Debug, Clone, Serialize)]
pub struct Versioned {
    pub revision: u64,
    pub settings: Settings,
}

pub fn config_dir() -> Result<PathBuf, String> {
    crate::util::mula_path("wallchanger")
}

pub fn load() -> Result<Settings, String> {
    SETTINGS.get()
}

/// The current settings and their revision.
pub fn load_versioned() -> Result<Versioned, String> {
    SETTINGS.read(|settings| Versioned { revision: REVISION.load(Ordering::SeqCst), settings: settings.clone() })
}

/// Changes the settings through `f`, normalizes and saves them, without racing other writers.
/// Callers outside this module go through [`super::update_settings`], which also notifies.
pub(super) fn update(f: impl FnOnce(&mut Settings)) -> Result<Versioned, String> {
    SETTINGS.update(|settings| {
        f(settings);
        normalize(settings);
        Ok(versioned(settings))
    })
}

/// Applies a partial update: each top-level key of `patch` replaces that setting.
pub(super) fn update_with_patch(patch: serde_json::Value) -> Result<Versioned, String> {
    SETTINGS.update(|settings| {
        *settings = apply_patch(settings, patch)?;
        Ok(versioned(settings))
    })
}

fn versioned(settings: &Settings) -> Versioned {
    Versioned { revision: REVISION.fetch_add(1, Ordering::SeqCst) + 1, settings: settings.clone() }
}

fn apply_patch(settings: &Settings, patch: serde_json::Value) -> Result<Settings, String> {
    let serde_json::Value::Object(patch) = patch else {
        return Err("A settings update must be a JSON object".to_string());
    };
    let mut value = serde_json::to_value(settings).map_err(|e| e.to_string())?;
    let fields = value.as_object_mut().expect("settings serialize to an object");
    for (key, field) in patch {
        if !fields.contains_key(&key) {
            return Err(format!("Unknown setting: {key}"));
        }
        fields.insert(key, field);
    }
    let mut next: Settings = serde_json::from_value(value).map_err(|e| format!("Invalid settings: {e}"))?;
    normalize(&mut next);
    Ok(next)
}

pub fn load_state() -> Result<RuntimeState, String> {
    STATE.get()
}

/// Stores the state a wallpaper change produced.
pub fn save_state(state: RuntimeState) -> Result<(), String> {
    STATE.set(state)
}

pub fn load_image_cache() -> Result<Vec<ImageCacheEntry>, String> {
    IMAGE_CACHE.get()
}

/// Stores the image size cache a scan produced; the file is only written when it changed.
pub fn save_image_cache(entries: &[ImageCacheEntry]) -> Result<(), String> {
    if IMAGE_CACHE.read(|cached| cached == entries)? {
        return Ok(());
    }
    IMAGE_CACHE.set(entries.to_vec())
}

/// Whether the interval service is switched on; stored on its own in `service.json`.
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
struct ServiceFlag {
    #[serde(default)]
    running: bool,
}

pub fn service_running() -> bool {
    SERVICE.read(|flag| flag.running).unwrap_or(false)
}

pub fn set_service_running(running: bool) -> Result<(), String> {
    SERVICE.set(ServiceFlag { running })
}

fn normalize(settings: &mut Settings) {
    settings.interval_minutes = settings.interval_minutes.clamp(1, 1440);
    settings.maximum_source_level = settings.maximum_source_level.clamp(1, 10);
    settings.wallhaven_api_key = settings.wallhaven_api_key.trim().to_string();
    if settings.use_wallhaven_api_key.take() == Some(false) {
        // The key is now sent whenever it is set, so a switched-off key must go.
        settings.wallhaven_api_key.clear();
    }

    for source in &mut settings.source_folders {
        source.path = source.path.trim().to_string();
        source.level = source.level.clamp(1, 10);
        if let SourceKind::Wallhaven { page_limit, purity } = &mut source.kind {
            *page_limit = (*page_limit).max(0);
            *purity = purity.normalized();
        }
    }
    settings.source_folders.retain(|s| !s.path.is_empty());

    settings.picture_name_overlay_font_size = settings.picture_name_overlay_font_size.max(1);
    settings.wallpaper_fade_duration_ms = settings.wallpaper_fade_duration_ms.max(0);
    settings.wallpaper_fade_steps = settings.wallpaper_fade_steps.max(1);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_the_documented_values() {
        let s = Settings::default();
        assert_eq!(s.interval_minutes, 30);
        assert_eq!(s.maximum_source_level, 10);
        assert_eq!(s.picture_name_overlay_font_size, 28);
        assert_eq!(s.wallpaper_fade_duration_ms, 600);
        assert_eq!(s.wallpaper_fade_steps, 12);
        assert_eq!(s.background_color_argb as u32, 0xFF00_0000);
        assert_eq!(s.picture_name_overlay_text_color_argb as u32, 0xFFFF_FFFF);
        assert!(s.use_separate_monitor_queues && s.enable_wallpaper_fade_transition);
        assert!(s.disable_windows_slideshow_when_running);
        assert_eq!(s.rotation_mode, RotationMode::Random);
        assert_eq!(s.scaling_mode, ScalingMode::Fill);
        assert!(s.source_folders.is_empty());
    }

    #[test]
    fn sources_are_tagged_by_kind() {
        let folder = serde_json::to_value(Source::folder("C:/Pics")).unwrap();
        assert_eq!(folder["kind"], "folder");
        assert_eq!(folder["include_subfolders"], true);
        assert_eq!(folder["level"], 5);

        let wallhaven = serde_json::to_value(Source::wallhaven("https://wallhaven.cc/search?q=x")).unwrap();
        assert_eq!(wallhaven["kind"], "wallhaven");
        assert_eq!(wallhaven["page_limit"], 1);
        assert_eq!(wallhaven["purity"], serde_json::json!({ "sfw": true, "sketchy": true, "nsfw": false }));

        let parsed: Source = serde_json::from_value(serde_json::json!({ "path": "x", "kind": "wallhaven" })).unwrap();
        assert_eq!(parsed.kind, SourceKind::Wallhaven { page_limit: 1, purity: Purity::default() });
        assert!(serde_json::from_value::<Source>(serde_json::json!({ "path": "x", "kind": "ftp" })).is_err());
    }

    #[test]
    fn purity_maps_to_the_wallhaven_parameter() {
        assert_eq!(Purity::default().as_param(), "110");
        assert_eq!(Purity { sfw: false, sketchy: false, nsfw: true }.as_param(), "001");
        assert_eq!(Purity { sfw: false, sketchy: false, nsfw: false }.normalized().as_param(), "100");
    }

    #[test]
    fn enums_use_the_pascal_case_names_the_ui_sends() {
        let s: Settings = serde_json::from_str(r#"{"rotation_mode": "Sequence", "scaling_mode": "FitInsideScreen"}"#).unwrap();
        assert_eq!(s.rotation_mode, RotationMode::Sequence);
        assert_eq!(serde_json::to_value(&s).unwrap()["scaling_mode"], "FitInsideScreen");
        assert!(serde_json::from_str::<Settings>(r#"{"rotation_mode": "sequence"}"#).is_err());
    }

    #[test]
    fn numeric_settings_are_clamped_into_range() {
        let mut s = Settings {
            interval_minutes: 0,
            maximum_source_level: 42,
            picture_name_overlay_font_size: -3,
            wallpaper_fade_duration_ms: -1,
            wallpaper_fade_steps: 0,
            ..Settings::default()
        };
        normalize(&mut s);
        assert_eq!(
            (s.interval_minutes, s.maximum_source_level, s.picture_name_overlay_font_size),
            (1, 10, 1)
        );
        assert_eq!((s.wallpaper_fade_duration_ms, s.wallpaper_fade_steps), (0, 1));

        s.interval_minutes = 99_999;
        s.maximum_source_level = 0;
        normalize(&mut s);
        assert_eq!((s.interval_minutes, s.maximum_source_level), (1440, 1));
    }

    #[test]
    fn sources_are_trimmed_clamped_and_empty_ones_dropped() {
        let mut url = Source::wallhaven("  https://wallhaven.cc/search?q=x  ");
        url.level = 99;
        url.kind = SourceKind::Wallhaven { page_limit: -4, purity: Purity { sfw: false, sketchy: false, nsfw: false } };
        let mut s = Settings { source_folders: vec![url, Source::folder("   ")], ..Settings::default() };
        normalize(&mut s);

        assert_eq!(s.source_folders.len(), 1);
        let source = &s.source_folders[0];
        assert_eq!((source.path.as_str(), source.level), ("https://wallhaven.cc/search?q=x", 10));
        assert_eq!(source.kind, SourceKind::Wallhaven { page_limit: 0, purity: Purity { sfw: true, sketchy: false, nsfw: false } });
    }

    #[test]
    fn the_api_key_is_trimmed() {
        let mut s = Settings { wallhaven_api_key: "  KEY  ".into(), ..Settings::default() };
        normalize(&mut s);
        assert_eq!(s.wallhaven_api_key, "KEY");
    }

    #[test]
    fn patches_replace_only_the_given_settings_and_are_normalized() {
        let base = Settings { interval_minutes: 15, ..Settings::default() };
        let next = apply_patch(&base, serde_json::json!({ "maximum_source_level": 99, "rotation_mode": "Sequence" })).unwrap();
        assert_eq!(next.interval_minutes, 15, "untouched settings keep their value");
        assert_eq!(next.maximum_source_level, 10, "patched values are normalized");
        assert_eq!(next.rotation_mode, RotationMode::Sequence);

        let sources = apply_patch(&base, serde_json::json!({ "source_folders": [{ "path": "C:/x", "kind": "folder" }] })).unwrap();
        assert_eq!(sources.source_folders, vec![Source::folder("C:/x")]);
    }

    #[test]
    fn invalid_patches_are_rejected() {
        let base = Settings::default();
        assert!(apply_patch(&base, serde_json::json!({ "no_such_setting": 1 })).unwrap_err().contains("Unknown setting"));
        assert!(apply_patch(&base, serde_json::json!({ "interval_minutes": "soon" })).is_err());
        assert!(apply_patch(&base, serde_json::json!([1, 2])).is_err());
    }

    /// A `settings.json` as written before sources were tagged by `kind` (trimmed from a real
    /// one), runtime state and the API key switch included.
    const OLD_SETTINGS: &str = r#"{
      "source_folders": [
        { "path": "https://wallhaven.cc/search?q=id%3A276", "enabled": true, "include_subfolders": false, "level": 5, "wallhaven_page_limit": 10, "wallhaven_purity": "111" },
        { "path": "D:\\Pictures\\Wallpapers", "enabled": false, "include_subfolders": false, "level": 3, "wallhaven_page_limit": 1, "wallhaven_purity": "" }
      ],
      "use_random_source_order": true,
      "interval_minutes": 45,
      "rotation_mode": "Sequence",
      "include_subfolders": false,
      "maximum_source_level": 7,
      "use_separate_monitor_queues": false,
      "keep_image_in_single_monitor_queue": true,
      "too_small_picture_handling": "Avoid",
      "too_large_picture_handling": "UseOnlyAsLastResort",
      "scaling_mode": "FitInsideScreen",
      "background_color_argb": -16777216,
      "show_picture_name_overlay": true,
      "picture_name_overlay_text_mode": "FolderAndFileName",
      "picture_name_overlay_font_size": 14,
      "picture_name_overlay_text_color_argb": -16777216,
      "picture_name_overlay_offset_x": 3,
      "picture_name_overlay_offset_y": -2,
      "picture_name_overlay_use_backdrop": false,
      "disable_windows_slideshow_when_running": false,
      "change_service_running": false,
      "change_on_start": true,
      "change_one_monitor_per_interval": true,
      "next_monitor_change_index": 1,
      "enable_wallpaper_fade_transition": false,
      "wallpaper_fade_duration_ms": 0,
      "wallpaper_fade_steps": 1,
      "show_wallpaper_change_notifications": false,
      "use_wallhaven_api_key": false,
      "wallhaven_api_key": "SWITCHED-OFF",
      "sequence_offset": 0,
      "queue_states": [{ "queue_key": "monitor:1", "last_image_path": "C:\\a.jpg", "next_image_path": "", "next_index": 0, "rotation_mode": "Random" }],
      "image_cache_entries": [{ "path": "C:\\a.jpg", "length": 1, "last_write_utc": "2026-08-28T07:17:06+00:00", "width": 1, "height": 1 }],
      "image_show_stats": [{ "path": "C:\\a.jpg", "shown_count": 1 }]
    }"#;

    #[test]
    fn settings_written_before_sources_had_a_kind_still_load() {
        let dir = crate::test_support::TempDir::new("settings_legacy");
        let path = dir.join("settings.json");
        std::fs::write(&path, OLD_SETTINGS).unwrap();
        let store = JsonStore::<Settings>::at(path.clone(), JsonFormat::Pretty, normalize);
        let s = store.get().unwrap();

        assert!(path.exists() && !dir.join("settings.json.bak").exists(), "the old file is kept in place");
        assert_eq!(
            s.source_folders,
            vec![
                Source {
                    path: "https://wallhaven.cc/search?q=id%3A276".into(),
                    enabled: true,
                    level: 5,
                    kind: SourceKind::Wallhaven { page_limit: 10, purity: Purity { sfw: true, sketchy: true, nsfw: true } },
                },
                Source {
                    path: r"D:\Pictures\Wallpapers".into(),
                    enabled: false,
                    level: 3,
                    kind: SourceKind::Folder { include_subfolders: false },
                },
            ]
        );
        let expected = Settings {
            source_folders: s.source_folders.clone(),
            use_random_source_order: true,
            interval_minutes: 45,
            rotation_mode: RotationMode::Sequence,
            maximum_source_level: 7,
            use_separate_monitor_queues: false,
            keep_image_in_single_monitor_queue: true,
            too_small_picture_handling: PictureSizeHandling::Avoid,
            too_large_picture_handling: PictureSizeHandling::UseOnlyAsLastResort,
            scaling_mode: ScalingMode::FitInsideScreen,
            background_color_argb: 0xFF00_0000u32 as i32,
            show_picture_name_overlay: true,
            picture_name_overlay_text_mode: PictureNameOverlayTextMode::FolderAndFileName,
            picture_name_overlay_font_size: 14,
            picture_name_overlay_text_color_argb: 0xFF00_0000u32 as i32,
            picture_name_overlay_offset_x: 3,
            picture_name_overlay_offset_y: -2,
            picture_name_overlay_use_backdrop: false,
            disable_windows_slideshow_when_running: false,
            change_on_start: true,
            change_one_monitor_per_interval: true,
            enable_wallpaper_fade_transition: false,
            wallpaper_fade_duration_ms: 0,
            wallpaper_fade_steps: 1,
            show_wallpaper_change_notifications: false,
            wallhaven_api_key: String::new(),
            use_wallhaven_api_key: None,
        };
        assert_eq!(s, expected, "every setting is kept; the switched-off API key is dropped");

        // The next save writes the current format, which reads back unchanged.
        store.update(|_| Ok(())).unwrap();
        let saved: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(saved["source_folders"][0]["kind"], "wallhaven");
        assert_eq!(saved["source_folders"][1]["kind"], "folder");
        assert!(saved.get("use_wallhaven_api_key").is_none() && saved.get("queue_states").is_none());
        assert_eq!(serde_json::from_value::<Settings>(saved).unwrap(), expected);
    }

    #[test]
    fn legacy_sources_are_typed_by_their_path() {
        let source = |json: serde_json::Value| serde_json::from_value::<Source>(json).unwrap().kind;
        let wallhaven = |purity| SourceKind::Wallhaven { page_limit: 1, purity };

        assert_eq!(source(serde_json::json!({ "path": "  HTTP://Wallhaven.cc/search?q=x" })), wallhaven(Purity::default()));
        assert_eq!(
            source(serde_json::json!({ "path": "https://wallhaven.cc/search", "wallhaven_purity": "001" })),
            wallhaven(Purity { sfw: false, sketchy: false, nsfw: true })
        );
        for unreadable in ["", "11", "1x0", "1100"] {
            assert_eq!(
                source(serde_json::json!({ "path": "https://wallhaven.cc/search", "wallhaven_purity": unreadable })),
                wallhaven(Purity::default()),
                "purity {unreadable:?}"
            );
        }
        // Only http(s) URLs to wallhaven.cc were Wallhaven sources.
        for folder in ["C:/wallhaven.cc", "https://example.com/pics", "wallhaven.cc/search?q=x"] {
            assert_eq!(source(serde_json::json!({ "path": folder })), SourceKind::Folder { include_subfolders: true }, "{folder}");
        }
    }

    #[test]
    fn an_api_key_that_was_switched_on_or_never_switched_is_kept() {
        let load = |json: &str| {
            let mut s: Settings = serde_json::from_str(json).unwrap();
            normalize(&mut s);
            s.wallhaven_api_key
        };
        assert_eq!(load(r#"{"use_wallhaven_api_key": true, "wallhaven_api_key": "KEY"}"#), "KEY");
        assert_eq!(load(r#"{"wallhaven_api_key": "KEY"}"#), "KEY");
        assert!(apply_patch(&Settings::default(), serde_json::json!({ "use_wallhaven_api_key": true })).is_err());
    }

    #[test]
    fn the_service_flag_defaults_to_off() {
        let flag: ServiceFlag = serde_json::from_str("{}").unwrap();
        assert!(!flag.running);
        assert_eq!(serde_json::to_value(ServiceFlag { running: true }).unwrap(), serde_json::json!({ "running": true }));
    }
}
