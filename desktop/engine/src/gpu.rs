//! GPU detection for the "use GPU" switch (`processing/base.py`).
//!
//! One PowerShell call lists the video adapters with their real VRAM.
//! Win32_VideoController.AdapterRAM is a 32-bit field (caps at 4 GB), so the
//! 64-bit size is read from the display driver's registry key when available.

use std::time::Duration;

use serde_json::Value;

use crate::tool::{self, Args};

const GPU_QUERY: &str = r#"
$ErrorActionPreference = 'SilentlyContinue'
$vram = @{}
Get-ItemProperty 'HKLM:\SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}\0*' |
  ForEach-Object {
    $q = $_.'HardwareInformation.qwMemorySize'
    if ($q -is [byte[]]) { $q = [BitConverter]::ToUInt64($q, 0) }
    if ($q -and $_.DriverDesc) { $vram[$_.DriverDesc] = [uint64]$q }
  }
@(Get-CimInstance Win32_VideoController | ForEach-Object {
    $mem = if ($vram.ContainsKey($_.Name)) { $vram[$_.Name] } else { [uint64]$_.AdapterRAM }
    [pscustomobject]@{ Name = $_.Name; VRAM = $mem }
}) | ConvertTo-Json -Compress
"#;

const GPU_VENDORS: &[&str] = &[
    "nvidia",
    "geforce",
    "quadro",
    "amd",
    "radeon",
    "intel arc",
    "arc ",
];
const VIRTUAL_ADAPTERS: &[&str] = &["basic display", "remote", "virtual", "parsec", "mirror"];

/// (available, description) of the best GPU.
pub fn detect(has_vulkan_upscaler: bool) -> (bool, String) {
    pick(&list_video_adapters(), has_vulkan_upscaler)
}

/// Choose the real GPU with the most VRAM from the adapter list.
pub fn pick(adapters: &[(String, u64)], has_vulkan_upscaler: bool) -> (bool, String) {
    let best = adapters
        .iter()
        .filter(|(name, _)| {
            let lower = name.to_lowercase();
            GPU_VENDORS.iter().any(|v| lower.contains(v))
                && !VIRTUAL_ADAPTERS.iter().any(|v| lower.contains(v))
        })
        .fold(None::<&(String, u64)>, |best, item| match best {
            Some(b) if b.1 >= item.1 => Some(b),
            _ => Some(item),
        });
    if let Some((name, vram)) = best {
        if *vram >= 512 * 1024 * 1024 {
            return (
                true,
                format!("{name} ({:.0} GB VRAM)", *vram as f64 / 1024f64.powi(3)),
            );
        }
        return (true, name.clone());
    }
    if has_vulkan_upscaler {
        // No adapter list (PowerShell blocked): the Vulkan tools still pick a GPU on their own.
        return (true, "GPU Vulkan".to_string());
    }
    (false, "No se detecto GPU compatible".to_string())
}

/// [(name, vram_bytes)] of the system's video adapters (Windows only).
pub fn list_video_adapters() -> Vec<(String, u64)> {
    if !cfg!(windows) {
        return Vec::new();
    }
    let args = Args::new().args(["-NoProfile", "-NonInteractive", "-Command", GPU_QUERY]);
    let powershell = crate::paths::windows_tool(&["WindowsPowerShell", "v1.0", "powershell.exe"]);
    let out = tool::run(&powershell, &args, Duration::from_secs(20), None, None);
    let data: Value = match serde_json::from_str(if out.stdout.trim().is_empty() {
        "[]"
    } else {
        out.stdout.trim()
    }) {
        Ok(v) => v,
        Err(e) => {
            log::warn!("No se pudo consultar la GPU: {e}");
            return Vec::new();
        }
    };
    let items = match data {
        Value::Array(items) => items,
        Value::Object(_) => vec![data],
        _ => Vec::new(),
    };
    items
        .iter()
        .filter_map(|item| {
            let name = item
                .get("Name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            let vram = item.get("VRAM").and_then(Value::as_u64).unwrap_or(0);
            (!name.is_empty()).then_some((name, vram))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_the_real_gpu_with_most_vram() {
        let adapters = vec![
            ("Microsoft Basic Display Adapter".to_string(), 0),
            ("AMD Radeon RX 7800 XT".to_string(), 16 * 1024 * 1024 * 1024),
            ("Parsec Virtual Display Adapter".to_string(), 0),
            ("NVIDIA GeForce GT 710".to_string(), 2 * 1024 * 1024 * 1024),
        ];
        assert_eq!(
            pick(&adapters, false),
            (true, "AMD Radeon RX 7800 XT (16 GB VRAM)".to_string())
        );
    }

    #[test]
    fn falls_back_to_vulkan_or_none() {
        assert_eq!(pick(&[], true), (true, "GPU Vulkan".to_string()));
        assert!(!pick(&[], false).0);
    }
}
