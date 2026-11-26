import { assetSrc } from "./ipc";

const loaded = new Map<string, Promise<void>>();

/**
 * Подключить TTF субтитров (`resources/fonts`) через asset protocol. Имя семейства —
 * имя файла: у каждого пресета свой файл начертания, синтетический полужирный не нужен.
 */
export function ensureFont(fontFile: string, fontPath: string): Promise<void> {
  let p = loaded.get(fontFile);
  if (!p) {
    const face = new FontFace(fontFile, `url("${assetSrc(fontPath)}")`);
    p = face.load().then((f) => {
      document.fonts.add(f);
    });
    p.catch(() => loaded.delete(fontFile));
    loaded.set(fontFile, p);
  }
  return p;
}
