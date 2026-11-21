//! Разбор stderr whisper-cli v1.9.5 (фикстуры — настоящий вывод в `fixtures/*.stderr`).
//!
//! Что там есть и зачем нам:
//! - `ggml_vulkan: 0 = <имя> (<драйвер>) | uma: … | matrix cores: <режим>` — устройство,
//!   которое увидел ggml (с `GGML_VK_VISIBLE_DEVICES` — только выбранное);
//! - `whisper_backend_init_gpu: using Vulkan0 backend` / `no GPU found`;
//! - `whisper_model_load:      Vulkan0 total size = …` — где реально лежат веса модели:
//!   `Vulkan0` или `CPU`. Это главный признак «GPU подхватилась»: при неверном индексе
//!   устройства whisper-cli не падает, а молча работает на CPU;
//! - `ggml_vulkan: Invalid device index …` — неверный `GGML_VK_VISIBLE_DEVICES`;
//! - `whisper_print_progress_callback: progress =  45%` (`-pp`, шаг 5 %);
//! - `whisper_full_with_state: auto-detected language: ru (p = 0.996956)`;
//! - `whisper_vad: vad_segment_info: orig_start: 0.10, orig_end: 2.65, vad_start: 0.00,
//!   vad_end: 2.55` — таблица соответствия шкал при `--vad` (секунды, 2 знака);
//! - сбои устройства: `DeviceLost`, `OutOfDeviceMemory` и т. п.

/// Сегмент речи VAD: на исходной шкале и на «сжатой» (после вырезания тишины), в
/// сотых долях секунды — как в whisper.cpp.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VadSegment {
    pub orig_start: i64,
    pub orig_end: i64,
    pub vad_start: i64,
    pub vad_end: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub enum StderrEvent {
    /// Устройство Vulkan, которое видит ggml.
    VkDevice {
        index: u32,
        name: String,
        matrix_cores: Option<String>,
    },
    /// Где загружены веса модели: `"Vulkan0"`, `"CPU"`.
    ModelBuffer(String),
    /// `using Vulkan0 backend`.
    UsingGpu(String),
    InvalidDevice,
    /// Сбой устройства (потеря устройства, нехватка видеопамяти).
    DeviceError(String),
    Progress(u32),
    Language {
        code: String,
        p: f64,
    },
    Vad(VadSegment),
    /// DTW отключён из-за flash attention (не должно случаться: передаём `-nfa`).
    DtwDisabled,
}

fn after<'a>(line: &'a str, marker: &str) -> Option<&'a str> {
    line.find(marker).map(|i| &line[i + marker.len()..])
}

/// `"2.65"` → 265.
fn centis(s: &str) -> Option<i64> {
    let v: f64 = s.trim().trim_end_matches(',').parse().ok()?;
    Some((v * 100.0).round() as i64)
}

pub fn parse_line(line: &str) -> Option<StderrEvent> {
    let line = line.trim();
    if let Some(rest) = line.strip_prefix("ggml_vulkan: ") {
        if rest.starts_with("Invalid device index") {
            return Some(StderrEvent::InvalidDevice);
        }
        if let Some(e) = device_error(line) {
            return Some(e);
        }
        // "0 = AMD Radeon 780M Graphics (AMD proprietary driver) | uma: 1 | …"
        let (idx, desc) = rest.split_once(" = ")?;
        let index = idx.trim().parse().ok()?;
        let head = desc.split(" | ").next()?.trim();
        let name = match head.rfind(" (") {
            Some(i) if head.ends_with(')') => &head[..i],
            _ => head,
        };
        let matrix_cores = desc
            .split(" | ")
            .find_map(|p| p.trim().strip_prefix("matrix cores: "))
            .map(|m| m.trim().to_owned());
        return Some(StderrEvent::VkDevice {
            index,
            name: name.trim().to_owned(),
            matrix_cores,
        });
    }
    if let Some(rest) = line.strip_prefix("whisper_model_load:")
        && let Some(i) = rest.find(" total size")
    {
        let name = rest[..i].trim();
        if !name.is_empty() && !name.contains(' ') {
            return Some(StderrEvent::ModelBuffer(name.to_owned()));
        }
    }
    if let Some(rest) = after(line, "whisper_backend_init_gpu: using ") {
        return rest
            .strip_suffix(" backend")
            .map(|b| StderrEvent::UsingGpu(b.trim().to_owned()));
    }
    if let Some(rest) = after(line, "progress =") {
        return rest
            .trim()
            .trim_end_matches('%')
            .trim()
            .parse()
            .ok()
            .map(StderrEvent::Progress);
    }
    if let Some(rest) = after(line, "auto-detected language: ") {
        // "ru (p = 0.996956)"
        let (code, p) = rest.split_once(" (p = ")?;
        let p = p.trim_end_matches(')').trim().parse().ok()?;
        return Some(StderrEvent::Language {
            code: code.trim().to_owned(),
            p,
        });
    }
    if let Some(rest) = after(line, "vad_segment_info: ") {
        let mut vals = [0i64; 4];
        for (slot, key) in
            vals.iter_mut()
                .zip(["orig_start:", "orig_end:", "vad_start:", "vad_end:"])
        {
            let v = after(rest, key)?.split_whitespace().next()?;
            *slot = centis(v)?;
        }
        return Some(StderrEvent::Vad(VadSegment {
            orig_start: vals[0],
            orig_end: vals[1],
            vad_start: vals[2],
            vad_end: vals[3],
        }));
    }
    if line.contains("dtw_token_timestamps is not supported with flash_attn") {
        return Some(StderrEvent::DtwDisabled);
    }
    device_error(line)
}

