//! Permanent, offline-first local karaoke catalog.
//!
//! Saved tracks live outside the auto-pruned cache (default:
//! `~/Music/Open Karaoke/Catalog`) with lossless FLAC stems, synced lyrics,
//! detected key, lyric timing offset, favorites, and user playlists.

use crate::audio::analysis::{KeyEstimate, ReferenceMelody};
use crate::audio::decode;
use crate::meta::Lyrics;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub const CATALOG_VERSION: u32 = 1;

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub fn is_safe_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 128 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct CatalogTrack {
    pub id: String,
    pub song_id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration: f64,
    pub artwork: Option<String>,
    pub year: Option<String>,
    pub explicit: bool,
    /// `"youtube"` or `"local"`.
    pub source_type: String,
    /// YouTube video ID (for youtube tracks) or same as `id` (for local imports).
    pub source_id: String,
    pub lyrics: Option<Lyrics>,
    pub key: Option<KeyEstimate>,
    #[serde(default)]
    pub user_offset: f64,
    #[serde(default)]
    pub favorite: bool,
    pub saved_at: u64,
    pub last_played: Option<u64>,
    #[serde(default = "default_stem_format")]
    pub stem_format: String,
    #[serde(default)]
    pub stem_bytes: u64,
    #[serde(default)]
    pub has_stems: bool,
    /// Separation model id that built this track's stems (`"kara_2"`, `"inst_hq_5"`, `"inst_hq_3"`).
    #[serde(default = "default_sep_model")]
    pub sep_model: String,
}

fn default_stem_format() -> String {
    "flac".into()
}

fn default_sep_model() -> String {
    "inst_hq_3".into()
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Playlist {
    pub id: String,
    pub name: String,
    pub track_ids: Vec<String>,
    pub created_at: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct CatalogData {
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(default)]
    pub tracks: Vec<CatalogTrack>,
    #[serde(default)]
    pub playlists: Vec<Playlist>,
}

fn default_version() -> u32 {
    CATALOG_VERSION
}

impl Default for CatalogData {
    fn default() -> Self {
        Self { version: CATALOG_VERSION, tracks: Vec::new(), playlists: Vec::new() }
    }
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct CatalogStatus {
    pub dir: String,
    pub default_dir: String,
    pub track_count: usize,
    pub total_bytes: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
struct AppConfig {
    catalog_dir: Option<String>,
    separation_model: Option<String>,
}

fn load_app_config(config_path: &Path) -> AppConfig {
    std::fs::read_to_string(config_path)
        .ok()
        .and_then(|raw| serde_json::from_str::<AppConfig>(&raw).ok())
        .unwrap_or_default()
}

fn save_app_config(config_path: &Path, cfg: &AppConfig) -> Result<(), String> {
    if let Some(parent) = config_path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let json = serde_json::to_string_pretty(cfg).map_err(|e| e.to_string())?;
    let tmp = config_path.with_extension("json.part");
    std::fs::write(&tmp, json).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, config_path).map_err(|e| e.to_string())
}

pub fn load_catalog_dir(config_path: &Path, default_dir: &Path) -> PathBuf {
    let cfg = load_app_config(config_path);
    if let Some(dir) = cfg.catalog_dir.filter(|s| !s.trim().is_empty()) {
        return PathBuf::from(dir);
    }
    default_dir.to_path_buf()
}

pub fn save_catalog_dir(config_path: &Path, dir: Option<&Path>) -> Result<(), String> {
    let mut cfg = load_app_config(config_path);
    cfg.catalog_dir = dir.map(|p| p.to_string_lossy().into_owned());
    save_app_config(config_path, &cfg)
}

pub fn load_separation_model(config_path: &Path) -> String {
    let cfg = load_app_config(config_path);
    let id = cfg.separation_model.unwrap_or_else(|| crate::audio::separate::MODEL.id.into());
    crate::audio::separate::model_by_id(&id).id.to_string()
}

pub fn save_separation_model(config_path: &Path, model_id: &str) -> Result<String, String> {
    let resolved = crate::audio::separate::model_by_id(model_id).id.to_string();
    let mut cfg = load_app_config(config_path);
    cfg.separation_model = Some(resolved.clone());
    save_app_config(config_path, &cfg)?;
    Ok(resolved)
}

pub fn track_dir(catalog_dir: &Path, track_id: &str) -> Result<PathBuf, String> {
    if !is_safe_id(track_id) {
        return Err("Invalid catalog track id".into());
    }
    Ok(catalog_dir.join("tracks").join(track_id))
}

pub fn flac_stem_paths(catalog_dir: &Path, track_id: &str) -> Result<(PathBuf, PathBuf), String> {
    let dir = track_dir(catalog_dir, track_id)?;
    Ok((dir.join("instrumental.flac"), dir.join("vocals.flac")))
}

pub fn melody_path(catalog_dir: &Path, track_id: &str) -> Result<PathBuf, String> {
    Ok(track_dir(catalog_dir, track_id)?.join("melody.json"))
}

pub fn read_melody(catalog_dir: &Path, track_id: &str) -> Option<ReferenceMelody> {
    let path = melody_path(catalog_dir, track_id).ok()?;
    let raw = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&raw).ok()
}

pub fn write_melody(catalog_dir: &Path, track_id: &str, melody: &ReferenceMelody) -> Result<(), String> {
    let path = melody_path(catalog_dir, track_id)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let tmp = path.with_extension("json.part");
    let json = serde_json::to_string(melody).map_err(|e| e.to_string())?;
    std::fs::write(&tmp, json).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &path).map_err(|e| e.to_string())
}

