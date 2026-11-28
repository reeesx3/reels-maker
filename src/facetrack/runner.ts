/**
 * Детекция лиц по запросам этапа `facetrack` (Rust ждёт ответы и сам считает трек).
 *
 * - Слушатель — на уровне `App`: пользователь может быть на любом экране.
 * - Запросы приходят по клипу (`facetrack://request`), как только готовы его кадры; при
 *   монтировании забираются и уже отправленные (`facetrack_pending`) — событие без
 *   слушателя теряется.
 * - Кадры клипа раздаются пулу детекторов (главный поток + Web Worker, `pool.ts`); JPEG
 *   декодируются с запасом вперёд, пока детекторы заняты. Детекция в главном потоке —
 *   ~5 мс (GPU), между кадрами цикл ждёт картинку, и интерфейс успевает отвечать. Таймеров
 *   в цикле нет: в свёрнутом окне Chromium их замедляет.
 * - `facetrack_progress` — не чаще 4 раз в секунду: прогресс этапа и «пульс» для его
 *   таймаута. Ошибка загрузки MediaPipe — `facetrack_progress(…, error)`: этап не ждёт.
 * - `facetrack://cancel` или ответ «Устаревший запуск…» — цикл этого запуска прекращается.
 */
import {
  facetrackPending,
  onJobState,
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
import { t } from "../lib/strings";
import { loadImage } from "./detector";
import type { FaceBox } from "./models";
import { createPool, type Pool, type Slot } from "./pool";

/** Модель и порог по замеру этапа 8 (full-range, 320 px, GPU → CPU). Rust отбирает рамки
 * сам (≥ 0,7 начинает дорожку, ≥ 0,45 продолжает) — сюда приходят все от 0,3. */
const MODEL = "full" as const;
const MODEL_NAME = "blaze_face_full_range";
const MIN_SCORE = 0.3;
const PROGRESS_MS = 250;
/** Второй детектор в Web Worker (`pool.ts`). */
const USE_WORKER = !(import.meta.env.DEV && localStorage.getItem("facetrack.worker") === "off");
/** Делегат Worker — тот же GPU, что у главного потока: у делегатов разные оценки
 * уверенности (на общих планах CPU чаще даёт ложные лица ≥ 0,6), а пороги трека подобраны на
 * GPU. CPU — только откат, если GPU не поднялся. */
const WORKER_DELEGATE =
  import.meta.env.DEV && localStorage.getItem("facetrack.workerDelegate") === "cpu" ? "cpu" : "gpu";
/** Сколько кадров декодировать вперёд. */
const AHEAD = 4;

interface Run {
  jobId: string;
  runId: string;
  queue: FacetrackClipRequest[];
  seen: Set<string>;
  stopped: boolean;
}

let run: Run | null = null;
let pumping = false;
let pool: Promise<Pool> | null = null;

const errorText = (err: unknown) => (err instanceof Error ? err.message : String(err));
const isStale = (err: unknown) => errorText(err).includes("Stale framing run");
const round = (v: number) => Math.round(v * 10000) / 10000;
const roundBox = (b: FaceBox): FaceBox => ({
  x: round(b.x),
  y: round(b.y),
  w: round(b.w),
  h: round(b.h),
  score: round(b.score),
});

function getPool(): Promise<Pool> {
  if (!pool) {
    pool = createPool(MODEL, MIN_SCORE, USE_WORKER, WORKER_DELEGATE).then(
      (p) => {
        console.info(
          "[facetrack] detectors:",
          p.slots.map((x) => `${x.name} ${x.delegate}`).join(", "),
          p.notes.join("; "),
        );
        return p;
      },
      (err: unknown) => {
        pool = null;
        throw err;
      },
    );
  }
  return pool;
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
  let p: Pool;
  try {
    p = await getPool();
  } catch (err) {
    r.stopped = true;
    await facetrackProgress(
      r.jobId,
      r.runId,
      clip.clipId,
      0,
      t.facetrack.loadFailed(errorText(err)),
    ).catch(() => undefined);
    return;
  }
  const files = clip.frames;
  const n = files.length;
  const results: FaceBox[][] = new Array<FaceBox[]>(n);
  const loading = new Map<number, Promise<HTMLImageElement | null>>();
  const load = (f: FrameRef | undefined): Promise<HTMLImageElement | null> =>
    f ? loadImage(frameSrc(f.file)).catch(() => null) : Promise.resolve(null);
  /** Кадр `i` и запас вперёд: декодирование идёт, пока детекторы заняты. */
  const take = (i: number) => {
    for (let k = i; k < Math.min(n, i + AHEAD); k += 1) {
      if (!loading.has(k)) loading.set(k, load(files[k]));
    }
    const img = loading.get(i) ?? load(files[i]);
    loading.delete(i);
    return img;
  };
  let next = 0;
  let done = 0;
  let last = performance.now();
  let failure: string | null = null;
  const slots = [...p.slots];

  const lane = async (slot: Slot): Promise<number> => {
    let mine = 0;
    while (!r.stopped && failure === null) {
      const i = next;
      if (i >= n) return mine;
      next += 1;
      const img = await take(i);
      if (r.stopped) return mine;
      try {
        results[i] = img ? (await slot.detect(img)).map(roundBox) : [];
      } catch (err) {
        if (slot.name === "worker" && slots.length > 1) {
          // Worker упал — кадр повторяется в главном потоке, дальше без Worker.
          slots.splice(slots.indexOf(slot), 1);
          p.slots = p.slots.filter((s) => s !== slot);
          console.warn("[facetrack] Worker:", errorText(err));
          const main = slots[0];
          results[i] = img && main ? (await main.detect(img)).map(roundBox) : [];
        } else {
          failure = t.facetrack.detectFailed(errorText(err));
          return mine;
        }
      }
      done += 1;
      mine += 1;
      const now = performance.now();
      if (now - last >= PROGRESS_MS) {
        last = now;
        facetrackProgress(r.jobId, r.runId, clip.clipId, done).catch((err: unknown) => {
          if (isStale(err)) r.stopped = true;
        });
      }
    }
    return mine;
  };
  const t0 = performance.now();
  const counts = await Promise.all(slots.map(lane));
  console.info(
    `[facetrack] ${clip.clipId}: ${n} frames in ${(performance.now() - t0).toFixed(0)} ms, ` +
      slots.map((x, k) => `${x.name} ${counts[k]}`).join(", "),
  );
  if (r.stopped) return;
  if (failure !== null) {
    r.stopped = true;
    pool = null;
    await facetrackProgress(r.jobId, r.runId, clip.clipId, done, failure).catch(() => undefined);
    return;
  }
  const frames: FaceFrame[] = files.map((f, i) => ({ t: f.t, faces: results[i] ?? [] }));
  try {
    await saveFaces(r.jobId, r.runId, clip.clipId, {
      frameW: clip.frameW,
      frameH: clip.frameH,
      model: MODEL_NAME,
      delegate: p.slots[0]?.delegate ?? "cpu",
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
    // Прогрев детектора, пока идут ранние этапы (распознавание речи — минуты): иначе
    // загрузка WASM и компиляция шейдеров (~2–5 с вместе с ffmpeg) ложатся на «Кадрирование».
    onJobState((state) => {
      if (alive && state.status === "running" && state.stages.facetrack !== "done") {
        getPool().catch(() => undefined);
      }
    }),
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