fn device_error(line: &str) -> Option<StderrEvent> {
    let lower = line.to_ascii_lowercase();
    const MARKERS: [&str; 6] = [
        "devicelost",
        "device lost",
        "outofdevicememory",
        "out of device memory",
        "erroroutofhostmemory",
        "vk::outofmemory",
    ];
    MARKERS
        .iter()
        .any(|m| lower.contains(m))
        .then(|| StderrEvent::DeviceError(line.to_owned()))
}

/// Сводка по stderr одного запуска.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StderrSummary {
    pub vk_devices: Vec<(u32, String, Option<String>)>,
    pub model_buffer: Option<String>,
    pub using_gpu: Option<String>,
    pub invalid_device: bool,
    pub device_errors: Vec<String>,
    pub progress: Option<u32>,
    pub language: Option<(String, f64)>,
    pub vad: Vec<VadSegment>,
    pub dtw_disabled: bool,
}

impl StderrSummary {
    pub fn feed(&mut self, event: StderrEvent) {
        match event {
            StderrEvent::VkDevice {
                index,
                name,
                matrix_cores,
            } => self.vk_devices.push((index, name, matrix_cores)),
            StderrEvent::ModelBuffer(b) => {
                self.model_buffer.get_or_insert(b);
            }
            StderrEvent::UsingGpu(b) => self.using_gpu = Some(b),
            StderrEvent::InvalidDevice => self.invalid_device = true,
            StderrEvent::DeviceError(e) => {
                if self.device_errors.len() < 10 {
                    self.device_errors.push(e);
                }
            }
            StderrEvent::Progress(p) => self.progress = Some(p),
            StderrEvent::Language { code, p } => self.language = Some((code, p)),
            StderrEvent::Vad(s) => self.vad.push(s),
            StderrEvent::DtwDisabled => self.dtw_disabled = true,
        }
    }

    #[cfg(test)]
    pub fn from_text(text: &str) -> Self {
        let mut s = Self::default();
        for line in text.split(['\n', '\r']) {
            if let Some(e) = parse_line(line) {
                s.feed(e);
            }
        }
        s
    }

    /// Веса модели загружены не в видеопамять (признак известен после загрузки модели).
    pub fn model_on_cpu(&self) -> Option<bool> {
        self.model_buffer
            .as_deref()
            .map(|b| !b.starts_with("Vulkan"))
    }

