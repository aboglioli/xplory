use std::time::Duration;

use crate::access::contract::Cost;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScriptingSettings {
    pub timeout: Duration,
    pub max_timeout: Duration,
    pub memory_bytes: usize,
    pub max_host_calls: usize,
    pub max_output_bytes: usize,
    pub max_log_lines: usize,
    pub max_concurrent_runs: usize,
    pub run_cost: Cost,
}

impl Default for ScriptingSettings {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(60),
            max_timeout: Duration::from_secs(600),
            memory_bytes: 64 * 1024 * 1024,
            max_host_calls: 200,
            max_output_bytes: 1024 * 1024,
            max_log_lines: 200,
            max_concurrent_runs: 4,
            run_cost: Cost::new(1),
        }
    }
}
