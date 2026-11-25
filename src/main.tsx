import { StrictMode } from "react";
import { createRoot } from "react-dom/client";

import { App } from "./App";
import "./index.css";

if (import.meta.env.DEV) {
  // Замеры детектора лиц через CDP (этап 8).
  void import("./facetrack/bench");
}

createRoot(document.getElementById("root") as HTMLElement).render(
  <StrictMode>
    <App />
  </StrictMode>,
);
