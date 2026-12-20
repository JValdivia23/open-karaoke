import {
  api,
  errorText,
  onSeparateDone,
  onSeparateError,
  onSeparateProgress,
  onSongMelody,
  type CatalogTrack,
  type Lyrics,
  type SeparateProgress,
  type SongInfo,
  type SongMeta,
  type Video,
} from "./api";
import { libraryEntry, saveToLibrary } from "./library";
import { parseLrc } from "./lrc";
import { mod12, SCALE_MAJOR, SCALE_MINOR } from "./music";
import { rankOriginals, type Ranked } from "./sources";
import { resetPitchTrail, useStore, type LyricsState, type SongState } from "./store";

export function trackToMeta(t: CatalogTrack): SongMeta {
  return {
    id: t.songId,
    title: t.title,
    artist: t.artist,
    album: t.album,
    duration: t.duration,
    artwork: t.artwork,
    year: t.year,
    explicit: t.explicit,
  };
}

function buildLyricsState(l: Lyrics | null | undefined): LyricsState {
  if (!l) return { status: "missing", lines: null, plain: null, instrumental: false };
  const lines = l.synced ? parseLrc(l.synced) : null;
  return {
    status: lines?.length || l.plain || l.instrumental ? "ready" : "missing",
    lines: lines?.length ? lines : null,
    plain: l.plain,
    instrumental: l.instrumental,
  };
}

let loadToken = 0;
const isCurrent = (token: number) => token === loadToken;

const st = () => useStore.getState();

/** Seconds of separated audio to have ready before singing can start. */
const HEAD_START = 30;

function applySongKey(info: SongInfo) {
  const song = st().song;
  if (!info.key || (song && !song.keyAuto)) return;
  st().setParams({
    tune_key: mod12(info.key.tonic + Math.round(info.semitones)),
    tune_scale: info.key.minor ? SCALE_MINOR : SCALE_MAJOR,
  });
}

async function settle<T>(p: Promise<T>): Promise<T | null> {
  try {
    return await p;
  } catch {
    return null;
  }
}

/**
 * How much audio must be separated before playback can start without ever
 * catching up with the separator. On fast machines that is the fixed head
 * start; on slow ones (separating slower than real time) it grows so the
 * rest of the song finishes before the singer gets there.
 */
export function startThreshold(p: SeparateProgress, duration: number): number {
  const speed = Math.max(p.speed, 0.05);
  const needed = speed >= 1.2 ? HEAD_START : duration * (1 - speed / 1.2) + HEAD_START;
  return Math.min(duration, needed);
}

/** Open a permanently saved catalog track (100% offline when stems exist). */
export async function openCatalogTrack(track: CatalogTrack, overrideSourcePath?: string) {
  const token = ++loadToken;
  resetPitchTrail();
  await api.pause().catch(() => {});
  const meta = trackToMeta(track);
  const lyricsState = track.lyrics
    ? buildLyricsState(track.lyrics)
    : { status: "missing" as const, lines: null, plain: null, instrumental: false };

  const initial: SongState = {
    meta,
    phase: track.hasStems ? "separating" : track.sourceType === "local" ? "separating" : "downloading",
    message: track.hasStems ? "Loading saved stems…" : "Preparing track…",
    progress: 0,
    info: null,
    lyrics: lyricsState,
    rawLyrics: track.lyrics,
    originals: [],
    sourceId: track.sourceId,
    sourcePath: overrideSourcePath ?? null,
    catalogTrackId: track.id,
    separation: null,
    melody: null,
    userOffset: track.userOffset ?? 0,
    keyAuto: true,
    busy: null,
  };
  useStore.setState({ song: initial, view: "stage", ended: false, pos: 0 });
  st().pushHistory(meta);
  void api.catalogUpdateTrack({ trackId: track.id, lastPlayed: Date.now() }).catch(() => {});

  // If saved stems exist on disk, load them directly (zero network needed).
  if (track.hasStems) {
    await separateIntoStage("", track.sourceId, token, track.id);
    return;
  }

  // Local import without stems yet: separate from the copied source file.
  if (track.sourceType === "local") {
    const srcPath = overrideSourcePath ?? (await api.catalogTrackSource(track.id).catch(() => null)) ?? "";
    if (!isCurrent(token)) return;
    if (!srcPath) {
      st().patchSong({ phase: "error", message: "The local audio file for this track is missing." });
      return;
    }
    st().patchSong({ sourcePath: srcPath });
    await separateIntoStage(srcPath, track.sourceId, token, track.id);
    return;
  }

  // YouTube catalog entry whose stems haven't been compressed/separated yet.
  await buildFrom(
    { id: track.sourceId, title: track.title, channel: track.artist, duration: track.duration, views: null },
    token,
    undefined,
    track.id,
  );
}

