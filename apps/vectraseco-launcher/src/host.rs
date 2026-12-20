//! Host CPU, GPU, RAM, and OS for the Sistema section.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HostInfo {
    pub os: String,
    pub cpu: String,
    pub gpu: String,
    pub ram_gb: u64,
    pub vram_gb: u64,
    pub is_amd: bool,
    pub is_nvidia: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct GpuAdapter {
    pub name: String,
    pub vram_bytes: u64,
}

pub fn collect() -> HostInfo {
    #[cfg(windows)]
    {
        collect_windows()
    }
    #[cfg(not(windows))]
    {
        HostInfo {
            os: std::env::consts::OS.to_owned(),
            cpu: String::new(),
            gpu: String::new(),
            ram_gb: 0,
            vram_gb: 0,
            is_amd: false,
            is_nvidia: false,
        }
    }
}

#[cfg(windows)]
fn collect_windows() -> HostInfo {
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let script = concat!(
        "$os = Get-CimInstance Win32_OperatingSystem;",
        "$cpu = (Get-CimInstance Win32_Processor | Select-Object -First 1).Name;",
        "$key = 'HKLM:\\SYSTEM\\CurrentControlSet\\Control\\Class\\{4d36e968-e325-11ce-bfc1-08002be10318}';",
        "$gpus = @(Get-CimInstance Win32_VideoController | ForEach-Object {",
        "  $name = ([string]$_.Name).Trim();",
        "  $ram = [uint64]0;",
        "  if ($_.AdapterRAM -and $_.AdapterRAM -gt 0) { $ram = [uint64]$_.AdapterRAM };",
        "  $reg = Get-ChildItem $key -ErrorAction SilentlyContinue | Where-Object {",
        "    (Get-ItemProperty $_.PSPath -ErrorAction SilentlyContinue).DriverDesc -eq $name",
        "  } | Select-Object -First 1;",
        "  if ($reg) {",
        "    $qw = (Get-ItemProperty $reg.PSPath -ErrorAction SilentlyContinue).'HardwareInformation.qwMemorySize';",
        "    if ($qw) { $ram = [uint64]$qw }",
        "  };",
        "  @{ name = $name; vram_bytes = $ram }",
        "});",
        "@{ os = $os.Caption.Trim(); cpu = ([string]$cpu).Trim(); ram_gb = [int][math]::Round($os.TotalVisibleMemorySize / 1MB); gpus = $gpus } | ConvertTo-Json -Compress -Depth 4"
    );
    let output = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .creation_flags(CREATE_NO_WINDOW)
        .output();
    if let Ok(output) = output {
        if output.status.success() {
            if let Ok(value) = serde_json::from_slice::<serde_json::Value>(&output.stdout) {
                return host_from_probe(&value);
            }
        }
    }
    HostInfo {
        os: "Windows".to_owned(),
        cpu: String::new(),
        gpu: String::new(),
        ram_gb: 0,
        vram_gb: 0,
        is_amd: false,
        is_nvidia: false,
    }
}

pub(crate) fn host_from_probe(value: &serde_json::Value) -> HostInfo {
    let ram = value
        .get("ram_gb")
        .and_then(|n| n.as_u64().or_else(|| n.as_f64().map(|n| n as u64)))
        .unwrap_or(0);
    let adapters = parse_adapters(value);
    let gpu = pick_display_gpu(&adapters);
    let gpu_name = gpu
        .map(|adapter| adapter.name.clone())
        .filter(|name| !name.is_empty())
        .unwrap_or_default();
    let vram_gb = gpu
        .map(|adapter| (adapter.vram_bytes + 512 * 1024 * 1024) / (1024 * 1024 * 1024))
        .unwrap_or(0);
    HostInfo {
        os: string_field(value, "os"),
        cpu: string_field(value, "cpu"),
        is_amd: is_amd(&gpu_name),
        is_nvidia: is_nvidia(&gpu_name),
        gpu: gpu_name,
        ram_gb: ram,
        vram_gb,
    }
}

