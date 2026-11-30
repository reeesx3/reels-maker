//! Выбор бэкенда whisper-cli: видеокарта (Vulkan) или процессор.
//!
//! GPU используется, только если правило в `hw::model` выбрало GPU-модель (дискретная
//! карта с Vulkan и VRAM ≥ 3 ГБ). Целевая карта — та же, по которой сработало правило
//! (дискретная с наибольшей VRAM). Её адаптер DXGI сопоставляется с устройством Vulkan:
//! 1. по LUID — однозначно, различает даже две одинаковые карты;
//! 2. по PCI vendor ID + device ID (при нескольких одинаковых — по порядку);
//! 3. по имени;
//! 4. не нашли — CPU.
//!
//! Найденный индекс уходит в `GGML_VK_VISIBLE_DEVICES`: ggml видит только эту карту, и
//! она становится `Vulkan0` (`-dev` не нужен). Что карта действительно подхватилась,
//! проверяется по stderr (`stderr::StderrSummary`).
//!
//! Сбой GPU запоминается в `<appData>/whisper-gpu.json`, чтобы следующие задачи сразу шли
//! на CPU (или сразу без матричных ядер). Ключ записи — ключ кэша `hw` (версии
//! приложения, ffmpeg, whisper, GPU и драйверов) + модель: при смене любого из них
//! запись не действует. Сбросить — кнопкой «Перепроверить GPU» в dev-панели.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::hw::HwInfo;
use crate::hw::gpu::GpuInfo;
use crate::hw::model::MODEL_RULES;
use crate::hw::vulkan::VulkanDevice;
use crate::jobs::fsio::write_atomic;

/// Только debug: использовать первую GPU Vulkan, даже если правило выбрало CPU-модель
/// (проверка пути GPU на машине со встроенной графикой).
pub const FORCE_GPU_ENV: &str = "REELS_WHISPER_GPU";
/// Только debug: заведомо неверное устройство → проверка отката на CPU.
pub const BREAK_GPU_ENV: &str = "REELS_WHISPER_BREAK_GPU";
/// Индекс, которого не бывает: ggml пишет «Invalid device index» и молча идёт на CPU.
pub const BROKEN_DEVICE_INDEX: u32 = 99;

pub const GPU_STATE_FILE: &str = "whisper-gpu.json";

/// Потоки whisper на GPU: вычисления на карте, CPU только готовит данные.
pub const GPU_THREADS: usize = 4;

/// Потоки на GPU с учётом процессора: не больше логических ядер. whisper собран без OpenMP,
/// пул потоков ggml ждёт в активном цикле, и потоков больше, чем ядер, почти останавливают
/// работу (на 2 vCPU с `-t 4` 11 с аудио не распознались за 14 мин — этап 11, раннер CI).
pub fn gpu_threads(hw: &HwInfo) -> usize {
    GPU_THREADS.min(hw.cpu.logical_cores.max(1))
}

pub fn debug_flag(name: &str) -> bool {
    cfg!(debug_assertions) && std::env::var(name).is_ok_and(|v| v.trim() == "1")
}

/// Как сопоставили адаптер DXGI с устройством Vulkan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatchBy {
    Luid,
    PciId,
    Name,
    /// `REELS_WHISPER_GPU=1`: первая GPU Vulkan без сопоставления.
    Forced,
}

impl MatchBy {
    pub fn label(self) -> &'static str {
        match self {
            Self::Luid => "LUID",
            Self::PciId => "PCI ID",
            Self::Name => "name",
            Self::Forced => "REELS_WHISPER_GPU",
        }
    }
}

/// Решение о бэкенде.
#[derive(Debug, Clone, PartialEq)]
pub enum Backend {
    Gpu {
        device: VulkanDevice,
        matched: MatchBy,
        /// Запускать без матричных ядер (`GGML_VK_DISABLE_COOPMAT*`): с ними карта
        /// уже падала.
        no_coopmat: bool,
    },
    Cpu {
        /// Почему не GPU — для `job.log`.
        reason: String,
    },
}

