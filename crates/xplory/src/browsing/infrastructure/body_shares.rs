pub(super) struct BodyShares {
    shares: Vec<BodyShare>,
    most_each: usize,
}

struct BodyShare {
    addresses: Vec<String>,
    taken: usize,
}

impl BodyShare {
    fn wants(&self, address: &str) -> bool {
        self.addresses
            .iter()
            .any(|part| address.contains(part.as_str()))
    }
}

impl BodyShares {
    pub(super) fn new(total: usize, askers: Vec<Vec<String>>) -> Self {
        Self {
            most_each: total / askers.len().max(1),
            shares: askers
                .into_iter()
                .map(|addresses| BodyShare {
                    addresses,
                    taken: 0,
                })
                .collect(),
        }
    }

    pub(super) fn take(&mut self, address: &str) -> bool {
        let most_each = self.most_each;
        let mut asking: Vec<_> = self
            .shares
            .iter_mut()
            .filter(|share| share.wants(address))
            .collect();
        let has_room = asking.iter().any(|share| share.taken < most_each);
        if has_room {
            asking.iter_mut().for_each(|share| share.taken += 1);
        }
        has_room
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
        assert!(shares.take("/api/items"));
        assert!(shares.take("/api/items"));
        assert!(!shares.take("/api/items"));
    }

    #[test]
    fn one_asker_has_everything() {
        let mut shares = BodyShares::new(3, vec![asker("/api")]);
        assert_eq!((0..5).filter(|_| shares.take("/api")).count(), 3);
    }
}
