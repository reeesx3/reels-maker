/**
 * Пул детекторов лиц: один в главном потоке, второй — в Web Worker. Кадры клипа раздаются
 * тому, кто свободен; главный поток декодирует JPEG (через `Image`) с запасом вперёд и
 * передаёт кадры в Worker как `ImageBitmap`. Замер этапа 8: один детектор в главном потоке —
 * ~9 мс на кадр (5 детекция + 2,5 загрузка + конкуренция с ffmpeg), бюджет этапа не сходился.
 * Worker не поднялся — работает один главный поток.
 */
import { detectFaces, loadDetector, type LoadedDetector } from "./detector";
import type { Delegate, FaceBox, FaceModel } from "./models";
import type { WorkerRequest, WorkerResponse } from "./worker";

export interface Slot {
  name: "main" | "worker";
  delegate: Delegate;
  detect(img: HTMLImageElement | HTMLCanvasElement): Promise<FaceBox[]>;
}

export interface Pool {
  slots: Slot[];
  /** Почему без Worker (для консоли). */
  notes: string[];
}

const WORKER_INIT_MS = 20_000;

/** Уступить очереди задач (ввод, ответы Worker): цепочка уже готовых промисов иначе держит
 * поток целиком. `MessageChannel`, а не `setTimeout`: таймеры в свёрнутом окне замедляются. */
export function yieldToEventLoop(): Promise<void> {
  return new Promise((resolve) => {
    const ch = new MessageChannel();
    ch.port1.onmessage = () => resolve();
    ch.port2.postMessage(null);
  });
}

function mainSlot(d: LoadedDetector): Slot {
  return {
    name: "main",
    delegate: d.delegate,
    detect: async (img) => {
      const faces = detectFaces(d.detector, img);
      await yieldToEventLoop();
      return faces;
    },
  };
}

function workerSlot(model: FaceModel, minScore: number, delegate: Delegate): Promise<Slot> {
  const worker = new Worker(new URL("./worker.ts", import.meta.url), { type: "module" });
  const pending = new Map<number, { ok: (f: FaceBox[]) => void; fail: (e: Error) => void }>();
  let nextId = 0;
  return new Promise<Slot>((resolve, reject) => {
    const timer = setTimeout(() => {
      worker.terminate();
      reject(new Error("Worker did not respond"));
    }, WORKER_INIT_MS);
    worker.onerror = (e) => {
      clearTimeout(timer);
      worker.terminate();
      const err = new Error(`Worker: ${e.message || "load error"}`);
      for (const p of pending.values()) p.fail(err);
      pending.clear();
      reject(err);
    };
    worker.onmessage = (e: MessageEvent<WorkerResponse>) => {
      const m = e.data;
      if (m.type === "ready") {
        clearTimeout(timer);
        resolve({
          name: "worker",
          delegate: m.delegate,
          detect: async (img) => {
            const bitmap = await createImageBitmap(img);
            const id = nextId++;
            return new Promise<FaceBox[]>((ok, fail) => {
              pending.set(id, { ok, fail });
              const req: WorkerRequest = { type: "detect", id, bitmap };
              worker.postMessage(req, [bitmap]);
            });
          },
        });
      } else if (m.type === "faces") {
        pending.get(m.id)?.ok(m.faces);
        pending.delete(m.id);
      } else if (m.id !== undefined) {
        pending.get(m.id)?.fail(new Error(m.message));
        pending.delete(m.id);
      } else {
        clearTimeout(timer);
        worker.terminate();
        reject(new Error(m.message));
      }
    };
    const init: WorkerRequest = { type: "init", model, minScore, delegate };
    worker.postMessage(init);
  });
}

/** Главный детектор обязателен (ошибка — исключение), Worker — по возможности. */
export async function createPool(
  model: FaceModel,
  minScore: number,
  useWorker: boolean,
  workerDelegate: Delegate,
): Promise<Pool> {
  const [main, worker] = await Promise.allSettled([
    loadDetector(model, "gpu", minScore),
    useWorker ? workerSlot(model, minScore, workerDelegate) : Promise.reject(new Error("disabled")),
  ]);
  if (main.status === "rejected") throw main.reason;
  const notes: string[] = [];
  if (main.value.gpuError) notes.push(`main thread without GPU: ${main.value.gpuError}`);
  const slots = [mainSlot(main.value)];
  if (worker.status === "fulfilled") slots.push(worker.value);
  else notes.push(`no Worker: ${String(worker.reason)}`);
  // Прогрев: первая детекция компилирует шейдеры GPU (~1 с) — делаем её заранее.
  const blank = document.createElement("canvas");
  blank.width = 320;
  blank.height = 180;
  await Promise.all(slots.map((s) => s.detect(blank).catch(() => [])));
  return { slots, notes };
}