/// Locate stems for `track_id` in the catalog (prefers FLAC, falls back to WAV).
pub fn find_stems(catalog_dir: &Path, track_id: &str) -> Option<(PathBuf, PathBuf, String)> {
    let dir = track_dir(catalog_dir, track_id).ok()?;
    let (iflac, vflac) = (dir.join("instrumental.flac"), dir.join("vocals.flac"));
    if iflac.is_file() && vflac.is_file() {
        return Some((iflac, vflac, "flac".into()));
    }
    let (iwav, vwav) = (dir.join("instrumental.wav"), dir.join("vocals.wav"));
    if iwav.is_file() && vwav.is_file() {
        return Some((iwav, vwav, "wav".into()));
    }
    None
}

/// Locate the original imported audio file inside a track folder, if present.
pub fn find_source(catalog_dir: &Path, track_id: &str) -> Option<PathBuf> {
    let dir = track_dir(catalog_dir, track_id).ok()?;
    let rd = std::fs::read_dir(dir).ok()?;
    for entry in rd.flatten() {
        let p = entry.path();
        if p.file_stem().and_then(|s| s.to_str()) == Some("source") && p.is_file() {
            return Some(p);
        }
    }
    None
}

pub fn stem_bytes(inst: &Path, vox: &Path) -> u64 {
    let a = std::fs::metadata(inst).map(|m| m.len()).unwrap_or(0);
    let b = std::fs::metadata(vox).map(|m| m.len()).unwrap_or(0);
    a + b
}

/// Write lossless 16-bit FLAC stems into the catalog track folder.
pub fn write_flac_stems(
    catalog_dir: &Path,
    track_id: &str,
    inst: &[f32],
    vox: &[f32],
    rate: u32,
) -> Result<(PathBuf, PathBuf, u64), String> {
    let (inst_path, vox_path) = flac_stem_paths(catalog_dir, track_id)?;
    decode::write_flac(&inst_path, inst, rate)?;
    decode::write_flac(&vox_path, vox, rate)?;
    let bytes = stem_bytes(&inst_path, &vox_path);
    Ok((inst_path, vox_path, bytes))
}

/// Parse an `.lrc` or `.txt` lyrics file into `Lyrics`.
pub fn parse_lyrics_file(path: &Path) -> Result<Lyrics, String> {
    let raw = std::fs::read_to_string(path).map_err(|e| format!("Could not read lyrics file: {e}"))?;
    let text = raw.trim();
    if text.is_empty() {
        return Ok(Lyrics::default());
    }
    let has_timestamps = text.lines().any(|line| {
        let b = line.trim().as_bytes();
        b.len() >= 6 && b[0] == b'[' && b[1].is_ascii_digit() && b[2].is_ascii_digit() && b[3] == b':'
    });
    if has_timestamps {
        Ok(Lyrics { synced: Some(text.to_string()), plain: None, instrumental: false })
    } else {
        Ok(Lyrics { synced: None, plain: Some(text.to_string()), instrumental: false })
    }
}

