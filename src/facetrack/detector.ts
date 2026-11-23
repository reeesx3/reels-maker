/**
 * MediaPipe Face Detector из локальных файлов: WASM — `public/mediapipe/wasm/` (копия из
 * node_modules, `scripts/copy-mediapipe.mjs`), модели — `public/mediapipe/models/`. Никаких
 * запросов в сеть: всё грузится с собственного источника приложения (CSP `'self'`).
 */
import { FaceDetector, type Detection } from "@mediapipe/tasks-vision";

export type FaceModel = "short" | "full";
export type Delegate = "gpu" | "cpu";

export const MODEL_FILES: Record<FaceModel, string> = {
  short: "blaze_face_short_range.tflite",
  full: "blaze_face_full_range.tflite",
};

/** Рамка лица в долях кадра 0–1. */
export interface FaceBox {
  x: number;
  y: number;
  w: number;
  h: number;
  score: number;
}

export interface LoadedDetector {
  detector: FaceDetector;
  model: FaceModel;
  /** Делегат, который реально заработал (GPU мог откатиться на CPU). */
  delegate: Delegate;
  /** Почему не GPU (если просили GPU). */
  gpuError?: string;
  loadMs: number;
}

const url = (path: string) => new URL(path, window.location.href).href;

const wasmFileset = () => ({
  wasmLoaderPath: url("/mediapipe/wasm/vision_wasm_internal.js"),
  wasmBinaryPath: url("/mediapipe/wasm/vision_wasm_internal.wasm"),
});

async function create(model: FaceModel, delegate: Delegate, minScore: number) {
  return FaceDetector.createFromOptions(wasmFileset(), {
    baseOptions: {
      modelAssetPath: url(`/mediapipe/models/${MODEL_FILES[model]}`),
      delegate: delegate === "gpu" ? "GPU" : "CPU",
    },
    runningMode: "IMAGE",
    minDetectionConfidence: minScore,
  });
}

/** Загрузить детектор; GPU при ошибке инициализации откатывается на CPU. */
export async function loadDetector(
  model: FaceModel,
  delegate: Delegate,
  minScore = 0.3,
): Promise<LoadedDetector> {
  const t0 = performance.now();
  if (delegate === "cpu") {
    const detector = await create(model, "cpu", minScore);
    return { detector, model, delegate: "cpu", loadMs: performance.now() - t0 };
  }
  try {
    const detector = await create(model, "gpu", minScore);
    return { detector, model, delegate: "gpu", loadMs: performance.now() - t0 };
  } catch (err) {
    const detector = await create(model, "cpu", minScore);
    return {
      detector,
      model,
      delegate: "cpu",
      gpuError: err instanceof Error ? err.message : String(err),
      loadMs: performance.now() - t0,
    };
  }
}

/** Рамки лиц на кадре в долях кадра. */
export function detectFaces(
  detector: FaceDetector,
  image: HTMLImageElement | ImageBitmap,
): FaceBox[] {
  const w = image instanceof HTMLImageElement ? image.naturalWidth : image.width;
  const h = image instanceof HTMLImageElement ? image.naturalHeight : image.height;
  const res = detector.detect(image);
  return res.detections.flatMap((d: Detection) => {
    const b = d.boundingBox;
    if (!b || w === 0 || h === 0) return [];
    return [
      {
        x: b.originX / w,
        y: b.originY / h,
        w: b.width / w,
        h: b.height / h,
        score: d.categories[0]?.score ?? 0,
      },
    ];
  });
}

/** Загрузить кадр через `Image` (asset protocol разрешён в `img-src`, `fetch` — нет). */
export function loadImage(src: string): Promise<HTMLImageElement> {
  return new Promise((resolve, reject) => {
    const img = new Image();
    // asset protocol — другой источник: без CORS WebGL MediaPipe отказывается брать кадр.
    img.crossOrigin = "anonymous";
    img.onload = () => resolve(img);
    img.onerror = () => reject(new Error(`не удалось загрузить кадр ${src}`));
    img.src = src;
  });
}
