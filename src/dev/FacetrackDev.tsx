/**
 * Dev-блок кадрирования (только debug-сборка): для выбранного клипа — кадр детекции с рамками
 * всех лиц (серые — отброшенные, зелёная — главное лицо сцены) и кропом (жёлтый), склейки,
 * график по времени (центр лица сырой / после медианы, центр кропа по симуляции и по ключевым
 * кадрам), «Пересчитать трек» по сохранённым рамкам с подменой параметров (без детекции) и
 * превью 360p с рамкой кропа поверх полного кадра — главный инструмент проверки «без дёрганий».
 */
import { useEffect, useMemo, useState } from "react";

import { errorText } from "../lib/format";
import {
  exportTrackPreview,
  frameSrc,
  getJobResult,
  getTrack,
  previewSrc,
  recomputeTrack,
  type ClipsFile,
  type TrackKeyframe,
  type TrackParamsPatch,
  type TrackView,
} from "../lib/ipc";

/** Как выражение рендера: кусочно-линейно, за краями — крайние значения. */
function xAt(keys: TrackKeyframe[], t: number): number | null {
  if (keys.length === 0) return null;
  let i = 0;
  while (i < keys.length && keys[i]!.t <= t) i += 1;
  if (i === 0) return keys[0]!.x;
  if (i === keys.length) return keys[i - 1]!.x;
  const a = keys[i - 1]!;
  const b = keys[i]!;
  return a.x + ((b.x - a.x) * (t - a.t)) / (b.t - a.t);
}

const PARAMS: { key: keyof TrackParamsPatch; label: string; def: number; step: number }[] = [
  { key: "deadZone", label: "мёртвая зона, cw", def: 0.15, step: 0.01 },
  { key: "vMax", label: "скорость, cw/с", def: 0.6, step: 0.05 },
  { key: "vFast", label: "у края, cw/с", def: 1.5, step: 0.1 },
  { key: "accel", label: "ускорение, cw/с²", def: 1.5, step: 0.1 },
  { key: "minScore", label: "уверенность", def: 0.7, step: 0.05 },
  { key: "trackShare", label: "порог blur", def: 0.35, step: 0.05 },
];

export function FacetrackDev({ jobId, running }: { jobId: string; running: boolean }) {
  const [clips, setClips] = useState<ClipsFile | null>(null);
  const [clipId, setClipId] = useState<string | null>(null);
  const [view, setView] = useState<TrackView | null>(null);
  const [frame, setFrame] = useState(0);
  const [params, setParams] = useState<Record<string, number>>(() =>
    Object.fromEntries(PARAMS.map((p) => [p.key, p.def])),
  );
  const [preview, setPreview] = useState<{ clipId: string; path: string } | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    getJobResult(jobId)
      .then((r) => {
        if (cancelled) return;
        setClips(r.clips);
        setClipId(r.clips?.clips[0]?.id ?? null);
      })
      .catch((err: unknown) => !cancelled && setError(errorText(err)));
    return () => {
      cancelled = true;
    };
  }, [jobId]);

  useEffect(() => {
    if (!clipId) return;
    let cancelled = false;
    getTrack(jobId, clipId)
      .then((v) => {
        if (cancelled) return;
        setView(v);
        setFrame(0);
      })
      .catch((err: unknown) => !cancelled && setError(errorText(err)));
    return () => {
      cancelled = true;
    };
  }, [jobId, clipId]);

  const act = async (name: string, f: () => Promise<void>) => {
    setBusy(name);
    setError(null);
    try {
      await f();
    } catch (err) {
      setError(errorText(err));
    } finally {
      setBusy(null);
    }
  };

  /** Главное лицо: `"<t>:<номер рамки>"`. */
  const mainFaces = useMemo(() => {
    const set = new Set<string>();
    for (const s of view?.debug?.scenes ?? []) {
      const tr = s.main != null ? s.tracks[s.main] : undefined;
      for (const [t, i] of tr?.points ?? []) set.add(`${t.toFixed(3)}:${i}`);
    }
    return set;
  }, [view]);

  return (
    <section className="w-full max-w-3xl rounded-2xl border border-amber-500/30 bg-zinc-900/80 p-4 text-sm select-text">
      <header className="mb-3 flex flex-wrap items-center gap-2">
        <h3 className="font-semibold text-amber-300">dev: кадрирование</h3>
        {clips?.clips.map((c) => (
          <button
            key={c.id}
            type="button"
            onClick={() => setClipId(c.id)}
            className={`cursor-pointer rounded px-2 py-0.5 font-mono text-xs ${
              c.id === clipId ? "bg-amber-500/30 text-amber-100" : "bg-zinc-800 text-zinc-400"
            }`}
          >
            {c.id}
          </button>
        ))}
      </header>
      {error && <p className="mb-2 text-red-300">{error}</p>}
      {view && <Info view={view} />}
      {view && view.frames.length > 0 && (
        <FrameView view={view} index={frame} mainFaces={mainFaces} onIndex={setFrame} />
      )}
      {view?.debug && <Chart view={view} />}
      <div className="mt-3 flex flex-wrap items-end gap-2">
        {PARAMS.map((p) => (
          <label key={p.key} className="flex flex-col text-xs text-zinc-400">
            {p.label}
            <input
              type="number"
              step={p.step}
              value={params[p.key]}
              onChange={(e) => setParams({ ...params, [p.key]: Number(e.target.value) })}
              className="w-24 rounded bg-zinc-800 px-1 py-0.5 text-zinc-100"
            />
          </label>
        ))}
        <button
          type="button"
          disabled={!clipId || busy !== null || running || !view?.faces}
          onClick={() =>
            void act("recompute", async () => {
              if (clipId) setView(await recomputeTrack(jobId, clipId, params));
            })
          }
          className="btn-secondary px-3 py-1"
        >
          Пересчитать трек
        </button>
        <button
          type="button"
          disabled={!clipId || busy !== null}
          onClick={() =>
            void act("preview", async () => {
              if (clipId) setPreview({ clipId, path: await exportTrackPreview(jobId, clipId) });
            })
          }
          className="btn-secondary px-3 py-1"
        >
          {busy === "preview" ? "Готовлю превью…" : "Превью с рамкой"}
        </button>
      </div>
      {preview && preview.clipId === clipId && (
        <video
          key={preview.path}
          src={previewSrc(preview.path)}
          controls
          className="mt-3 w-full rounded bg-black"
        />
      )}
    </section>
  );
}

