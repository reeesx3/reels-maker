import { useEffect, useState } from "react";

import { errorText } from "../lib/format";
import { getApiKeys, type ApiKeyCheck, type ApiKeyStatus } from "../lib/ipc";
import { t } from "../lib/strings";

/** Текст результата проверки ключа: сообщение Rust + подсказка по коду. */
export const checkText = (c: ApiKeyCheck): string =>
  c.ok
    ? t.keys.works
    : [c.message.replace(/[.!]?$/, "."), t.keys.hints[c.code]].filter(Boolean).join(" ");

/** Ключи из Credential Manager; `reload` — перечитать. */
export function useApiKeys() {
  const [keys, setKeys] = useState<ApiKeyStatus[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [version, setVersion] = useState(0);
  useEffect(() => {
    let cancelled = false;
    getApiKeys()
      .then((k) => !cancelled && setKeys(k))
      .catch((err: unknown) => !cancelled && setError(errorText(err)));
    return () => {
      cancelled = true;
    };
  }, [version]);
  return { keys, error, reload: () => setVersion((v) => v + 1) };
}
