//! Громкость: двухпроходный `loudnorm` (I −14 LUFS, TP, LRA 11).
//!
//! Проход 1 — отдельный лёгкий запуск только по звуку клипа (`-vn … -f null`), фильтр
//! печатает JSON в stderr. Проход 2 — внутри основного рендера: `loudnorm` с `measured_*`
//! и `linear=true`. Если линейное усиление вывело бы пики выше TP (у речи частый случай:
//! пик − громкость ≈ 18 дБ, а запас −14 → −2 dBTP всего 12 дБ), фильтр сам переходит в
//! динамический режим, но уже по замеренным значениям; режим берём из его JSON второго
//! прохода. Почти тишина не нормализуется (иначе шум «вытягивается» на +40 дБ).

use super::params::LoudnessParams;

/// Итог `loudnorm` (`print_format=json`). Значения `-inf`/`inf` → `None`.
#[derive(Debug, Clone, PartialEq)]
pub struct LoudnormStats {
    pub input_i: Option<f64>,
    pub input_tp: Option<f64>,
    pub input_lra: Option<f64>,
    pub input_thresh: Option<f64>,
    pub output_i: Option<f64>,
    pub output_tp: Option<f64>,
    pub target_offset: Option<f64>,
    /// `"linear"` или `"dynamic"`.
    pub normalization_type: Option<String>,
}

fn json_number(v: &serde_json::Value) -> Option<f64> {
    let n = match v {
        serde_json::Value::String(s) => s.trim().parse::<f64>().ok()?,
        serde_json::Value::Number(n) => n.as_f64()?,
        _ => return None,
    };
    n.is_finite().then_some(n)
}

/// Найти JSON `loudnorm` в stderr: последний блок `{ … }` с ключом `input_i` (вокруг —
/// строки ffmpeg, в том числе с фигурными скобками).
pub fn parse_loudnorm(stderr: &str) -> Option<LoudnormStats> {
    let mut search_end = stderr.len();
    while let Some(close) = stderr[..search_end].rfind('}') {
        let Some(open) = stderr[..close].rfind('{') else {
            break;
        };
        let block = &stderr[open..=close];
        if block.contains("\"input_i\"")
            && let Ok(v) = serde_json::from_str::<serde_json::Value>(block)
        {
            let num = |k: &str| v.get(k).and_then(json_number);
            return Some(LoudnormStats {
                input_i: num("input_i"),
                input_tp: num("input_tp"),
                input_lra: num("input_lra"),
                input_thresh: num("input_thresh"),
                output_i: num("output_i"),
                output_tp: num("output_tp"),
                target_offset: num("target_offset"),
                normalization_type: v
                    .get("normalization_type")
                    .and_then(|t| t.as_str())
                    .map(str::to_owned),
            });
        }
        search_end = open;
    }
    None
}

/// Режим нормализации (контракт `render.json.clips[].loudness.mode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LoudnessMode {
    Linear,
    Dynamic,
    Skipped,
}

/// Что делать во втором проходе.
#[derive(Debug, Clone, PartialEq)]
pub enum LoudnessPlan {
    /// Замер есть: `loudnorm` с `measured_*`.
    Measured(LoudnormStats),
    /// Замер не удался: однопроходный (динамический) `loudnorm`.
    SinglePass,
    /// Почти тишина: без нормализации.
    Skip,
}

impl LoudnessPlan {
    pub fn from_measure(stats: Option<LoudnormStats>, p: &LoudnessParams) -> Self {
        match stats {
            None => Self::SinglePass,
            Some(s) => match s.input_i {
                Some(i) if i >= p.silence_below => {
                    if s.input_tp.is_some() && s.input_lra.is_some() && s.input_thresh.is_some() {
                        Self::Measured(s)
                    } else {
                        Self::SinglePass
                    }
                }
                _ => Self::Skip,
            },
        }
    }

