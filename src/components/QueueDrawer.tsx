import { openCatalogTrack, openSong, playNextInQueue } from "../lib/loader";
import { formatTime } from "../lib/music";
import { useStore, type QueueItem } from "../lib/store";
import { ChevronDown, ChevronUp, ListMusic, MusicNote, Play, Trash } from "./Icons";

export function QueueDrawer() {
  const open = useStore((s) => s.queueOpen);
  const queue = useStore((s) => s.queue);
  const song = useStore((s) => s.song);
  const catalog = useStore((s) => s.catalog);
  const set = useStore((s) => s.set);
  const dequeue = useStore((s) => s.dequeue);
  const moveQueue = useStore((s) => s.moveQueue);
  const clearQueue = useStore((s) => s.clearQueue);

  if (!open) return null;

  const playItem = async (item: QueueItem) => {
    dequeue(item.qid);
    set({ queueOpen: false });
    if (item.catalogTrackId) {
      const track = catalog.tracks.find((t) => t.id === item.catalogTrackId);
      if (track) {
        await openCatalogTrack(track);
        return;
      }
    }
    await openSong(item.meta);
  };

  return (
    <div className="drawer-bg" onMouseDown={(e) => e.target === e.currentTarget && set({ queueOpen: false })}>
      <div className="drawer">
        <div className="drawer-head">
          <div className="row" style={{ gap: 8 }}>
            <ListMusic style={{ width: 18, height: 18, color: "var(--accent)" }} />
            <h3>Up next</h3>
            <span className="badge">{queue.length}</span>
          </div>
          <div className="row" style={{ gap: 6 }}>
            {queue.length > 0 && (
              <button className="btn small" onClick={clearQueue}>
                Clear
              </button>
            )}
            <button className="icon-btn" onClick={() => set({ queueOpen: false })} title="Close">
              ×
            </button>
          </div>
        </div>

        {song && (
          <div className="queue-now">
            <div className="queue-section-label">Now on stage</div>
            <div className="queue-item now">
              {song.meta.artwork ? (
                <img src={song.meta.artwork.replace("600x600", "300x300")} alt="" />
              ) : (
                <div className="cat-art-ph sm">
                  <MusicNote />
                </div>
              )}
              <div className="queue-meta">
                <b>{song.meta.title}</b>
                <span>{song.meta.artist}</span>
              </div>
            </div>
          </div>
        )}

        <div className="drawer-body">
          {queue.length === 0 ? (
            <div className="queue-empty">
              <ListMusic />
              <b>Queue is empty</b>
              <p>Add songs from Discover, My Catalog, or any playlist to line up your karaoke set.</p>
            </div>
          ) : (
            <>
              <div className="row" style={{ justifyContent: "space-between", marginBottom: 10 }}>
                <span className="queue-section-label" style={{ margin: 0 }}>
                  Queued ({queue.length})
                </span>
                <button
                  className="btn small primary"
                  onClick={() => {
                    set({ queueOpen: false });
                    void playNextInQueue();
                  }}
                >
                  <Play /> Play next
                </button>
              </div>
              {queue.map((item, idx) => (
                <div key={item.qid} className="queue-item">
                  <button className="queue-play" onClick={() => void playItem(item)} title="Play now">
                    {item.meta.artwork ? (
                      <img src={item.meta.artwork.replace("600x600", "300x300")} alt="" />
                    ) : (
                      <div className="cat-art-ph sm">
                        <MusicNote />
                      </div>
                    )}
                  </button>
                  <button className="queue-meta" onClick={() => void playItem(item)}>
                    <b>{item.meta.title}</b>
                    <span>
                      {item.meta.artist}
                      {item.meta.duration > 0 ? ` · ${formatTime(item.meta.duration)}` : ""}
                    </span>
                  </button>
                  <div className="queue-btns">
                    <button className="icon-btn tiny" disabled={idx === 0} onClick={() => moveQueue(item.qid, -1)} title="Move up">
                      <ChevronUp />
                    </button>
                    <button
                      className="icon-btn tiny"
                      disabled={idx === queue.length - 1}
                      onClick={() => moveQueue(item.qid, 1)}
                      title="Move down"
                    >
                      <ChevronDown />
                    </button>
                    <button className="icon-btn tiny" onClick={() => dequeue(item.qid)} title="Remove">
                      <Trash />
                    </button>
                  </div>
                </div>
              ))}
            </>
          )}
        </div>
      </div>
    </div>
  );
}
