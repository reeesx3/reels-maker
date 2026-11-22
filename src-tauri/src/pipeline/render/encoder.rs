//! Энкодеры H.264: аргументы ffmpeg и классификация ошибок.
//!
//! Общее для всех: профиль High, уровень 4.2, закрытый GOP ≈ 1 с (`-g` = округлённая
//! частота), до 2 B-кадров, CABAC, постоянное качество с потолком `-maxrate`/`-bufsize`
//! (не CBR). Числа — в [`RenderParams`].

use serde::{Deserialize, Serialize};

use super::graph::Rate;
use super::params::RenderParams;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Encoder {
    #[serde(rename = "h264_nvenc")]
    Nvenc,
    #[serde(rename = "h264_qsv")]
    Qsv,
    #[serde(rename = "h264_amf")]
    Amf,
    #[serde(rename = "libx264")]
    X264,
}

impl Encoder {
    pub const ALL: [Encoder; 4] = [Self::Nvenc, Self::Qsv, Self::Amf, Self::X264];

    pub fn name(self) -> &'static str {
        match self {
            Self::Nvenc => "h264_nvenc",
            Self::Qsv => "h264_qsv",
            Self::Amf => "h264_amf",
            Self::X264 => "libx264",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|e| e.name() == s.trim())
    }

    pub fn is_hardware(self) -> bool {
        self != Self::X264
    }
}

impl std::fmt::Display for Encoder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

/// Аргументы видеоэнкодера (после `-map`, до `-c:a`).
///
/// `x264_threads` — потоки libx264 на процесс (пул делит ядра). `break_hw` — только
/// debug/тесты: аппаратный энкодер получает заведомо неверный пресет (проверка отката).
pub fn video_args(
    enc: Encoder,
    rate: Rate,
    p: &RenderParams,
    x264_threads: Option<u32>,
    break_hw: bool,
) -> Vec<String> {
    let maxrate = p.maxrate_for(rate.as_f64());
    let bufsize = (f64::from(maxrate) * p.bufsize_factor).round() as u32;
    let gop = rate.as_f64().round().max(1.0) as u32;
    let mut a: Vec<String> = vec!["-c:v".into(), enc.name().into()];
    let push =
        |a: &mut Vec<String>, items: &[&str]| a.extend(items.iter().map(|s| (*s).to_owned()));
    match enc {
        Encoder::X264 => {
            push(&mut a, &["-preset", p.x264.preset, "-crf"]);
            a.push(format!("{}", p.x264.crf));
            push(
                &mut a,
                &["-profile:v", "high", "-level:v", "4.2", "-coder", "cabac"],
            );
            if let Some(t) = x264_threads {
                a.push("-threads".into());
                a.push(t.to_string());
            }
        }
        Encoder::Nvenc => {
            let n = &p.nvenc;
            push(
                &mut a,
                &["-preset", n.preset, "-tune", n.tune, "-rc", "vbr", "-cq"],
            );
            a.push(n.cq.to_string());
            push(&mut a, &["-b:v", "0", "-spatial-aq", "1", "-aq-strength"]);
            a.push(n.aq_strength.to_string());
            a.push("-rc-lookahead".into());
            a.push(n.lookahead.to_string());
            push(
                &mut a,
                &["-profile:v", "high", "-level:v", "4.2", "-coder", "cabac"],
            );
        }
        Encoder::Qsv => {
            // global_quality вместе с maxrate → QVBR (qsvenc.c); целевой битрейт QVBR —
            // половина потолка.
            push(&mut a, &["-preset", p.qsv.preset, "-global_quality"]);
            a.push(p.qsv.global_quality.to_string());
            a.push("-b:v".into());
            a.push(format!("{}k", maxrate / 2));
            push(
                &mut a,
                &["-look_ahead", "0", "-profile:v", "high", "-level", "42"],
            );
        }
        Encoder::Amf => {
            let m = &p.amf;
            push(
                &mut a,
                &[
                    "-usage",
                    "transcoding",
                    "-quality",
                    m.quality,
                    "-rc",
                    "qvbr",
                ],
            );
            a.push("-qvbr_quality_level".into());
            a.push(m.qvbr_level.to_string());
            push(&mut a, &["-preanalysis", bool_str(m.preanalysis)]);
            push(&mut a, &["-vbaq", bool_str(m.vbaq)]);
            push(
                &mut a,
                &["-profile:v", "high", "-level:v", "4.2", "-coder", "cabac"],
            );
        }
    }
    a.push("-bf".into());
    a.push(p.b_frames.to_string());
    a.push("-g".into());
    a.push(gop.to_string());
    a.push("-maxrate".into());
    a.push(format!("{maxrate}k"));
    a.push("-bufsize".into());
    a.push(format!("{bufsize}k"));
    if break_hw && enc.is_hardware() {
        push(&mut a, &["-preset:v", "reels_break_hw"]);
    }
    a
}

fn bool_str(b: bool) -> &'static str {
    if b { "true" } else { "false" }
}

