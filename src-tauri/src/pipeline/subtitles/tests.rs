//! Golden-файлы, инварианты на случайных клипах, этап целиком и интеграционные тесты с
//! настоящим ffmpeg (`#[ignore]`).
//!
//! Golden-файлы (`golden/<язык>.<стиль>.ass`) обновляются только явно:
//! `REELS_UPDATE_GOLDEN=1 cargo test subtitles::tests::golden`.

use std::path::{Path, PathBuf};

use super::ass::{AssDoc, generate};
use super::layout::available_width;
use super::metrics::FontSet;
use super::params::SubtitleParams;
use super::styles::{SubtitleStyleId, preset};
use super::text::InputWord;

/// Слова с правдоподобным темпом: длительность по длине слова, паузы после запятых и
/// предложений (часть пауз ≥ 0,35 с — обязательный разрыв строки).
pub fn timed(text: &str) -> (Vec<InputWord>, f64) {
    let mut t = 0.15;
    let mut out = Vec::new();
    for w in text.split_whitespace() {
        let len = w.chars().filter(|c| c.is_alphanumeric()).count() as f64;
        let dur = (0.12 + 0.055 * len).min(0.9);
        out.push(InputWord {
            text: w.into(),
            start: round3(t),
            end: round3(t + dur),
        });
        t += dur + 0.04;
        if w.ends_with([',', ';', ':']) || w == "—" {
            t += 0.12;
        }
        if w.ends_with(['.', '!', '?', '…']) {
            t += 0.45;
        }
    }
    (out, round3(t + 0.3))
}

fn round3(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

pub const RU_TEXT: &str = "Привет! Сегодня расскажу, как монтировать вертикальные ролики за пять \
    минут. Ёжик в тумане — это классика, правда? Главное — не бояться: достопримечательности \
    снимаем широко, а людей крупно... Экономия 50% времени, «серьёзно»! А что дальше?! Йога для \
    монтажёров и {фигурные} скобки.";

pub const EN_TEXT: &str = "Hi there! Today I'll show you how to cut vertical videos in five \
    minutes. Is it hard? Not really — just follow three simple steps, okay... First, pick the \
    moment; second, trim it; third, export. That's 100% doable, \"right\"?! Wow.";

/// Стресс-текст для проверки безопасной зоны: широкие буквы, длинные слова, по четыре слова.
pub const STRESS_TEXT: &str = "ШШШШ ЖЖЖЖ WWWW MMMM ЖЖЖЖЖЖ ШШШШШШ? Четыре слова в строке! \
    достопримечательности WWWWWWWWWWWWWW ЩЩЩЩЩЩЩЩЩЩЩЩ Ш Ж W Щ ?! Ёлки йод «ЖЖЖ»!";

fn make(text: &str, id: SubtitleStyleId) -> AssDoc {
    let (words, dur) = timed(text);
    generate(
        &words,
        dur,
        &preset(id),
        FontSet::repo(),
        &SubtitleParams::default(),
    )
}

fn golden_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("src/pipeline/subtitles/golden")
}

#[test]
fn golden_files() {
    let update = std::env::var("REELS_UPDATE_GOLDEN").is_ok_and(|v| v == "1");
    let mut mismatched = Vec::new();
    for (lang, text) in [("ru", RU_TEXT), ("en", EN_TEXT)] {
        for id in SubtitleStyleId::ALL {
            let doc = make(text, id);
            let path = golden_dir().join(format!("{lang}.{id}.ass"));
            if update {
                std::fs::create_dir_all(golden_dir()).unwrap();
                std::fs::write(&path, doc.text.as_bytes()).unwrap();
                continue;
            }
            let want = std::fs::read_to_string(&path).unwrap_or_else(|e| {
                panic!("{}: {e} (REELS_UPDATE_GOLDEN=1 — создать)", path.display())
            });
            if want.replace("\r\n", "\n") != doc.text {
                mismatched.push(path.display().to_string());
            }
        }
    }
    assert!(
        mismatched.is_empty(),
        "вывод отличается от golden-файлов (проверьте diff и обновите: REELS_UPDATE_GOLDEN=1): {mismatched:?}"
    );
}

