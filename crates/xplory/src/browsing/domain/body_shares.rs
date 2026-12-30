pub(crate) struct BodyShares {
    shares: Vec<BodyShare>,
    spare: usize,
}

struct BodyShare {
    addresses: Vec<String>,
    reserved: usize,
}

impl BodyShare {
    fn wants(&self, address: &str) -> bool {
        self.addresses
            .iter()
            .any(|part| address.contains(part.as_str()))
    }
}

impl BodyShares {
    pub(crate) fn new(total: usize, askers: Vec<Vec<String>>) -> Self {
        let count = askers.len().max(1);
        Self {
            spare: total % count,
            shares: askers
                .into_iter()
                .map(|addresses| BodyShare {
                    addresses,
                    reserved: total / count,
                })
                .collect(),
        }
    }

    pub(crate) fn take(&mut self, address: &str) -> bool {
        let mut is_wanted = false;
        for share in self.shares.iter_mut().filter(|share| share.wants(address)) {
            is_wanted = true;
            if share.reserved > 0 {
                share.reserved -= 1;
                self.spare += 1;
            }
        }
        if !is_wanted || self.spare == 0 {
            return false;
        }
        self.spare -= 1;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asker(part: &str) -> Vec<String> {
        vec![part.to_owned()]
    }

    #[test]
    fn a_broad_asker_leaves_the_others_their_share() {
        let mut shares = BodyShares::new(4, vec![asker("/api"), asker("/stock")]);
        let broad = (0..5).filter(|_| shares.take("/api/items")).count();
        assert_eq!(broad, 2);
        assert!(shares.take("/stock"));
        assert!(shares.take("/stock"));
        assert!(!shares.take("/stock"));
        assert!(!shares.take("/other"));
    }

    #[test]
    fn a_body_wanted_twice_is_taken_once_for_both() {
        let mut shares = BodyShares::new(4, vec![asker("/api"), asker("/api/items")]);
        assert_eq!((0..6).filter(|_| shares.take("/api/items")).count(), 4);
        assert!(!shares.take("/api"));
    }

    #[test]
    fn rounding_and_overlap_leave_capacity_without_spending_a_late_filters_share() {
        let mut shares = BodyShares::new(20, vec![asker("/api"), asker("/items"), asker("/stock")]);
        assert!(!shares.take("/other"));
        assert_eq!((0..20).filter(|_| shares.take("/api/items")).count(), 14);
        assert_eq!((0..20).filter(|_| shares.take("/stock")).count(), 6);
        assert!(!shares.take("/api/items/stock"));
    }

    #[test]
    fn one_asker_has_everything() {
        let mut shares = BodyShares::new(3, vec![asker("/api")]);
        assert_eq!((0..5).filter(|_| shares.take("/api")).count(), 3);
    }
}
