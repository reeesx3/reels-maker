import { useEffect } from "react";

import { KeyboardHelp, Toasts } from "./components/common";
import { startFacetrackListener } from "./facetrack/runner";
import { useHotkeys } from "./hooks/useHotkeys";
import { Clips } from "./screens/Clips";
import { Import } from "./screens/Import";
import { Progress } from "./screens/Progress";
import { useAppStore } from "./store/app";

/** Переключение экранов через Zustand, без роутера. Детекция лиц для этапа «Кадрирование»
 * и правки клипов слушает запросы на уровне приложения: пользователь может быть на любом
 * экране. Окно горячих клавиш — `?` / F1 на любом экране. */
export function App() {
  const screen = useAppStore((s) => s.screen);
  const setHelp = useAppStore((s) => s.setHelp);
  useEffect(() => startFacetrackListener(), []);
  useHotkeys(0, [
    { key: "?", shift: true, handler: () => setHelp(true) },
    { key: "F1", handler: () => setHelp(true) },
  ]);
  return (
    <>
      {screen === "progress" ? <Progress /> : screen === "clips" ? <Clips /> : <Import />}
      <Toasts />
      <KeyboardHelp />
    </>
  );
}
