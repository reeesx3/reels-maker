//! План частей для «Турбо»: сколько частей, где резать, как склеивать.
//!
//! - Размер части — по лимиту файла Groq с запасом 20 %: Ogg Opus 32 кбит/с ≈ 4,1 КБ/с с
//!   накладными, 25 МБ × 0,8 ≈ 81 мин. Обычное видео идёт одним запросом.
//! - Граница `k` — середина самой длинной паузы ≥ 0,3 с в окне ±60 с от `k·длина/N`
//!   (паузы — `silencedetect`). Разрез в паузе — встык; паузы нет — в точке `k·длина/N`
//!   с перекрытием по 3 с с каждой стороны.
//! - Склейка: слово берётся из той части, в чью «свою» зону (между точками разреза)
//!   попадает его середина. Так слово на границе не теряется и не задваивается (замер
//!   на TED: все четыре варианта — встык/с перекрытием, в паузе/посреди слова — без потерь).

/// Лимит файла бесплатного тарифа Groq (25 МБ).
pub const LIMIT_BYTES: u64 = 25 * 1000 * 1000;
/// Запас до лимита.
pub const SAFETY: f64 = 0.8;
/// Ogg Opus 32 кбит/с + накладные контейнера.
pub const BYTES_PER_SEC: f64 = 32_000.0 / 8.0 * 1.03;
/// Перекрытие, если граница не в паузе.
pub const OVERLAP_SEC: f64 = 3.0;
/// Где искать паузу вокруг целевой границы.
pub const SEARCH_SEC: f64 = 60.0;
/// Самая короткая пауза, в которой можно резать.
pub const MIN_PAUSE_SEC: f64 = 0.3;
/// Сколько тишины оставить у края части, разрезанной в паузе. Часть начинается у конца
/// паузы, а не в её середине: с тишиной в начале whisper (и Groq) прижимает первые слова к
/// началу окна — на эталоне вся часть съезжала на −0,5 с.
pub const PAUSE_EDGE_SEC: f64 = 0.15;

/// Граница частей: момент разреза и пауза, в которой он сделан (`None` — посреди речи).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Cut {
    pub at: f64,
    pub pause: Option<(f64, f64)>,
}

/// Часть аудио: что отправляется (`start..end`) и чьи слова берутся (`own_start..own_end`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Part {
    pub index: usize,
    pub start: f64,
    pub end: f64,
    pub own_start: f64,
    pub own_end: f64,
}

impl Part {
    pub fn len(&self) -> f64 {
        self.end - self.start
    }
}

/// Самая длинная часть, которая с запасом помещается в лимит.
pub fn max_part_sec(limit_bytes: u64) -> f64 {
    limit_bytes as f64 * SAFETY / BYTES_PER_SEC
}

/// Число частей.
pub fn part_count(duration: f64, max_part_sec: f64) -> usize {
    if duration <= max_part_sec || max_part_sec <= 0.0 {
        1
    } else {
        (duration / max_part_sec).ceil() as usize
    }
}

/// Паузы из stderr `silencedetect` (`silence_start: X` … `silence_end: Y`), со сдвигом
/// `offset` (фильтр считает время от начала куска, отданного на `-ss`).
pub fn parse_silences(stderr: &str, offset: f64) -> Vec<(f64, f64)> {
    let num = |line: &str, key: &str| -> Option<f64> {
        let rest = line.split(key).nth(1)?;
        rest.split(['|', ' '])
            .find(|s| !s.trim().is_empty())?
            .trim()
            .parse()
            .ok()
    };
    let mut out = Vec::new();
    let mut open: Option<f64> = None;
    for line in stderr.lines() {
        if let Some(s) = num(line, "silence_start:") {
            open = Some(s);
        } else if let Some(e) = num(line, "silence_end:")
            && let Some(s) = open.take()
        {
            out.push((s.max(0.0) + offset, e + offset));
        }
    }
    out
}