pub struct CatalogStore {
    pub config_path: PathBuf,
    pub default_dir: PathBuf,
    pub dir: PathBuf,
    pub separation_model: String,
    pub data: CatalogData,
}

impl CatalogStore {
    pub fn open(config_path: PathBuf, default_dir: PathBuf) -> Self {
        let dir = load_catalog_dir(&config_path, &default_dir);
        let separation_model = load_separation_model(&config_path);
        let _ = std::fs::create_dir_all(&dir);
        let mut store = Self { config_path, default_dir, dir, separation_model, data: CatalogData::default() };
        store.reload();
        store
    }

    pub fn set_separation_model(&mut self, model_id: &str) -> Result<String, String> {
        let resolved = save_separation_model(&self.config_path, model_id)?;
        self.separation_model = resolved.clone();
        Ok(resolved)
    }

    fn index_path(&self) -> PathBuf {
        self.dir.join("catalog.json")
    }

    pub fn reload(&mut self) {
        let path = self.index_path();
        let mut data = std::fs::read_to_string(&path)
            .ok()
            .and_then(|s| serde_json::from_str::<CatalogData>(&s).ok())
            .unwrap_or_default();
        // Reconcile on-disk stems so metadata stays truthful if files were copied/moved.
        for t in &mut data.tracks {
            if let Some((i, v, fmt)) = find_stems(&self.dir, &t.id) {
                t.has_stems = true;
                t.stem_format = fmt;
                t.stem_bytes = stem_bytes(&i, &v);
            } else {
                t.has_stems = false;
                t.stem_bytes = 0;
            }
        }
        self.data = data;
    }