/** Search for the original → download → AI separation. Lyrics load in parallel. */
export async function openSong(meta: SongMeta) {
  // Prefer a permanently saved catalog copy if we have one (instant & offline).
  const savedCatalog = st().catalog.tracks.find((t) => t.songId === meta.id || t.id === meta.id);
  if (savedCatalog && savedCatalog.hasStems) {
    await openCatalogTrack(savedCatalog);
    return;
  }

  const token = ++loadToken;
  resetPitchTrail();
  await api.pause().catch(() => {});
  const initial: SongState = {
    meta,
    phase: "searching",
    message: "Finding the original recording…",
    progress: 0,
    info: null,
    lyrics: { status: "loading", lines: null, plain: null, instrumental: false },
    rawLyrics: null,
    originals: [],
    sourceId: null,
    sourcePath: null,
    catalogTrackId: savedCatalog?.id ?? null,
    separation: null,
    melody: null,
    userOffset: savedCatalog?.userOffset ?? 0,
    keyAuto: true,
    busy: null,
  };
  useStore.setState({ song: initial, view: "stage", ended: false, pos: 0 });
  st().pushHistory(meta);

  const saved = libraryEntry(meta.id);
  const showLyrics = (l: Lyrics) => {
    st().patchSong({ lyrics: buildLyricsState(l), rawLyrics: l });
  };
  if (savedCatalog?.lyrics) {
    showLyrics(savedCatalog.lyrics);
  } else if (saved?.lyrics) {
    showLyrics(saved.lyrics);
  } else {
    api
      .getLyrics(meta)
      .then((l) => {
        if (!isCurrent(token)) return;
        showLyrics(l);
        saveToLibrary(meta.id, { lyrics: l });
      })
      .catch(() => isCurrent(token) && st().patchSong({ lyrics: { status: "missing", lines: null, plain: null, instrumental: false } }));
  }

  // Sung before: reuse the chosen recording instead of searching again.
  if (saved?.sourceId) {
    st().patchSong({ originals: saved.originals });
    const source = saved.originals.find((r) => r.video.id === saved.sourceId)?.video ?? {
      id: saved.sourceId,
      title: meta.title,
      channel: meta.artist,
      duration: meta.duration,
      views: null,
    };
    const ready = await api.stemsCached([saved.sourceId]).catch(() => [] as string[]);
    if (!isCurrent(token)) return;
    await buildFrom(source, token, ready.length ? saved.sourcePath : undefined, savedCatalog?.id);
    return;
  }

  const q = `${meta.artist} ${meta.title.replace(/\s*[([].*?[)\]]/g, "")}`;
  const [official, plain] = await Promise.all([settle(api.ytSearch(`${q} official audio`, 8)), settle(api.ytSearch(`${q} audio`, 6))]);
  if (!isCurrent(token)) return;
  if (!official && !plain) {
    st().patchSong({ phase: "error", message: "Couldn't reach YouTube. Check your connection and try again." });
    return;
  }
  const originals = rankOriginals([...(official ?? []), ...(plain ?? [])], meta);
  st().patchSong({ originals });
  saveToLibrary(meta.id, { originals: originals.slice(0, 6) });
  if (!originals.length) {
    st().patchSong({ phase: "error", message: "No recording of this song was found." });
    return;
  }
  await buildFrom(originals[0].video, token, undefined, savedCatalog?.id);
}

