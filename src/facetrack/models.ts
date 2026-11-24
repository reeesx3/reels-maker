/** Модели и типы детектора лиц — общие для главного потока и Web Worker. */
/** Замер этапа 8: short-range на средних планах находила лицо в 18–62 % кадров — только full. */
export type FaceModel = "full";
export type Delegate = "gpu" | "cpu";

/** Файлы моделей в `public/mediapipe/models/` (BlazeFace float16, версия 1). */
export const MODEL_FILES: Record<FaceModel, string> = {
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