/// Почему энкодер не справился.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EncoderFailure {
    /// Исчерпаны сессии / память энкодера: подождать слот и повторить на том же.
    Sessions,
    /// Прочий сбой: повтор на libx264.
    Failed,
}

/// Признаки исчерпания сессий в stderr (без учёта регистра). nvenc на потребительских
/// картах ограничивает число одновременных сессий (`OpenEncodeSessionEx failed: out of
/// memory (10)` или `incompatible client key (21)`), у AMF и QSV — нехватка памяти
/// энкодера.
const SESSION_MARKERS: [&str; 7] = [
    "openencodesessionex failed",
    "out of memory (10)",
    "incompatible client key (21)",
    "amf_out_of_memory",
    "amf_resource_unavailable",
    "mfx_err_memory_alloc",
    "memory allocation failed (-4)",
];

pub fn classify_failure(stderr: &str) -> EncoderFailure {
    let low = stderr.to_lowercase();
    if SESSION_MARKERS.iter().any(|m| low.contains(m)) {
        EncoderFailure::Sessions
    } else {
        EncoderFailure::Failed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn joined(enc: Encoder, rate: Rate, threads: Option<u32>, brk: bool) -> String {
        video_args(enc, rate, &RenderParams::default(), threads, brk).join(" ")
    }

    const R25: Rate = Rate { num: 25, den: 1 };
    const R5994: Rate = Rate {
        num: 60000,
        den: 1001,
    };

    #[test]
    fn names_roundtrip() {
        for e in Encoder::ALL {
            assert_eq!(Encoder::parse(e.name()), Some(e));
            let json = serde_json::to_string(&e).unwrap();
            assert_eq!(json, format!("\"{}\"", e.name()));
        }
        assert_eq!(Encoder::parse("h264_vaapi"), None);
        assert!(!Encoder::X264.is_hardware() && Encoder::Amf.is_hardware());
    }

    #[test]
    fn x264_args() {
        assert_eq!(
            joined(Encoder::X264, R25, Some(8), false),
            "-c:v libx264 -preset veryfast -crf 20 -profile:v high -level:v 4.2 -coder cabac \
             -threads 8 -bf 2 -g 25 -maxrate 12000k -bufsize 24000k"
        );
        // 59,94 → GOP 60, потолок для высокой частоты.
        let s = joined(Encoder::X264, R5994, None, true);
        assert!(
            s.ends_with("-bf 2 -g 60 -maxrate 16000k -bufsize 32000k"),
            "{s}"
        );
        assert!(!s.contains("-threads"));
        assert!(!s.contains("reels_break_hw"), "libx264 не ломается");
    }

    #[test]
    fn nvenc_args() {
        assert_eq!(
            joined(Encoder::Nvenc, R25, Some(8), false),
            "-c:v h264_nvenc -preset p5 -tune hq -rc vbr -cq 21 -b:v 0 -spatial-aq 1 \
             -aq-strength 8 -rc-lookahead 20 -profile:v high -level:v 4.2 -coder cabac \
             -bf 2 -g 25 -maxrate 12000k -bufsize 24000k"
        );
    }

    #[test]
    fn qsv_args() {
        assert_eq!(
            joined(Encoder::Qsv, R25, None, false),
            "-c:v h264_qsv -preset medium -global_quality 22 -b:v 6000k -look_ahead 0 \
             -profile:v high -level 42 -bf 2 -g 25 -maxrate 12000k -bufsize 24000k"
        );
    }

    #[test]
    fn amf_args_and_break() {
        assert_eq!(
            joined(Encoder::Amf, R25, None, false),
            "-c:v h264_amf -usage transcoding -quality quality -rc qvbr -qvbr_quality_level 36 \
             -preanalysis true -vbaq true -profile:v high -level:v 4.2 -coder cabac \
             -bf 2 -g 25 -maxrate 12000k -bufsize 24000k"
        );
        assert!(joined(Encoder::Amf, R25, None, true).ends_with("-preset:v reels_break_hw"));
    }

    #[test]
    fn failure_classes() {
        let nv = "[h264_nvenc @ 0x1] OpenEncodeSessionEx failed: out of memory (10): (no details)\n\
                  [vost#0:0/h264_nvenc @ 0x2] Error while opening encoder";
        assert_eq!(classify_failure(nv), EncoderFailure::Sessions);
        assert_eq!(
            classify_failure(
                "[h264_nvenc @ 0x1] OpenEncodeSessionEx failed: incompatible client key (21)"
            ),
            EncoderFailure::Sessions
        );
        assert_eq!(
            classify_failure("[h264_amf @ 0x1] AMF_OUT_OF_MEMORY"),
            EncoderFailure::Sessions
        );
        assert_eq!(
            classify_failure("[h264_amf @ 0x1] Unable to parse option value \"reels_break_hw\""),
            EncoderFailure::Failed
        );
        assert_eq!(classify_failure(""), EncoderFailure::Failed);
    }
}
