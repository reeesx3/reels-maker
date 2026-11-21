import { Import } from "./screens/Import";
import { Progress } from "./screens/Progress";
import { useAppStore } from "./store/app";

/** Переключение экранов через Zustand, без роутера. */
export function App() {
  const screen = useAppStore((s) => s.screen);
  return screen === "progress" ? <Progress /> : <Import />;
}