/// `"Intel(R) Arc(TM) Graphics"` → `"intelrarctmgraphics"`.
fn norm_name(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// Совпадают ли имена устройства в DXGI/Vulkan/stderr (без регистра и знаков; одно
/// может содержать другое: «NVIDIA GeForce RTX 4060 Laptop GPU» и «… Laptop GPU (NVIDIA)»).
pub fn names_match(a: &str, b: &str) -> bool {
    let (a, b) = (norm_name(a), norm_name(b));
    !a.is_empty() && !b.is_empty() && (a == b || a.contains(&b) || b.contains(&a))
}

/// Найти устройство Vulkan для адаптера DXGI. `all` — все адаптеры DXGI (для
/// одинаковых карт без LUID — порядковый номер среди таких же).
pub fn match_device(
    target: &GpuInfo,
    all: &[GpuInfo],
    devices: &[VulkanDevice],
) -> Option<(VulkanDevice, MatchBy)> {
    let gpus: Vec<&VulkanDevice> = devices.iter().filter(|d| d.kind.is_gpu()).collect();
    if let Some(luid) = &target.luid
        && let Some(d) = gpus.iter().find(|d| d.luid.as_ref() == Some(luid))
    {
        return Some(((*d).clone(), MatchBy::Luid));
    }
    if target.pci_vendor_id != 0 {
        let same_pci = |v: u32, d: u32| v == target.pci_vendor_id && d == target.pci_device_id;
        let candidates: Vec<&&VulkanDevice> = gpus
            .iter()
            .filter(|d| same_pci(d.vendor_id, d.device_id))
            .collect();
        let ordinal = all
            .iter()
            .filter(|g| same_pci(g.pci_vendor_id, g.pci_device_id))
            .position(|g| g == target)
            .unwrap_or(0);
        if let Some(d) = candidates.get(ordinal).or(candidates.first()) {
            return Some(((**d).clone(), MatchBy::PciId));
        }
    }
    gpus.iter()
        .find(|d| names_match(&d.name, &target.name))
        .map(|d| ((*d).clone(), MatchBy::Name))
}

/// Карта, ради которой правило выбрало GPU-модель, или почему GPU не используется.
pub fn target_gpu(hw: &HwInfo) -> Result<&GpuInfo, String> {
    let rule = MODEL_RULES
        .iter()
        .find(|r| r.model == hw.recommended_model)
        .ok_or_else(|| format!("no rule for model {}", hw.recommended_model))?;
    if rule.min_discrete_vram_mb.is_none() {
        return Err(format!(
            "the rule picked a CPU model ({}): {}",
            hw.recommended_model, hw.model_reason
        ));
    }
    if !hw.vulkan_available {
        return Err("no Vulkan driver".into());
    }
    hw.gpus
        .iter()
        .filter(|g| !g.integrated)
        .max_by_key(|g| g.dedicated_vram_mb)
        .ok_or_else(|| "no discrete GPU".into())
}

/// Выбрать бэкенд. Чистая функция: железо, запись о прошлом сбое, debug-флаг.
pub fn choose(hw: &HwInfo, record: Option<&GpuRecord>, force_gpu: bool) -> Backend {
    let cpu = |reason: String| Backend::Cpu { reason };
    if hw.forced_cpu {
        return cpu("REELS_HW_FORCE_CPU=1".into());
    }
    if let Some(r) = record
        && r.mode == GpuMode::Cpu
    {
        return cpu(format!(
            "the GPU crashed before ({}): {}",
            GPU_STATE_FILE, r.reason
        ));
    }
    let no_coopmat = record.is_some_and(|r| r.mode == GpuMode::NoCoopmat);
    if force_gpu && let Some(d) = hw.vulkan_devices.iter().find(|d| d.kind.is_gpu()) {
        return Backend::Gpu {
            device: d.clone(),
            matched: MatchBy::Forced,
            no_coopmat,
        };
    }
    let target = match target_gpu(hw) {
        Ok(t) => t,
        Err(reason) => return cpu(reason),
    };
    match match_device(target, &hw.gpus, &hw.vulkan_devices) {
        Some((device, matched)) => Backend::Gpu {
            device,
            matched,
            no_coopmat,
        },
        None => cpu(format!(
            "{} not found among Vulkan devices ({})",
            target.name,
            hw.vulkan_devices
                .iter()
                .map(|d| d.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

/// Потоки на CPU: физические ядра (минимум 1).
pub fn cpu_threads(hw: &HwInfo) -> usize {
    match hw.cpu.physical_cores {
        0 => hw.cpu.logical_cores.max(1),
        n => n,
    }
}

// --- whisper-gpu.json ---

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GpuMode {
    /// GPU не работает — сразу CPU.
    Cpu,
    /// GPU работает только без матричных ядер.
    NoCoopmat,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GpuRecord {
    pub key: String,
    pub mode: GpuMode,
    pub reason: String,
    pub at_ms: u64,
}

/// Ключ записи: ключ кэша `hw` (в нём уже версия whisper и драйверы) + модель.
pub fn record_key(hw_key: &str, model_id: &str) -> String {
    format!("{hw_key}|model={model_id}")
}

/// Хранилище `whisper-gpu.json`.
#[derive(Debug, Clone)]
pub struct GpuStateStore {
    path: Option<PathBuf>,
}

impl GpuStateStore {
    /// `None` — некуда писать (тесты, нет appData): записи нет и не будет.
    pub fn new(path: Option<PathBuf>) -> Self {
        Self { path }
    }

    #[cfg(debug_assertions)]
    pub fn path(&self) -> Option<&std::path::Path> {
        self.path.as_deref()
    }

    /// Запись как есть (для dev-панели), даже если ключ уже другой.
    pub fn raw(&self) -> Option<GpuRecord> {
        let text = std::fs::read_to_string(self.path.as_ref()?).ok()?;
        serde_json::from_str(&text).ok()
    }

    /// Запись для этого ключа.
    pub fn load(&self, key: &str) -> Option<GpuRecord> {
        self.raw().filter(|r| r.key == key)
    }

    pub fn save(&self, record: &GpuRecord) -> std::io::Result<()> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let json = serde_json::to_vec_pretty(record).map_err(std::io::Error::other)?;
        write_atomic(path, &json, ".tmp")
    }

    #[cfg(any(debug_assertions, test))]
    pub fn reset(&self) -> std::io::Result<()> {
        match &self.path {
            Some(p) => match std::fs::remove_file(p) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            },
            None => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hw::CpuInfo;
    use crate::hw::gpu::Vendor;
    use crate::hw::tools::{FfmpegInfo, WhisperInfo};
    use crate::hw::vulkan::VulkanDeviceType as T;
    use crate::test_util::TempDir;

    fn gpu(
        name: &str,
        vendor: u32,
        device: u32,
        vram: u64,
        integrated: bool,
        luid: &str,
    ) -> GpuInfo {
        GpuInfo {
            name: name.into(),
            vendor: Vendor::from_pci_id(vendor),
            dedicated_vram_mb: vram,
            integrated,
            driver_version: None,
            pci_vendor_id: vendor,
            pci_device_id: device,
            luid: (!luid.is_empty()).then(|| luid.to_owned()),
        }
    }

    fn vk(index: u32, name: &str, vendor: u32, device: u32, kind: T, luid: &str) -> VulkanDevice {
        VulkanDevice {
            index,
            name: name.into(),
            vendor_id: vendor,
            device_id: device,
            kind,
            luid: (!luid.is_empty()).then(|| luid.to_owned()),
        }
    }

    fn hw(gpus: Vec<GpuInfo>, vulkan: Vec<VulkanDevice>) -> HwInfo {
        let input = crate::hw::model::ModelInput {
            gpus: &gpus,
            vulkan_available: true,
            ram_total_mb: 16_000,
            physical_cores: 8,
        };
        let (recommended_model, model_reason) =
            crate::hw::model::recommend(&input, crate::i18n::Lang::Ru);
        HwInfo {
            os: "windows".into(),
            os_version: String::new(),
            arch: "x86_64".into(),
            cpu: CpuInfo {
                name: "CPU".into(),
                physical_cores: 8,
                logical_cores: 16,
            },
            ram_total_mb: 16_000,
            ram_available_mb: 8_000,
            gpus,
            vulkan_available: true,
            vulkan_devices: vulkan,
            ffmpeg: FfmpegInfo::default(),
            whisper: WhisperInfo::default(),
            encoders: vec![],
            best_encoder: None,
            recommended_model,
            model_reason,
            detected_at: 0,
            from_cache: false,
            forced_cpu: false,
        }
    }

    fn chosen(b: &Backend) -> (u32, MatchBy) {
        match b {
            Backend::Gpu {
                device, matched, ..
            } => (device.index, *matched),
            Backend::Cpu { reason } => panic!("CPU: {reason}"),
        }
    }

    const NV: u32 = 0x10DE;
    const AMD: u32 = 0x1002;
    const INTEL: u32 = 0x8086;

    /// Гибрид NVIDIA + Intel: Vulkan перечисляет Intel первой — выбираем NVIDIA.
    #[test]
    fn hybrid_nvidia_intel() {
        let h = hw(
            vec![
                gpu(
                    "Intel(R) UHD Graphics",
                    INTEL,
                    0x9A49,
                    128,
                    true,
                    "00000000000a0001",
                ),
                gpu(
                    "NVIDIA GeForce RTX 3060 Laptop GPU",
                    NV,
                    0x2520,
                    6144,
                    false,
                    "00000000000b0002",
                ),
            ],
            vec![
                vk(
                    0,
                    "Intel(R) UHD Graphics",
                    INTEL,
                    0x9A49,
                    T::Integrated,
                    "00000000000a0001",
                ),
                vk(
                    1,
                    "NVIDIA GeForce RTX 3060 Laptop GPU",
                    NV,
                    0x2520,
                    T::Discrete,
                    "00000000000b0002",
                ),
            ],
        );
        assert_eq!(h.recommended_model, "large-v3-turbo-q5_0");
        assert_eq!(chosen(&choose(&h, None, false)), (1, MatchBy::Luid));
    }

    /// AMD dGPU + AMD iGPU (один vendor): различаем по LUID, без LUID — по device ID.
    #[test]
    fn amd_dgpu_and_igpu() {
        let gpus = vec![
            gpu(
                "AMD Radeon(TM) Graphics",
                AMD,
                0x15BF,
                512,
                true,
                "0000000000000a01",
            ),
            gpu(
                "AMD Radeon RX 7600S",
                AMD,
                0x7480,
                8176,
                false,
                "0000000000000b02",
            ),
        ];
        let mut devices = vec![
            vk(
                0,
                "AMD Radeon(TM) Graphics",
                AMD,
                0x15BF,
                T::Integrated,
                "0000000000000a01",
            ),
            vk(
                1,
                "AMD Radeon RX 7600S",
                AMD,
                0x7480,
                T::Discrete,
                "0000000000000b02",
            ),
        ];
        assert_eq!(
            chosen(&choose(&hw(gpus.clone(), devices.clone()), None, false)),
            (1, MatchBy::Luid)
        );
        devices.iter_mut().for_each(|d| d.luid = None);
        assert_eq!(
            chosen(&choose(&hw(gpus, devices), None, false)),
            (1, MatchBy::PciId)
        );
    }

    /// Только встроенная графика: правило выбирает CPU-модель → CPU.
    #[test]
    fn only_igpu_goes_to_cpu() {
        let h = hw(
            vec![gpu("AMD Radeon 780M Graphics", AMD, 0x1900, 512, true, "1")],
            vec![vk(
                0,
                "AMD Radeon 780M Graphics",
                AMD,
                0x1900,
                T::Integrated,
                "1",
            )],
        );
        assert_eq!(h.recommended_model, "small");
        assert!(matches!(choose(&h, None, false), Backend::Cpu { .. }));
        // Debug-флаг REELS_WHISPER_GPU=1 — всё же встроенная GPU.
        assert_eq!(chosen(&choose(&h, None, true)), (0, MatchBy::Forced));
    }

    /// Две одинаковые NVIDIA: LUID различает; без LUID — по порядку среди одинаковых.
    #[test]
    fn two_identical_nvidia() {
        let gpus = vec![
            gpu(
                "NVIDIA GeForce RTX 3060",
                NV,
                0x2504,
                12288,
                false,
                "0000000000000c01",
            ),
            gpu(
                "NVIDIA GeForce RTX 3060",
                NV,
                0x2504,
                12288,
                false,
                "0000000000000c02",
            ),
        ];
        // В Vulkan порядок обратный.
        let devices = vec![
            vk(
                0,
                "NVIDIA GeForce RTX 3060",
                NV,
                0x2504,
                T::Discrete,
                "0000000000000c02",
            ),
            vk(
                1,
                "NVIDIA GeForce RTX 3060",
                NV,
                0x2504,
                T::Discrete,
                "0000000000000c01",
            ),
        ];
        let h = hw(gpus, devices);
        // Цель — первая с максимальной VRAM (max_by_key берёт последнюю из равных).
        let target = target_gpu(&h).unwrap().luid.clone().unwrap();
        let (idx, by) = chosen(&choose(&h, None, false));
        assert_eq!(by, MatchBy::Luid);
        assert_eq!(
            h.vulkan_devices[idx as usize].luid.as_deref(),
            Some(target.as_str())
        );
    }

    /// Нет совпадения по PCI (другой device ID в Vulkan) → по имени; нет и имени → CPU.
    #[test]
    fn name_fallback_then_cpu() {
        let gpus = vec![gpu("NVIDIA GeForce RTX 4070", NV, 0x2786, 12282, false, "")];
        let h = hw(
            gpus.clone(),
            vec![
                vk(
                    0,
                    "llvmpipe (LLVM 15.0.7, 256 bits)",
                    0x10005,
                    0,
                    T::Cpu,
                    "",
                ),
                vk(1, "NVIDIA GeForce RTX 4070", NV, 0x9999, T::Discrete, ""),
            ],
        );
        // Неверный device ID не совпал по PCI, но совпало имя.
        let h2 = HwInfo {
            gpus: vec![GpuInfo {
                pci_device_id: 0x2786,
                ..gpus[0].clone()
            }],
            ..h.clone()
        };
        assert_eq!(chosen(&choose(&h2, None, false)), (1, MatchBy::Name));
        let h3 = HwInfo {
            vulkan_devices: vec![vk(0, "Microsoft Basic Render", 0x1414, 0x8c, T::Cpu, "")],
            ..h
        };
        match choose(&h3, None, false) {
            Backend::Cpu { reason } => assert!(reason.contains("not found"), "{reason}"),
            b => panic!("{b:?}"),
        }
    }

    #[test]
    fn forced_cpu_and_failure_record() {
        let gpus = vec![gpu("NVIDIA GeForce RTX 4060", NV, 0x2882, 8188, false, "1")];
        let devices = vec![vk(
            0,
            "NVIDIA GeForce RTX 4060",
            NV,
            0x2882,
            T::Discrete,
            "1",
        )];
        let mut h = hw(gpus, devices);
        let rec = |mode| GpuRecord {
            key: "k".into(),
            mode,
            reason: "DeviceLost".into(),
            at_ms: 1,
        };
        assert!(matches!(
            choose(&h, Some(&rec(GpuMode::Cpu)), false),
            Backend::Cpu { .. }
        ));
        match choose(&h, Some(&rec(GpuMode::NoCoopmat)), false) {
            Backend::Gpu { no_coopmat, .. } => assert!(no_coopmat),
            b => panic!("{b:?}"),
        }
        h.forced_cpu = true;
        assert!(matches!(choose(&h, None, false), Backend::Cpu { .. }));
    }

    #[test]
    fn names() {
        assert!(names_match(
            "NVIDIA GeForce RTX 4060 Laptop GPU",
            "nvidia geforce rtx 4060 laptop gpu"
        ));
        assert!(!names_match(
            "Intel(R) Arc(TM) Graphics",
            "Intel Arc Graphics"
        ));
        assert!(names_match(
            "AMD Radeon RX 7600S",
            "AMD Radeon RX 7600S (RADV NAVI33)"
        ));
        assert!(!names_match("", "x"));
    }

    #[test]
    fn state_store_roundtrip_and_key() {
        let tmp = TempDir::new("gpu-state");
        let store = GpuStateStore::new(Some(tmp.path().join("sub").join(GPU_STATE_FILE)));
        assert_eq!(store.load("k"), None);
        let r = GpuRecord {
            key: record_key("v=2|app=0.1.0", "large-v3-turbo-q5_0"),
            mode: GpuMode::Cpu,
            reason: "код 0xC0000409".into(),
            at_ms: 5,
        };
        store.save(&r).unwrap();
        assert_eq!(store.load(&r.key), Some(r.clone()));
        assert_eq!(store.load("другой ключ"), None);
        assert_eq!(store.raw(), Some(r));
        store.reset().unwrap();
        assert_eq!(store.raw(), None);
        store.reset().unwrap();
        GpuStateStore::new(None)
            .save(&store.raw().unwrap_or(GpuRecord {
                key: String::new(),
                mode: GpuMode::Cpu,
                reason: String::new(),
                at_ms: 0,
            }))
            .unwrap();
    }

    #[test]
    fn threads() {
        let mut h = hw(vec![], vec![]);
        assert_eq!(cpu_threads(&h), 8);
        h.cpu.physical_cores = 0;
        assert_eq!(cpu_threads(&h), 16);
        assert_eq!(gpu_threads(&h), GPU_THREADS);
        h.cpu.logical_cores = 2;
        assert_eq!(gpu_threads(&h), 2);
        h.cpu.logical_cores = 0;
        assert_eq!(gpu_threads(&h), 1);
    }
}