#[test]
fn golden_texts_are_cleaned_and_split_sensibly() {
    let doc = make(RU_TEXT, SubtitleStyleId::Classic);
    let words: Vec<&str> = doc
        .lines
        .iter()
        .flat_map(|l| l.words.iter().map(|w| w.text.as_str()))
        .collect();
    assert!(
        words.contains(&"Привет!") && words.contains(&"правда?") && words.contains(&"дальше?!")
    );
    assert!(words.contains(&"«серьёзно»!") && words.contains(&"50%") && words.contains(&"Ёжик"));
    assert!(words.contains(&"крупно") && words.contains(&"расскажу"));
    assert!(
        !words
            .iter()
            .any(|w| w.contains(',') || w.contains('.') || *w == "—")
    );
    assert!(doc.text.contains("\\{фигурные\\}"));
    assert_eq!(doc.report.squeezed, ["достопримечательности"]);
    // Строка «Привет» — отдельно (конец предложения).
    assert_eq!(doc.lines[0].words.len(), 1);
}

/// Детерминированный генератор (LCG), без внешних крейтов.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        self.0 >> 33
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }

    fn unit(&mut self) -> f64 {
        self.next() as f64 / f64::from(1u32 << 31)
    }
}

const VOCAB: &[&str] = &[
    "и",
    "в",
    "мы",
    "это",
    "очень",
    "люди,",
    "телефоны",
    "приложения.",
    "почему?",
    "Да!",
    "—",
    "достопримечательности",
    "интернет-технологий",
    "«важно»",
    "50%",
    "ШШШ",
    "ЖЖЖЖ",
    "WWW",
    "the",
    "a",
    "powerful",
    "enthusiastically",
    "okay...",
    "really?!",
    "world,",
    "I'm",
    "ёлка",
    "йогурт",
    "…",
    "сказал:",
    "из-за",
    "MMMMMMMM",
    "Щедрость",
    "communication.",
    "x",
    "{скобки}",
];

#[test]
fn invariants_on_random_clips() {
    let p = SubtitleParams::default();
    let mut rng = Rng(0x5EED_2026_1122);
    for case in 0..300 {
        let n = 1 + rng.below(70) as usize;
        let mut t = rng.unit() * 0.5 - 0.2; // иногда первое слово начинается до клипа
        let mut words = Vec::with_capacity(n);
        for _ in 0..n {
            let text = VOCAB[rng.below(VOCAB.len() as u64) as usize];
            let dur = 0.05 + rng.unit() * 0.7;
            words.push(InputWord {
                text: text.into(),
                start: t,
                end: t + dur,
            });
            t += dur
                + if rng.below(5) == 0 {
                    rng.unit() * 1.2
                } else {
                    rng.unit() * 0.08
                };
        }
        // Клип иногда обрезает последние слова.
        let dur = (t - rng.unit() * 0.8).max(0.5);
        let dur_cs = (dur * 100.0).round() as u32;
        for id in SubtitleStyleId::ALL {
            let style = preset(id);
            let doc = generate(&words, dur, &style, FontSet::repo(), &p);
            let avail = available_width(&style, &p);
            let peak = if style.bounce { p.bounce_peak } else { 1.0 };
            let mut prev_end = 0;
            for line in &doc.lines {
                let ctx = format!("case {case} {id}: {line:?}");
                assert!(line.start < line.end && line.end <= dur_cs, "{ctx}");
                assert!(line.start >= prev_end, "наложение строк: {ctx}");
                prev_end = line.end;
                assert!((1..=4).contains(&line.words.len()), "{ctx}");
                // Ровно одно активное слово в каждый момент строки, окна подряд.
                let mut t = line.start;
                for w in &line.words {
                    assert_eq!(w.active.0, t, "{ctx}");
                    assert!(w.active.1 >= w.active.0, "{ctx}");
                    t = w.active.1;
                }
                assert_eq!(t, line.end, "{ctx}");
                // Ширина: текст с пиком «прыжка» и чернилами/плашкой — в 696 px.
                let first = &line.words[0];
                let last = line.words.last().unwrap();
                let width = last.x + last.width / 2.0 - (first.x - first.width / 2.0);
                let max_w = line.words.iter().map(|w| w.width).fold(0.0, f64::max);
                let peak_width = width + (peak - 1.0) * max_w;
                assert!(peak_width <= avail + 1e-6, "{ctx}");
                assert!(
                    peak_width + (p.safe.width() - avail) <= 696.0 + 1e-6,
                    "{ctx}"
                );
                if let Some(r) = line.plate {
                    assert!(
                        r.x >= p.safe.x0 - 1e-6 && r.x + r.w <= p.safe.x1 + 1e-6,
                        "{ctx}"
                    );
                }
            }
            // Все события файла — внутри [0; длительность клипа].
            for ev in doc.text.lines().filter(|l| l.starts_with("Dialogue:")) {
                let f: Vec<&str> = ev.splitn(4, ',').collect();
                let parse = |s: &str| -> u32 {
                    let (hms, c) = s.split_once('.').unwrap();
                    let v: Vec<u32> = hms.split(':').map(|x| x.parse().unwrap()).collect();
                    ((v[0] * 60 + v[1]) * 60 + v[2]) * 100 + c.parse::<u32>().unwrap()
                };
                let (s, e) = (parse(f[1]), parse(f[2]));
                assert!(s < e && e <= dur_cs, "case {case} {id}: {ev}");
            }
        }
    }
}

