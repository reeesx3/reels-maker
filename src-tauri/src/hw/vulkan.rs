//! Перечень Vulkan-устройств — тот же, что видит ggml в whisper-cli.
//!
//! `GGML_VK_VISIBLE_DEVICES=<i>` в ggml (тег v1.9.5, `ggml_vk_instance_init`) — это
//! индекс в `vkEnumeratePhysicalDevices`. Поэтому перечисляем устройства сами тем же
//! вызовом и сопоставляем с адаптерами DXGI (по LUID, PCI ID или имени, см.
//! `pipeline::transcribe::backend`).
//!
//! Свой минимальный FFI вместо крейта `ash`: нужно пять функций (`vkGetInstanceProcAddr`,
//! `vkCreateInstance`, `vkEnumeratePhysicalDevices`, `vkGetPhysicalDeviceProperties(2)`,
//! `vkDestroyInstance`) и три структуры. `vulkan-1.dll` грузится из System32 через уже
//! имеющийся `LoadLibraryExW` — как в `gpu::vulkan_loader_available`.
//!
//! Порядок устройств у нас и у whisper-cli совпадает, пока у обоих одинаковое окружение
//! загрузчика. Если пользователь задал в настройках графики Windows разные предпочтения
//! GPU для приложения и для `whisper-cli.exe`, порядок может разойтись — это ловится по
//! имени устройства в stderr whisper-cli (`backend::GpuCheck`), и задача идёт на CPU.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VulkanDeviceType {
    Discrete,
    Integrated,
    Virtual,
    Cpu,
    Other,
}

impl VulkanDeviceType {
    pub fn from_raw(t: u32) -> Self {
        match t {
            1 => Self::Integrated,
            2 => Self::Discrete,
            3 => Self::Virtual,
            4 => Self::Cpu,
            _ => Self::Other,
        }
    }

    /// Настоящая видеокарта (ggml по умолчанию берёт только такие).
    pub fn is_gpu(self) -> bool {
        matches!(self, Self::Discrete | Self::Integrated)
    }
}

/// Элемент `HwInfo.vulkanDevices`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VulkanDevice {
    /// Индекс в `vkEnumeratePhysicalDevices` = значение для `GGML_VK_VISIBLE_DEVICES`.
    pub index: u32,
    pub name: String,
    pub vendor_id: u32,
    pub device_id: u32,
    #[serde(rename = "type")]
    pub kind: VulkanDeviceType,
    /// `deviceLUID` (16 hex-цифр), если драйвер его сообщает.
    #[serde(default)]
    pub luid: Option<String>,
}

#[cfg(windows)]
mod ffi {
    use std::ffi::{c_char, c_void};

    pub type VkInstance = *mut c_void;
    pub type VkPhysicalDevice = *mut c_void;
    pub type VkResult = i32;
    pub type PfnVoid = Option<unsafe extern "system" fn()>;
    pub type PfnGetInstanceProcAddr =
        unsafe extern "system" fn(VkInstance, *const c_char) -> PfnVoid;
    pub type PfnCreateInstance = unsafe extern "system" fn(
        *const InstanceCreateInfo,
        *const c_void,
        *mut VkInstance,
    ) -> VkResult;
    pub type PfnDestroyInstance = unsafe extern "system" fn(VkInstance, *const c_void);
    pub type PfnEnumeratePhysicalDevices =
        unsafe extern "system" fn(VkInstance, *mut u32, *mut VkPhysicalDevice) -> VkResult;
    pub type PfnGetProperties =
        unsafe extern "system" fn(VkPhysicalDevice, *mut PhysicalDeviceProperties);
    pub type PfnGetProperties2 =
        unsafe extern "system" fn(VkPhysicalDevice, *mut PhysicalDeviceProperties2);

    pub const STYPE_APPLICATION_INFO: u32 = 0;
    pub const STYPE_INSTANCE_CREATE_INFO: u32 = 1;
    pub const STYPE_PHYSICAL_DEVICE_PROPERTIES_2: u32 = 1_000_059_001;
    pub const STYPE_PHYSICAL_DEVICE_ID_PROPERTIES: u32 = 1_000_071_004;
    pub const API_VERSION_1_1: u32 = (1 << 22) | (1 << 12);
    pub const VK_SUCCESS: VkResult = 0;
    pub const VK_INCOMPLETE: VkResult = 5;

    #[repr(C)]
    pub struct ApplicationInfo {
        pub s_type: u32,
        pub p_next: *const c_void,
        pub p_application_name: *const c_char,
        pub application_version: u32,
        pub p_engine_name: *const c_char,
        pub engine_version: u32,
        pub api_version: u32,
    }

