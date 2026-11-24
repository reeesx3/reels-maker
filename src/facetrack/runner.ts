/**
 * Детекция лиц по запросам этапа `facetrack` (Rust ждёт ответы и сам считает трек).
 *
 * - Слушатель — на уровне `App`: пользователь может быть на любом экране.
 * - Запросы приходят по клипу (`facetrack://request`), как только готовы его кадры; при
 *   монтировании забираются и уже отправленные (`facetrack_pending`) — событие без
 *   слушателя теряется.
 * - Кадры обрабатываются по одному в главном потоке; следующий JPEG грузится, пока
 *   детектируется текущий. Детекция кадра — ~5 мс (GPU), между кадрами цикл ждёт загрузку
 *   картинки, и интерфейс успевает отвечать. Таймеров в цикле нет: в свёрнутом окне
 *   Chromium их замедляет.
 * - `facetrack_progress` — не чаще 4 раз в секунду: прогресс этапа и «пульс» для его
 *   таймаута. Ошибка загрузки MediaPipe — `facetrack_progress(…, error)`: этап не ждёт.
 * - `facetrack://cancel` или ответ «Устаревший запуск…» — цикл этого запуска прекращается.
 */
import {
  facetrackPending,
  facetrackProgress,
  frameSrc,
  onFacetrackCancel,
  onFacetrackRequest,
  saveFaces,
  type FaceFrame,
  type FacetrackClipRequest,
  type FacetrackRequest,
  type FrameRef,
} from "../lib/ipc";
import { detectFaces, loadDetector, loadImage, type LoadedDetector } from "./detector";

/** Модель и порог по замеру этапа 8 (full-range, 320 px, GPU → CPU). Rust отбирает рамки
 * сам (≥ 0,7 начинает дорожку, ≥ 0,45 продолжает) — сюда приходят все от 0,3. */
const MODEL = "full" as const;
const MODEL_NAME = "blaze_face_full_range";
const MIN_SCORE = 0.3;
const PROGRESS_MS = 250;

interface Run {
  jobId: string;
  runId: string;
  queue: FacetrackClipRequest[];
  seen: Set<string>;
  stopped: boolean;
}

let run: Run | null = null;
let pumping = false;
let detector: Promise<LoadedDetector> | null = null;

const errorText = (err: unknown) => (err instanceof Error ? err.message : String(err));
const isStale = (err: unknown) => errorText(err).includes("Устаревший запуск");
const round = (v: number) => Math.round(v * 10000) / 10000;

function getDetector(): Promise<LoadedDetector> {
  if (!detector) {
    detector = loadDetector(MODEL, "gpu", MIN_SCORE).catch((err: unknown) => {
      detector = null;
      throw err;
    });
  }
  return detector;
}

function handleRequest(req: FacetrackRequest) {
  if (!run || run.jobId !== req.jobId || run.runId !== req.runId) {
    if (run) run.stopped = true;
    run = { jobId: req.jobId, runId: req.runId, queue: [], seen: new Set(), stopped: false };
  }
  for (const clip of req.clips) {
    if (run.seen.has(clip.clipId)) continue;
    run.seen.add(clip.clipId);
    run.queue.push(clip);
  }
  void pump();
}

function stopRun(jobId: string, runId: string) {
  if (run && run.jobId === jobId && run.runId === runId) {
    run.stopped = true;
    run = null;
  }
}

async function pump() {
  if (pumping) return;
  pumping = true;
  try {
    for (;;) {
      const r = run;
      const clip = r?.queue.shift();
      if (!r || !clip || r.stopped) break;
      await processClip(r, clip);
    }
  } finally {
    pumping = false;
  }
}

async function processClip(r: Run, clip: FacetrackClipRequest) {
  let d: LoadedDetector;
  try {
    d = await getDetector();
  } catch (err) {
    r.stopped = true;
    await facetrackProgress(
      r.jobId,
      r.runId,
      clip.clipId,
      0,
      `модуль распознавания лиц не загрузился (${errorText(err)})`,
    ).catch(() => undefined);
    return;
  }
  const frames: FaceFrame[] = [];
  let last = performance.now();
  const files = clip.frames;
  const load = (f: FrameRef | undefined): Promise<HTMLImageElement | null> =>
    f ? loadImage(frameSrc(f.file)).catch(() => null) : Promise.resolve(null);
  let next = load(files[0]);
  for (const [i, f] of files.entries()) {
    const img = await next;
    if (r.stopped) return;
    next = load(files[i + 1]);
    let faces: FaceFrame["faces"] = [];
    if (img) {
      try {
        faces = detectFaces(d.detector, img).map((b) => ({
          x: round(b.x),
          y: round(b.y),
          w: round(b.w),
          h: round(b.h),
          score: round(b.score),
        }));
      } catch (err) {
        r.stopped = true;
        detector = null;
        await facetrackProgress(
          r.jobId,
          r.runId,
          clip.clipId,
          i,
          `ошибка распознавания лиц (${errorText(err)})`,
        ).catch(() => undefined);
        return;
      }
    }
    frames.push({ t: f.t, faces });
    const now = performance.now();
    if (now - last >= PROGRESS_MS) {
      last = now;
      facetrackProgress(r.jobId, r.runId, clip.clipId, i + 1).catch((err: unknown) => {
        if (isStale(err)) r.stopped = true;
      });
    }
  }
  try {
    await saveFaces(r.jobId, r.runId, clip.clipId, {
      frameW: clip.frameW,
      frameH: clip.frameH,
      model: MODEL_NAME,
      delegate: d.delegate,
      frames,
    });
  } catch (err) {
    if (isStale(err)) r.stopped = true;
    else console.error("[facetrack] save_faces:", errorText(err));
  }
}

/** Подписаться на запросы этапа; возвращает отписку. */
export function startFacetrackListener(): () => void {
  let alive = true;
  const unlisten = [
    onFacetrackRequest((req) => alive && handleRequest(req)),
    onFacetrackCancel((ev) => alive && stopRun(ev.jobId, ev.runId)),
  ];
  facetrackPending()
    .then((req) => {
      if (alive && req && req.clips.length > 0) handleRequest(req);
    })
    .catch(() => undefined);
  return () => {
    alive = false;
    for (const u of unlisten) void u.then((f) => f());
  };
}