fn parse_adapters(value: &serde_json::Value) -> Vec<GpuAdapter> {
    let mut adapters = Vec::new();
    if let Some(list) = value.get("gpus").and_then(|gpus| gpus.as_array()) {
        for item in list {
            let name = string_field(item, "name");
            if name.is_empty() {
                continue;
            }
            let vram_bytes = item
                .get("vram_bytes")
                .and_then(|n| n.as_u64().or_else(|| n.as_f64().map(|n| n as u64)))
                .unwrap_or(0);
            adapters.push(GpuAdapter { name, vram_bytes });
        }
    }
    if adapters.is_empty() {
        let name = string_field(value, "gpu");
        if !name.is_empty() {
            adapters.push(GpuAdapter {
                name,
                vram_bytes: 0,
            });
        }
    }
    adapters
}

pub(crate) fn is_virtual_adapter(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    const MARKERS: &[&str] = &[
        "jzfs",
        "microsoft basic display",
        "microsoft remote display",
        "remote desktop",
        "parsec virtual",
        "virtualbox",
        "vmware",
        "hyper-v",
        "citrix",
        "indirect display",
        "usb display",
        "teamviewer",
        "moonlight",
        "sunshine",
        "virtual display",
        "idd ",
    ];
    MARKERS.iter().any(|marker| name.contains(marker))
}

pub(crate) fn is_amd(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.contains("amd") || name.contains("radeon") || name.contains("ati ")
}

pub(crate) fn is_nvidia(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.contains("nvidia")
        || name.contains("geforce")
        || name.contains("rtx")
        || name.contains("gtx")
        || name.contains("quadro")
}

fn is_intel(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.contains("intel") || name.contains("arc ") || name.contains("iris")
}

fn vendor_priority(name: &str) -> u8 {
    if is_amd(name) || is_nvidia(name) || is_intel(name) {
        2
    } else {
        1
    }
}

pub(crate) fn pick_display_gpu(adapters: &[GpuAdapter]) -> Option<&GpuAdapter> {
    if adapters.is_empty() {
        return None;
    }
    let real: Vec<&GpuAdapter> = adapters
        .iter()
        .filter(|adapter| !is_virtual_adapter(&adapter.name))
        .collect();
    let pool = if real.is_empty() {
        adapters.iter().collect::<Vec<_>>()
    } else {
        real
    };
    pool.into_iter()
        .max_by_key(|adapter| (vendor_priority(&adapter.name), adapter.vram_bytes))
}

fn string_field(value: &serde_json::Value, key: &str) -> String {
    value
        .get(key)
        .and_then(|n| n.as_str())
        .unwrap_or("")
        .trim()
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn virtual_adapter_is_dropped_in_favor_of_the_dedicated_card() {
        let adapters = [
            GpuAdapter {
                name: "JZFSDisplayDriver Device".to_owned(),
                vram_bytes: 0,
            },
            GpuAdapter {
                name: "AMD Radeon RX 9060 XT".to_owned(),
                vram_bytes: 16 * 1024 * 1024 * 1024,
            },
        ];
        let picked = pick_display_gpu(&adapters).unwrap();
        assert_eq!(picked.name, "AMD Radeon RX 9060 XT");
        assert!(is_virtual_adapter("JZFSDisplayDriver Device"));
        assert!(is_amd(&picked.name));
        assert!(!is_nvidia(&picked.name));
    }

    #[test]
    fn probe_json_fills_vram_and_vendor_flags() {
        let value = serde_json::json!({
            "os": "Windows 11",
            "cpu": "Ryzen 7 5800X3D",
            "ram_gb": 32,
            "gpus": [
                {"name": "Microsoft Basic Display Adapter", "vram_bytes": 0},
                {"name": "NVIDIA GeForce RTX 4070", "vram_bytes": 12288u64 * 1024 * 1024}
            ]
        });
        let host = host_from_probe(&value);
        assert_eq!(host.gpu, "NVIDIA GeForce RTX 4070");
        assert_eq!(host.vram_gb, 12);
        assert!(host.is_nvidia);
        assert!(!host.is_amd);
        assert_eq!(host.ram_gb, 32);
    }
}
