//! Оценка выбора моментов на готовом транскрипте: отчёт в Markdown.
//!
//! ```text
//! cargo run --example highlights_eval -- <папка задачи | transcript.json>
//!     [--provider gemini|groq|heuristic] [--count N] [--min S] [--max S]
//!     [--thinking minimal|low|medium] [--model ID] [--out report.md] [-v] [--replay]
//! ```
//!
//! `--replay` — без сети: взять ответы Gemini из `highlights.raw.json` папки задачи и
//! заново прогнать разбор, привязку и отбор (сравнение порогов `HighlightParams` на одних
//! и тех же ответах модели).
//!
//! Ключи — как в приложении: Credential Manager, в debug-сборке их перекрывают
//! `REELS_GEMINI_KEY` / `REELS_GROQ_KEY`. Работают и остальные отладочные переменные
//! (`REELS_LLM_FAIL`, `REELS_LLM_BASE_URL_*`, `REELS_GEMINI_MODEL`…). Без новых
//! зависимостей: аргументы разбираются вручную.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use reels_maker_lib::highlights_api::{
    ApiKeys, CancellationToken, Candidate, ClipProvider, ClipSpan, Event, Force, Gathered,
    HighlightParams, Input, Lang, LlmSettings, PROMPT_VERSION, Session, Transcript, build_lines,
    check_invariants, choose_clips, chunk_by_time, first_words, gather, parse_response,
    sentence_end_at, sentence_start_at, user_agent,
};

struct Args {
    path: PathBuf,
    provider: Option<Force>,
    count: usize,
    min: f64,
    max: f64,
    thinking: Option<String>,
    model: Option<String>,
    out: Option<PathBuf>,
    verbose: bool,
    replay: bool,
}

fn usage() -> ! {
    eprintln!(
        "использование: highlights_eval <папка задачи | transcript.json> [--provider gemini|groq|heuristic] \
         [--count N] [--min S] [--max S] [--thinking minimal|low|medium] [--model ID] [--out report.md] [-v]"
    );
    std::process::exit(2);
}

fn parse_args() -> Args {
    let mut it = std::env::args().skip(1);
    let mut a = Args {
        path: PathBuf::new(),
        provider: None,
        count: 5,
        min: 15.0,
        max: 30.0,
        thinking: None,
        model: None,
        out: None,
        verbose: false,
        replay: false,
    };
    let mut path = None;
    while let Some(arg) = it.next() {
        let mut val = || it.next().unwrap_or_else(|| usage());
        match arg.as_str() {
            "--provider" => a.provider = Some(Force::parse(&val()).unwrap_or_else(|| usage())),
            "--count" => a.count = val().parse().unwrap_or_else(|_| usage()),
            "--min" => a.min = val().parse().unwrap_or_else(|_| usage()),
            "--max" => a.max = val().parse().unwrap_or_else(|_| usage()),
            "--thinking" => a.thinking = Some(val()),
            "--model" => a.model = Some(val()),
            "--out" => a.out = Some(PathBuf::from(val())),
            "-v" | "--verbose" => a.verbose = true,
            "--replay" => a.replay = true,
            "-h" | "--help" => usage(),
            s if s.starts_with('-') => usage(),
            s => path = Some(PathBuf::from(s)),
        }
    }
    a.path = path.unwrap_or_else(|| usage());
    a
}

fn clock(t: f64) -> String {
    let s = t.max(0.0);
    let m = (s / 60.0).floor();
    format!("{:02}:{:05.2}", m as u64, s - m * 60.0)
}

fn md(s: &str) -> String {
    s.replace('|', "\\|").replace('\n', " ")
}

fn load(path: &Path) -> (Transcript, f64, String) {
    let tr_path = if path.is_dir() {
        path.join("transcript.json")
    } else {
        path.to_path_buf()
    };
    let text =
        std::fs::read_to_string(&tr_path).unwrap_or_else(|e| panic!("{}: {e}", tr_path.display()));
    let tr: Transcript =
        serde_json::from_str(&text).unwrap_or_else(|e| panic!("{}: {e}", tr_path.display()));
    // Длительность видео — из source.json рядом, если есть.
    let dur = tr_path
        .parent()
        .map(|d| d.join("source.json"))
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .and_then(|v| v["durationSec"].as_f64())
        .unwrap_or(tr.duration)
        .max(tr.words.last().map_or(0.0, |w| w.end));
    (tr, dur, tr_path.display().to_string())
}