function Info({ view }: { view: TrackView }) {
  const t = view.track;
  return (
    <p className="mb-2 font-mono text-xs text-zinc-400">
      кадр {view.srcW}×{view.srcH}, кроп {view.cropW}×{view.cropH} ·{" "}
      {t
        ? `${t.mode === "track" ? `трек, ${t.keyframes.length} точек` : "размытый фон"} · лицо ${Math.round(t.faceShare * 100)} % · склейки ${t.cuts.map((c) => c.toFixed(2)).join(", ") || "—"}`
        : "трека нет (по центру)"}
      {view.faces && ` · ${view.faces.model}, ${view.faces.delegate}`}
    </p>
  );
}

function FrameView({
  view,
  index,
  mainFaces,
  onIndex,
}: {
  view: TrackView;
  index: number;
  mainFaces: Set<string>;
  onIndex: (i: number) => void;
}) {
  const f = view.frames[Math.min(index, view.frames.length - 1)]!;
  const faces = view.faces?.frames.find((x) => Math.abs(x.t - f.t) < 1e-3)?.faces ?? [];
  const keys = view.track?.mode === "track" ? view.track.keyframes : [];
  const x = xAt(keys, f.t) ?? (view.track?.mode === "blur" ? null : (view.srcW - view.cropW) / 2);
  const W = 480;
  const H = (W * view.srcH) / view.srcW;
  return (
    <div className="flex flex-col gap-1">
      <div className="relative" style={{ width: W, height: H }}>
        <img src={frameSrc(f.file)} alt="" width={W} height={H} className="absolute inset-0" />
        <svg width={W} height={H} className="absolute inset-0">
          {faces.map((b, i) => {
            const main = mainFaces.has(`${f.t.toFixed(3)}:${i}`);
            return (
              <g key={i}>
                <rect
                  x={b.x * W}
                  y={b.y * H}
                  width={b.w * W}
                  height={b.h * H}
                  fill="none"
                  stroke={main ? "#22c55e" : b.score >= 0.7 ? "#a1a1aa" : "#71717a"}
                  strokeDasharray={b.score >= 0.7 ? undefined : "3 3"}
                  strokeWidth={main ? 3 : 1.5}
                />
                <text x={b.x * W} y={b.y * H - 2} fontSize={10} fill="#e4e4e7">
                  {b.score.toFixed(2)}
                </text>
              </g>
            );
          })}
          {x != null && (
            <rect
              x={(x / view.srcW) * W}
              y={0}
              width={(view.cropW / view.srcW) * W}
              height={H}
              fill="none"
              stroke="#facc15"
              strokeWidth={2}
            />
          )}
        </svg>
      </div>
      <input
        type="range"
        min={0}
        max={view.frames.length - 1}
        value={index}
        onChange={(e) => onIndex(Number(e.target.value))}
        style={{ width: W }}
      />
      <span className="font-mono text-xs text-zinc-500">
        {f.t.toFixed(2)} с · лиц {faces.length}
      </span>
    </div>
  );
}

function Chart({ view }: { view: TrackView }) {
  const d = view.debug!;
  const W = 640;
  const H = 200;
  const sx = (t: number) => (t / Math.max(view.len, 0.1)) * W;
  const sy = (x: number) => H - (x / view.srcW) * H;
  const half = view.cropW / 2;
  const line = (pts: [number, number][], dx = 0) =>
    pts.map(([t, x], i) => `${i ? "L" : "M"}${sx(t).toFixed(1)},${sy(x + dx).toFixed(1)}`).join("");
  const keys = view.track?.mode === "track" ? view.track.keyframes : [];
  return (
    <svg width={W} height={H} className="mt-2 rounded bg-zinc-950">
      {(view.track?.cuts ?? view.faces?.cuts ?? []).map((c) => (
        <line key={c} x1={sx(c)} x2={sx(c)} y1={0} y2={H} stroke="#ef4444" strokeDasharray="4 3" />
      ))}
      {d.raw.map(([t, x], i) => (
        <circle key={i} cx={sx(t)} cy={sy(x)} r={1.8} fill="#71717a" />
      ))}
      <path d={line(d.target)} fill="none" stroke="#60a5fa" strokeWidth={1} />
      <path d={line(d.sim, half)} fill="none" stroke="#22c55e" strokeWidth={1.5} />
      <path
        d={line(
          keys.map((k) => [k.t, k.x] as [number, number]),
          half,
        )}
        fill="none"
        stroke="#facc15"
        strokeWidth={1}
        strokeDasharray="2 2"
      />
      <text x={4} y={12} fontSize={10} fill="#a1a1aa">
        серые — центр лица, синяя — после медианы, зелёная — центр кропа, жёлтая — ключевые кадры
      </text>
    </svg>
  );
}
