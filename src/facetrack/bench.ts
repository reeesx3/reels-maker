/**
 * Только debug: замеры моделей, размеров кадра и делегатов (этап 8, решение 7). Подключается
 * из main.tsx в dev-сборке и вешает `window.__facetrackBench` для запуска через CDP.
 */
import { facetrackExtract, frameSrc, type ExtractedClip } from "../lib/ipc";
import {
  detectFaces,
  loadDetector,
  loadImage,
  type Delegate,
  type FaceBox,
  type FaceModel,
} from "./detector";

interface BenchFrame {
  clipId: string;
  t: number;
  faces: FaceBox[];
}

interface BenchResult {
  model: FaceModel;
  delegate: Delegate;
  gpuError?: string;
  loadMs: number;
  frames: number;
  /** Загрузка и декодирование JPEG, мс на кадр. */
  imageMs: number;
  /** Детекция, мс на кадр (без первого кадра — прогрев). */
  detectMs: number;
  firstDetectMs: number;
  results: BenchFrame[];
}

async function run(
  clips: ExtractedClip[],
  model: FaceModel,
  delegate: Delegate,
  minScore = 0.3,
): Promise<BenchResult> {
  const d = await loadDetector(model, delegate, minScore);
  const results: BenchFrame[] = [];
  let imageMs = 0;
  let detectMs = 0;
  let firstDetectMs = 0;
  let n = 0;
  for (const c of clips) {
    for (const f of c.frames) {
      const t0 = performance.now();
      const img = await loadImage(frameSrc(f.file));
      const t1 = performance.now();
      const faces = detectFaces(d.detector, img);
      const t2 = performance.now();
      imageMs += t1 - t0;
      if (n === 0) firstDetectMs = t2 - t1;
      else detectMs += t2 - t1;
      n += 1;
      results.push({ clipId: c.clipId, t: f.t, faces });
    }
  }
  d.detector.close();
  return {
    model,
    delegate: d.delegate,
    gpuError: d.gpuError,
    loadMs: d.loadMs,
    frames: n,
    imageMs: imageMs / Math.max(n, 1),
    detectMs: detectMs / Math.max(n - 1, 1),
    firstDetectMs,
    results,
  };
}

declare global {
  interface Window {
    __facetrackBench?: {
      extract: typeof facetrackExtract;
      run: typeof run;
    };
  }
}

window.__facetrackBench = { extract: facetrackExtract, run };