    /// Фильтр для основного прохода или `None`.
    pub fn filter(&self, p: &LoudnessParams) -> Option<String> {
        let base = format!("loudnorm=I={}:TP={}:LRA={}", p.i, p.tp, p.lra);
        match self {
            Self::Skip => None,
            Self::SinglePass => Some(format!("{base}:print_format=json")),
            Self::Measured(s) => Some(format!(
                "{base}:measured_I={:.2}:measured_TP={:.2}:measured_LRA={:.2}:\
                 measured_thresh={:.2}:offset={:.2}:linear=true:print_format=json",
                s.input_i.unwrap_or(p.i),
                s.input_tp.unwrap_or(p.tp),
                s.input_lra.unwrap_or(0.0),
                s.input_thresh.unwrap_or(-70.0),
                s.target_offset.unwrap_or(0.0),
            )),
        }
    }
}

/// Фильтр прохода замера.
pub fn measure_filter(p: &LoudnessParams) -> String {
    format!(
        "{},loudnorm=I={}:TP={}:LRA={}:print_format=json",
        super::graph::audio_prefix(),
        p.i,
        p.tp,
        p.lra
    )
}

/// Итог для отчёта: режим, громкость до (замер) и после, true peak после.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoudnessReport {
    pub mode: LoudnessMode,
    pub input_i: Option<f64>,
    pub output_i: Option<f64>,
    pub true_peak: Option<f64>,
}

