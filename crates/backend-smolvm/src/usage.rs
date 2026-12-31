use serde::Deserialize;

#[derive(Deserialize)]
pub struct Usage {
    name: String,
    pub cpu_percent: Option<f64>,
    pub memory: GuestMemory,
}
#[derive(Deserialize)]
pub struct GuestMemory {
    pub used_bytes: u64,
    pub total_bytes: u64,
}
impl Usage {
    pub fn parse(bytes: &[u8], vm: &str) -> Option<Self> {
        let value: Self = serde_json::from_slice(bytes).ok()?;
        (value.name == vm
            && value.cpu_percent.is_none_or(|n| n.is_finite() && n >= 0.0)
            && value.memory.used_bytes <= value.memory.total_bytes)
            .then_some(value)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pinned_stats_schema_and_units() {
        let bytes = include_bytes!("../../../contracts/smolvm/1.35.4/stats-running.json");
        let usage = Usage::parse(bytes, "vmstudio-p20-1354-life").unwrap();
        assert_eq!(usage.cpu_percent, Some(0.0));
        assert_eq!(usage.memory.used_bytes / 1_048_576, 72);
        assert_eq!(usage.memory.total_bytes / 1_048_576, 517);
        assert!(Usage::parse(bytes, "other").is_none());
        assert!(Usage::parse(b"{}", "other").is_none());
    }
}