    #[repr(C)]
    pub struct InstanceCreateInfo {
        pub s_type: u32,
        pub p_next: *const c_void,
        pub flags: u32,
        pub p_application_info: *const ApplicationInfo,
        pub enabled_layer_count: u32,
        pub pp_enabled_layer_names: *const *const c_char,
        pub enabled_extension_count: u32,
        pub pp_enabled_extension_names: *const *const c_char,
    }

    /// `VkPhysicalDeviceProperties`: нужные поля в начале, остальное (`limits`,
    /// `sparseProperties`) — непрозрачный хвост. Размер на x64 — 824 байта,
    /// выравнивание 8 (в `limits` есть 64-битные поля).
    #[repr(C)]
    pub struct PhysicalDeviceProperties {
        pub api_version: u32,
        pub driver_version: u32,
        pub vendor_id: u32,
        pub device_id: u32,
        pub device_type: u32,
        pub device_name: [c_char; 256],
        pub pipeline_cache_uuid: [u8; 16],
        pub tail: [u64; 66],
    }

    #[repr(C)]
    pub struct PhysicalDeviceProperties2 {
        pub s_type: u32,
        pub p_next: *mut c_void,
        pub properties: PhysicalDeviceProperties,
    }

    #[repr(C)]
    pub struct PhysicalDeviceIdProperties {
        pub s_type: u32,
        pub p_next: *mut c_void,
        pub device_uuid: [u8; 16],
        pub driver_uuid: [u8; 16],
        pub device_luid: [u8; 8],
        pub device_node_mask: u32,
        pub device_luid_valid: u32,
    }

    const _: () = assert!(size_of::<PhysicalDeviceProperties>() == 824);
    const _: () = assert!(size_of::<PhysicalDeviceProperties2>() == 840);
    const _: () = assert!(size_of::<PhysicalDeviceIdProperties>() == 64);
}

