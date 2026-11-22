# Фикстуры этапа highlights

Формат ответов API: `{ status, headers, body }`. `headers` урезаны до нужных
(`content-type`, `retry-after`, `x-ratelimit-*`), `body` — тело как есть. Ключей нет; id
организации, запроса и ответа Groq заменены на `XXXX…`.

| Файл | Откуда |
|---|---|
| `gemini_ok.json` | живой ответ `gemini-3.1-flash-lite` (`thinkingLevel: minimal`) на `synthetic_ru.json`, 21.11.2026 |
| `gemini_bad_request.json` | живой ответ: неверное значение `thinkingLevel` (400 `INVALID_ARGUMENT`) |
| `gemini_invalid_key.json` | живой ответ на неверный ключ (400 `API_KEY_INVALID`) |
| `gemini_bad_schema.json` | `gemini_ok.json` с текстом не по схеме (синтетика) |
| `gemini_429.json` | **синтетика** по документации: 429 `RESOURCE_EXHAUSTED` с `RetryInfo.retryDelay` |
| `gemini_region.json` | **синтетика**: 400 `FAILED_PRECONDITION` «User location is not supported…» (с этой машины не воспроизводится) |
| `groq_ok.json` | живой ответ `openai/gpt-oss-120b` (строгий `json_schema`, `reasoning_effort: low`, `include_reasoning: false`) |
| `groq_invalid_key.json` | живой ответ на неверный ключ (401 `invalid_api_key`) |
| `groq_429_tpm.json` | живой ответ: лимит токенов в минуту (429, `retry-after`, «Please try again in 25.1325s») |
| `groq_413.json` | живой ответ: запрос больше лимита токенов в минуту (413 «Request too large») |
| `groq_region.json` | **синтетика**: 403 со страницей Cloudflare (с этой машины не воспроизводится) |

Транскрипты `synthetic_ru.json` (349 слов, 3:13) и `synthetic_en.json` (269 слов, 2:18) —
текст написан для проекта, тайминги слов сгенерированы (≈2 слова/с, паузы после
предложений). Используются в живых проверках и интеграционных тестах `#[ignore]`.
