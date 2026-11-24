/** Модели и типы детектора лиц — общие для главного потока и Web Worker. */
export type FaceModel = "short" | "full";
export type Delegate = "gpu" | "cpu";

/** Файлы моделей в `public/mediapipe/models/` (BlazeFace float16, версия 1). */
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
