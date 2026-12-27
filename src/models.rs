use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceAuthStart {
    pub device_code: String,
    pub user_code: String,
    pub verification_url: String,
    pub interval: u64,
    pub expires_in: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserProfile {
    pub uid: String,
    pub login: String,
    pub display_name: String,
    pub has_plus: bool,
    pub avatar_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtistBrief {
    pub id: String,
    pub name: String,
    pub cover_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AlbumBrief {
    pub id: String,
    pub title: String,
    pub year: Option<i32>,
    pub cover_url: Option<String>,
    pub artists: Vec<String>,
    pub track_count: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Track {
    pub id: String,
    pub title: String,
    pub artists: Vec<ArtistBrief>,
    pub album_id: Option<String>,
    pub album_title: Option<String>,
    pub cover_url: Option<String>,
    pub duration_ms: u64,
    pub explicit: bool,
    pub available: bool,
    pub liked: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaylistBrief {
    pub uid: String,
    pub kind: String,
    pub title: String,
    pub track_count: u32,
    pub cover_url: Option<String>,
    pub description: Option<String>,
    pub revision: i64,
    pub visibility: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaylistDetail {
    pub uid: String,
    pub kind: String,
    pub title: String,
    pub description: Option<String>,
    pub track_count: u32,
    pub cover_url: Option<String>,
    pub revision: i64,
    pub visibility: String,
    pub tracks: Vec<Track>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AlbumDetail {
    pub id: String,
    pub title: String,
    pub year: Option<i32>,
    pub cover_url: Option<String>,
    pub artists: Vec<ArtistBrief>,
    pub tracks: Vec<Track>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtistDetail {
    pub id: String,
    pub name: String,
    pub cover_url: Option<String>,
    pub monthly_listeners: Option<u64>,
    pub popular_tracks: Vec<Track>,
    pub albums: Vec<AlbumBrief>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchResults {
    pub query: String,
    pub tracks: Vec<Track>,
    pub albums: Vec<AlbumBrief>,
    pub artists: Vec<ArtistBrief>,
    pub playlists: Vec<PlaylistBrief>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WaveSettings {
    pub mood_energy: String,
    pub diversity: String,
    pub language: String,
}

impl Default for WaveSettings {
    fn default() -> Self {
        Self {
            mood_energy: "all".to_string(),
            diversity: "default".to_string(),
            language: "any".to_string(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WaveBatch {
    pub batch_id: String,
    pub tracks: Vec<Track>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LyricLine {
    pub time_ms: u64,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LyricsData {
    pub track_id: String,
    pub synced: bool,
    pub lines: Vec<LyricLine>,
    pub writers: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum QualityPreference {
    Nq,
    Hq,
    Lossless,
}

impl Default for QualityPreference {
    fn default() -> Self {
        Self::Lossless
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EqPreset {
    Flat,
    Bass,
    Vocal,
}

impl Default for EqPreset {
    fn default() -> Self {
        Self::Flat
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GlowSpeed {
    Slow,
    Normal,
    Fast,
}

impl Default for GlowSpeed {
    fn default() -> Self {
        Self::Normal
    }
}

fn default_volume() -> f32 {
    0.8
}
fn default_true() -> bool {
    true
}
fn default_seek_step() -> u32 {
    5
}
fn default_glow_intensity() -> u32 {
    100
}
fn default_cover_cache_mb() -> u32 {
    6
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppSettings {
    #[serde(default)]
    pub quality: QualityPreference,
    #[serde(default = "default_volume")]
    pub volume: f32,
    #[serde(default)]
    pub wave: WaveSettings,
    #[serde(default)]
    pub eq_preset: EqPreset,
    #[serde(default = "default_true")]
    pub limiter_enabled: bool,
    #[serde(default = "default_seek_step")]
    pub seek_step_secs: u32,
    #[serde(default)]
    pub autoplay_wave: bool,
    #[serde(default = "default_true")]
    pub glow_enabled: bool,
    #[serde(default)]
    pub glow_speed: GlowSpeed,
    #[serde(default = "default_glow_intensity")]
    pub glow_intensity: u32,
    #[serde(default = "default_true")]
    pub glow_reactive: bool,
    #[serde(default = "default_true")]
    pub show_codec_badge: bool,
    #[serde(default)]
    pub eco_mode: bool,
    #[serde(default = "default_cover_cache_mb")]
    pub cover_cache_limit_mb: u32,
    #[serde(default = "default_true")]
    pub minimize_to_tray: bool,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            quality: QualityPreference::Lossless,
            volume: 0.8,
            wave: WaveSettings::default(),
            eq_preset: EqPreset::Flat,
            limiter_enabled: true,
            seek_step_secs: 5,
            autoplay_wave: false,
            glow_enabled: true,
            glow_speed: GlowSpeed::Normal,
            glow_intensity: 100,
            glow_reactive: true,
            show_codec_badge: true,
            eco_mode: false,
            cover_cache_limit_mb: 6,
            minimize_to_tray: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamInfo {
    pub url: String,
    pub codec_label: String,
    pub decryption_key: Option<[u8; 16]>,
    pub content_length_hint: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryStats {
    pub process_mb: f64,
    pub cover_cache_kb: usize,
    pub cover_cache_count: usize,
}