/// Ответы Gemini из `highlights.raw.json` → кандидаты (части — тот же план по времени).
fn replay(path: &Path, input: &Input<'_>) -> Gathered {
    let dir = if path.is_dir() {
        path.to_path_buf()
    } else {
        path.parent().map(Path::to_path_buf).unwrap_or_default()
    };
    let raw_path = dir.join("highlights.raw.json");
    let text = std::fs::read_to_string(&raw_path)
        .unwrap_or_else(|e| panic!("{}: {e}", raw_path.display()));
    let v: serde_json::Value = serde_json::from_str(&text).expect("highlights.raw.json");
    let plan = chunk_by_time(input.lines, input.count, input.params);
    let mut g = Gathered {
        chunks: plan.len(),
        ..Default::default()
    };
    for r in v["requests"].as_array().into_iter().flatten() {
        if r["provider"] != "gemini" || r["outcome"] != "ok" {
            continue;
        }
        let label = r["chunk"].as_str().unwrap_or("");
        let Some(idx) = label
            .split('/')
            .next()
            .and_then(|n| n.trim().parse::<usize>().ok())
        else {
            continue;
        };
        let Some(chunk) = plan.get(idx - 1) else {
            eprintln!("часть {label} не совпала с планом — пропущена");
            continue;
        };
        let answer = r["text"].as_str().unwrap_or("");
        match parse_response(
            answer,
            chunk,
            input.lines,
            input.words,
            input.span,
            input.params,
        ) {
            Ok(p) => {
                for rej in p.rejected {
                    eprintln!("отброшен ответ модели: {rej}");
                }
                g.candidates.extend(p.clips.into_iter().map(|c| Candidate {
                    start_word: c.start_word,
                    end_word: c.end_word,
                    title: c.title,
                    hook: c.hook,
                    score: c.score,
                    reason: c.reason,
                    provider: ClipProvider::Gemini,
                    chunk: chunk.index,
                }));
                g.chunk_providers.push(ClipProvider::Gemini);
            }
            Err(e) => eprintln!("часть {label}: {e}"),
        }
        if let Some(m) = r["model"].as_str()
            && !g.models.iter().any(|x| x == m)
        {
            g.models.push(m.to_owned());
        }
    }
    g
}

