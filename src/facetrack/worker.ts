/**
 * Второй детектор лиц в Web Worker (module worker): кадры приходят из главного потока как
 * `ImageBitmap` (главный поток декодирует JPEG через `Image` — у asset protocol нет `fetch`),
 * ответ — рамки в долях кадра. MediaPipe в module worker грузит ES-модульный вариант WASM
 * (`vision_wasm_module_internal.*`), делегат GPU — через `OffscreenCanvas`, при ошибке — CPU.
 */
import { FaceDetector } from "@mediapipe/tasks-vision";

import { MODEL_FILES, type Delegate, type FaceBox, type FaceModel } from "./models";

export type WorkerRequest =
  | { type: "init"; model: FaceModel; minScore: number; delegate: Delegate }
  | { type: "detect"; id: number; bitmap: ImageBitmap };

export type WorkerResponse =
  | { type: "ready"; delegate: Delegate; gpuError?: string }
  | { type: "faces"; id: number; faces: FaceBox[] }
  | { type: "error"; id?: number; message: string };

const scope = self as unknown as {
  onmessage: ((e: MessageEvent<WorkerRequest>) => void) | null;
  postMessage(m: WorkerResponse): void;
};

const url = (path: string) => new URL(path, self.location.origin).href;
let detector: FaceDetector | null = null;

async function create(model: FaceModel, delegate: Delegate, minScore: number) {
  return FaceDetector.createFromOptions(
    {
      wasmLoaderPath: url("/mediapipe/wasm/vision_wasm_module_internal.js"),
      wasmBinaryPath: url("/mediapipe/wasm/vision_wasm_module_internal.wasm"),
    },
    {
      baseOptions: {
        modelAssetPath: url(`/mediapipe/models/${MODEL_FILES[model]}`),
        delegate: delegate === "gpu" ? "GPU" : "CPU",
      },
      runningMode: "IMAGE",
      minDetectionConfidence: minScore,
    },
  );
}

const message = (err: unknown) => (err instanceof Error ? err.message : String(err));

scope.onmessage = (e) => {
  const req = e.data;
  if (req.type === "init") {
    void (async () => {
      try {
        if (req.delegate === "cpu") {
          detector = await create(req.model, "cpu", req.minScore);
          scope.postMessage({ type: "ready", delegate: "cpu" });
          return;
        }
        try {
          detector = await create(req.model, "gpu", req.minScore);
          scope.postMessage({ type: "ready", delegate: "gpu" });
        } catch (err) {
          detector = await create(req.model, "cpu", req.minScore);
          scope.postMessage({ type: "ready", delegate: "cpu", gpuError: message(err) });
        }
      } catch (err) {
        scope.postMessage({ type: "error", message: message(err) });
      }
    })();
    return;
  }
  const { id, bitmap } = req;
  try {
    if (!detector) throw new Error("детектор не загружен");
    const { width: w, height: h } = bitmap;
    const faces = detector.detect(bitmap).detections.flatMap((d) => {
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
    scope.postMessage({ type: "faces", id, faces });
  } catch (err) {
    scope.postMessage({ type: "error", id, message: message(err) });
  } finally {
    bitmap.close();
  }
};
