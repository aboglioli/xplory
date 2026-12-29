use std::io::{self, Write};

use serde::Serialize;

#[derive(Default)]
struct ByteCount(u64);

impl Write for ByteCount {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0 = self.0.saturating_add(bytes.len() as u64);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub(super) fn encoded_size(value: &impl Serialize) -> u64 {
    let mut count = ByteCount::default();
    serde_json::to_writer(&mut count, value).map_or(u64::MAX, |()| count.0)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn escaping_and_unicode_cost_the_bytes_actually_returned() {
        let content = json!({"text":"🛒\n\"hello\"","data":[false, 0, null]});
        assert_eq!(
            encoded_size(&content),
            serde_json::to_vec(&content).unwrap().len() as u64
        );
    }
}