/// Окно поиска паузы вокруг цели: не больше [`SEARCH_SEC`] и не больше 15 % части (иначе
/// на коротком аудио соседние границы выбрали бы одну и ту же длинную паузу).
pub fn search_sec(max_part_sec: f64) -> f64 {
    SEARCH_SEC.min(max_part_sec * 0.15)
}

/// Границы 1..n: середина паузы рядом с целью или сама цель. Разрезы идут по возрастанию,
/// и ни одна часть не длиннее `max_part_sec`.
pub fn cut_points(duration: f64, n: usize, silences: &[(f64, f64)], max_part_sec: f64) -> Vec<Cut> {
    let window = search_sec(max_part_sec);
    let mut prev = 0.0;
    (1..n)
        .map(|k| {
            let target = duration * k as f64 / n as f64;
            let next_target = duration * (k + 1) as f64 / n as f64;
            let best = silences
                .iter()
                .filter(|(s, e)| e - s >= MIN_PAUSE_SEC)
                .filter(|(s, e)| ((s + e) / 2.0 - target).abs() <= window)
                .filter(|(s, e)| {
                    let mid = (s + e) / 2.0;
                    mid > prev && mid - prev <= max_part_sec && next_target - mid <= max_part_sec
                })
                .max_by(|a, b| {
                    let (la, lb) = (a.1 - a.0, b.1 - b.0);
                    la.total_cmp(&lb).then_with(|| {
                        // При равной длине — ближе к цели.
                        let da = ((a.0 + a.1) / 2.0 - target).abs();
                        let db = ((b.0 + b.1) / 2.0 - target).abs();
                        db.total_cmp(&da)
                    })
                });
            let cut = match best {
                Some(&(s, e)) => Cut {
                    at: (s + e) / 2.0,
                    pause: Some((s, e)),
                },
                None => Cut {
                    at: target,
                    pause: None,
                },
            };
            prev = cut.at;
            cut
        })
        .collect()
}

/// Части по границам. Разрез в паузе: часть начинается у конца паузы и кончается у её
/// начала (с запасом [`PAUSE_EDGE_SEC`]); посреди речи — перекрытие [`OVERLAP_SEC`].
pub fn plan(duration: f64, cuts: &[Cut]) -> Vec<Part> {
    let edge = |at: f64| Cut { at, pause: None };
    let mut bounds = vec![edge(0.0)];
    bounds.extend_from_slice(cuts);
    bounds.push(edge(duration));
    let last = bounds.len() - 2;
    bounds
        .windows(2)
        .enumerate()
        .map(|(index, w)| {
            let (a, b) = (w[0], w[1]);
            let start = if index == 0 {
                0.0
            } else {
                match a.pause {
                    Some((_, e)) => (e - PAUSE_EDGE_SEC).max(a.at),
                    None => (a.at - OVERLAP_SEC).max(0.0),
                }
            };
            let end = if index == last {
                duration
            } else {
                match b.pause {
                    Some((s, _)) => (s + PAUSE_EDGE_SEC).min(b.at),
                    None => (b.at + OVERLAP_SEC).min(duration),
                }
            };
            Part {
                index,
                start,
                end,
                own_start: a.at,
                own_end: b.at,
            }
        })
        .collect()
}

