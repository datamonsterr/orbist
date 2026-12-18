//! The heavy-job load gate.

use super::Load;

/// Heaviest processor load a heavy job may start under.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub max_cpu_percent: u8,
}

impl Default for Limits {
    fn default() -> Self {
        orbist_trace::skip!("Default constant");
        Self {
            max_cpu_percent: 90,
        }
    }
}

/// Why the gate held a heavy job.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Busy {
    #[error("the machine is busy: {0}% CPU")]
    Cpu(u8),
}

/// Holds a heavy job while the machine is over `limits`.
pub fn admit(load: Load, limits: Limits) -> Result<(), Busy> {
    orbist_trace::skip!("Pure decision; the start request records the held outcome");
    if load.cpu_percent > limits.max_cpu_percent {
        Err(Busy::Cpu(load.cpu_percent))
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gate_holds_a_busy_machine() {
        let limits = Limits::default();
        let load = |cpu_percent| Load {
            cpu_percent,
            ram_mib: 0,
        };
        assert_eq!(admit(load(50), limits), Ok(()));
        assert_eq!(admit(load(90), limits), Ok(()));
        assert_eq!(admit(load(95), limits), Err(Busy::Cpu(95)));
    }
}
