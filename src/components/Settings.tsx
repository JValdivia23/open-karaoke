import { useEffect, useState } from "react";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import { revealItemInDir } from "@tauri-apps/plugin-opener";
import { api, errorText, type DeviceList } from "../lib/api";
import { syncAllParams, useStore } from "../lib/store";
import { Select } from "./Controls";
import { Folder } from "./Icons";

const BUFFERS = [
  { label: "Auto (system default — best for PipeWire)", value: 0 },
  { label: "64 samples (lowest latency)", value: 64 },
  { label: "128 samples", value: 128 },
  { label: "256 samples", value: 256 },
  { label: "512 samples", value: 512 },
  { label: "1024 samples", value: 1024 },
  { label: "2048 samples (safest)", value: 2048 },
];

export async function openAudio() {
  const { audioPrefs, toast } = useStore.getState();
  try {
    const status = await api.audioOpen(audioPrefs.input, audioPrefs.output, audioPrefs.buffer);
    useStore.setState({ audio: status });
    syncAllParams();
    if (status.inputError) toast(`Microphone unavailable: ${status.inputError}`, "error");
    return status;
  } catch (e) {
    toast(`Audio device error: ${errorText(e)}`, "error");
    return null;
  }
}

export function Settings() {
  const open = useStore((s) => s.settingsOpen);
  const prefs = useStore((s) => s.audioPrefs);
  const audio = useStore((s) => s.audio);
  const catalogStatus = useStore((s) => s.catalogStatus);
  const sepModels = useStore((s) => s.sepModels);
  const refreshCatalog = useStore((s) => s.refreshCatalog);
  const refreshSepModels = useStore((s) => s.refreshSepModels);
  const toast = useStore((s) => s.toast);
  const set = useStore((s) => s.set);
  const [devices, setDevices] = useState<DeviceList | null>(null);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    if (open) {
      api.audioDevices().then(setDevices).catch(() => setDevices(null));
      void refreshCatalog();
      void refreshSepModels();
    }
  }, [open, refreshCatalog, refreshSepModels]);

  if (!open) return null;

  const setModel = async (modelId: string) => {
    try {
      const updated = await api.setSeparationModel(modelId);
      useStore.setState({ sepModels: updated });
      const chosen = updated.models.find((m) => m.id === updated.active);
      toast(`Default separation model: ${chosen?.name ?? updated.active}`, "success");
    } catch (e) {
      toast(errorText(e), "error");
    }
  };

  const chooseCatalogDir = async () => {
    try {
      const picked = await openDialog({
        directory: true,
        multiple: false,
        title: "Choose local catalog folder",
        defaultPath: catalogStatus?.dir,
      });
      if (!picked || typeof picked !== "string") return;
      await api.catalogSetDir(picked);
      await refreshCatalog();
      toast("Updated local catalog folder", "success");
    } catch (e) {
      toast(errorText(e), "error");
    }
  };

  const resetCatalogDir = async () => {
    try {
      await api.catalogSetDir(null);
      await refreshCatalog();
      toast("Reset catalog folder to default", "info");
    } catch (e) {
      toast(errorText(e), "error");
    }
  };

  const apply = async (p: Partial<typeof prefs>) => {
    set({ audioPrefs: { ...prefs, ...p } });
    setBusy(true);
    await openAudio();
    setBusy(false);
  };

  const opt = (list: string[] | undefined, def: string | null | undefined) => [
    { label: `System default${def ? ` (${def})` : ""}`, value: "" },
    ...(list ?? []).map((d) => ({ label: d, value: d })),
  ];

  return (
    <div className="modal-bg" onMouseDown={(e) => e.target === e.currentTarget && set({ settingsOpen: false })}>
      <div className="modal">
        <h3>Audio setup</h3>
        <div className="sub">Headphones give the best experience: no feedback, and you hear the autotune exactly as recorded.</div>

        <label>Microphone</label>
        <Select value={prefs.input ?? ""} options={opt(devices?.inputs, devices?.defaultInput)} onChange={(v) => apply({ input: v || null })} />

        <label>Output</label>
        <Select value={prefs.output ?? ""} options={opt(devices?.outputs, devices?.defaultOutput)} onChange={(v) => apply({ output: v || null })} />

        <label>Buffer size</label>
        <Select value={prefs.buffer ?? 0} options={BUFFERS} onChange={(v) => apply({ buffer: v || null })} />
        <p className="help">Auto lets PipeWire/ALSA pick a glitch-free buffer size. Lower fixed sizes reduce voice delay if your hardware supports them.</p>

        {audio && (
          <div className="status-box">
            <span>Output</span>
            <b>{audio.output}</b>
            <span>Microphone</span>
            <b className={audio.inputError ? "err" : ""}>{audio.inputError ?? audio.input ?? "None"}</b>
            <span>Sample rate</span>
            <b>{(audio.sampleRate / 1000).toFixed(1)} kHz</b>
            <span>Voice latency</span>
            <b>≈ {Math.round(audio.latencyMs)} ms</b>
          </div>
        )}

        {sepModels && (
          <>
            <h3 style={{ marginTop: 22, fontSize: 16 }}>Vocal separation model</h3>
            <div className="sub" style={{ marginBottom: 10 }}>
              Choose whether to keep chorus/backing vocals or remove all vocals completely.
            </div>
            <Select
              value={sepModels.active}
              options={sepModels.models.map((m) => ({
                label: `${m.name}${m.installed ? "" : " (downloads on use)"}`,
                value: m.id,
              }))}
              onChange={(v) => void setModel(v)}
            />
            <p className="help">{sepModels.models.find((m) => m.id === sepModels.active)?.description}</p>
          </>
        )}

        <h3 style={{ marginTop: 22, fontSize: 16 }}>Local catalog</h3>
        <div className="sub" style={{ marginBottom: 10 }}>
          Saved tracks, lossless FLAC stems, lyrics, and playlists are stored here and never auto-pruned.
        </div>
        {catalogStatus && (
          <div className="status-box" style={{ gridTemplateColumns: "auto 1fr" }}>
            <span>Folder</span>
            <b style={{ wordBreak: "break-all" }}>{catalogStatus.dir}</b>
            <span>Saved</span>
            <b>
              {catalogStatus.trackCount} {catalogStatus.trackCount === 1 ? "track" : "tracks"} ·{" "}
              {(catalogStatus.totalBytes / (1024 * 1024)).toFixed(1)} MB
            </b>
          </div>
        )}
        <div className="row" style={{ marginTop: 10, flexWrap: "wrap" }}>
          <button className="btn small" onClick={() => void chooseCatalogDir()}>
            <Folder /> Change folder…
          </button>
          {catalogStatus && (
            <button className="btn small" onClick={() => revealItemInDir(catalogStatus.dir).catch((e) => toast(errorText(e), "error"))}>
              Open folder
            </button>
          )}
          {catalogStatus && catalogStatus.dir !== catalogStatus.defaultDir && (
            <button className="btn small" onClick={() => void resetCatalogDir()}>
              Reset to default
            </button>
          )}
        </div>

        <div className="row" style={{ justifyContent: "flex-end", marginTop: 20 }}>
          <button className="btn" disabled={busy} onClick={() => apply({})}>
            Reconnect
          </button>
          <button className="btn primary" onClick={() => set({ settingsOpen: false })}>
            Done
          </button>
        </div>
      </div>
    </div>
  );
}
