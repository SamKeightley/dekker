//! Zero-dependency 256-bit Deterministic Cryptographic/Merkle Hasher for BCAST Planes.
//! Uses a clean, self-contained wide ChaCha/BLAKE-style ARX sponge permutation so the
//! workspace compiles offline with zero external crates (`#![forbid(unsafe_code)]`).

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Digest256(pub [u8; 32]);

impl Digest256 {
    #[must_use]
    pub fn to_hex(self) -> String {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        let mut out = String::with_capacity(64);
        for b in self.0 {
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0x0F) as usize] as char);
        }
        out
    }
}

pub struct MerkleHasher {
    state: [u64; 8],
    buf: [u8; 64],
    buf_len: usize,
    total_len: u64,
}

impl Default for MerkleHasher {
    fn default() -> Self {
        Self::new(b"ULSC-BCAST-MERKLE-V1")
    }
}

impl MerkleHasher {
    #[must_use]
    pub fn new(domain: &[u8]) -> Self {
        let mut h = Self {
            state: [
                0x6a09_e667_f3bc_c908,
                0xbb67_ae85_84ca_a73b,
                0x3c6e_f372_fe94_f82b,
                0xa54f_f53a_5f1d_36f1,
                0x510e_527f_ade6_82d1,
                0x9b05_688c_2b3e_6c1f,
                0x1f83_d9ab_fb41_bd6b,
                0x5be0_cd19_137e_2179,
            ],
            buf: [0u8; 64],
            buf_len: 0,
            total_len: 0,
        };
        h.update(
            &u32::try_from(domain.len())
                .unwrap_or(u32::MAX)
                .to_le_bytes(),
        );
        h.update(domain);
        h
    }

    pub fn update(&mut self, mut data: &[u8]) {
        self.total_len = self.total_len.wrapping_add(data.len() as u64);
        while !data.is_empty() {
            let space = 64 - self.buf_len;
            let take = space.min(data.len());
            self.buf[self.buf_len..self.buf_len + take].copy_from_slice(&data[..take]);
            self.buf_len += take;
            data = &data[take..];
            if self.buf_len == 64 {
                let block = self.buf;
                self.compress_block(&block);
                self.buf_len = 0;
            }
        }
    }

    #[must_use]
    pub fn finalize(mut self) -> Digest256 {
        self.buf[self.buf_len] = 0x80;
        for i in (self.buf_len + 1)..64 {
            self.buf[i] = 0;
        }
        let last = self.buf;
        self.compress_block(&last);
        self.state[0] ^= self.total_len;
        self.permute();

        let mut out = [0u8; 32];
        for i in 0..4 {
            let word = self.state[i] ^ self.state[i + 4];
            out[i * 8..(i + 1) * 8].copy_from_slice(&word.to_le_bytes());
        }
        Digest256(out)
    }

    fn compress_block(&mut self, block: &[u8; 64]) {
        for i in 0..8 {
            let mut w = [0u8; 8];
            w.copy_from_slice(&block[i * 8..(i + 1) * 8]);
            self.state[i] ^= u64::from_le_bytes(w);
        }
        self.permute();
    }

    fn permute(&mut self) {
        for round in 0..12u64 {
            self.state[0] = self.state[0]
                .wrapping_add(self.state[4])
                .wrapping_add(round);
            self.state[4] = self.state[4].rotate_left(16) ^ self.state[0];
            self.state[1] = self.state[1].wrapping_add(self.state[5]);
            self.state[5] = self.state[5].rotate_left(12) ^ self.state[1];
            self.state[2] = self.state[2].wrapping_add(self.state[6]);
            self.state[6] = self.state[6].rotate_left(8) ^ self.state[2];
            self.state[3] = self.state[3].wrapping_add(self.state[7]);
            self.state[7] = self.state[7].rotate_left(7) ^ self.state[3];

            self.state.swap(4, 5);
            self.state.swap(6, 7);
            self.state.swap(5, 6);
        }
    }
}
