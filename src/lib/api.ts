import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

export interface ToolStatus {
  ready: boolean;
  ytdlp: boolean;
  deno: boolean;
  model: boolean;
}

export interface SongMeta {
  id: string;
  title: string;
  artist: string;
  album: string;
  duration: number;
  artwork: string | null;
  year: string | null;
  explicit: boolean;
}

export interface Lyrics {
  synced: string | null;
  plain: string | null;
  instrumental: boolean;
}

export interface Video {
  id: string;
  title: string;
  channel: string;
  duration: number | null;
  views: number | null;
}

export interface KeyEstimate {
  tonic: number;
  minor: boolean;
  confidence: number;
}

export interface MelodyNote {
  start: number;
  end: number;
  midi: number;
}

export interface ReferenceMelody {
  hopSec: number;
  contour: number[];
  notes: MelodyNote[];
}

export interface SyncProgress {
  stage: string;
  label: string;
  fraction: number;
}

export interface SongInfo {
  duration: number;
  sourceDuration: number;
  key: KeyEstimate | null;
  semitones: number;
  tempo: number;
  hasGuide: boolean;
  /** The AI is still separating; playback can already start. */
  separating: boolean;
  vocalRemoved: boolean;
  sepModel: string | null;
}

export interface SeparationModelItem {
  id: string;
  name: string;
  description: string;
  keepsBacking: boolean;
  installed: boolean;
}

export interface SeparationModelsState {
  active: string;
  models: SeparationModelItem[];
}

export interface SeparateProgress {
  /** The job this event belongs to; anything else is stale. */
  job: number;
  fraction: number;
  /** Seconds of the song ready to play. */
  ready: number;
  /** Separation speed relative to real time. */
  speed: number;
}

export interface DeviceList {
  inputs: string[];
  outputs: string[];
  defaultInput: string | null;
  defaultOutput: string | null;
}

export interface AudioStatus {
  sampleRate: number;
  output: string;
  input: string | null;
  inputError: string | null;
  buffer: number | null;
  latencyMs: number;
}

export interface Score {
  accuracy: number;
  sung: number;
  points: number;
  streak: number;
}

export interface CatalogTrack {
  id: string;
  songId: string;
  title: string;
  artist: string;
  album: string;
  duration: number;
  artwork: string | null;
  year: string | null;
  explicit: boolean;
  sourceType: "youtube" | "local" | string;
  sourceId: string;
  lyrics: Lyrics | null;
  key: KeyEstimate | null;
  userOffset: number;
  favorite: boolean;
  savedAt: number;
  lastPlayed: number | null;
  stemFormat: string;
  stemBytes: number;
  hasStems: boolean;
  sepModel?: string;
}

export interface Playlist {
  id: string;
  name: string;
  trackIds: string[];
  createdAt: number;
}

export interface CatalogData {
  version: number;
  tracks: CatalogTrack[];
  playlists: Playlist[];
}

export interface CatalogStatus {
  dir: string;
  defaultDir: string;
  trackCount: number;
  totalBytes: number;
}

export interface ProbedAudio {
  title: string;
  artist: string;
  album: string;
  year: string | null;
  duration: number;
  sidecarLrc: string | null;
}

export interface SaveTrackReq {
  songId: string;
  title: string;
  artist: string;
  album: string;
  duration: number;
  artwork: string | null;
  year: string | null;
  explicit: boolean;
  sourceId: string;
  lyrics: Lyrics | null;
  key: KeyEstimate | null;
  userOffset: number;
  favorite: boolean;
}

export interface UpdateTrackReq {
  trackId: string;
  title?: string;
  artist?: string;
  album?: string;
  lyrics?: Lyrics;
  userOffset?: number;
  lastPlayed?: number;
}

export interface ImportLocalReq {
  audioPath: string;
  title: string;
  artist: string;
  album: string;
  year: string | null;
  duration: number;
  lyricsPath: string | null;
  lyrics: Lyrics | null;
}

export interface ImportedTrack {
  track: CatalogTrack;
  sourcePath: string;
}

/** [song seconds, sung MIDI, corrected MIDI, target note, voiced 0/1] */
export type PitchPoint = [number, number, number, number, number];

export interface Tick {
  pos: number;
  duration: number;
  playing: boolean;
  ended: boolean;
  recording: boolean;
  mic: number;
  out: number;
  pitch: PitchPoint[];
  score: Score;
  /** Voice Lab: [state 0 idle / 1 recording / 2 playing, position s, length s] */
  lab: [number, number, number];
  /** Playback caught up with the separator and is waiting. */
  buffering: boolean;
  /** Seconds of the song ready to play. */
  ready: number;
  error: string | null;
}

