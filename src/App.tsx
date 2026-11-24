import { useEffect } from "react";

import { startFacetrackListener } from "./facetrack/runner";
import { Import } from "./screens/Import";
import { Progress } from "./screens/Progress";
import { Results } from "./screens/Results";
import { useAppStore } from "./store/app";

/** Переключение экранов через Zustand, без роутера. Детекция лиц для этапа «Кадрирование»
 * слушает запросы на уровне приложения: пользователь может быть на любом экране. */
export function App() {
  const screen = useAppStore((s) => s.screen);
  useEffect(() => startFacetrackListener(), []);
  if (screen === "progress") return <Progress />;
  if (screen === "results") return <Results />;
  return <Import />;
}
