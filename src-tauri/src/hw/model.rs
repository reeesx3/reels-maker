//! Выбор модели whisper по железу.
//!
//! Правила — таблица констант [`MODEL_RULES`], проверяются сверху вниз, побеждает первое
//! подходящее. Пороги стартовые; откалибруем замерами на этапе 12.

use super::gpu::GpuInfo;
use crate::i18n::{Lang, hw as m};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModelRule {
    pub model: &'static str,
    /// Нужна дискретная GPU с Vulkan и не меньше стольких МБ видеопамяти.
    pub min_discrete_vram_mb: Option<u64>,
    /// Нужно не меньше стольких МБ оперативной памяти.
    pub min_ram_mb: Option<u64>,
    /// Нужно не меньше стольких физических ядер CPU.
    pub min_physical_cores: Option<usize>,
}

/// Модуль «8 ГБ» система видит как ~7,6–7,9 ГБ (часть резервируют прошивка и iGPU),
/// карту «3 ГБ» — чуть меньше 3072 МБ. Пороги с запасом, чтобы такие машины проходили.
const RAM_8GB_MB: u64 = 7 * 1024 + 512;
const VRAM_3GB_MB: u64 = 2900;

pub const MODEL_RULES: [ModelRule; 3] = [
    // GPU с Vulkan: квантованная large-v3-turbo (~550 МБ) в VRAM помещается и быстра.
    ModelRule {
        model: "large-v3-turbo-q5_0",
        min_discrete_vram_mb: Some(VRAM_3GB_MB),
        min_ram_mb: None,
        min_physical_cores: None,
    },
    // CPU: small — разумный компромисс скорости и качества на 4+ ядрах.
    ModelRule {
        model: "small",
        min_discrete_vram_mb: None,
        min_ram_mb: Some(RAM_8GB_MB),
        min_physical_cores: Some(4),
    },
    // Всё остальное.
    ModelRule {
        model: "base",
        min_discrete_vram_mb: None,
        min_ram_mb: None,
        min_physical_cores: None,
    },
];

#[derive(Debug, Clone, Copy)]
pub struct ModelInput<'a> {
    pub gpus: &'a [GpuInfo],
    pub vulkan_available: bool,
    pub ram_total_mb: u64,
    pub physical_cores: usize,
}

/// Проверить правило: `Ok(почему подходит)` или `Err(почему нет)`; тексты — на языке `l`.
fn check(rule: &ModelRule, input: &ModelInput, l: Lang) -> Result<String, String> {
    let gb = |mb| m::gb(l, mb);
    let mut ok = Vec::new();
    if let Some(min) = rule.min_discrete_vram_mb {
        let best = input
            .gpus
            .iter()
            .filter(|g| !g.integrated)
            .max_by_key(|g| g.dedicated_vram_mb);
        match best {
            None => return Err(m::no_discrete_gpu(l)),
            Some(_) if !input.vulkan_available => {
                return Err(m::no_vulkan(l));
            }
            Some(g) if g.dedicated_vram_mb < min => {
                return Err(m::vram_low(l, &g.name, &gb(g.dedicated_vram_mb), &gb(min)));
            }
            Some(g) => ok.push(m::discrete_ok(l, &g.name, &gb(g.dedicated_vram_mb))),
        }
    }
    if let Some(min) = rule.min_ram_mb {
        if input.ram_total_mb < min {
            return Err(m::ram_low(l, &gb(input.ram_total_mb), &gb(min)));
        }
        ok.push(m::ram_ok(l, &gb(input.ram_total_mb)));
    }
    if let Some(min) = rule.min_physical_cores {
        if input.physical_cores < min {
            return Err(m::cores_low(l, input.physical_cores, min));
        }
        ok.push(m::cores_ok(l, input.physical_cores));
    }
    Ok(ok.join(", "))
}

/// Причина выбора модели для сведений о железе — на языке `l` (в кэше `hw.json` лежит
/// английская; экранам её пересчитывает `get_hw_info`).
pub fn reason_for(info: &super::HwInfo, l: Lang) -> String {
    recommend(
        &ModelInput {
            gpus: &info.gpus,
            vulkan_available: info.vulkan_available,
            ram_total_mb: info.ram_total_mb,
            physical_cores: info.cpu.physical_cores,
        },
        l,
    )
    .1
}

/// Рекомендуемая модель и объяснение для пользователя на языке `l`.
pub fn recommend(input: &ModelInput, l: Lang) -> (String, String) {
    recommend_with(&MODEL_RULES, input, l)
}

