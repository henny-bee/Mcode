//! Linux: the Vulkan loader opens every installed driver when wgpu lists
//! adapters, and keeps them mapped for the app's life (llvmpipe alone brings
//! libLLVM). Load only the drivers for the GPUs the kernel reports.
use std::sync::atomic::{AtomicBool, Ordering};

const SELECT: &str = "VK_LOADER_DRIVERS_SELECT";
/// Variables a user sets to choose drivers themselves.
const USER_CHOICE: &[&str] = &[
    SELECT,
    "VK_LOADER_DRIVERS_DISABLE",
    "VK_DRIVER_FILES",
    "VK_ICD_FILENAMES",
];
static SELECTED: AtomicBool = AtomicBool::new(false);

/// Call first in main, before any thread starts.
pub(crate) fn select() {
    if USER_CHOICE
        .iter()
        .any(|name| std::env::var_os(name).is_some())
    {
        return;
    }
    let Ok(cards) = std::fs::read_dir("/sys/class/drm") else {
        return;
    };
    let kernel_drivers = cards.flatten().filter_map(|card| {
        let driver = std::fs::read_link(card.path().join("device/driver")).ok()?;
        Some(driver.file_name()?.to_string_lossy().into_owned())
    });
    if let Some(patterns) = patterns(kernel_drivers) {
        // SAFETY: main calls this before starting any thread.
        unsafe { std::env::set_var(SELECT, patterns) };
        SELECTED.store(true, Ordering::Relaxed);
    }
}

/// Once the GPU is set up, so the terminal and agents MCode starts see every
/// driver again.
pub(crate) fn release() {
    if SELECTED.swap(false, Ordering::Relaxed) {
        // SAFETY: the loader read it when the instance was created; Rust's own
        // readers hold std's env lock, and other threads only read it at
        // instance creation.
        unsafe { std::env::remove_var(SELECT) };
    }
}

/// Loader globs for the drivers of these kernel drivers (one per card, so
/// repeats are fine). None when no card was found or one is unknown, so the
/// loader keeps every driver, llvmpipe included.
fn patterns(kernel_drivers: impl Iterator<Item = String>) -> Option<String> {
    let mut globs: Vec<&str> = Vec::new();
    for driver in kernel_drivers {
        let glob = match driver.as_str() {
            "nvidia" => "*nvidia*",
            "i915" | "xe" => "*intel*",
            "amdgpu" | "radeon" => "*radeon*",
            "nouveau" => "*nouveau*",
            "virtio-pci" | "virtio_gpu" => "*virtio*",
            // Firmware framebuffers have no Vulkan driver.
            "simpledrm" | "efidrm" | "vesadrm" => continue,
            _ => return None,
        };
        if !globs.contains(&glob) {
            globs.push(glob);
        }
    }
    (!globs.is_empty()).then(|| globs.join(","))
}

#[cfg(test)]
mod tests {
    use super::patterns;

    fn of(drivers: &[&str]) -> Option<String> {
        patterns(drivers.iter().map(|d| d.to_string()))
    }

    #[test]
    fn known_gpus_select_their_drivers_once() {
        assert_eq!(of(&["nvidia", "i915"]).as_deref(), Some("*nvidia*,*intel*"));
        assert_eq!(of(&["amdgpu", "amdgpu"]).as_deref(), Some("*radeon*"));
        assert_eq!(of(&["xe"]).as_deref(), Some("*intel*"));
        assert_eq!(of(&["simpledrm", "nvidia"]).as_deref(), Some("*nvidia*"));
    }

    #[test]
    fn an_unknown_gpu_or_none_keeps_every_driver() {
        assert_eq!(of(&[]), None);
        assert_eq!(of(&["nvidia", "vmwgfx"]), None);
        assert_eq!(of(&["simpledrm"]), None);
    }
}
