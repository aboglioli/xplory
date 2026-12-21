use std::time::Duration;

use crate::access::contract::Cost;
use crate::reading::domain::ReadStep;

#[derive(Debug, Clone)]
pub struct ReadSettings {
    pub default_max_age: Duration,
    pub max_part_chars: usize,
    pub render_timeout: Duration,
    pub head_cost: Cost,
    pub http_cost: Cost,
    pub browser_cost: Cost,
    pub program_cost: Cost,
    pub history_page_size: usize,
}

impl ReadSettings {
    pub fn cost_of(&self, step: ReadStep) -> Cost {
        match step {
            ReadStep::Site | ReadStep::Head => self.head_cost,
            ReadStep::Http => self.http_cost,
            ReadStep::Browser => self.browser_cost,
        }
    }
}

impl Default for ReadSettings {
    fn default() -> Self {
        Self {
            default_max_age: Duration::from_secs(300),
            max_part_chars: 200_000,
            render_timeout: Duration::from_secs(30),
            head_cost: Cost::new(1),
            http_cost: Cost::new(1),
            browser_cost: Cost::new(5),
            program_cost: Cost::new(5),
            history_page_size: 50,
        }
    }
}
