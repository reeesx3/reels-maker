//! SRT «одно слово — одна реплика» для проверки синхронности в mpv / VLC (dev-панель).

use super::words::Word;

/// Имя файла рядом с `transcript.json`.
#[cfg(debug_assertions)]
pub const WORDS_SRT_FILE: &str = "transcript.words.srt";

/// `65.123` → `00:01:05,123`.
pub fn srt_time(sec: f64) -> String {
    let ms = (sec.max(0.0) * 1000.0).round() as u64;
    format!(
        "{:02}:{:02}:{:02},{:03}",
        ms / 3_600_000,
        ms / 60_000 % 60,
        ms / 1000 % 60,
        ms % 1000
    )
}

pub fn words_to_srt(words: &[Word]) -> String {
    let mut out = String::new();
    for (n, w) in words.iter().enumerate() {
        out.push_str(&format!(
            "{}\n{} --> {}\n{}\n\n",
            n + 1,
            srt_time(w.start),
            srt_time(w.end),
            w.w
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times() {
        assert_eq!(srt_time(0.0), "00:00:00,000");
        assert_eq!(srt_time(65.1234), "00:01:05,123");
        assert_eq!(srt_time(3725.5), "01:02:05,500");
        assert_eq!(srt_time(-1.0), "00:00:00,000");
    }

    #[test]
    fn one_cue_per_word() {
        let words = vec![
            Word {
                i: 0,
                w: "Привет,".into(),
                start: 0.1,
                end: 0.5,
                p: 0.9,
            },
            Word {
                i: 1,
                w: "мир".into(),
                start: 0.5,
                end: 0.9,
                p: 0.8,
            },
        ];
        assert_eq!(
            words_to_srt(&words),
            "1\n00:00:00,100 --> 00:00:00,500\nПривет,\n\n2\n00:00:00,500 --> 00:00:00,900\nмир\n\n"
        );
    }
}