fn main() {
    let args = parse_args();
    let (tr, duration, src) = load(&args.path);
    let params = HighlightParams::default();
    let span = ClipSpan {
        min_sec: args.min,
        max_sec: args.max,
    };

    let mut llm = LlmSettings::new(
        ApiKeys::system(),
        user_agent(env!("CARGO_PKG_VERSION")),
        Arc::new(Session::default()),
    );
    if args.provider.is_some() {
        llm.force = args.provider;
    }
    if let Some(t) = &args.thinking {
        llm.gemini_thinking = t.clone();
    }
    if let Some(m) = &args.model {
        match llm.force {
            Some(Force::Groq) => llm.groq_model = m.clone(),
            _ => llm.gemini_model = m.clone(),
        }
    }

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("tokio");
    let lines = build_lines(&tr.words, &params);
    let input = Input {
        words: &tr.words,
        lines: &lines,
        duration,
        span,
        count: args.count,
        language: &tr.language,
        params: &params,
        lang: Lang::Ru,
    };
    let log = Arc::new(Mutex::new(Vec::<String>::new()));
    let log_c = log.clone();
    let verbose = args.verbose;
    let report = move |e: Event| match e {
        Event::Log(s) => {
            if verbose {
                eprintln!("[log] {s}");
            }
            log_c.lock().unwrap().push(s);
        }
        Event::Progress { pct, message } => {
            if verbose {
                eprintln!("[{pct:5.1}%] {message}");
            }
        }
        Event::Rebase(_) => {}
    };
    let cancel = CancellationToken::new();
    let t0 = Instant::now();
    let gathered = if args.replay {
        replay(&args.path, &input)
    } else {
        rt.block_on(gather(&input, &llm, &cancel, &report))
            .unwrap_or_else(|_| panic!("отменено"))
    };
    let gather_sec = t0.elapsed().as_secs_f64();
    let (out, fell_back) = choose_clips(
        gathered.candidates.clone(),
        &tr.words,
        duration,
        span,
        args.count,
        &params,
        Lang::Ru,
    );
    let total_sec = t0.elapsed().as_secs_f64();
    let errors = check_invariants(&out.clips, &tr.words, duration, span);

    let mut r = String::new();
    let _ = writeln!(r, "# highlights_eval — {}\n", md(&src));
    let _ = writeln!(
        r,
        "- Слов: {}, длительность {}, язык `{}`",
        tr.words.len(),
        clock(duration),
        tr.language
    );
    let _ = writeln!(
        r,
        "- Источник: {} · модели: {} · thinking `{}` · промпт `{PROMPT_VERSION}`",
        match args.provider {
            Some(Force::Gemini) => "только Gemini",
            Some(Force::Groq) => "только Groq",
            Some(Force::Heuristic) => "только эвристика",
            None => "цепочка Gemini → Groq → эвристика",
        },
        if gathered.models.is_empty() {
            "—".into()
        } else {
            gathered.models.join(", ")
        },
        llm.gemini_thinking
    );
    let _ = writeln!(
        r,
        "- Частей: {}, источники по частям: {}",
        gathered.chunks,
        gathered
            .chunk_providers
            .iter()
            .map(|p| format!("{p:?}").to_lowercase())
            .collect::<Vec<_>>()
            .join(", ")
    );
    if let Some(f) = &gathered.fallback_reason {
        let _ = writeln!(r, "- fallbackReason: {f}");
    }
    if fell_back {
        let _ = writeln!(r, "- **Клипы от AI не прошли отбор — эвристика**");
    }
    let (mut tin, mut tout, mut tthink) = (0u64, 0u64, 0u64);
    for e in &gathered.raw {
        tin += e.usage.input.unwrap_or(0);
        tout += e.usage.output.unwrap_or(0);
        tthink += e.usage.thinking.unwrap_or(0);
    }
    let _ = writeln!(
        r,
        "- Время: сбор {gather_sec:.1} с, всего {total_sec:.1} с · запросов {} · токены: вход {tin}, выход {tout}, размышления {tthink}",
        gathered.raw.len()
    );
    let _ = writeln!(
        r,
        "- Инварианты: {}\n",
        if errors.is_empty() {
            "соблюдены".to_owned()
        } else {
            format!("**нарушены**: {}", errors.join("; "))
        }
    );

    if !gathered.raw.is_empty() {
        let _ = writeln!(
            r,
            "## Запросы\n\n| # | источник | модель | часть | попытка | HTTP | с | вход (оценка) | выход | размышл. | итог |\n|---|---|---|---|---|---|---|---|---|---|---|"
        );
        for (i, e) in gathered.raw.iter().enumerate() {
            let f = |v: Option<u64>| v.map_or("—".into(), |v| v.to_string());
            let _ = writeln!(
                r,
                "| {} | {} | {} | {} | {} | {} | {:.1} | {} ({}) | {} | {} | {} |",
                i + 1,
                e.provider,
                e.model,
                e.chunk,
                e.attempt,
                e.status.map_or("—".into(), |s| s.to_string()),
                e.sec,
                f(e.usage.input),
                e.estimated_input_tokens,
                f(e.usage.output),
                f(e.usage.thinking),
                md(&e.outcome)
            );
        }
        let _ = writeln!(r);
    }

    let _ = writeln!(
        r,
        "## Клипы\n\n| # | время | длит. | score | источник | начало/конец по предложению | title | hook |\n|---|---|---|---|---|---|---|---|"
    );
    for (i, c) in out.clips.iter().enumerate() {
        let _ = writeln!(
            r,
            "| {} | {}–{} | {:.1} | {} | {} | {}/{} | {} | {} |",
            i + 1,
            clock(c.start),
            clock(c.end),
            c.end - c.start,
            c.score.unwrap_or(0),
            c.provider.as_str(),
            if sentence_start_at(&tr.words, c.start_word) {
                "да"
            } else {
                "нет"
            },
            if sentence_end_at(&tr.words, c.end_word) {
                "да"
            } else {
                "нет"
            },
            md(&c.title),
            md(&c.hook)
        );
    }
    let _ = writeln!(r);
    for (i, c) in out.clips.iter().enumerate() {
        let text = first_words(&tr.words, c.start_word, c.end_word, usize::MAX);
        let _ = writeln!(
            r,
            "### {}. {} ({}–{}, {:.1} с, score {})\n\n> {}\n\n_{}_\n",
            i + 1,
            md(&c.title),
            clock(c.start),
            clock(c.end),
            c.end - c.start,
            c.score.unwrap_or(0),
            text,
            md(&c.reason)
        );
    }
    let notes = &out.log;
    if !notes.is_empty() {
        let _ = writeln!(r, "## Отбор\n");
        for n in notes {
            let _ = writeln!(r, "- {}", md(n));
        }
        let _ = writeln!(r);
    }
    let _ = writeln!(r, "## Лог\n\n```text");
    for l in log.lock().unwrap().iter() {
        let _ = writeln!(r, "{l}");
    }
    let _ = writeln!(r, "```");

    match &args.out {
        Some(p) => {
            std::fs::write(p, &r).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
            eprintln!("отчёт: {}", p.display());
        }
        None => print!("{r}"),
    }
    if !errors.is_empty() {
        std::process::exit(1);
    }
}
