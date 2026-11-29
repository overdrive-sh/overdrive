//! Deterministic byte streams shared by the host harness and the guest program.
pub struct Gen(u64);
impl Gen {
    pub fn new(seed: u64) -> Self {
        Self(seed | 1)
    }
    pub fn fill(&mut self, buf: &mut [u8]) {
        let mut x = self.0;
        for c in buf.chunks_mut(8) {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            let b = x.to_le_bytes();
            c.copy_from_slice(&b[..c.len()]);
        }
        self.0 = x;
    }
}
pub const SEED_CLIENT_TO_GUEST: u64 = 0x1111_2222_3333_4444;
pub const SEED_GUEST_TO_CLIENT: u64 = 0x5555_6666_7777_8888;
pub fn hex(d: &[u8]) -> String {
    d.iter().map(|b| format!("{b:02x}")).collect()
}
