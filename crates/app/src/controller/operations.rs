use super::{Event, Operation};
use std::{collections::BTreeMap, time::Instant};

/// No entry means idle. A branch reserves two names for one child process.
#[derive(Default)]
pub(super) struct Operations {
    entries: BTreeMap<String, InFlight>,
}

pub(super) enum InFlight {
    Source {
        operation: Operation,
        branch_child: Option<String>,
        process: Process,
        phase: Phase,
    },
    BranchTarget {
        phase: Phase,
    },
}

#[derive(Clone, Copy)]
pub(super) enum Process {
    Unobserved,
    Started(Instant),
    ExitLogged,
}

#[derive(Clone, Copy)]
pub(super) enum Phase {
    Pending,
    TimedOut,
    Uncertain,
    UncertainAfterTimeout,
}

impl InFlight {
    pub(super) fn operation(&self) -> Operation {
        match self {
            Self::Source { operation, .. } => *operation,
            Self::BranchTarget { .. } => Operation::Branch,
        }
    }

    fn phase(&self) -> Phase {
        match self {
            Self::Source { phase, .. } | Self::BranchTarget { phase } => *phase,
        }
    }

    fn set_phase(&mut self, next: Phase) {
        match self {
            Self::Source { phase, .. } | Self::BranchTarget { phase } => *phase = next,
        }
    }

    pub(super) fn uncertain(&self) -> bool {
        matches!(
            self.phase(),
            Phase::Uncertain | Phase::UncertainAfterTimeout
        )
    }

    pub(super) fn timed_out(&self) -> bool {
        matches!(self.phase(), Phase::TimedOut | Phase::UncertainAfterTimeout)
    }

    fn apply_timeout(&mut self) {
        self.set_phase(if self.uncertain() {
            Phase::UncertainAfterTimeout
        } else {
            Phase::TimedOut
        });
    }

    fn apply_uncertainty(&mut self) {
        self.set_phase(if self.timed_out() {
            Phase::UncertainAfterTimeout
        } else {
            Phase::Uncertain
        });
    }
}

impl Operations {
    pub(super) fn get(&self, name: &str) -> Option<&InFlight> {
        self.entries.get(name)
    }
    pub(super) fn iter(&self) -> impl Iterator<Item = (&String, &InFlight)> {
        self.entries.iter()
    }
    pub(super) fn branch_child(&self, name: &str) -> Option<&str> {
        match self.get(name)? {
            InFlight::Source { branch_child, .. } => branch_child.as_deref(),
            InFlight::BranchTarget { .. } => None,
        }
    }

    pub(super) fn begin(&mut self, name: &str, operation: Operation, branch_child: Option<String>) {
        if let Some(child) = &branch_child {
            self.entries.insert(
                child.clone(),
                InFlight::BranchTarget {
                    phase: Phase::Pending,
                },
            );
        }
        self.entries.insert(
            name.to_owned(),
            InFlight::Source {
                operation,
                branch_child,
                process: Process::Unobserved,
                phase: Phase::Pending,
            },
        );
    }

    fn process(&mut self, name: &str) -> Option<&mut Process> {
        match self.entries.get_mut(name)? {
            InFlight::Source { process, .. } => Some(process),
            InFlight::BranchTarget { .. } => None,
        }
    }
    pub(super) fn started(&mut self, name: &str) {
        if let Some(process) = self.process(name) {
            *process = Process::Started(Instant::now());
        }
    }
    /// Return the log fields once. An exit observed after restart has no local start time.
    pub(super) fn record_exit(&mut self, name: &str, code: Option<i32>) -> Option<Event<'static>> {
        let process = self.process(name)?;
        let started = match *process {
            Process::Unobserved => None,
            Process::Started(t) => Some(t),
            Process::ExitLogged => return None,
        };
        *process = Process::ExitLogged;
        Some(Event::ChildExit {
            exit_code: code,
            duration_ms: started.map(|t| t.elapsed().as_millis() as u64),
        })
    }

    fn update_pair(&mut self, name: &str, transition: fn(&mut InFlight)) {
        let child = self.branch_child(name).map(str::to_owned);
        if let Some(state) = self.entries.get_mut(name) {
            transition(state);
        }
        if let Some(child) = child.and_then(|name| self.entries.get_mut(&name)) {
            transition(child);
        }
    }
    pub(super) fn mark_uncertain(&mut self, name: &str) {
        self.update_pair(name, InFlight::apply_uncertainty);
    }
    pub(super) fn mark_timeout(&mut self, name: &str) -> bool {
        if self.get(name).is_none_or(InFlight::timed_out) {
            return false;
        }
        self.update_pair(name, InFlight::apply_timeout);
        true
    }

    pub(super) fn finish(&mut self, name: &str) {
        if let Some(InFlight::Source {
            branch_child: Some(child),
            ..
        }) = self.entries.remove(name)
        {
            self.entries.remove(&child);
        }
    }
}
