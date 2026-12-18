import { useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { api, errorText, type Lyrics } from "../lib/api";
import { openCatalogTrack } from "../lib/loader";
import { formatTime } from "../lib/music";
import { useStore } from "../lib/store";
import { FileText, MusicNote, Play, Search as SearchIcon, Upload } from "./Icons";

export function ImportModal() {
  const isOpen = useStore((s) => s.importOpen);
  const set = useStore((s) => s.set);
  const refreshCatalog = useStore((s) => s.refreshCatalog);
  const toast = useStore((s) => s.toast);

  const [audioPath, setAudioPath] = useState("");
  const [title, setTitle] = useState("");
  const [artist, setArtist] = useState("");
  const [album, setAlbum] = useState("");
  const [year, setYear] = useState<string | null>(null);
  const [duration, setDuration] = useState(0);
  const [lyricsPath, setLyricsPath] = useState<string | null>(null);
  const [fetchedLyrics, setFetchedLyrics] = useState<Lyrics | null>(null);
  const [fetchingLyrics, setFetchingLyrics] = useState(false);
  const [busy, setBusy] = useState(false);

  if (!isOpen) return null;

  const reset = () => {
    setAudioPath("");
    setTitle("");
    setArtist("");
    setAlbum("");
    setYear(null);
    setDuration(0);
    setLyricsPath(null);
    setFetchedLyrics(null);
  };

  const close = () => {
    if (busy) return;
    reset();
    set({ importOpen: false });
  };

  const pickAudio = async () => {
    try {
      const picked = await open({
        multiple: false,
        title: "Choose an audio file",
        filters: [
          {
            name: "Audio files",
            extensions: ["mp3", "flac", "wav", "m4a", "ogg", "opus", "aac", "mp4", "mkv", "webm"],
          },
        ],
      });
      if (!picked || typeof picked !== "string") return;
      setAudioPath(picked);
      setFetchedLyrics(null);
      const probed = await api.catalogProbeAudio(picked);
      setTitle(probed.title);
      setArtist(probed.artist);
      setAlbum(probed.album);
      setYear(probed.year);
      setDuration(probed.duration);
      setLyricsPath(probed.sidecarLrc);
      if (probed.sidecarLrc) {
        toast("Found matching .lrc lyrics file automatically", "success");
      }
    } catch (e) {
      toast(`Could not read audio file: ${errorText(e)}`, "error");
    }
  };

  const pickLyrics = async () => {
    try {
      const picked = await open({
        multiple: false,
        title: "Choose a lyrics file (.lrc or .txt)",
        filters: [{ name: "Lyrics", extensions: ["lrc", "txt"] }],
      });
      if (!picked || typeof picked !== "string") return;
      setLyricsPath(picked);
      setFetchedLyrics(null);
    } catch (e) {
      toast(errorText(e), "error");
    }
  };

  const fetchLrclib = async () => {
    if (!title.trim()) return;
    setFetchingLyrics(true);
    try {
      const l = await api.getLyrics({
        id: "local",
        title: title.trim(),
        artist: artist.trim(),
        album: album.trim(),
        duration,
        artwork: null,
        year,
        explicit: false,
      });
      if (l.synced || l.plain || l.instrumental) {
        setFetchedLyrics(l);
        setLyricsPath(null);
        toast(l.synced ? "Found time-synced lyrics on LRCLIB" : "Found plain lyrics on LRCLIB", "success");
      } else {
        toast("No lyrics found on LRCLIB for this title/artist", "info");
      }
    } catch (e) {
      toast(`LRCLIB lookup failed: ${errorText(e)}`, "error");
    } finally {
      setFetchingLyrics(false);
    }
  };

  const submit = async (singNow: boolean) => {
    if (!audioPath || !title.trim()) return;
    setBusy(true);
    try {
      const res = await api.catalogImportLocal({
        audioPath,
        title: title.trim(),
        artist: artist.trim() || "Unknown Artist",
        album: album.trim(),
        year,
        duration,
        lyricsPath,
        lyrics: fetchedLyrics,
      });
      await refreshCatalog();
      reset();
      set({ importOpen: false });
      toast(`Imported "${res.track.title}" into your catalog`, "success");
      if (singNow) {
        await openCatalogTrack(res.track, res.sourcePath);
      } else {
        set({ view: "catalog" });
      }
    } catch (e) {
      toast(`Import failed: ${errorText(e)}`, "error");
    } finally {
      setBusy(false);
    }
  };

  const fileName = audioPath ? audioPath.split(/[/\\]/).pop() : "";
  const lyricsName = lyricsPath ? lyricsPath.split(/[/\\]/).pop() : "";

  return (
    <div className="modal-bg" onMouseDown={(e) => e.target === e.currentTarget && close()}>
      <div className="modal" style={{ width: "min(520px, 100%)" }}>
        <h3>Import local audio</h3>
        <div className="sub">
          Add any MP3, FLAC, WAV, M4A, or OGG from your computer. Open Karaoke separates the vocals locally and saves compressed FLAC stems permanently.
        </div>

        <label>Audio file</label>
        <button className="pick-box" onClick={() => void pickAudio()} disabled={busy}>
          <MusicNote />
          <div className="pick-meta">
            <b>{fileName || "Choose an audio file…"}</b>
            <span>
              {audioPath
                ? duration > 0
                  ? `${formatTime(duration)} · click to change`
                  : "Click to change"
                : "MP3, FLAC, WAV, M4A, OGG, OPUS"}
            </span>
          </div>
          <Upload />
        </button>

        {audioPath && (
          <>
            <div className="two" style={{ marginTop: 14 }}>
              <div>
                <label style={{ marginTop: 0 }}>Title</label>
                <input className="text-input full" value={title} onChange={(e) => setTitle(e.target.value)} />
              </div>
              <div>
                <label style={{ marginTop: 0 }}>Artist</label>
                <input className="text-input full" value={artist} onChange={(e) => setArtist(e.target.value)} />
              </div>
            </div>

            <label>Album (optional)</label>
            <input className="text-input full" value={album} onChange={(e) => setAlbum(e.target.value)} placeholder="Optional" />

            <label>Lyrics (optional)</label>
            <div className="row">
              <button className="btn small" style={{ flex: 1 }} onClick={() => void pickLyrics()} disabled={busy}>
                <FileText /> {lyricsName || "Attach .lrc / .txt file"}
              </button>
              <button className="btn small" onClick={() => void fetchLrclib()} disabled={busy || fetchingLyrics || !title.trim()}>
                <SearchIcon /> {fetchingLyrics ? "Searching…" : "Fetch LRCLIB"}
              </button>
            </div>
            {(lyricsPath || fetchedLyrics) && (
              <p className="help" style={{ color: "var(--ok)" }}>
                {lyricsPath
                  ? `Using lyrics file: ${lyricsName}`
                  : fetchedLyrics?.synced
                    ? "Synced LRC lyrics ready from LRCLIB"
                    : "Plain lyrics ready from LRCLIB"}
              </p>
            )}
          </>
        )}

        <div className="row" style={{ justifyContent: "flex-end", marginTop: 22 }}>
          <button className="btn" onClick={close} disabled={busy}>
            Cancel
          </button>
          <button className="btn" onClick={() => void submit(false)} disabled={!audioPath || !title.trim() || busy}>
            Save to catalog
          </button>
          <button className="btn primary" onClick={() => void submit(true)} disabled={!audioPath || !title.trim() || busy}>
            <Play /> {busy ? "Importing…" : "Import & Sing"}
          </button>
        </div>
      </div>
    </div>
  );
}