impl LoudnessReport {
    /// `pass2` — JSON `loudnorm` основного прохода (если фильтр был).
    pub fn new(
        plan: &LoudnessPlan,
        measured_i: Option<f64>,
        pass2: Option<&LoudnormStats>,
    ) -> Self {
        let round = |v: Option<f64>| v.map(|x| (x * 100.0).round() / 100.0);
        let mode = match plan {
            LoudnessPlan::Skip => LoudnessMode::Skipped,
            LoudnessPlan::SinglePass => LoudnessMode::Dynamic,
            LoudnessPlan::Measured(_) => {
                match pass2.and_then(|s| s.normalization_type.as_deref()) {
                    Some("linear") => LoudnessMode::Linear,
                    _ => LoudnessMode::Dynamic,
                }
            }
        };
        Self {
            mode,
            input_i: round(measured_i.or_else(|| pass2.and_then(|s| s.input_i))),
            output_i: round(pass2.and_then(|s| s.output_i)),
            true_peak: round(pass2.and_then(|s| s.output_tp)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NORMAL: &str = "size=N/A time=00:00:28.20 bitrate=N/A speed=27.4x\n\
[Parsed_loudnorm_2 @ 000001f2c3e4a5c0] \n\
{\n\t\"input_i\" : \"-25.22\",\n\t\"input_tp\" : \"-7.39\",\n\t\"input_lra\" : \"5.10\",\n\
\t\"input_thresh\" : \"-35.67\",\n\t\"output_i\" : \"-15.81\",\n\t\"output_tp\" : \"-1.50\",\n\
\t\"output_lra\" : \"3.30\",\n\t\"output_thresh\" : \"-26.28\",\n\
\t\"normalization_type\" : \"dynamic\",\n\t\"target_offset\" : \"1.81\"\n}\n\
[out#0/null @ 000001f2c3e4b000] video:0KiB audio:5292KiB {weird} muxing overhead: unknown\n";

    const SILENCE: &str = "[Parsed_loudnorm_0 @ 0x1] \n{\n\t\"input_i\" : \"-inf\",\n\
\t\"input_tp\" : \"-inf\",\n\t\"input_lra\" : \"0.00\",\n\t\"input_thresh\" : \"-inf\",\n\
\t\"output_i\" : \"-inf\",\n\t\"output_tp\" : \"-inf\",\n\t\"output_lra\" : \"0.00\",\n\
\t\"output_thresh\" : \"-inf\",\n\t\"normalization_type\" : \"dynamic\",\n\
\t\"target_offset\" : \"inf\"\n}\n";

    #[test]
    fn parse_with_noise_around() {
        let s = parse_loudnorm(NORMAL).unwrap();
        assert_eq!(s.input_i, Some(-25.22));
        assert_eq!(s.input_tp, Some(-7.39));
        assert_eq!(s.input_lra, Some(5.10));
        assert_eq!(s.input_thresh, Some(-35.67));
        assert_eq!(s.output_i, Some(-15.81));
        assert_eq!(s.target_offset, Some(1.81));
        assert_eq!(s.normalization_type.as_deref(), Some("dynamic"));
    }

    #[test]
    fn parse_inf_and_garbage() {
        let s = parse_loudnorm(SILENCE).unwrap();
        assert_eq!(s.input_i, None);
        assert_eq!(s.target_offset, None);
        assert_eq!(s.input_lra, Some(0.0));
        assert_eq!(parse_loudnorm("no json here {at all}"), None);
        assert_eq!(parse_loudnorm("{\"input_i\": broken"), None);
        assert_eq!(parse_loudnorm(""), None);
    }

    #[test]
    fn plans() {
        let p = LoudnessParams {
            i: -14.0,
            tp: -2.0,
            lra: 11.0,
            silence_below: -50.0,
        };
        let m = parse_loudnorm(NORMAL).unwrap();
        let plan = LoudnessPlan::from_measure(Some(m.clone()), &p);
        assert_eq!(
            plan.filter(&p).unwrap(),
            "loudnorm=I=-14:TP=-2:LRA=11:measured_I=-25.22:measured_TP=-7.39:measured_LRA=5.10:\
             measured_thresh=-35.67:offset=1.81:linear=true:print_format=json"
        );
        // Тишина → без нормализации.
        let silence = LoudnessPlan::from_measure(parse_loudnorm(SILENCE), &p);
        assert_eq!(silence, LoudnessPlan::Skip);
        assert_eq!(silence.filter(&p), None);
        let mut quiet = m.clone();
        quiet.input_i = Some(-55.0);
        assert_eq!(
            LoudnessPlan::from_measure(Some(quiet), &p),
            LoudnessPlan::Skip
        );
        // Замер не удался → однопроходный.
        let single = LoudnessPlan::from_measure(None, &p);
        assert_eq!(
            single.filter(&p).unwrap(),
            "loudnorm=I=-14:TP=-2:LRA=11:print_format=json"
        );
        assert_eq!(
            measure_filter(&p),
            "aresample=async=1:first_pts=0,aformat=channel_layouts=stereo,\
             loudnorm=I=-14:TP=-2:LRA=11:print_format=json"
        );
    }

    #[test]
    fn reports() {
        let m = parse_loudnorm(NORMAL).unwrap();
        let plan = LoudnessPlan::Measured(m.clone());
        let mut pass2 = m.clone();
        pass2.output_i = Some(-14.04);
        pass2.output_tp = Some(-2.0);
        pass2.normalization_type = Some("linear".into());
        let r = LoudnessReport::new(&plan, m.input_i, Some(&pass2));
        assert_eq!(r.mode, LoudnessMode::Linear);
        assert_eq!(
            (r.input_i, r.output_i, r.true_peak),
            (Some(-25.22), Some(-14.04), Some(-2.0))
        );
        pass2.normalization_type = Some("dynamic".into());
        assert_eq!(
            LoudnessReport::new(&plan, m.input_i, Some(&pass2)).mode,
            LoudnessMode::Dynamic
        );
        let skip = LoudnessReport::new(&LoudnessPlan::Skip, None, None);
        assert_eq!(skip.mode, LoudnessMode::Skipped);
        assert_eq!(
            serde_json::to_string(&skip).unwrap(),
            r#"{"mode":"skipped","inputI":null,"outputI":null,"truePeak":null}"#
        );
    }
}