/// Перечислить Vulkan-устройства. Пусто — нет загрузчика, драйвера или устройств.
#[cfg(windows)]
pub fn enumerate() -> Result<Vec<VulkanDevice>, String> {
    use std::ffi::{CStr, c_void};
    use std::ptr::{null, null_mut};

    use windows::Win32::Foundation::FreeLibrary;
    use windows::Win32::System::LibraryLoader::{
        GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
    };
    use windows::core::{s, w};

    use super::gpu::luid_from_bytes;
    use ffi::*;

    // SAFETY: загрузка системной DLL; все указатели функций получены от загрузчика
    // Vulkan и вызываются с корректными структурами, которые живут до конца вызова.
    // Экземпляр уничтожается до выгрузки DLL.
    unsafe {
        let module = LoadLibraryExW(w!("vulkan-1.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32)
            .map_err(|e| format!("vulkan-1.dll: {e}"))?;
        let result = (|| {
            let gipa = GetProcAddress(module, s!("vkGetInstanceProcAddr"))
                .ok_or("no vkGetInstanceProcAddr")?;
            let gipa: PfnGetInstanceProcAddr = std::mem::transmute(gipa);
            let load = |inst: VkInstance, name: &CStr| gipa(inst, name.as_ptr());

            let create: PfnCreateInstance = std::mem::transmute(
                load(null_mut(), c"vkCreateInstance").ok_or("no vkCreateInstance")?,
            );
            let app = ApplicationInfo {
                s_type: STYPE_APPLICATION_INFO,
                p_next: null(),
                p_application_name: c"Reels Maker".as_ptr(),
                application_version: 1,
                p_engine_name: null(),
                engine_version: 0,
                api_version: API_VERSION_1_1,
            };
            let info = InstanceCreateInfo {
                s_type: STYPE_INSTANCE_CREATE_INFO,
                p_next: null(),
                flags: 0,
                p_application_info: &app,
                enabled_layer_count: 0,
                pp_enabled_layer_names: null(),
                enabled_extension_count: 0,
                pp_enabled_extension_names: null(),
            };
            let mut instance: VkInstance = null_mut();
            let r = create(&info, null(), &mut instance);
            if r != VK_SUCCESS {
                return Err(format!("vkCreateInstance: {r}"));
            }

            let devices = (|| {
                let enum_devices: PfnEnumeratePhysicalDevices = std::mem::transmute(
                    load(instance, c"vkEnumeratePhysicalDevices")
                        .ok_or("no vkEnumeratePhysicalDevices")?,
                );
                let props2: Option<PfnGetProperties2> =
                    load(instance, c"vkGetPhysicalDeviceProperties2")
                        .map(|f| std::mem::transmute(f));
                let props1: PfnGetProperties = std::mem::transmute(
                    load(instance, c"vkGetPhysicalDeviceProperties")
                        .ok_or("no vkGetPhysicalDeviceProperties")?,
                );

                let mut count = 0u32;
                let r = enum_devices(instance, &mut count, null_mut());
                if r != VK_SUCCESS {
                    return Err(format!("vkEnumeratePhysicalDevices: {r}"));
                }
                let mut handles: Vec<VkPhysicalDevice> = vec![null_mut(); count as usize];
                let r = enum_devices(instance, &mut count, handles.as_mut_ptr());
                if r != VK_SUCCESS && r != VK_INCOMPLETE {
                    return Err(format!("vkEnumeratePhysicalDevices: {r}"));
                }
                handles.truncate(count as usize);

                let mut out = Vec::new();
                for (index, &dev) in handles.iter().enumerate() {
                    let mut id = PhysicalDeviceIdProperties {
                        s_type: STYPE_PHYSICAL_DEVICE_ID_PROPERTIES,
                        p_next: null_mut(),
                        device_uuid: [0; 16],
                        driver_uuid: [0; 16],
                        device_luid: [0; 8],
                        device_node_mask: 0,
                        device_luid_valid: 0,
                    };
                    let mut p2: PhysicalDeviceProperties2 = std::mem::zeroed();
                    p2.s_type = STYPE_PHYSICAL_DEVICE_PROPERTIES_2;
                    let luid = match props2 {
                        Some(f) => {
                            p2.p_next = (&raw mut id).cast::<c_void>();
                            f(dev, &mut p2);
                            (id.device_luid_valid != 0).then(|| luid_from_bytes(id.device_luid))
                        }
                        None => {
                            props1(dev, &mut p2.properties);
                            None
                        }
                    };
                    let p = &p2.properties;
                    let name = CStr::from_ptr(p.device_name.as_ptr())
                        .to_string_lossy()
                        .trim()
                        .to_owned();
                    out.push(VulkanDevice {
                        index: index as u32,
                        name,
                        vendor_id: p.vendor_id,
                        device_id: p.device_id,
                        kind: VulkanDeviceType::from_raw(p.device_type),
                        luid,
                    });
                }
                Ok(out)
            })();

            let destroy: Option<PfnDestroyInstance> =
                load(instance, c"vkDestroyInstance").map(|f| std::mem::transmute(f));
            if let Some(destroy) = destroy {
                destroy(instance, null());
            }
            devices
        })();
        let _ = FreeLibrary(module);
        result
    }
}

#[cfg(not(windows))]
pub fn enumerate() -> Result<Vec<VulkanDevice>, String> {
    Ok(Vec::new())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_types() {
        assert_eq!(VulkanDeviceType::from_raw(2), VulkanDeviceType::Discrete);
        assert_eq!(VulkanDeviceType::from_raw(1), VulkanDeviceType::Integrated);
        assert_eq!(VulkanDeviceType::from_raw(4), VulkanDeviceType::Cpu);
        assert_eq!(VulkanDeviceType::from_raw(99), VulkanDeviceType::Other);
        assert!(!VulkanDeviceType::Cpu.is_gpu());
    }

    #[test]
    fn serializes_contract_shape() {
        let d = VulkanDevice {
            index: 1,
            name: "NVIDIA GeForce RTX 4060 Laptop GPU".into(),
            vendor_id: 0x10DE,
            device_id: 0x28E0,
            kind: VulkanDeviceType::Discrete,
            luid: None,
        };
        let v = serde_json::to_value(&d).unwrap();
        assert_eq!(v["type"], "discrete");
        assert_eq!(v["vendorId"], 0x10DE);
        assert_eq!(v["deviceId"], 0x28E0);
    }

    /// На машине разработчика: перечень совпадает с DXGI хотя бы по одному адаптеру.
    /// Без загрузчика Vulkan (раннер CI, Windows Sandbox) — пропуск.
    #[test]
    #[cfg(windows)]
    fn enumerates_and_matches_dxgi_luid() {
        let vk = match enumerate() {
            Ok(vk) => vk,
            Err(e) => {
                println!("no Vulkan loader, skipped: {e}");
                return;
            }
        };
        println!("{vk:#?}");
        let dxgi = super::super::gpu::enumerate().unwrap();
        println!("{dxgi:#?}");
        if vk.iter().any(|d| d.kind.is_gpu()) {
            assert!(
                vk.iter()
                    .any(|d| dxgi.iter().any(|g| g.luid.is_some() && g.luid == d.luid)),
                "LUID не совпал ни у одного адаптера"
            );
        }
    }
}
