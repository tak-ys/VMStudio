#[derive(Debug, Copy, Clone)]
pub struct HostLimits {
    pub logical_cpus: u32,
    pub physical_memory_mib: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResourceError {
    Cpus,
    Memory,
}

impl HostLimits {
    pub fn validate(self, cpus: u32, memory_mib: u64) -> Result<(), ResourceError> {
        if !(1..=self.logical_cpus).contains(&cpus) {
            return Err(ResourceError::Cpus);
        }
        if !(256..=self.physical_memory_mib / 2).contains(&memory_mib) {
            return Err(ResourceError::Memory);
        }
        Ok(())
    }
}