async function separateIntoStage(
  path: string,
  sourceId: string,
  token: number,
  catalogTrackId?: string,
  modelId?: string,
  force = false,
) {
  const existingCatalogId =
    catalogTrackId ?? st().catalog.tracks.find((t) => t.sourceId === sourceId || t.id === sourceId)?.id ?? null;
  const modelName = modelId
    ? st().sepModels?.models.find((m) => m.id === modelId)?.name
    : undefined;
  st().patchSong({
    phase: "separating",
    message: modelName ? `Separating with ${modelName}…` : "Separating the vocals with AI…",
    sourceId,
    sourcePath: path || st().song?.sourcePath || null,
    catalogTrackId: existingCatalogId,
    separation: { job: token, fraction: 0, ready: 0, speed: 0 },
  });
  try {
    const info = await api.songSeparate(path, sourceId, token, modelId ?? null, force);
    if (!isCurrent(token)) return;
    void st().refreshSepModels();
    const songId = st().song?.meta.id;
    if (songId && !sourceId.startsWith("local_")) {
      const originals = st().song?.originals ?? [];
      saveToLibrary(songId, { sourceId, sourcePath: path, originals: originals.slice(0, 6) });
    }
    applySongKey(info);
    // Cached or catalog songs come back complete; otherwise wait for the head start.
    st().patchSong(info.separating ? { info } : { info, phase: "ready", separation: null });
    if (!st().song?.melody) {
      api
        .songMelody()
        .then((m) => {
          if (isCurrent(token) && m) st().patchSong({ melody: m });
        })
        .catch(() => {});
    }
  } catch (e) {
    if (!isCurrent(token) || errorText(e) === "superseded") return;
    if (path) {
      await fallBackToRemover(path, errorText(e), token);
    } else {
      st().patchSong({ phase: "error", message: errorText(e) });
    }
  }
}

/**
 * Prepare `video` as the song's recording. `cachedPath` skips the download
 * when the separated stems are already on disk (the backend then never
 * needs the original file).
 */
async function buildFrom(video: Video, token: number, cachedPath?: string, catalogTrackId?: string) {
  let path = cachedPath ?? "";
  if (!cachedPath) {
    st().patchSong({ phase: "downloading", message: "Downloading the original recording…", progress: 0 });
    try {
      path = await api.ytDownload(video.id);
    } catch (e) {
      if (isCurrent(token)) st().patchSong({ phase: "error", message: errorText(e) });
      return;
    }
    if (!isCurrent(token)) return;
  }
  await separateIntoStage(path, video.id, token, catalogTrackId);
}

/** When the AI can't run, the basic remover still gives a usable track. */
async function fallBackToRemover(path: string, reason: string, token: number) {
  st().toast(`AI separation unavailable (${reason}). Using the basic vocal remover instead.`, "error");
  st().patchSong({ phase: "separating", message: "Removing the vocals…", separation: null });
  try {
    const info = await api.songVocalRemoval(path);
    if (!isCurrent(token)) return;
    applySongKey(info);
    st().patchSong({ info, phase: "ready" });
  } catch (e) {
    if (isCurrent(token) && errorText(e) !== "superseded") st().patchSong({ phase: "error", message: errorText(e) });
  }
}

/** Route separator events to the current song. Call once at startup. */
export function listenForSeparation() {
  const progress = onSeparateProgress((p) => {
    const song = st().song;
    if (p.job !== loadToken || !song?.info?.separating) return;
    const patch: Partial<SongState> = { separation: p };
    if (song.phase === "separating" && p.ready >= startThreshold(p, song.info.sourceDuration)) patch.phase = "ready";
    st().patchSong(patch);
  });
  const done = onSeparateDone(({ job, info }) => {
    const song = st().song;
    if (job !== loadToken || !song) return;
    st().patchSong({ info, separation: null, phase: song.phase === "separating" ? "ready" : song.phase });
  });
  const failed = onSeparateError(({ job, message }) => {
    const song = st().song;
    if (job !== loadToken || !song?.sourcePath) return;
    void api.pause();
    void fallBackToRemover(song.sourcePath, message, job);
  });
  const melody = onSongMelody(({ job, melody }) => {
    const song = st().song;
    if (job !== loadToken || !song) return;
    st().patchSong({ melody });
  });
  return () => {
    for (const un of [progress, done, failed, melody]) void un.then((f) => f());
  };
}

