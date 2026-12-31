//! One outstanding read and at most one pending selection. No timer or mutation channel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Ticket {
    pub generation: u64,
    pub vm: String,
    pub request: u64,
}

#[derive(Default)]
pub(crate) struct Reads {
    pub current: Option<Ticket>,
    sequence: u64,
    busy: bool,
}

impl Reads {
    pub fn select(&mut self, generation: u64, vm: &str, refresh: bool) -> Option<Ticket> {
        let same = self
            .current
            .as_ref()
            .is_some_and(|t| t.generation == generation && t.vm == vm);
        if same && (!refresh || self.busy) {
            return None;
        }
        self.sequence += 1;
        self.current = (!vm.is_empty()).then(|| Ticket {
            generation,
            vm: vm.to_owned(),
            request: self.sequence,
        });
        if self.busy {
            return None;
        }
        self.busy = self.current.is_some();
        self.current.clone()
    }
    // Completion always belongs to the only running job. A stale completion
    // releases the slot to the most recent still-visible selection.
    pub fn complete(&mut self, ticket: &Ticket) -> (bool, Option<Ticket>) {
        let usable = self.current.as_ref() == Some(ticket);
        self.busy = !usable && self.current.is_some();
        (
            usable,
            if self.busy {
                self.current.clone()
            } else {
                None
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn navigation_and_version_change_coalesce_and_discard_stale_reads() {
        let mut reads = Reads::default();
        assert!(reads.select(1, "", false).is_none());
        let first = reads.select(1, "a", false).unwrap();
        assert!(reads.select(1, "a", true).is_none());
        assert!(reads.select(1, "b", false).is_none());
        assert!(reads.select(1, "a", false).is_none());
        let (usable, new) = reads.complete(&first);
        assert!(!usable);
        let new = new.unwrap();
        assert_ne!(new.request, first.request);
        assert!(reads.select(2, "a", false).is_none());
        let (usable, next) = reads.complete(&new);
        assert!(!usable);
        let next = next.unwrap();
        assert_eq!(next.generation, 2);
        assert!(reads.select(2, "", false).is_none());
        assert_eq!(reads.complete(&next), (false, None));
        assert!(reads.current.is_none());
    }
    #[test]
    fn selection_and_explicit_refresh_are_the_only_triggers() {
        let mut reads = Reads::default();
        let first = reads.select(0, "a", false).unwrap();
        assert_eq!(reads.complete(&first), (true, None));
        for _ in 0..5 {
            assert!(reads.select(0, "a", false).is_none());
        }
        let refresh = reads.select(0, "a", true).unwrap();
        assert_ne!(refresh.request, first.request);
        assert!(reads.select(0, "a", true).is_none());
        assert_eq!(reads.complete(&refresh), (true, None));
    }
}
