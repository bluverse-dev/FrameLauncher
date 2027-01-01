use serde::Serialize;

#[derive(Serialize)]
pub struct RamRecommendation {
    total_mb: u64,
    recommended_mb: u32,
}

#[cfg(windows)]
fn total_ram_mb() -> Option<u64> {
    #[repr(C)]
    #[derive(Default)]
    struct MemoryStatusEx {
        length: u32,
        memory_load: u32,
        total_phys: u64,
        avail_phys: u64,
        total_page_file: u64,
        avail_page_file: u64,
        total_virtual: u64,
        avail_virtual: u64,
        avail_extended_virtual: u64,
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GlobalMemoryStatusEx(buffer: *mut MemoryStatusEx) -> i32;
    }
    let mut status = MemoryStatusEx { length: std::mem::size_of::<MemoryStatusEx>() as u32, ..Default::default() };
    // SAFETY: структура відповідає MEMORYSTATUSEX, а поле length заповнене її розміром.
    let ok = unsafe { GlobalMemoryStatusEx(&mut status) } != 0;
    ok.then(|| status.total_phys / 1024 / 1024)
}

#[cfg(target_os = "linux")]
fn total_ram_mb() -> Option<u64> {
    let info = std::fs::read_to_string("/proc/meminfo").ok()?;
    let line = info.lines().find(|l| l.starts_with("MemTotal:"))?;
    line.split_whitespace().nth(1)?.parse::<u64>().ok().map(|kb| kb / 1024)
}

#[cfg(target_os = "macos")]
fn total_ram_mb() -> Option<u64> {
    let out = std::process::Command::new("/usr/sbin/sysctl").args(["-n", "hw.memsize"]).output().ok()?;
    String::from_utf8_lossy(&out.stdout).trim().parse::<u64>().ok().map(|b| b / 1024 / 1024)
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn total_ram_mb() -> Option<u64> {
    None
}

/// Пороги трохи вищі за номінал: система показує дещо менше або більше за «паспортний» обсяг.
/// Операційній системі завжди лишається щонайменше 2 ГБ (окрім зовсім слабких ПК, де мінімум 1 ГБ для гри).
fn recommend(total_mb: u64) -> u32 {
    let tier: u64 = match total_mb {
        0..=4608 => 1536,
        4609..=6656 => 2048,
        6657..=8704 => 3072,
        8705..=16896 => 4096,
        _ => 6144,
    };
    let limit = total_mb.saturating_sub(2048) / 256 * 256;
    tier.min(limit).max(1024) as u32
}

#[tauri::command]
pub fn recommended_ram() -> Option<RamRecommendation> {
    total_ram_mb().map(|total_mb| RamRecommendation { total_mb, recommended_mb: recommend(total_mb) })
}

#[cfg(test)]
mod tests {
    use super::recommend;

    #[test]
    fn keeps_memory_for_the_system() {
        assert_eq!(recommend(2048), 1024);
        assert_eq!(recommend(3500), 1280);
        assert_eq!(recommend(8050), 3072);
        assert_eq!(recommend(16300), 4096);
        assert_eq!(recommend(65536), 6144);
    }
}