/** Re-separate the currently loaded song using a specific AI separation model. */
export async function reseparateWithModel(modelId: string) {
  const song = st().song;
  if (!song?.sourceId) return;
  const token = ++loadToken;
  await api.pause().catch(() => {});
  resetPitchTrail();
  useStore.setState({ pos: 0, ended: false, playing: false });
  st().patchSong({ info: null, melody: null });
  await separateIntoStage(song.sourcePath ?? "", song.sourceId, token, song.catalogTrackId ?? undefined, modelId, true);
}

/** Use a different recording of the song (e.g. if the first had an intro). */
export async function switchSource(r: Ranked) {
  const token = ++loadToken;
  await api.pause().catch(() => {});
  resetPitchTrail();
  st().patchSong({ userOffset: 0, info: null });
  await buildFrom(r.video, token);
}

export async function switchToVocalRemover() {
  const path = st().song?.sourcePath;
  if (!path) return;
  const token = ++loadToken;
  await api.pause().catch(() => {});
  st().patchSong({ phase: "separating", message: "Removing the vocals…", separation: null });
  try {
    const info = await api.songVocalRemoval(path);
    if (!isCurrent(token)) return;
    applySongKey(info);
    st().patchSong({ info, phase: "ready" });
  } catch (e) {
    if (isCurrent(token) && errorText(e) !== "superseded") st().patchSong({ phase: "error", message: errorText(e) });
  }
}

export async function transform(semitones: number, tempo: number) {
  const song = st().song;
  if (!song?.info) return;
  st().patchSong({ busy: semitones !== song.info.semitones ? "Changing key…" : "Changing tempo…" });
  try {
    const info = await api.songTransform(semitones, tempo);
    st().patchSong({ info, busy: null });
    applySongKey(info);
  } catch (e) {
    st().patchSong({ busy: null });
    if (errorText(e) !== "superseded") st().toast(errorText(e), "error");
  }
}

export async function saveCurrentSongToCatalog(opts?: { favorite?: boolean }): Promise<CatalogTrack | null> {
  const song = st().song;
  if (!song?.sourceId) {
    st().toast("Wait until a recording is loaded before saving.", "error");
    return null;
  }
  try {
    const track = await api.catalogSaveTrack({
      songId: song.meta.id,
      title: song.meta.title,
      artist: song.meta.artist,
      album: song.meta.album,
      duration: song.info?.sourceDuration || song.meta.duration,
      artwork: song.meta.artwork,
      year: song.meta.year,
      explicit: song.meta.explicit,
      sourceId: song.sourceId,
      lyrics: song.rawLyrics,
      key: song.info?.key ?? null,
      userOffset: song.userOffset,
      favorite: opts?.favorite ?? false,
    });
    st().patchSong({ catalogTrackId: track.id });
    await st().refreshCatalog();
    st().toast(
      track.hasStems
        ? `Saved "${track.title}" to catalog (FLAC)`
        : `Saved "${track.title}" — stems will compress to FLAC once separation finishes`,
      "success",
    );
    return track;
  } catch (e) {
    st().toast(`Could not save track: ${errorText(e)}`, "error");
    return null;
  }
}

export async function playNextInQueue(): Promise<boolean> {
  const next = st().popNextQueue();
  if (!next) return false;
  if (next.catalogTrackId) {
    const track = st().catalog.tracks.find((t) => t.id === next.catalogTrackId);
    if (track) {
      await openCatalogTrack(track);
      return true;
    }
  }
  await openSong(next.meta);
  return true;
}

export function closeSong() {
  loadToken++;
  void api.songUnload();
  useStore.setState((s) => ({ song: null, view: s.lastHomeView, playing: false }));
}