#[test]
fn vertical_extent_inside_safe_zone() {
    let p = SubtitleParams::default();
    for id in SubtitleStyleId::ALL {
        let s = preset(id);
        let peak = if s.bounce { p.bounce_peak } else { 1.0 };
        let half = match s.plate {
            Some(pl) => s.size / 2.0 + pl.pad_y,
            None => s.size * peak / 2.0 + s.ink_extra(),
        };
        assert!(
            p.center_y + half <= p.safe.y1,
            "{id}: низ {}",
            p.center_y + half
        );
        assert!(p.center_y - half >= p.safe.y0, "{id}");
    }
}

// --- Этап целиком (без ffmpeg) -------------------------------------------------------------

fn write_job(dir: &Path, words: &[InputWord], clip_ranges: &[(usize, usize)]) {
    use serde_json::json;
    let tr_words: Vec<_> = words
        .iter()
        .enumerate()
        .map(|(i, w)| json!({ "i": i, "w": w.text, "start": w.start + 100.0, "end": w.end + 100.0, "p": 0.9 }))
        .collect();
    let transcript = json!({
        "language": "ru", "duration": 200.0, "model": "base", "backend": "cpu", "words": tr_words
    });
    let clips: Vec<_> = clip_ranges
        .iter()
        .enumerate()
        .map(|(i, &(a, b))| {
            json!({
                "id": format!("c{:02}", i + 1), "startWord": a, "endWord": b,
                "start": words[a].start + 100.0 - 0.15, "end": words[b].end + 100.0 + 0.3,
                "title": "t", "hook": "h", "score": 50, "reason": "r",
                "provider": "heuristic", "status": "candidate"
            })
        })
        .collect();
    let file = json!({
        "schemaVersion": 1,
        "meta": { "providers": ["heuristic"], "models": [], "promptVersion": "4.2", "chunks": 1, "createdAt": 0 },
        "clips": clips
    });
    std::fs::write(dir.join("transcript.json"), transcript.to_string()).unwrap();
    std::fs::write(dir.join("clips.json"), file.to_string()).unwrap();
}

async fn run_stage(
    dir: &Path,
    style: &str,
    fonts_dir: PathBuf,
) -> Result<(), crate::jobs::stages::StageError> {
    use crate::jobs::model::{JobOptions, Stage};
    use crate::jobs::stages::StageRunner;
    let opts = JobOptions {
        subtitle_style: style.into(),
        ..JobOptions::default()
    };
    let (ctx, _) = crate::test_util::stage_ctx(dir, Stage::Subtitles, &dir.join("нет.mp4"), opts);
    let stage = super::SubtitleStage::new(super::SubtitleDeps {
        fonts_dir,
        params: SubtitleParams::default(),
    });
    assert_eq!(stage.outputs(), ["subs"]);
    stage.run(&ctx).await
}