pub fn recommend_with(rules: &[ModelRule], input: &ModelInput, l: Lang) -> (String, String) {
    let mut rejected = Vec::new();
    for rule in rules {
        match check(rule, input, l) {
            Ok(why) => {
                let mut reason = String::new();
                if !rejected.is_empty() {
                    reason.push_str(&rejected.join("; "));
                    reason.push_str(". ");
                }
                if why.is_empty() {
                    reason.push_str(&m::lightest(l, rule.model));
                } else {
                    reason.push_str(&capitalize(&why));
                }
                return (rule.model.to_owned(), reason);
            }
            Err(why) => rejected.push(m::not_model(l, rule.model, &why)),
        }
    }
    // Последнее правило таблицы безусловное, сюда не доходим.
    ("base".to_owned(), rejected.join("; "))
}

fn capitalize(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(c) => c.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hw::gpu::Vendor;

    fn gpu(name: &str, vendor: Vendor, vram: u64, integrated: bool) -> GpuInfo {
        GpuInfo {
            name: name.into(),
            vendor,
            dedicated_vram_mb: vram,
            integrated,
            driver_version: None,
            pci_vendor_id: 0,
            pci_device_id: 0,
            luid: None,
        }
    }

    fn input(gpus: &[GpuInfo], vulkan: bool, ram: u64, cores: usize) -> ModelInput<'_> {
        ModelInput {
            gpus,
            vulkan_available: vulkan,
            ram_total_mb: ram,
            physical_cores: cores,
        }
    }

    #[test]
    fn last_rule_is_unconditional() {
        let last = MODEL_RULES.last().unwrap();
        assert_eq!(last.min_discrete_vram_mb, None);
        assert_eq!(last.min_ram_mb, None);
        assert_eq!(last.min_physical_cores, None);
    }

    #[test]
    fn hybrid_laptop_gets_turbo() {
        let gpus = [
            gpu("Intel(R) UHD Graphics", Vendor::Intel, 128, true),
            gpu(
                "NVIDIA GeForce RTX 4060 Laptop GPU",
                Vendor::Nvidia,
                7948,
                false,
            ),
        ];
        let (model, reason) = recommend(&input(&gpus, true, 16_000, 8), Lang::Ru);
        assert_eq!(model, "large-v3-turbo-q5_0");
        assert!(reason.contains("RTX 4060"), "{reason}");
    }

    #[test]
    fn integrated_gpu_with_big_carveout_is_not_discrete() {
        // Radeon 780M: BIOS может выделить 4 ГБ «выделенной» памяти, но это UMA.
        let gpus = [gpu("AMD Radeon 780M Graphics", Vendor::Amd, 4096, true)];
        let (model, reason) = recommend(&input(&gpus, true, 32_000, 8), Lang::Ru);
        assert_eq!(model, "small");
        assert!(reason.contains("нет дискретной GPU"), "{reason}");
    }

    #[test]
    fn no_vulkan_or_small_vram_falls_back_to_cpu() {
        let gpus = [gpu("GTX 1650", Vendor::Nvidia, 4096, false)];
        assert_eq!(
            recommend(&input(&gpus, false, 16_000, 4), Lang::Ru).0,
            "small"
        );
        let gpus = [gpu("GT 1030", Vendor::Nvidia, 2048, false)];
        assert_eq!(
            recommend(&input(&gpus, true, 16_000, 4), Lang::Ru).0,
            "small"
        );
        // Ровно «3 ГБ» по паспорту, меньше 3072 МБ по факту — проходит.
        let gpus = [gpu("GTX 1060 3GB", Vendor::Nvidia, 3011, false)];
        assert_eq!(
            recommend(&input(&gpus, true, 16_000, 4), Lang::Ru).0,
            "large-v3-turbo-q5_0"
        );
    }

    #[test]
    fn weak_machine_gets_base() {
        assert_eq!(recommend(&input(&[], false, 7_900, 2), Lang::Ru).0, "base");
        assert_eq!(recommend(&input(&[], false, 4_000, 8), Lang::Ru).0, "base");
        // «8 ГБ» с резервом под iGPU — всё ещё small.
        assert_eq!(recommend(&input(&[], false, 7_800, 4), Lang::Ru).0, "small");
    }

    #[test]
    fn forced_cpu_profile() {
        // REELS_HW_FORCE_CPU: GPU нет, Vulkan нет.
        let (model, reason) = recommend(&input(&[], false, 32_000, 8), Lang::Ru);
        assert_eq!(model, "small");
        assert!(
            reason.starts_with("Не large-v3-turbo-q5_0: нет дискретной GPU"),
            "{reason}"
        );
    }
}