    pub fn persist(&self) -> Result<(), String> {
        std::fs::create_dir_all(&self.dir).map_err(|e| e.to_string())?;
        let path = self.index_path();
        let tmp = path.with_extension("json.part");
        let json = serde_json::to_string_pretty(&self.data).map_err(|e| e.to_string())?;
        std::fs::write(&tmp, json).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, &path).map_err(|e| e.to_string())
    }

    pub fn status(&self) -> CatalogStatus {
        let total_bytes = self.data.tracks.iter().map(|t| t.stem_bytes).sum();
        CatalogStatus {
            dir: self.dir.to_string_lossy().into_owned(),
            default_dir: self.default_dir.to_string_lossy().into_owned(),
            track_count: self.data.tracks.len(),
            total_bytes,
        }
    }

    pub fn set_dir(&mut self, new_dir: Option<PathBuf>) -> Result<CatalogStatus, String> {
        let target = new_dir.unwrap_or_else(|| self.default_dir.clone());
        std::fs::create_dir_all(&target).map_err(|e| format!("Could not create catalog folder: {e}"))?;
        let persist_opt = if target == self.default_dir { None } else { Some(target.as_path()) };
        save_catalog_dir(&self.config_path, persist_opt)?;
        self.dir = target;
        self.reload();
        Ok(self.status())
    }

    /// Find stems for a track id OR source id (e.g. YouTube video id).
    pub fn find_stems_for_source(&self, id_or_source: &str) -> Option<(PathBuf, PathBuf)> {
        if let Some(track) = self.data.tracks.iter().find(|t| t.id == id_or_source || t.source_id == id_or_source) {
            if let Some((i, v, _)) = find_stems(&self.dir, &track.id) {
                return Some((i, v));
            }
        }
        // Fallback: check direct track_id on disk even if called with yt_<id>.
        if let Some((i, v, _)) = find_stems(&self.dir, id_or_source) {
            return Some((i, v));
        }
        None
    }

    pub fn find_track_id_for_source(&self, id_or_source: &str) -> Option<String> {
        self.data
            .tracks
            .iter()
            .find(|t| t.id == id_or_source || t.source_id == id_or_source)
            .map(|t| t.id.clone())
    }

    pub fn upsert_track(&mut self, mut track: CatalogTrack) -> Result<CatalogTrack, String> {
        if !is_safe_id(&track.id) {
            return Err("Invalid catalog track id".into());
        }
        if let Some((i, v, fmt)) = find_stems(&self.dir, &track.id) {
            track.has_stems = true;
            track.stem_format = fmt;
            track.stem_bytes = stem_bytes(&i, &v);
        }
        if let Some(existing) = self.data.tracks.iter_mut().find(|t| t.id == track.id) {
            // Preserve user fields when re-saving unless explicitly set.
            let favorite = existing.favorite || track.favorite;
            let last_played = track.last_played.or(existing.last_played);
            let lyrics = track.lyrics.or_else(|| existing.lyrics.clone());
            let key = track.key.or(existing.key);
            *existing = CatalogTrack { favorite, last_played, lyrics, key, ..track };
            let out = existing.clone();
            self.persist()?;
            Ok(out)
        } else {
            let out = track.clone();
            self.data.tracks.insert(0, track);
            self.persist()?;
            Ok(out)
        }
    }

    pub fn mark_stems_ready(
        &mut self,
        track_id: &str,
        key: Option<KeyEstimate>,
        duration: Option<f64>,
        bytes: u64,
        format: &str,
        sep_model: Option<&str>,
    ) -> Result<Option<CatalogTrack>, String> {
        let Some(t) = self.data.tracks.iter_mut().find(|t| t.id == track_id) else {
            return Ok(None);
        };
        t.has_stems = true;
        t.stem_bytes = bytes;
        t.stem_format = format.to_string();
        if let Some(m) = sep_model {
            t.sep_model = m.to_string();
        }
        if key.is_some() {
            t.key = key;
        }
        if let Some(d) = duration.filter(|d| *d > 0.0) {
            t.duration = d;
        }
        let out = t.clone();
        self.persist()?;
        Ok(Some(out))
    }

    pub fn remove_track(&mut self, track_id: &str) -> Result<(), String> {
        if !is_safe_id(track_id) {
            return Err("Invalid catalog track id".into());
        }
        self.data.tracks.retain(|t| t.id != track_id);
        for pl in &mut self.data.playlists {
            pl.track_ids.retain(|id| id != track_id);
        }
        if let Ok(dir) = track_dir(&self.dir, track_id) {
            if dir.exists() {
                let _ = std::fs::remove_dir_all(dir);
            }
        }
        self.persist()
    }

    pub fn toggle_favorite(&mut self, track_id: &str) -> Result<CatalogTrack, String> {
        let t = self
            .data
            .tracks
            .iter_mut()
            .find(|t| t.id == track_id)
            .ok_or_else(|| "Track not found in catalog".to_string())?;
        t.favorite = !t.favorite;
        let out = t.clone();
        self.persist()?;
        Ok(out)
    }

    pub fn update_track(
        &mut self,
        track_id: &str,
        title: Option<String>,
        artist: Option<String>,
        album: Option<String>,
        lyrics: Option<Lyrics>,
        user_offset: Option<f64>,
        last_played: Option<u64>,
    ) -> Result<CatalogTrack, String> {
        let t = self
            .data
            .tracks
            .iter_mut()
            .find(|t| t.id == track_id)
            .ok_or_else(|| "Track not found in catalog".to_string())?;
        if let Some(v) = title.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
            t.title = v;
        }
        if let Some(v) = artist.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
            t.artist = v;
        }
        if let Some(v) = album {
            t.album = v.trim().to_string();
        }
        if let Some(v) = lyrics {
            t.lyrics = Some(v);
        }
        if let Some(v) = user_offset {
            t.user_offset = v;
        }
        if let Some(v) = last_played {
            t.last_played = Some(v);
        }
        let out = t.clone();
        self.persist()?;
        Ok(out)
    }

    pub fn create_playlist(&mut self, name: &str) -> Result<Playlist, String> {
        let name = name.trim();
        if name.is_empty() {
            return Err("Playlist name cannot be empty".into());
        }
        let ts = now_ms();
        let mut id = format!("pl_{ts}");
        let mut n = 1;
        while self.data.playlists.iter().any(|p| p.id == id) {
            id = format!("pl_{ts}_{n}");
            n += 1;
        }
        let pl = Playlist { id, name: name.to_string(), track_ids: Vec::new(), created_at: ts };
        self.data.playlists.push(pl.clone());
        self.persist()?;
        Ok(pl)
    }

    pub fn rename_playlist(&mut self, playlist_id: &str, name: &str) -> Result<Playlist, String> {
        let name = name.trim();
        if name.is_empty() {
            return Err("Playlist name cannot be empty".into());
        }
        let pl = self
            .data
            .playlists
            .iter_mut()
            .find(|p| p.id == playlist_id)
            .ok_or_else(|| "Playlist not found".to_string())?;
        pl.name = name.to_string();
        let out = pl.clone();
        self.persist()?;
        Ok(out)
    }

    pub fn delete_playlist(&mut self, playlist_id: &str) -> Result<(), String> {
        self.data.playlists.retain(|p| p.id != playlist_id);
        self.persist()
    }

    pub fn playlist_add_track(&mut self, playlist_id: &str, track_id: &str) -> Result<Playlist, String> {
        if !self.data.tracks.iter().any(|t| t.id == track_id) {
            return Err("Save the track to your catalog first".into());
        }
        let pl = self
            .data
            .playlists
            .iter_mut()
            .find(|p| p.id == playlist_id)
            .ok_or_else(|| "Playlist not found".to_string())?;
        if !pl.track_ids.iter().any(|id| id == track_id) {
            pl.track_ids.push(track_id.to_string());
        }
        let out = pl.clone();
        self.persist()?;
        Ok(out)
    }

    pub fn playlist_remove_track(&mut self, playlist_id: &str, track_id: &str) -> Result<Playlist, String> {
        let pl = self
            .data
            .playlists
            .iter_mut()
            .find(|p| p.id == playlist_id)
            .ok_or_else(|| "Playlist not found".to_string())?;
        pl.track_ids.retain(|id| id != track_id);
        let out = pl.clone();
        self.persist()?;
        Ok(out)
    }

    pub fn playlist_reorder(&mut self, playlist_id: &str, track_ids: Vec<String>) -> Result<Playlist, String> {
        let pl = self
            .data
            .playlists
            .iter_mut()
            .find(|p| p.id == playlist_id)
            .ok_or_else(|| "Playlist not found".to_string())?;
        pl.track_ids = track_ids;
        let out = pl.clone();
        self.persist()?;
        Ok(out)
    }

    /// Copy a local audio file into the catalog and create its track record.
    pub fn import_local(
        &mut self,
        audio_path: &Path,
        title: String,
        artist: String,
        album: String,
        year: Option<String>,
        duration: f64,
        lyrics: Option<Lyrics>,
    ) -> Result<(CatalogTrack, PathBuf), String> {
        if !audio_path.is_file() {
            return Err(format!("Audio file not found: {}", audio_path.display()));
        }
        let ext = audio_path
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .filter(|e| matches!(e.as_str(), "mp3" | "flac" | "wav" | "m4a" | "mp4" | "ogg" | "opus" | "aac" | "webm" | "mkv"))
            .unwrap_or_else(|| "audio".into());

        // Stable-ish unique id derived from file content hash prefix + timestamp if collision.
        let meta = std::fs::metadata(audio_path).map_err(|e| e.to_string())?;
        let mut hasher = Sha256::new();
        hasher.update(audio_path.to_string_lossy().as_bytes());
        hasher.update(meta.len().to_le_bytes());
        hasher.update(now_ms().to_le_bytes());
        let hash = format!("{:x}", hasher.finalize());
        let id = format!("local_{}", &hash[..12]);

        let dir = track_dir(&self.dir, &id)?;
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let dest = dir.join(format!("source.{ext}"));
        std::fs::copy(audio_path, &dest).map_err(|e| format!("Could not copy audio file: {e}"))?;

        let track = CatalogTrack {
            id: id.clone(),
            song_id: id.clone(),
            title: title.trim().to_string(),
            artist: artist.trim().to_string(),
            album: album.trim().to_string(),
            duration,
            artwork: None,
            year,
            explicit: false,
            source_type: "local".into(),
            source_id: id,
            lyrics,
            key: None,
            user_offset: 0.0,
            favorite: false,
            saved_at: now_ms(),
            last_played: None,
            stem_format: "flac".into(),
            stem_bytes: 0,
            has_stems: false,
            sep_model: self.separation_model.clone(),
        };
        let saved = self.upsert_track(track)?;
        Ok((saved, dest))
    }
}