export const api = {
  toolsStatus: () => invoke<ToolStatus>("tools_status"),
  toolsInstall: () => invoke<ToolStatus>("tools_install"),
  separationModels: () => invoke<SeparationModelsState>("separation_models"),
  setSeparationModel: (modelId: string) => invoke<SeparationModelsState>("set_separation_model", { modelId }),
  searchSongs: (query: string) => invoke<SongMeta[]>("search_songs", { query }),
  getLyrics: (m: SongMeta) =>
    invoke<Lyrics>("get_lyrics", { artist: m.artist, title: m.title, album: m.album, duration: m.duration }),
  ytSearch: (query: string, limit = 10) => invoke<Video[]>("yt_search", { query, limit }),
  ytDownload: (id: string) => invoke<string>("yt_download", { id }),
  songSeparate: (path: string, id: string, job: number, model: string | null = null, force = false) =>
    invoke<SongInfo>("song_separate", { path, id, job, model, force }),
  stemsCached: (ids: string[]) => invoke<string[]>("stems_cached", { ids }),
  songVocalRemoval: (path: string) => invoke<SongInfo>("song_vocal_removal", { path }),
  songTransform: (semitones: number, tempo: number) => invoke<SongInfo>("song_transform", { semitones, tempo }),
  songMelody: () => invoke<ReferenceMelody | null>("song_melody"),
  songAutoSyncLyrics: (lyricsText: string | null, trackId: string | null = null) =>
    invoke<Lyrics>("song_auto_sync_lyrics", { lyricsText, trackId }),
  songUnload: () => invoke<void>("song_unload"),
  play: () => invoke<void>("transport_play"),
  pause: () => invoke<void>("transport_pause"),
  seek: (seconds: number) => invoke<void>("transport_seek", { seconds }),
  setParams: (params: [string, number][]) => invoke<string[]>("set_params", { params }),
  audioDevices: () => invoke<DeviceList>("audio_devices"),
  audioOpen: (input: string | null, output: string | null, buffer: number | null) =>
    invoke<AudioStatus>("audio_open", { input, output, buffer }),
  audioStatus: () => invoke<AudioStatus>("audio_status"),
  recordStart: (name: string) => invoke<string>("record_start", { name }),
  recordStop: () => invoke<string | null>("record_stop"),
  labRecord: () => invoke<void>("lab_record"),
  labStopRecord: () => invoke<number>("lab_stop_record"),
  labPlay: (looped: boolean) => invoke<void>("lab_play", { looped }),
  labStop: () => invoke<void>("lab_stop"),
  labBypass: (on: boolean) => invoke<void>("lab_bypass", { on }),
  labExport: () => invoke<string>("lab_export"),
  recordingsDir: () => invoke<string>("recordings_dir"),
  catalogGet: () => invoke<CatalogData>("catalog_get"),
  catalogStatus: () => invoke<CatalogStatus>("catalog_status"),
  catalogSetDir: (dir: string | null) => invoke<CatalogStatus>("catalog_set_dir", { dir }),
  catalogSaveTrack: (req: SaveTrackReq) => invoke<CatalogTrack>("catalog_save_track", { req }),
  catalogRemoveTrack: (trackId: string) => invoke<void>("catalog_remove_track", { trackId }),
  catalogToggleFavorite: (trackId: string) => invoke<CatalogTrack>("catalog_toggle_favorite", { trackId }),
  catalogUpdateTrack: (req: UpdateTrackReq) => invoke<CatalogTrack>("catalog_update_track", { req }),
  catalogTrackSource: (trackId: string) => invoke<string | null>("catalog_track_source", { trackId }),
  catalogProbeAudio: (path: string) => invoke<ProbedAudio>("catalog_probe_audio", { path }),
  catalogImportLocal: (req: ImportLocalReq) => invoke<ImportedTrack>("catalog_import_local", { req }),
  catalogParseLyricsFile: (path: string) => invoke<Lyrics>("catalog_parse_lyrics_file", { path }),
  catalogCreatePlaylist: (name: string) => invoke<Playlist>("catalog_create_playlist", { name }),
  catalogRenamePlaylist: (playlistId: string, name: string) => invoke<Playlist>("catalog_rename_playlist", { playlistId, name }),
  catalogDeletePlaylist: (playlistId: string) => invoke<void>("catalog_delete_playlist", { playlistId }),
  catalogPlaylistAddTrack: (playlistId: string, trackId: string) => invoke<Playlist>("catalog_playlist_add_track", { playlistId, trackId }),
  catalogPlaylistRemoveTrack: (playlistId: string, trackId: string) =>
    invoke<Playlist>("catalog_playlist_remove_track", { playlistId, trackId }),
  catalogPlaylistReorder: (playlistId: string, trackIds: string[]) => invoke<Playlist>("catalog_playlist_reorder", { playlistId, trackIds }),
};

export function onTick(cb: (t: Tick) => void): Promise<UnlistenFn> {
  return listen<Tick>("engine://tick", (e) => cb(e.payload));
}

export function onSetupProgress(cb: (p: { step: string; label: string; fraction: number }) => void) {
  return listen<{ step: string; label: string; fraction: number }>("setup://progress", (e) => cb(e.payload));
}

export function onSeparateProgress(cb: (p: SeparateProgress) => void) {
  return listen<SeparateProgress>("separate://progress", (e) => cb(e.payload));
}

export function onSeparateDone(cb: (e: { job: number; info: SongInfo }) => void) {
  return listen<{ job: number; info: SongInfo }>("separate://done", (e) => cb(e.payload));
}

export function onSeparateError(cb: (e: { job: number; message: string }) => void) {
  return listen<{ job: number; message: string }>("separate://error", (e) => cb(e.payload));
}

export function onSongMelody(cb: (e: { job: number; melody: ReferenceMelody }) => void) {
  return listen<{ job: number; melody: ReferenceMelody }>("song://melody", (e) => cb(e.payload));
}

export function onSyncProgress(cb: (p: SyncProgress) => void) {
  return listen<SyncProgress>("sync://progress", (e) => cb(e.payload));
}

export function onDownloadProgress(cb: (p: { id: string; fraction: number }) => void) {
  return listen<{ id: string; fraction: number }>("download://progress", (e) => cb(e.payload));
}

export function onCatalogUpdated(cb: () => void) {
  return listen<void>("catalog://updated", () => cb());
}

export function errorText(e: unknown): string {
  if (typeof e === "string") return e;
  if (e instanceof Error) return e.message;
  return JSON.stringify(e);
}