    /// Режим матричных ядер первого устройства Vulkan (`KHR_coopmat`, `NV_coopmat2`, `none`).
    pub fn matrix_cores(&self) -> Option<&str> {
        self.vk_devices.first().and_then(|d| d.2.as_deref())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VK_OK: &str = include_str!("fixtures/vk_vad_ok.stderr");
    const VK_CRASH: &str = include_str!("fixtures/vk_coopmat_crash.stderr");
    const VK_INVALID: &str = include_str!("fixtures/vk_invalid_index.stderr");
    const CPU: &str = include_str!("fixtures/cpu_progress.stderr");
    const RU: &str = include_str!("fixtures/ru_vad.stderr");

    /// Запуск на 780M с `GGML_VK_DISABLE_COOPMAT=1` (с матричными ядрами он падает,
    /// см. `VK_CRASH`).
    #[test]
    fn vulkan_run_on_amd() {
        let s = StderrSummary::from_text(VK_OK);
        assert_eq!(
            s.vk_devices,
            [(
                0,
                "AMD Radeon 780M Graphics".to_owned(),
                Some("none".to_owned())
            )]
        );
        assert_eq!(s.model_buffer.as_deref(), Some("Vulkan0"));
        assert_eq!(s.model_on_cpu(), Some(false));
        assert_eq!(s.using_gpu.as_deref(), Some("Vulkan0"));
        assert_eq!(s.language, Some(("en".into(), 0.997857)));
        assert_eq!(s.progress, Some(100));
        assert_eq!(s.vad.len(), 6);
        assert_eq!(
            s.vad[1],
            VadSegment {
                orig_start: 343,
                orig_end: 601,
                vad_start: 275,
                vad_end: 533
            }
        );
        assert!(s.device_errors.is_empty() && !s.invalid_device && !s.dtw_disabled);
    }

    #[test]
    fn coopmat_crash_has_device_but_no_result() {
        let s = StderrSummary::from_text(VK_CRASH);
        assert_eq!(s.matrix_cores(), Some("KHR_coopmat"));
        assert_eq!(s.model_buffer.as_deref(), Some("Vulkan0"));
        assert_eq!(s.progress, None);
        assert_eq!(s.language, None);
    }

    #[test]
    fn invalid_index_silently_falls_to_cpu() {
        let s = StderrSummary::from_text(VK_INVALID);
        assert!(s.invalid_device);
        assert!(s.vk_devices.is_empty());
        assert_eq!(s.model_on_cpu(), Some(true));
        assert_eq!(s.using_gpu, None);
    }

    #[test]
    fn cpu_run_with_progress_steps() {
        let mut steps = Vec::new();
        for line in CPU.lines() {
            if let Some(StderrEvent::Progress(p)) = parse_line(line) {
                steps.push(p);
            }
        }
        assert_eq!(steps, [26, 52, 74, 100]);
        // С `-ng` ggml всё равно перечисляет устройство Vulkan, но веса модели — на CPU.
        let s = StderrSummary::from_text(CPU);
        assert_eq!(s.model_on_cpu(), Some(true));
        assert_eq!(s.vk_devices.len(), 1);
        assert_eq!(s.using_gpu, None);
        assert_eq!(s.language.as_ref().map(|l| l.0.as_str()), Some("ru"));
    }

    #[test]
    fn russian_language_probability() {
        let s = StderrSummary::from_text(RU);
        let (code, p) = s.language.unwrap();
        assert_eq!(code, "ru");
        assert!(p > 0.9);
        assert!(!s.vad.is_empty());
    }

    /// Строки, которых нет в фикстурах этой машины (AMD 780M), по формату из исходников
    /// ggml v1.9.5 (`ggml_vk_print_gpu_info`, `ggml_vk_print_device_lost_info`).
    #[test]
    fn other_vendor_lines_and_errors() {
        assert_eq!(
            parse_line(
                "ggml_vulkan: 0 = NVIDIA GeForce RTX 4060 Laptop GPU (NVIDIA) | uma: 0 | fp16: 1 | bf16: 1 | fp4: 0 | warp size: 32 | shared memory: 49152 | int dot: 1 | matrix cores: NV_coopmat2"
            ),
            Some(StderrEvent::VkDevice {
                index: 0,
                name: "NVIDIA GeForce RTX 4060 Laptop GPU".into(),
                matrix_cores: Some("NV_coopmat2".into())
            })
        );
        assert_eq!(
            parse_line(
                "ggml_vulkan: 0 = Intel(R) Arc(TM) Graphics (Intel Corporation) | uma: 1 | fp16: 1 | bf16: 0 | fp4: 0 | warp size: 32 | shared memory: 32768 | int dot: 1 | matrix cores: none"
            ),
            Some(StderrEvent::VkDevice {
                index: 0,
                name: "Intel(R) Arc(TM) Graphics".into(),
                matrix_cores: Some("none".into())
            })
        );
        assert!(matches!(
            parse_line(
                "ggml_vulkan: Device memory allocation of size 1 failed: ErrorOutOfDeviceMemory"
            ),
            Some(StderrEvent::DeviceError(_))
        ));
        assert!(matches!(
            parse_line("terminate called after throwing an instance of 'vk::DeviceLostError'"),
            Some(StderrEvent::DeviceError(_))
        ));
        assert_eq!(
            parse_line(
                "whisper_init_with_params_no_state: dtw_token_timestamps is not supported with flash_attn - disabling"
            ),
            Some(StderrEvent::DtwDisabled)
        );
        assert_eq!(
            parse_line("whisper_print_progress_callback: progress =   5%"),
            Some(StderrEvent::Progress(5))
        );
        assert_eq!(
            parse_line("whisper_vad_init_with_params:          CPU total size =     0.88 MB"),
            None
        );
    }
}