pub fn youtube_track_id(source_id: &str) -> Result<String, String> {
    if !is_safe_id(source_id) {
        return Err("Invalid source id".into());
    }
    Ok(format!("yt_{source_id}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("ok_catalog_test_{name}_{}", now_ms()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    fn flac_stem_round_trip_and_catalog_persistence() {
        let root = temp_dir("roundtrip");
        let cfg = root.join("config.json");
        let cat_dir = root.join("Catalog");

        let mut store = CatalogStore::open(cfg.clone(), cat_dir.clone());
        let sr = 44_100u32;
        let frames = 4410; // 0.1 s stereo
        let inst: Vec<f32> = (0..frames)
            .flat_map(|i| {
                let v = (std::f32::consts::TAU * 440.0 * i as f32 / sr as f32).sin() * 0.4;
                [v, -v]
            })
            .collect();
        let vox: Vec<f32> = vec![0.0; frames * 2];

        let id = youtube_track_id("dQw4w9WgXcQ").unwrap();
        let (_, _, bytes) = write_flac_stems(&store.dir, &id, &inst, &vox, sr).unwrap();
        assert!(bytes > 0);
        // 0.1 s stereo 16-bit WAV would be ~17,684 bytes per stem (~35 KB total);
        // FLAC should compress the sine + silence dramatically smaller.
        assert!(bytes < 20_000, "expected compressed FLAC stems, got {bytes} bytes");

        let track = CatalogTrack {
            id: id.clone(),
            song_id: "itunes:123".into(),
            title: "Test Song".into(),
            artist: "Test Artist".into(),
            album: "Test Album".into(),
            duration: 0.1,
            artwork: None,
            year: Some("2026".into()),
            explicit: false,
            source_type: "youtube".into(),
            source_id: "dQw4w9WgXcQ".into(),
            lyrics: Some(Lyrics { synced: Some("[00:00.00] Hello".into()), plain: None, instrumental: false }),
            key: None,
            user_offset: 0.1,
            favorite: false,
            saved_at: now_ms(),
            last_played: None,
            stem_format: "flac".into(),
            stem_bytes: 0,
            has_stems: false,
            sep_model: "inst_hq_3".into(),
        };
        let saved = store.upsert_track(track).unwrap();
        assert!(saved.has_stems);
        assert_eq!(saved.stem_format, "flac");
        assert_eq!(saved.stem_bytes, bytes);

        // Verify Symphonia decodes the written FLAC stem accurately.
        let (inst_path, _) = store.find_stems_for_source("dQw4w9WgXcQ").unwrap();
        let decoded = decode::decode_file(&inst_path, sr).unwrap();
        assert_eq!(decoded.len(), inst.len());
        let max_err = inst.iter().zip(&decoded).map(|(a, b)| (a - b).abs()).fold(0.0f32, f32::max);
        assert!(max_err < 1e-3, "max FLAC decode err: {max_err}");

        // Favorites & playlists persist across reopen.
        store.toggle_favorite(&id).unwrap();
        let pl = store.create_playlist("Party Mix").unwrap();
        store.playlist_add_track(&pl.id, &id).unwrap();

        let reopened = CatalogStore::open(cfg, cat_dir);
        assert_eq!(reopened.data.tracks.len(), 1);
        assert!(reopened.data.tracks[0].favorite);
        assert_eq!(reopened.data.playlists.len(), 1);
        assert_eq!(reopened.data.playlists[0].track_ids, vec![id.clone()]);

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn parse_lyrics_detects_synced_vs_plain() {
        let root = temp_dir("lyrics");
        let lrc = root.join("song.lrc");
        std::fs::write(&lrc, "[00:12.50] First line\n[00:16.00] Second line\n").unwrap();
        let parsed = parse_lyrics_file(&lrc).unwrap();
        assert!(parsed.synced.is_some());
        assert!(parsed.plain.is_none());

        let txt = root.join("song.txt");
        std::fs::write(&txt, "Just plain lyrics\nNo timestamps here").unwrap();
        let parsed2 = parse_lyrics_file(&txt).unwrap();
        assert!(parsed2.synced.is_none());
        assert!(parsed2.plain.is_some());

        let _ = std::fs::remove_dir_all(root);
    }
}
