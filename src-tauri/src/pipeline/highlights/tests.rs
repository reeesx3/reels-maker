//! Инварианты отбора на случайных транскриптах (свой генератор с фиксированным seed).

use super::choose_clips;
use super::params::{ClipSpan, HighlightParams};
use super::select::{Candidate, ClipProvider, any_window, check_invariants};
use crate::pipeline::transcribe::words::Word;

/// xorshift64* — детерминированный генератор для тестов.
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed.max(1))
    }

    pub fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// [0, 1).
    pub fn f(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
    }

    pub fn range(&mut self, lo: f64, hi: f64) -> f64 {
        lo + (hi - lo) * self.f()
    }

    pub fn below(&mut self, n: usize) -> usize {
        if n == 0 {
            0
        } else {
            (self.next_u64() % n as u64) as usize
        }
    }
}

const ENDINGS: &[&str] = &["", "", "", "", "", ",", ".", "?", "!", "…", ".»", ";"];
const STEMS: &[&str] = &[
    "ну",
    "слово",
    "word",
    "вот",
    "and",
    "так",
    "почему",
    "123",
    "so",
];

/// Случайный транскрипт: слова по возрастанию времени без наложений, разные паузы
/// (сплошная речь, обычные, длинные), случайная пунктуация.
pub fn random_words(rng: &mut Rng, n: usize) -> (Vec<Word>, f64) {
    let mut t = rng.range(0.0, 3.0);
    let mut words = Vec::with_capacity(n);
    for i in 0..n {
        let dur = rng.range(0.05, 0.9);
        let stem = STEMS[rng.below(STEMS.len())];
        let end = ENDINGS[rng.below(ENDINGS.len())];
        words.push(Word {
            i,
            w: format!("{stem}{end}"),
            start: (t * 1000.0).round() / 1000.0,
            end: ((t + dur) * 1000.0).round() / 1000.0,
            p: rng.f(),
        });
        t += dur;
        t += match rng.below(10) {
            0 => rng.range(0.0, 0.04),
            1 => rng.range(0.5, 4.0),
            _ => rng.range(0.05, 0.3),
        };
    }
    let duration = words.last().map_or(1.0, |w: &Word| w.end) + rng.range(0.0, 2.0);
    (words, duration)
}

fn random_span(rng: &mut Rng) -> ClipSpan {
    let min = rng.range(5.0, 40.0).round();
    let max = (min + rng.range(1.0, 50.0))
        .min(90.0)
        .round()
        .max(min + 1.0);
    ClipSpan {
        min_sec: min,
        max_sec: max,
    }
}

fn random_cands(rng: &mut Rng, n_words: usize, k: usize) -> Vec<Candidate> {
    (0..k)
        .map(|i| {
            let s = rng.below(n_words);
            let e = (s + rng.below(120)).min(n_words.saturating_sub(1));
            Candidate {
                start_word: s,
                end_word: e,
                title: format!("t{i}"),
                hook: "h".into(),
                score: rng.below(101) as u32,
                reason: "r".into(),
                provider: if rng.below(2) == 0 {
                    ClipProvider::Gemini
                } else {
                    ClipProvider::Groq
                },
                chunk: rng.below(3),
            }
        })
        .collect()
}

#[test]
fn invariants_hold_on_random_transcripts() {
    let p = HighlightParams::default();
    let mut rng = Rng::new(0x5eed_2026_1121);
    for case in 0..400 {
        let n = rng.below(700);
        let (words, duration) = random_words(&mut rng, n);
        let span = random_span(&mut rng);
        let count = 1 + rng.below(10);
        let k = rng.below(25);
        let cands = if n > 0 {
            random_cands(&mut rng, n, k)
        } else {
            Vec::new()
        };
        let (out, _) = choose_clips(
            cands,
            &words,
            duration,
            span,
            count,
            &p,
            crate::i18n::Lang::Ru,
        );
        let errs = check_invariants(&out.clips, &words, duration, span);
        assert!(
            errs.is_empty(),
            "случай {case}: n={n} span={span:?}: {errs:?}"
        );
        assert!(out.clips.len() <= count, "случай {case}");
        let has_window = any_window(&words, duration, span, &p).is_some();
        assert_eq!(
            !out.clips.is_empty(),
            has_window,
            "случай {case}: n={n} span={span:?}"
        );
    }
}
