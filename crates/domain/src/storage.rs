use crate::MachineDetails;

pub const MAX_GIB: u64 = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DiskSizes {
    pub storage: u64,
    pub overlay: u64,
}

impl DiskSizes {
    pub fn observed(details: &MachineDetails) -> Option<Self> {
        Some(Self {
            storage: details.storage.gib()?,
            overlay: details.overlay.gib()?,
        })
    }

    pub fn growth_from(self, before: Self) -> Option<DiskChanges> {
        let changed = |old, new| {
            if old == new {
                Some(None)
            } else if old < new && new <= MAX_GIB {
                Some(Some(new))
            } else {
                None
            }
        };
        let changes = DiskChanges {
            storage: changed(before.storage, self.storage)?,
            overlay: changed(before.overlay, self.overlay)?,
        };
        (changes.storage.is_some() || changes.overlay.is_some()).then_some(changes)
    }
}

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub struct DiskChanges {
    pub storage: Option<u64>,
    pub overlay: Option<u64>,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn an_external_limit_can_stay_unchanged_while_the_other_disk_grows() {
        for limit in [32, 1024, u64::MAX] {
            let before = DiskSizes {
                storage: limit,
                overlay: 1,
            };
            let after = DiskSizes {
                overlay: 2,
                ..before
            };
            assert_eq!(
                after.growth_from(before),
                Some(DiskChanges {
                    storage: None,
                    overlay: Some(2)
                })
            );
            assert_eq!(before.growth_from(before), None);
            assert_eq!(
                DiskSizes {
                    storage: 31,
                    overlay: 2
                }
                .growth_from(before),
                None
            );
        }
    }
}
