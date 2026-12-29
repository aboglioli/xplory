pub struct ContentAllowance(u64);

impl ContentAllowance {
    pub fn new(bytes: u64) -> Self {
        Self(bytes)
    }

    pub fn is_exhausted(&self) -> bool {
        self.0 == 0
    }

    pub fn accepts(&mut self, size: u64) -> bool {
        let fits = size <= self.0;
        self.0 = self.0.saturating_sub(size);
        fits
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_is_kept_in_order_and_never_only_in_part() {
        let mut remaining = ContentAllowance::new(10);
        assert!(remaining.accepts(8));
        assert!(!remaining.accepts(3));
        assert!(remaining.is_exhausted());
        assert!(!remaining.accepts(1));
        let mut exact = ContentAllowance::new(10);
        assert!(exact.accepts(10));
        assert!(exact.is_exhausted());
    }
}
