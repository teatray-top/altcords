//! Vulkan adapter enumeration uses the same per-device-type ordering as CubeCL.
use qwen3_tts_burn::WgpuDevice;
use std::sync::OnceLock;

pub struct Gpu {
    pub id: String,
    pub label: String,
    device: WgpuDevice,
    pci: String,
    vendor: u32,
    chip: u32,
    aliases: Vec<String>,
}

pub fn available() -> &'static [Gpu] {
    static GPUS: OnceLock<Vec<Gpu>> = OnceLock::new();
    GPUS.get_or_init(|| {
        std::panic::catch_unwind(|| {
            let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
            desc.backends = wgpu::Backends::VULKAN;
            let instance = wgpu::Instance::new(desc);
            let mut counts = [0usize; 3];
            let mut gpus: Vec<Gpu> = Vec::new();
            for adapter in pollster::block_on(instance.enumerate_adapters(wgpu::Backends::VULKAN)) {
                let info = adapter.get_info();
                let (kind, slot) = match info.device_type {
                    wgpu::DeviceType::DiscreteGpu => ("discrete", 0),
                    wgpu::DeviceType::IntegratedGpu => ("integrated", 1),
                    wgpu::DeviceType::VirtualGpu => ("virtual", 2),
                    _ => continue,
                };
                // Count every raw entry, including duplicates, to preserve CubeCL's indices.
                let index = counts[slot];
                counts[slot] += 1;
                let id = format!("{kind}:{index}:{}", info.name);
                if let Some(existing) = gpus.iter_mut().find(|gpu| {
                    same_physical_gpu(
                        (&gpu.pci, gpu.vendor, gpu.chip),
                        (&info.device_pci_bus_id, info.vendor, info.device),
                    )
                }) {
                    existing.aliases.push(id);
                    continue;
                }
                let device = match slot {
                    0 => WgpuDevice::DiscreteGpu(index),
                    1 => WgpuDevice::IntegratedGpu(index),
                    _ => WgpuDevice::VirtualGpu(index),
                };
                gpus.push(Gpu {
                    id,
                    label: info.name,
                    device,
                    pci: info.device_pci_bus_id,
                    vendor: info.vendor,
                    chip: info.device,
                    aliases: Vec::new(),
                });
            }
            gpus
        })
        .unwrap_or_default()
    })
}

fn same_physical_gpu(a: (&str, u32, u32), b: (&str, u32, u32)) -> bool {
    // Model names / device IDs alone would merge two distinct cards of the same model.
    !a.0.is_empty() && a == b
}

fn matches_id(gpu: &Gpu, id: &str) -> bool {
    gpu.id == id || gpu.aliases.iter().any(|alias| alias == id)
}

pub fn selected(id: &str) -> Result<WgpuDevice, String> {
    if id.is_empty() {
        return Ok(WgpuDevice::default());
    }
    available()
        .iter()
        .find(|gpu| matches_id(gpu, id))
        .map(|gpu| gpu.device.clone())
        .ok_or_else(|| {
            format!("Selected Vulkan GPU is unavailable: {id}. Choose another GPU and restart.")
        })
}

pub fn picker(ui: &mut eframe::egui::Ui, id: &mut String) -> bool {
    let before = id.clone();
    let label = if id.is_empty() {
        crate::i18n::t("gpu_auto").to_string()
    } else {
        available()
            .iter()
            .find(|gpu| matches_id(gpu, id))
            .map(|gpu| gpu.label.clone())
            .unwrap_or_else(|| id.clone())
    };
    ui.horizontal(|ui| {
        ui.label("GPU");
        eframe::egui::ComboBox::from_id_salt("tts_gpu")
            .selected_text(label)
            .width(310.0)
            .show_ui(ui, |ui| {
                ui.selectable_value(id, String::new(), crate::i18n::t("gpu_auto"));
                for gpu in available() {
                    ui.selectable_value(id, gpu.id.clone(), &gpu.label);
                }
            });
    });
    ui.label(eframe::egui::RichText::new(crate::i18n::t("gpu_restart")).weak());
    if available().is_empty() {
        ui.label(crate::i18n::t("gpu_none"));
    }
    *id != before
}

#[cfg(test)]
mod tests {
    #[test]
    fn dedup_uses_physical_address_not_model() {
        assert!(super::same_physical_gpu(
            ("0000:01:00.0", 1, 2),
            ("0000:01:00.0", 1, 2)
        ));
        assert!(!super::same_physical_gpu(
            ("0000:01:00.0", 1, 2),
            ("0000:02:00.0", 1, 2)
        ));
        assert!(!super::same_physical_gpu(("", 1, 2), ("", 1, 2)));
    }

    #[test]
    fn old_configs_keep_automatic_gpu_selection() {
        let old: crate::config::Config = serde_json::from_str("{}").unwrap();
        assert!(old.gpu_device.is_empty());
        let mut cfg = old;
        cfg.gpu_device = "discrete:1:test GPU".into();
        let json = serde_json::to_string(&cfg).unwrap();
        let restored: crate::config::Config = serde_json::from_str(&json).unwrap();
        assert_eq!(restored.gpu_device, cfg.gpu_device);
    }

    #[test]
    fn selection_resolves_only_available_adapters() {
        assert!(super::selected("").is_ok());
        assert!(super::selected("missing:gpu").is_err());
        for gpu in super::available() {
            println!(
                "{} PCI={} => {:?} aliases={:?}",
                gpu.label, gpu.pci, gpu.device, gpu.aliases
            );
            for alias in &gpu.aliases {
                assert_eq!(super::selected(alias).unwrap(), gpu.device);
            }
            assert_eq!(super::selected(&gpu.id).unwrap(), gpu.device);
            let setup = qwen3_tts_burn::burn::backend::wgpu::init_setup::<
                qwen3_tts_burn::burn::backend::wgpu::graphics::Vulkan,
            >(&gpu.device, Default::default());
            assert_eq!(
                Some(setup.adapter.get_info().name.as_str()),
                gpu.id.splitn(3, ':').nth(2)
            );
        }
    }
}