/// Своё ли слово для части (по середине; у последней части конец включительно).
pub fn owns(part: &Part, last: bool, start: f64, end: f64) -> bool {
    let mid = (start + end) / 2.0;
    mid >= part.own_start && (mid < part.own_end || (last && mid <= part.own_end))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_and_counts() {
        let m = max_part_sec(LIMIT_BYTES);
        assert!((4800.0..4900.0).contains(&m), "{m}");
        assert_eq!(part_count(598.0, m), 1);
        assert_eq!(part_count(m * 2.5, m), 3);
        // REELS_GROQ_ASR_PART_MB=1 → короткое аудио делится.
        let small = max_part_sec(1_000_000);
        assert_eq!(part_count(598.0, small), 4);
    }

    #[test]
    fn silences_are_parsed_with_offset() {
        let err = "\
[Parsed_silencedetect_0 @ 0x1] silence_start: 8.401625
[Parsed_silencedetect_0 @ 0x1] silence_end: 8.766875 | silence_duration: 0.36525
[Parsed_silencedetect_0 @ 0x1] silence_start: 64.010813
[Parsed_silencedetect_0 @ 0x1] silence_end: 64.775937 | silence_duration: 0.765125
[Parsed_silencedetect_0 @ 0x1] silence_start: 119.5
";
        let s = parse_silences(err, 240.0);
        assert_eq!(s.len(), 2);
        assert!((s[0].0 - 248.401625).abs() < 1e-9);
        assert!((s[1].1 - 304.775937).abs() < 1e-9);
    }

    #[test]
    fn cut_in_longest_pause_near_target() {
        let sil = [
            (290.0, 290.4),
            (304.0, 304.8),
            (380.0, 381.5),
            (299.0, 299.2),
        ];
        let cuts = cut_points(600.0, 2, &sil, 4800.0);
        // (380, 381.5) длиннее, но дальше 60 с от 300; (299, 299.2) короче порога.
        assert_eq!(
            cuts,
            vec![Cut {
                at: 304.4,
                pause: Some((304.0, 304.8))
            }]
        );
        // Нет пауз — разрез в цели, с перекрытием.
        assert_eq!(
            cut_points(600.0, 2, &[], 4800.0),
            vec![Cut {
                at: 300.0,
                pause: None
            }]
        );
        assert!(cut_points(600.0, 1, &sil, 4800.0).is_empty());
    }

    #[test]
    fn short_parts_do_not_share_one_long_pause() {
        // 47,6 с аудио, части по ~9,7 с, одна длинная пауза 11–14 с: её может взять только
        // ближайшая граница, остальные режутся у своих целей.
        let max = 9.7;
        let n = part_count(47.6, max);
        let cuts = cut_points(47.6, n, &[(11.0, 14.0), (28.0, 28.5)], max);
        assert_eq!(cuts.len(), n - 1);
        let mut prev = 0.0;
        for c in &cuts {
            assert!(c.at > prev && c.at - prev <= max + 1e-9, "{cuts:?}");
            prev = c.at;
        }
        assert!(47.6 - prev <= max + 1e-9, "{cuts:?}");
    }

    #[test]
    fn plan_overlaps_only_outside_pauses() {
        let p = plan(
            900.0,
            &[
                Cut {
                    at: 300.5,
                    pause: Some((300.0, 301.0)),
                },
                Cut {
                    at: 600.0,
                    pause: None,
                },
            ],
        );
        assert_eq!(p.len(), 3);
        // Часть 1 кончается у начала паузы, часть 2 начинается у её конца.
        assert_eq!((p[0].start, p[0].end), (0.0, 300.15));
        assert_eq!((p[1].start, p[1].end), (300.85, 603.0));
        assert_eq!((p[1].own_start, p[1].own_end), (300.5, 600.0));
        assert_eq!((p[2].start, p[2].end), (597.0, 900.0));
        assert_eq!((p[2].own_start, p[2].own_end), (600.0, 900.0));
        let one = plan(100.0, &[]);
        assert_eq!(one.len(), 1);
        assert_eq!((one[0].start, one[0].end), (0.0, 100.0));
    }

    #[test]
    fn boundary_word_belongs_to_exactly_one_part() {
        let parts = plan(
            600.0,
            &[Cut {
                at: 300.0,
                pause: None,
            }],
        );
        // Слово через границу (299,8–300,4) попало в обе части с перекрытием.
        for (s, e) in [(299.8, 300.4), (299.5, 300.0), (300.0, 300.6), (0.0, 0.3)] {
            let n = parts
                .iter()
                .enumerate()
                .filter(|(i, p)| owns(p, *i == parts.len() - 1, s, e))
                .count();
            assert_eq!(n, 1, "{s}–{e}");
        }
        // Последнее слово, кончающееся ровно в конце видео.
        assert!(owns(&parts[1], true, 599.9, 600.0));
    }
}