#[tokio::test]
async fn stage_writes_every_clip_and_rerun_is_byte_identical() {
    let tmp = crate::test_util::TempDir::new("subs-stage");
    let dir = tmp.path().join("задача с пробелами");
    std::fs::create_dir_all(&dir).unwrap();
    let (words, _) = timed(RU_TEXT);
    write_job(&dir, &words, &[(0, 20), (21, 39), (5, 9)]);

    run_stage(&dir, "default", super::fonts::repo_fonts_dir())
        .await
        .unwrap();
    let read = |id: &str| std::fs::read(dir.join("subs").join(format!("{id}.ass"))).unwrap();
    let first: Vec<Vec<u8>> = ["c01", "c02", "c03"].iter().map(|id| read(id)).collect();
    let names: Vec<String> = std::fs::read_dir(dir.join("subs"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names.len(), 3, "{names:?}");

    let log = std::fs::read_to_string(dir.join("job.log")).unwrap();
    assert!(
        log.contains("стиль субтитров \"default\" неизвестен — используется «Классика»"),
        "{log}"
    );
    assert!(log.contains("стиль: classic («Классика»)"));
    assert!(log.contains("c01: слов 21, строк"));
    assert!(log.contains("ужаты по ширине: достопримечательности"));

    // Время — от начала клипа: первое слово c01 начинается через 0,15 с.
    let text = String::from_utf8(first[0].clone()).unwrap();
    assert!(text.contains("Dialogue: 0,0:00:00.15,"), "{text}");

    // Перезапуск (раннер сначала удаляет `subs/`) даёт байт-в-байт то же.
    crate::jobs::fsio::remove_any(&dir.join("subs")).unwrap();
    run_stage(&dir, "default", super::fonts::repo_fonts_dir())
        .await
        .unwrap();
    for (id, before) in ["c01", "c02", "c03"].iter().zip(&first) {
        assert_eq!(&read(id), before, "{id}");
    }
}

#[tokio::test]
async fn stage_errors_in_russian() {
    use crate::jobs::stages::StageError;
    let msg = |e: StageError| match e {
        StageError::Failed { message, .. } => message,
        StageError::Cancelled => "cancelled".into(),
    };
    let tmp = crate::test_util::TempDir::new("subs-errors");
    let dir = tmp.path().to_path_buf();
    // Нет шрифтов.
    let e = run_stage(&dir, "classic", tmp.path().join("fonts"))
        .await
        .unwrap_err();
    assert_eq!(
        msg(e),
        "Не найдены шрифты субтитров — переустановите программу"
    );
    // Нет clips.json.
    let e = run_stage(&dir, "classic", super::fonts::repo_fonts_dir())
        .await
        .unwrap_err();
    assert_eq!(msg(e), "Нет списка клипов — сначала нужно выбрать моменты");
    // Пустой список клипов.
    let (words, _) = timed(EN_TEXT);
    write_job(&dir, &words, &[]);
    let e = run_stage(&dir, "classic", super::fonts::repo_fonts_dir())
        .await
        .unwrap_err();
    assert_eq!(msg(e), "Список клипов пуст — субтитры делать не для чего");
}

// --- Интеграционные тесты с настоящим ffmpeg ------------------------------------------------

#[cfg(test)]
mod ffmpeg {
    use std::ffi::OsString;
    use std::time::Duration;

    use super::*;
    use crate::pipeline::subtitles::filter_path::{BT709_TAGS, subtitles_filter};
    use crate::sidecar::{RunOptions, Sidecar};

    async fn ffmpeg(args: Vec<OsString>) -> (bool, String) {
        let out = crate::test_util::sidecars()
            .run(
                Sidecar::Ffmpeg,
                &args,
                &RunOptions::with_timeout(Duration::from_secs(600)),
            )
            .await
            .expect("ffmpeg из src-tauri/binaries");
        (out.success(), out.stderr_text())
    }

    fn args(list: &[&str]) -> Vec<OsString> {
        list.iter().map(OsString::from).collect()
    }

    /// Объединённый прямоугольник отличий от серого холста по всем кадрам (bbox).
    fn bbox_union(stderr: &str) -> Option<(u32, u32, u32, u32)> {
        let mut u: Option<(u32, u32, u32, u32)> = None;
        for line in stderr.lines().filter(|l| l.contains("Parsed_bbox")) {
            let get = |k: &str| -> Option<u32> {
                let i = line.find(&format!(" {k}:"))? + k.len() + 2;
                line[i..]
                    .split(|c: char| !c.is_ascii_digit())
                    .next()?
                    .parse()
                    .ok()
            };
            let (Some(x1), Some(x2), Some(y1), Some(y2)) =
                (get("x1"), get("x2"), get("y1"), get("y2"))
            else {
                continue;
            };
            u = Some(match u {
                None => (x1, x2, y1, y2),
                Some((a, b, c, d)) => (a.min(x1), b.max(x2), c.min(y1), d.max(y2)),
            });
        }
        u
    }

    /// Каждый стиль на стресс-тексте поверх серого холста 1080×1920: разница с холстом →
    /// `bbox` по всем кадрам (100 к/с — кадр на пике «прыжка» попадает точно). Объединённый
    /// прямоугольник (текст, обводка, тень, плашка, пик «прыжка») — внутри безопасной зоны.
    /// Заодно: лог libass без ошибок и подмен шрифтов, путь задачи с кириллицей и пробелами.
    #[tokio::test]
    #[ignore = "нужен ffmpeg в src-tauri/binaries"]
    async fn bbox_inside_safe_zone_and_bundled_fonts() {
        let p = SubtitleParams::default();
        let tmp = crate::test_util::TempDir::new("subs-bbox");
        let dir = tmp.path().join("Задача с пробелами");
        std::fs::create_dir_all(&dir).unwrap();
        let fonts = super::super::fonts::repo_fonts_dir();
        for id in SubtitleStyleId::ALL {
            let style = preset(id);
            let doc = make(STRESS_TEXT, id);
            let ass = dir.join(format!("субтитры {id}.ass"));
            std::fs::write(&ass, doc.text.as_bytes()).unwrap();
            let dur = f64::from(doc.lines.last().unwrap().end) / 100.0;
            let graph = format!(
                "[0:v]format=yuv420p,{BT709_TAGS},split[a][b];[a]{}[s];[s][b]blend=all_mode=difference,bbox=min_val=10",
                subtitles_filter(&ass, &fonts)
            );
            let rate = if style.bounce { 100 } else { 25 };
            let (ok, err) = ffmpeg(args(&[
                "-hide_banner",
                "-loglevel",
                "info",
                "-f",
                "lavfi",
                "-i",
                &format!("color=gray:s=1080x1920:r={rate}:d={dur:.2}"),
                "-filter_complex",
                &graph,
                "-f",
                "null",
                "-",
            ]))
            .await;
            assert!(ok, "{id}: {err}");
            let (x1, x2, y1, y2) =
                bbox_union(&err).unwrap_or_else(|| panic!("{id}: bbox пуст\n{err}"));
            eprintln!("{id}: x {x1}–{x2}, y {y1}–{y2} (зона x 192–888, y 288–1248)");
            assert!(
                f64::from(x1) >= p.safe.x0 && f64::from(x2) <= p.safe.x1,
                "{id}: x {x1}–{x2}"
            );
            assert!(
                f64::from(y1) >= p.safe.y0 && f64::from(y2) <= p.safe.y1,
                "{id}: y {y1}–{y2}"
            );
            // Текст действительно доходит почти до краёв (ужатые слова), иначе проверка пуста.
            assert!(x2 - x1 > 600, "{id}: ширина {}", x2 - x1);

            // Лог libass: шрифт из fontsdir, без подмен и ошибок. Отдельный прогон без `bbox`:
            // строки bbox по каждому кадру вытесняют начало лога из хвоста stderr (64 КБ).
            let (ok, err) = ffmpeg(args(&[
                "-hide_banner",
                "-loglevel",
                "info",
                "-f",
                "lavfi",
                "-i",
                &format!("color=gray:s=1080x1920:r=10:d={dur:.2}"),
                "-vf",
                &format!(
                    "format=yuv420p,{BT709_TAGS},{}",
                    subtitles_filter(&ass, &fonts)
                ),
                "-f",
                "null",
                "-",
            ]))
            .await;
            assert!(ok, "{id}: {err}");
            let ps = style.font_file.trim_end_matches(".ttf");
            let selects: Vec<&str> = err.lines().filter(|l| l.contains("fontselect:")).collect();
            assert!(!selects.is_empty(), "{id}: нет строк fontselect\n{err}");
            for l in &selects {
                assert!(
                    l.contains(&format!("-> {ps}, 0, {ps}")),
                    "{id}: подмена шрифта: {l}"
                );
            }
            for l in err.lines().filter(|l| l.contains("Parsed_subtitles")) {
                let low = l.to_lowercase();
                assert!(
                    !(low.contains("error")
                        || low.contains("not found")
                        || low.contains("fail")
                        || low.contains("unknown")),
                    "{id}: {l}"
                );
            }
        }
    }

    /// Цвет акцента после фильтра `subtitles` и кодирования libx264 (как в превью и рендере:
    /// кадр с метками BT.709, выход с метками BT.709) совпадает с пресетом с точностью ±6.
    #[tokio::test]
    #[ignore = "нужен ffmpeg в src-tauri/binaries"]
    async fn accent_colors_survive_encoding() {
        let tmp = crate::test_util::TempDir::new("subs-color");
        let fonts = super::super::fonts::repo_fonts_dir();
        let accents: Vec<_> = SubtitleStyleId::ALL
            .iter()
            .map(|id| preset(*id).accent)
            .collect();
        let mut ass = String::from(
            "[Script Info]\nScriptType: v4.00+\nPlayResX: 300\nPlayResY: 100\nYCbCr Matrix: TV.709\n\n\
             [V4+ Styles]\nFormat: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, \
             BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, \
             Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding\n\
             Style: P,Montserrat,20,&H00FFFFFF,&H000000FF,&H00000000,&H00000000,0,0,0,0,100,100,0,0,1,0,0,7,0,0,0,1\n\n\
             [Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n",
        );
        for (i, c) in accents.iter().enumerate() {
            ass.push_str(&format!(
                "Dialogue: 0,0:00:00.00,0:00:05.00,P,,0,0,0,,{{\\an7\\pos({},0)\\1c{}\\p1}}m 0 0 l 100 0 100 100 0 100{{\\p0}}\n",
                i * 100,
                c.ass_tag()
            ));
        }
        let ass_path = tmp.path().join("цвет.ass");
        std::fs::write(&ass_path, ass).unwrap();
        let mp4 = tmp.path().join("c.mp4");
        let vf = format!(
            "format=yuv420p,{BT709_TAGS},{}",
            subtitles_filter(&ass_path, &fonts)
        );
        let mut a = args(&[
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=gray:s=300x100:d=1",
            "-vf",
            &vf,
        ]);
        a.extend(args(&[
            "-c:v",
            "libx264",
            "-crf",
            "12",
            "-pix_fmt",
            "yuv420p",
            "-colorspace",
            "bt709",
            "-color_primaries",
            "bt709",
            "-color_trc",
            "bt709",
            "-color_range",
            "tv",
            "-y",
        ]));
        a.push(mp4.clone().into_os_string());
        let (ok, err) = ffmpeg(a).await;
        assert!(ok, "{err}");
        let rgb = tmp.path().join("c.rgb");
        let mut a = args(&["-hide_banner", "-loglevel", "error", "-i"]);
        a.push(mp4.into_os_string());
        a.extend(args(&[
            "-vf",
            "scale=in_color_matrix=bt709:in_range=tv,format=rgb24",
            "-frames:v",
            "1",
            "-f",
            "rawvideo",
            "-y",
        ]));
        a.push(rgb.clone().into_os_string());
        let (ok, err) = ffmpeg(a).await;
        assert!(ok, "{err}");
        let px = std::fs::read(rgb).unwrap();
        for (i, c) in accents.iter().enumerate() {
            let at = (50 * 300 + i * 100 + 50) * 3;
            let got = (px[at], px[at + 1], px[at + 2]);
            let want = (c.0, c.1, c.2);
            let d = |a: u8, b: u8| (i32::from(a) - i32::from(b)).abs();
            assert!(
                d(got.0, want.0) <= 6 && d(got.1, want.1) <= 6 && d(got.2, want.2) <= 6,
                "{}: получено {got:?}, нужно {want:?}",
                c.hex()
            );
        }
    }
}
