use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

struct V4Block {
    network: Ipv4Addr,
    prefix: u32,
}

struct V6Block {
    head: u32,
    prefix: u32,
}

const SPECIAL_V4: [V4Block; 15] = [
    V4Block::new(0, 0, 0, 0, 8),
    V4Block::new(10, 0, 0, 0, 8),
    V4Block::new(100, 64, 0, 0, 10),
    V4Block::new(127, 0, 0, 0, 8),
    V4Block::new(169, 254, 0, 0, 16),
    V4Block::new(172, 16, 0, 0, 12),
    V4Block::new(192, 0, 0, 0, 24),
    V4Block::new(192, 0, 2, 0, 24),
    V4Block::new(192, 88, 99, 0, 24),
    V4Block::new(192, 168, 0, 0, 16),
    V4Block::new(198, 18, 0, 0, 15),
    V4Block::new(198, 51, 100, 0, 24),
    V4Block::new(203, 0, 113, 0, 24),
    V4Block::new(224, 0, 0, 0, 4),
    V4Block::new(240, 0, 0, 0, 4),
];

const SPECIAL_V6_INSIDE_GLOBAL_UNICAST: [V6Block; 4] = [
    V6Block::new(0x2001, 0x0000, 23),
    V6Block::new(0x2001, 0x0db8, 32),
    V6Block::new(0x2002, 0x0000, 16),
    V6Block::new(0x3fff, 0x0000, 20),
];

const GLOBAL_UNICAST: V6Block = V6Block::new(0x2000, 0x0000, 3);

pub fn is_public_address(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(address) => is_public_v4(address),
        IpAddr::V6(address) => is_public_v6(address),
    }
}

fn is_public_v4(address: Ipv4Addr) -> bool {
    !SPECIAL_V4.iter().any(|block| block.contains(address))
}

fn is_public_v6(address: Ipv6Addr) -> bool {
    if let Some(mapped) = address.to_ipv4_mapped() {
        return is_public_v4(mapped);
    }
    GLOBAL_UNICAST.contains(address)
        && !SPECIAL_V6_INSIDE_GLOBAL_UNICAST
            .iter()
            .any(|block| block.contains(address))
}

impl V4Block {
    const fn new(a: u8, b: u8, c: u8, d: u8, prefix: u32) -> Self {
        Self {
            network: Ipv4Addr::new(a, b, c, d),
            prefix,
        }
    }

    fn contains(&self, address: Ipv4Addr) -> bool {
        let mask = u32::MAX << (32 - self.prefix);
        u32::from(address) & mask == u32::from(self.network) & mask
    }
}

impl V6Block {
    const fn new(first: u32, second: u32, prefix: u32) -> Self {
        Self {
            head: (first << 16) | second,
            prefix,
        }
    }

    fn contains(&self, address: Ipv6Addr) -> bool {
        let segments = address.segments();
        let head = (u32::from(segments[0]) << 16) | u32::from(segments[1]);
        let mask = u32::MAX << (32 - self.prefix);
        head & mask == self.head & mask
    }
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use super::*;

    fn is_public(text: &str) -> bool {
        is_public_address(IpAddr::from_str(text).unwrap())
    }

    #[test]
    fn public_unicast_addresses_are_public() {
        for text in [
            "8.8.8.8",
            "1.1.1.1",
            "93.184.216.34",
            "172.32.0.1",
            "100.63.255.255",
            "100.128.0.1",
            "198.17.255.255",
            "192.169.0.1",
            "2606:4700:4700::1111",
            "2a00:1450:4001:81b::200e",
            "2001:4860:4860::8888",
            "::ffff:8.8.8.8",
        ] {
            assert!(is_public(text), "{text}");
        }
    }

    #[test]
    fn every_special_purpose_ipv4_block_is_refused() {
        for text in [
            "0.0.0.0",
            "0.1.2.3",
            "10.0.0.1",
            "100.64.0.1",
            "100.127.255.255",
            "127.0.0.1",
            "127.255.255.254",
            "169.254.169.254",
            "172.16.0.1",
            "172.31.255.255",
            "192.0.0.8",
            "192.0.2.1",
            "192.88.99.1",
            "192.168.1.1",
            "198.18.0.1",
            "198.19.255.255",
            "198.51.100.7",
            "203.0.113.9",
            "224.0.0.1",
            "239.255.255.250",
            "240.0.0.1",
            "255.255.255.255",
        ] {
            assert!(!is_public(text), "{text}");
        }
    }

    #[test]
    fn every_special_purpose_ipv6_block_is_refused() {
        for text in [
            "::",
            "::1",
            "::2",
            "64:ff9b:1::1",
            "100::1",
            "2001::1",
            "2001:2::1",
            "2001:10::1",
            "2001:db8::1",
            "3fff::1",
            "5f00::1",
            "fc00::1",
            "fd12:3456::1",
            "fe80::1",
            "fec0::1",
            "ff02::1",
        ] {
            assert!(!is_public(text), "{text}");
        }
    }

    #[test]
    fn translation_and_tunnel_forms_are_refused_even_with_a_public_ipv4_payload() {
        for text in [
            "64:ff9b::808:808",
            "2002:808:808::1",
            "::808:808",
            "::8.8.8.8",
        ] {
            assert!(!is_public(text), "{text}");
        }
    }

    #[test]
    fn an_ipv4_mapped_address_is_judged_by_its_ipv4_address() {
        for text in [
            "::ffff:127.0.0.1",
            "::ffff:10.1.2.3",
            "::ffff:169.254.169.254",
        ] {
            assert!(!is_public(text), "{text}");
        }
    }
}
