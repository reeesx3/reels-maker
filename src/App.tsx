import { Import } from "./screens/Import";
import { Progress } from "./screens/Progress";
import { Results } from "./screens/Results";
import { useAppStore } from "./store/app";

/** Переключение экранов через Zustand, без роутера. */
export function App() {
  const screen = useAppStore((s) => s.screen);
  if (screen === "progress") return <Progress />;
  if (screen === "results") return <Results />;
  return <Import />;
}
