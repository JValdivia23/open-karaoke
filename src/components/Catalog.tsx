import { useMemo, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { revealItemInDir } from "@tauri-apps/plugin-opener";
import { api, errorText, onSyncProgress, type CatalogTrack, type Playlist, type SyncProgress } from "../lib/api";
import { openCatalogTrack, trackToMeta } from "../lib/loader";
import { formatTime, keyName } from "../lib/music";
import { useStore } from "../lib/store";
import {
  FileText,
  Folder,
  Heart,
  Library,
  ListMusic,
  MusicNote,
  Play,
  Plus,
  Search as SearchIcon,
  Sparkles,
  Trash,
  Upload,
} from "./Icons";

type Filter = "all" | "favorites" | "local" | `pl:${string}`;

function formatBytes(bytes: number): string {
  if (bytes <= 0) return "0 MB";
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(0)} KB`;
  if (bytes < 1024 * 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  return `${(bytes / (1024 * 1024 * 1024)).toFixed(2)} GB`;
}

export function Catalog() {
  const catalog = useStore((s) => s.catalog);
  const status = useStore((s) => s.catalogStatus);
  const refreshCatalog = useStore((s) => s.refreshCatalog);
  const enqueue = useStore((s) => s.enqueue);
  const enqueueMany = useStore((s) => s.enqueueMany);
  const set = useStore((s) => s.set);
  const toast = useStore((s) => s.toast);

  const [filter, setFilter] = useState<Filter>("all");
  const [query, setQuery] = useState("");
  const [creatingPl, setCreatingPl] = useState(false);
  const [newPlName, setNewPlName] = useState("");
  const [renamingPl, setRenamingPl] = useState<string | null>(null);
  const [renameVal, setRenameVal] = useState("");
  const [plMenuTrack, setPlMenuTrack] = useState<string | null>(null);
  const [confirmRemove, setConfirmRemove] = useState<string | null>(null);
  const [syncingTrack, setSyncingTrack] = useState<{ title: string; progress: SyncProgress } | null>(null);

  const activePlaylist: Playlist | null = useMemo(() => {
    if (!filter.startsWith("pl:")) return null;
    const id = filter.slice(3);
    return catalog.playlists.find((p) => p.id === id) ?? null;
  }, [catalog.playlists, filter]);

  const trackById = useMemo(() => new Map(catalog.tracks.map((t) => [t.id, t])), [catalog.tracks]);

  const visibleTracks = useMemo(() => {
    let list: CatalogTrack[];
    if (activePlaylist) {
      list = activePlaylist.trackIds.map((id) => trackById.get(id)).filter((t): t is CatalogTrack => !!t);
    } else if (filter === "favorites") {
      list = catalog.tracks.filter((t) => t.favorite);
    } else if (filter === "local") {
      list = catalog.tracks.filter((t) => t.sourceType === "local");
    } else {
      list = catalog.tracks;
    }
    const q = query.trim().toLowerCase();
    if (!q) return list;
    return list.filter(
      (t) =>
        t.title.toLowerCase().includes(q) ||
        t.artist.toLowerCase().includes(q) ||
        t.album.toLowerCase().includes(q),
    );
  }, [activePlaylist, catalog.tracks, filter, query, trackById]);

  const favCount = useMemo(() => catalog.tracks.filter((t) => t.favorite).length, [catalog.tracks]);
  const localCount = useMemo(() => catalog.tracks.filter((t) => t.sourceType === "local").length, [catalog.tracks]);

  const createPlaylist = async () => {
    const name = newPlName.trim();
    if (!name) return;
    try {
      const pl = await api.catalogCreatePlaylist(name);
      await refreshCatalog();
      setCreatingPl(false);
      setNewPlName("");
      setFilter(`pl:${pl.id}`);
      toast(`Created playlist "${pl.name}"`, "success");
    } catch (e) {
      toast(errorText(e), "error");
    }
  };

  const commitRename = async (playlistId: string) => {
    const name = renameVal.trim();
    if (!name) {
      setRenamingPl(null);
      return;
    }
    try {
      await api.catalogRenamePlaylist(playlistId, name);
      await refreshCatalog();
      setRenamingPl(null);
    } catch (e) {
      toast(errorText(e), "error");
    }
  };

  const deletePlaylist = async (pl: Playlist) => {
    try {
      await api.catalogDeletePlaylist(pl.id);
      await refreshCatalog();
      if (filter === `pl:${pl.id}`) setFilter("all");
      toast(`Deleted playlist "${pl.name}"`, "info");
    } catch (e) {
      toast(errorText(e), "error");
    }
  };

  const toggleFav = async (track: CatalogTrack) => {
    try {
      await api.catalogToggleFavorite(track.id);
      await refreshCatalog();
    } catch (e) {
      toast(errorText(e), "error");
    }
  };

  const toggleTrackInPlaylist = async (pl: Playlist, trackId: string) => {
    try {
      if (pl.trackIds.includes(trackId)) {
        await api.catalogPlaylistRemoveTrack(pl.id, trackId);
      } else {
        await api.catalogPlaylistAddTrack(pl.id, trackId);
      }
      await refreshCatalog();
    } catch (e) {
      toast(errorText(e), "error");
    }
  };

  const attachLyrics = async (track: CatalogTrack) => {
    try {
      const picked = await open({
        multiple: false,
        title: `Select lyrics for "${track.title}"`,
        filters: [{ name: "Lyrics", extensions: ["lrc", "txt"] }],
      });
      if (!picked || typeof picked !== "string") return;
      const lyrics = await api.catalogParseLyricsFile(picked);
      await api.catalogUpdateTrack({ trackId: track.id, lyrics });
      await refreshCatalog();
      toast(`Attached lyrics to "${track.title}"`, "success");
    } catch (e) {
      toast(`Could not load lyrics: ${errorText(e)}`, "error");
    }
  };

  const autoSyncTrack = async (track: CatalogTrack) => {
    if (syncingTrack) return;
    setSyncingTrack({ title: track.title, progress: { stage: "starting", label: "Preparing Whisper…", fraction: 0 } });
    const unlisten = await onSyncProgress((progress) => setSyncingTrack({ title: track.title, progress }));
    try {
      await api.songAutoSyncLyrics(null, track.id);
      await refreshCatalog();
      toast(`Auto-synced lyrics for "${track.title}" (word-by-word LRC saved)`, "success");
    } catch (e) {
      toast(`Auto-sync failed: ${errorText(e)}`, "error");
    } finally {
      unlisten();
      setSyncingTrack(null);
    }
  };

  const removeTrack = async (track: CatalogTrack) => {
    try {
      await api.catalogRemoveTrack(track.id);
      await refreshCatalog();
      setConfirmRemove(null);
      toast(`Removed "${track.title}" from catalog`, "info");
    } catch (e) {
      toast(errorText(e), "error");
    }
  };

  const queueAll = (tracks: CatalogTrack[]) => {
    if (!tracks.length) return;
    enqueueMany(tracks.map((t) => ({ meta: trackToMeta(t), catalogTrackId: t.id })));
  };

  const playAll = async (tracks: CatalogTrack[]) => {
    if (!tracks.length) return;
    const [first, ...rest] = tracks;
    if (rest.length) {
      enqueueMany(rest.map((t) => ({ meta: trackToMeta(t), catalogTrackId: t.id })));
    }
    await openCatalogTrack(first);
  };

  return (
    <div className="catalog-view" onClick={() => plMenuTrack && setPlMenuTrack(null)}>
      <aside className="catalog-side">
        <div className="catalog-side-group">
          <div className="catalog-side-label">Library</div>
          <button className={`cat-nav ${filter === "all" ? "on" : ""}`} onClick={() => setFilter("all")}>
            <Library />
            <span>All saved</span>
            <b>{catalog.tracks.length}</b>
          </button>
          <button className={`cat-nav ${filter === "favorites" ? "on" : ""}`} onClick={() => setFilter("favorites")}>
            <Heart filled={filter === "favorites"} />
            <span>Favorites</span>
            <b>{favCount}</b>
          </button>
          <button className={`cat-nav ${filter === "local" ? "on" : ""}`} onClick={() => setFilter("local")}>
            <Upload />
            <span>Local files</span>
            <b>{localCount}</b>
          </button>
        </div>

        <div className="catalog-side-group" style={{ flex: 1, minHeight: 0, display: "flex", flexDirection: "column" }}>
          <div className="catalog-side-head">
            <span className="catalog-side-label">Playlists</span>
            <button className="icon-btn tiny" onClick={() => setCreatingPl(true)} title="New playlist">
              <Plus />
            </button>
          </div>
          {creatingPl && (
            <div className="name-row" style={{ marginBottom: 8 }}>
              <input
                autoFocus
                className="text-input"
                placeholder="Playlist name…"
                value={newPlName}
                maxLength={40}
                onChange={(e) => setNewPlName(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter") void createPlaylist();
                  if (e.key === "Escape") {
                    setCreatingPl(false);
                    setNewPlName("");
                  }
                }}
              />
              <button className="btn small primary" onClick={() => void createPlaylist()} disabled={!newPlName.trim()}>
                Add
              </button>
            </div>
          )}
          <div className="catalog-playlists">
            {catalog.playlists.map((pl) =>
              renamingPl === pl.id ? (
                <div key={pl.id} className="name-row" style={{ marginBottom: 6 }}>
                  <input
                    autoFocus
                    className="text-input"
                    value={renameVal}
                    maxLength={40}
                    onChange={(e) => setRenameVal(e.target.value)}
                    onBlur={() => void commitRename(pl.id)}
                    onKeyDown={(e) => {
                      if (e.key === "Enter") void commitRename(pl.id);
                      if (e.key === "Escape") setRenamingPl(null);
                    }}
                  />
                </div>
              ) : (
                <div key={pl.id} className={`cat-nav pl-row ${filter === `pl:${pl.id}` ? "on" : ""}`}>
                  <button
                    className="pl-main"
                    onClick={() => setFilter(`pl:${pl.id}`)}
                    onDoubleClick={() => {
                      setRenamingPl(pl.id);
                      setRenameVal(pl.name);
                    }}
                    title="Double-click to rename"
                  >
                    <ListMusic />
                    <span>{pl.name}</span>
                    <b>{pl.trackIds.length}</b>
                  </button>
                  <button
                    className="pl-del"
                    title="Delete playlist"
                    onClick={(e) => {
                      e.stopPropagation();
                      void deletePlaylist(pl);
                    }}
                  >
                    ×
                  </button>
                </div>
              ),
            )}
            {!catalog.playlists.length && !creatingPl && (
              <p className="help" style={{ margin: "4px 6px" }}>
                Create playlists for parties, warmups, or genres.
              </p>
            )}
          </div>
        </div>

        {status && (
          <div className="catalog-storage">
            <div>
              <b>{formatBytes(status.totalBytes)}</b> saved locally
            </div>
            <div className="dim" title={status.dir}>
              Lossless FLAC · never auto-pruned
            </div>
            <button
              className="btn small"
              style={{ width: "100%", marginTop: 8 }}
              onClick={() => revealItemInDir(status.dir).catch((e) => toast(errorText(e), "error"))}
            >
              <Folder /> Open folder
            </button>
          </div>
        )}
      </aside>

      <main className="catalog-main">
        <div className="catalog-top">
          <div>
            <h2>
              {activePlaylist
                ? activePlaylist.name
                : filter === "favorites"
                  ? "Favorites"
                  : filter === "local"
                    ? "Local files"
                    : "My Catalog"}
            </h2>
            <div className="sub">
              {visibleTracks.length} {visibleTracks.length === 1 ? "song" : "songs"} · works 100% offline
            </div>
          </div>
          <div className="row">
            {visibleTracks.length > 0 && (
              <>
                <button className="btn small" onClick={() => queueAll(visibleTracks)} title="Add visible songs to party queue">
                  <ListMusic /> Queue all
                </button>
                <button className="btn small primary" onClick={() => void playAll(visibleTracks)}>
                  <Play /> Sing all
                </button>
              </>
            )}
            <button className="btn small" onClick={() => set({ importOpen: true })}>
              <Upload /> Import audio
            </button>
          </div>
        </div>

        <div className="catalog-search">
          <SearchIcon />
          <input
            value={query}
            placeholder="Filter your local catalog by title, artist, or album…"
            onChange={(e) => setQuery(e.target.value)}
            spellCheck={false}
          />
          {query && (
            <button className="x-clear" onClick={() => setQuery("")}>
              ×
            </button>
          )}
        </div>

        {syncingTrack && (
          <div className="sync-banner">
            <div className="row" style={{ justifyContent: "space-between", marginBottom: 6 }}>
              <span>
                <Sparkles style={{ width: 14, height: 14, color: "var(--accent)", verticalAlign: "-2px", marginRight: 6 }} />
                <b>{syncingTrack.title}</b> · {syncingTrack.progress.label}
              </span>
              <b>{Math.round(syncingTrack.progress.fraction * 100)}%</b>
            </div>
            <div className="progress">
              <div style={{ width: `${Math.max(4, syncingTrack.progress.fraction * 100)}%` }} />
            </div>
          </div>
        )}

        {visibleTracks.length === 0 ? (
          <div className="catalog-empty">
            <div className="catalog-empty-icon">
              <MusicNote />
            </div>
            <h3>
              {query
                ? `No saved songs match “${query}”`
                : activePlaylist
                  ? `“${activePlaylist.name}” is empty`
                  : filter === "favorites"
                    ? "No favorites yet"
                    : "Your offline catalog is empty"}
            </h3>
            <p>
              {query
                ? "Try a different search term or clear the filter."
                : activePlaylist
                  ? "Add tracks from your catalog using the playlist menu on any song."
                  : "Save any song while singing to keep its FLAC stems permanently, or import your own MP3, FLAC, or WAV files."}
            </p>
            {!query && (
              <div className="row" style={{ justifyContent: "center" }}>
                <button className="btn primary" onClick={() => set({ importOpen: true })}>
                  <Upload /> Import local audio
                </button>
                <button className="btn" onClick={() => set({ view: "search" })}>
                  <SearchIcon /> Discover songs
                </button>
              </div>
            )}
          </div>
        ) : (
          <div className="catalog-list">
            {visibleTracks.map((t) => (
              <div key={t.id} className="cat-row">
                <button className="cat-play-art" onClick={() => void openCatalogTrack(t)} title={`Sing "${t.title}"`}>
                  {t.artwork ? (
                    <img src={t.artwork.replace("600x600", "300x300")} alt="" loading="lazy" />
                  ) : (
                    <div className="cat-art-ph">
                      <MusicNote />
                    </div>
                  )}
                  <span className="cat-art-play">
                    <Play />
                  </span>
                </button>

                <button className="cat-info" onClick={() => void openCatalogTrack(t)}>
                  <div className="cat-title">
                    {t.title}
                    {t.sourceType === "local" && <span className="pill">Local</span>}
                    {t.hasStems ? (
                      <>
                        <span className="pill ok" title="Compressed lossless stems saved on disk">
                          {t.stemFormat.toUpperCase()} · {formatBytes(t.stemBytes)}
                        </span>
                        {t.sepModel === "kara_2" ? (
                          <span className="pill ok">Karaoke 2</span>
                        ) : t.sepModel === "inst_hq_5" ? (
                          <span className="pill">HQ 5</span>
                        ) : (
                          <span className="pill">HQ 3</span>
                        )}
                      </>
                    ) : (
                      <span className="pill warn">Separates on play</span>
                    )}
                    {t.key && <span className="pill">{keyName(t.key.tonic, t.key.minor ? 2 : 1)}</span>}
                    {t.lyrics?.synced ? (
                      <span className="pill">LRC</span>
                    ) : t.lyrics?.plain ? (
                      <span className="pill">Lyrics</span>
                    ) : null}
                  </div>
                  <div className="cat-sub">
                    {t.artist}
                    {t.album ? ` · ${t.album}` : ""}
                    {t.duration > 0 ? ` · ${formatTime(t.duration)}` : ""}
                  </div>
                </button>

                <div className="cat-actions" onClick={(e) => e.stopPropagation()}>
                  <button
                    className={`icon-btn ${t.favorite ? "fav-on" : ""}`}
                    title={t.favorite ? "Remove favorite" : "Favorite"}
                    onClick={() => void toggleFav(t)}
                  >
                    <Heart filled={t.favorite} />
                  </button>
                  <button
                    className="icon-btn"
                    title="Add to queue"
                    onClick={() => enqueue(trackToMeta(t), t.id)}
                  >
                    <ListMusic />
                  </button>
                  <button
                    className="icon-btn"
                    title="Attach .lrc or .txt lyrics file"
                    onClick={() => void attachLyrics(t)}
                  >
                    <FileText />
                  </button>
                  {t.hasStems && (
                    <button
                      className="icon-btn"
                      disabled={!!syncingTrack}
                      title="Auto-sync lyrics word-by-word with local Whisper"
                      onClick={() => void autoSyncTrack(t)}
                    >
                      <Sparkles />
                    </button>
                  )}

                  <div style={{ position: "relative" }}>
                    <button
                      className="icon-btn"
                      title="Add to playlist"
                      onClick={() => setPlMenuTrack(plMenuTrack === t.id ? null : t.id)}
                    >
                      <Plus />
                    </button>
                    {plMenuTrack === t.id && (
                      <div className="cat-popover">
                        <div className="cat-popover-title">Playlists</div>
                        {catalog.playlists.length === 0 ? (
                          <div className="help" style={{ margin: "4px 8px 6px" }}>
                            No playlists yet.
                          </div>
                        ) : (
                          catalog.playlists.map((pl) => {
                            const has = pl.trackIds.includes(t.id);
                            return (
                              <button key={pl.id} className={`cat-pop-item ${has ? "on" : ""}`} onClick={() => void toggleTrackInPlaylist(pl, t.id)}>
                                <span>{has ? "✓" : "+"}</span>
                                {pl.name}
                              </button>
                            );
                          })
                        )}
                      </div>
                    )}
                  </div>

                  {activePlaylist ? (
                    <button
                      className="icon-btn"
                      title={`Remove from "${activePlaylist.name}"`}
                      onClick={() => void toggleTrackInPlaylist(activePlaylist, t.id)}
                    >
                      <Trash />
                    </button>
                  ) : confirmRemove === t.id ? (
                    <button className="btn small danger" onClick={() => void removeTrack(t)}>
                      Delete?
                    </button>
                  ) : (
                    <button
                      className="icon-btn"
                      title="Delete from catalog"
                      onClick={() => setConfirmRemove(t.id)}
                    >
                      <Trash />
                    </button>
                  )}
                </div>
              </div>
            ))}
          </div>
        )}
      </main>
    </div>
  );
}
