//! Names both ends of a port preview derive on their own.
use sha2::{Digest, Sha256};

/// The ID in a durable guest link's hostname. It commits to the device: a link
/// without an end date keeps its address while the device is offline, and no
/// other device can present a seed for it meanwhile. The Relay recomputes it.
pub fn guest_id(device_id: &str, seed: &str) -> String {
    let digest = Sha256::digest(format!("pockymoe preview guest\0{device_id}\0{seed}"));
    digest[..16].iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_guest_id_fits_a_hostname_and_depends_on_the_device_and_the_seed() {
        let id = super::guest_id("device", "seed");
        assert_eq!(id.len(), 32);
        assert!(id
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()));
        assert_eq!(id, super::guest_id("device", "seed"));
        assert_ne!(id, super::guest_id("other", "seed"));
        assert_ne!(id, super::guest_id("device", "other"));
    }
}
