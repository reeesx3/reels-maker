import { useEffect, useEffectEvent, useState, type ReactNode } from "react";

import { onFileDrop, type UnlistenFn } from "../lib/ipc";
import { t } from "../lib/strings";

interface DropZoneProps {
  /** Вызывается с настоящими путями брошенных файлов. */
  onDrop: (paths: string[]) => void;
  children: ReactNode;
}

/**
 * Большая зона drag-and-drop. Слушает перетаскивание файлов во всё окно
 * и подсвечивается, пока файл находится над окном.
 */
export function DropZone({ onDrop, children }: DropZoneProps) {
  const [hovering, setHovering] = useState(false);

  const handleDrop = useEffectEvent((paths: string[]) => {
    setHovering(false);
    onDrop(paths);
  });

  useEffect(() => {
    let disposed = false;
    let unlisten: UnlistenFn | undefined;

    onFileDrop({
      onEnter: () => setHovering(true),
      onDrop: (paths) => handleDrop(paths),
      onLeave: () => setHovering(false),
    })
      .then((fn) => {
        if (disposed) fn();
        else unlisten = fn;
      })
      .catch((err: unknown) => console.error("drag-and-drop listener failed", err));

    return () => {
      disposed = true;
      unlisten?.();
    };
  }, []);

  return (
    <div
      className={[
        "relative flex min-h-72 w-full max-w-3xl flex-col items-center justify-center",
        "rounded-3xl border-2 border-dashed px-10 py-12 text-center transition-colors duration-150",
        hovering
          ? "border-accent-400 bg-accent-500/10"
          : "border-line-strong bg-surface-1 hover:border-zinc-500",
      ].join(" ")}
    >
      {children}
      {hovering && (
        <div className="pointer-events-none absolute inset-0 flex items-center justify-center rounded-3xl bg-zinc-950/80">
          <p className="text-xl font-medium text-accent-300">{t.import.release}</p>
        </div>
      )}
    </div>
  );
}
