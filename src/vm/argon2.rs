const BLAKE2_IV: [u64; 8] = [
    0x6a09e667f3bcc908, 0xbb67ae8584caa73b, 0x3c6ef372fe94f82b, 0xa54ff53a5f1d36f1,
    0x510e527fade682d1, 0x9b05688c2b3e6c1f, 0x1f83d9abfb41bd6b, 0x5be0cd19137e2179,
];

const BLAKE2_SIGMA: [[usize; 16]; 10] = [
    [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15],
    [14, 10, 4, 8, 9, 15, 13, 6, 1, 12, 0, 2, 11, 7, 5, 3],
    [11, 8, 12, 0, 5, 2, 15, 13, 10, 14, 3, 6, 7, 1, 9, 4],
    [7, 9, 3, 1, 13, 12, 11, 14, 2, 6, 5, 10, 4, 0, 15, 8],
    [9, 0, 5, 7, 2, 4, 10, 15, 14, 1, 11, 12, 6, 8, 3, 13],
    [2, 12, 6, 10, 0, 11, 8, 3, 4, 13, 7, 5, 15, 14, 1, 9],
    [12, 5, 1, 15, 14, 13, 4, 10, 0, 7, 6, 3, 9, 2, 8, 11],
    [13, 11, 7, 14, 12, 1, 3, 9, 5, 0, 15, 4, 8, 6, 2, 10],
    [6, 15, 14, 9, 11, 3, 0, 8, 12, 2, 13, 7, 1, 4, 10, 5],
    [10, 2, 8, 4, 7, 6, 1, 5, 15, 11, 9, 14, 3, 12, 13, 0],
];

const ROUND_COLUMNS: [[usize; 4]; 4] = [[0, 4, 8, 12], [1, 5, 9, 13], [2, 6, 10, 14], [3, 7, 11, 15]];
const ROUND_DIAGONALS: [[usize; 4]; 4] = [[0, 5, 10, 15], [1, 6, 11, 12], [2, 7, 8, 13], [3, 4, 9, 14]];

struct Blake2b {
    state: [u64; 8],
    buffer: [u8; 128],
    buffered: usize,
    count: u128,
}

impl Blake2b {
    fn new(out_len: usize) -> Self {
        let mut state = BLAKE2_IV;
        state[0] ^= 0x0101_0000 | out_len as u64;
        Self { state, buffer: [0; 128], buffered: 0, count: 0 }
    }

    fn update(&mut self, mut data: &[u8]) {
        while !data.is_empty() {
            if self.buffered == 128 {
                self.compress(false);
                self.buffered = 0;
            }
            let len = data.len().min(128 - self.buffered);
            self.buffer[self.buffered..self.buffered + len].copy_from_slice(&data[..len]);
            self.buffered += len;
            data = &data[len..];
        }
    }

    fn finalize(mut self, out: &mut [u8]) {
        self.buffer[self.buffered..].fill(0);
        self.compress(true);
        for (chunk, word) in out.chunks_mut(8).zip(self.state) {
            chunk.copy_from_slice(&word.to_le_bytes()[..chunk.len()]);
        }
    }

    fn compress(&mut self, last: bool) {
        let words: [u64; 16] = std::array::from_fn(|i| {
            u64::from_le_bytes(self.buffer[8 * i..8 * i + 8].try_into().unwrap())
        });
        self.count += self.buffered as u128;
        let mut v = [0; 16];
        v[..8].copy_from_slice(&self.state);
        v[8..].copy_from_slice(&BLAKE2_IV);
        v[12] ^= self.count as u64;
        v[13] ^= (self.count >> 64) as u64;
        if last {
            v[14] = !v[14];
        }
        for round in 0..12 {
            let sigma = BLAKE2_SIGMA[round % 10];
            for (i, positions) in ROUND_COLUMNS.into_iter().chain(ROUND_DIAGONALS).enumerate() {
                blake2_mix(&mut v, positions, words[sigma[2 * i]], words[sigma[2 * i + 1]]);
            }
        }
        for i in 0..8 {
            self.state[i] ^= v[i] ^ v[i + 8];
        }
    }
}

#[inline]
fn blake2_mix(v: &mut [u64; 16], [a, b, c, d]: [usize; 4], x: u64, y: u64) {
    v[a] = v[a].wrapping_add(v[b]).wrapping_add(x);
    v[d] = (v[d] ^ v[a]).rotate_right(32);
    v[c] = v[c].wrapping_add(v[d]);
    v[b] = (v[b] ^ v[c]).rotate_right(24);
    v[a] = v[a].wrapping_add(v[b]).wrapping_add(y);
    v[d] = (v[d] ^ v[a]).rotate_right(16);
    v[c] = v[c].wrapping_add(v[d]);
    v[b] = (v[b] ^ v[c]).rotate_right(63);
}

fn variable_hash(input: &[u8], mut output: &mut [u8]) {
    let mut hash = Blake2b::new(output.len().min(64));
    hash.update(&(output.len() as u32).to_le_bytes());
    hash.update(input);
    if output.len() <= 64 {
        hash.finalize(output);
        return;
    }

    let mut chain = [0; 64];
    hash.finalize(&mut chain);
    loop {
        let (head, tail) = output.split_at_mut(32);
        head.copy_from_slice(&chain[..32]);
        output = tail;
        let mut hash = Blake2b::new(output.len().min(64));
        hash.update(&chain);
        if output.len() <= 64 {
            hash.finalize(output);
            break;
        }
        hash.finalize(&mut chain);
    }
}

type Block = [u64; 128];
const ZERO_BLOCK: Block = [0; 128];

#[inline]
fn blamka(a: u64, b: u64) -> u64 {
    a.wrapping_add(b).wrapping_add(2u64.wrapping_mul(u64::from(a as u32) * u64::from(b as u32)))
}

#[inline]
fn argon_mix(v: &mut [u64; 16], [a, b, c, d]: [usize; 4]) {
    v[a] = blamka(v[a], v[b]);
    v[d] = (v[d] ^ v[a]).rotate_right(32);
    v[c] = blamka(v[c], v[d]);
    v[b] = (v[b] ^ v[c]).rotate_right(24);
    v[a] = blamka(v[a], v[b]);
    v[d] = (v[d] ^ v[a]).rotate_right(16);
    v[c] = blamka(v[c], v[d]);
    v[b] = (v[b] ^ v[c]).rotate_right(63);
}

#[inline]
fn permute(words: &mut [u64; 16]) {
    for positions in ROUND_COLUMNS.into_iter().chain(ROUND_DIAGONALS) {
        argon_mix(words, positions);
    }
}

fn compress(left: &Block, right: &Block) -> Block {
    let xor: Block = std::array::from_fn(|i| left[i] ^ right[i]);
    let mut result = xor;
    for row in result.chunks_exact_mut(16) {
        permute(row.try_into().unwrap());
    }
    for col in 0..8 {
        let index = |i: usize| (i / 2) * 16 + 2 * col + i % 2;
        let mut words = std::array::from_fn(|i| result[index(i)]);
        permute(&mut words);
        for (i, word) in words.into_iter().enumerate() {
            result[index(i)] = word;
        }
    }
    xor_block(&mut result, &xor);
    result
}

fn xor_block(target: &mut Block, source: &Block) {
    for (a, b) in target.iter_mut().zip(source) {
        *a ^= b;
    }
}

pub(super) struct Params {
    memory: u32,
    passes: u32,
    lanes: usize,
    segment_len: usize,
    tag_len: usize,
}

impl Params {
    pub(super) fn new(memory: i64, passes: i64, lanes: i64, tag_len: i64, inputs: [&[u8]; 4]) -> Result<Self, &'static str> {
        if !(1..=0x00ff_ffff).contains(&lanes)
            || !(8 * lanes..=i64::from(u32::MAX)).contains(&memory)
            || !(1..=i64::from(u32::MAX)).contains(&passes)
            || !(4..=i64::from(u32::MAX)).contains(&tag_len)
            || inputs[1].len() < 8
            || inputs.iter().any(|part| u32::try_from(part.len()).is_err())
        {
            return Err("invalid Argon2id parameters");
        }
        Ok(Self {
            memory: memory as u32,
            passes: passes as u32,
            lanes: lanes as usize,
            segment_len: (memory / (4 * lanes)) as usize,
            tag_len: tag_len as usize,
        })
    }

    pub(super) fn work(&self) -> u64 {
        u64::from(self.memory) * u64::from(self.passes)
    }

    pub(super) fn allocation(&self) -> Option<usize> {
        self.blocks().checked_mul(1024)?.checked_add(self.tag_len)
    }

    fn blocks(&self) -> usize {
        self.lanes * self.segment_len * 4
    }

    pub(super) fn hash(&self, inputs: [&[u8]; 4]) -> Result<Vec<u8>, &'static str> {
        let mut output = Vec::new();
        output.try_reserve_exact(self.tag_len).map_err(|_| "out of memory")?;
        let mut blocks = Vec::new();
        blocks.try_reserve_exact(self.blocks()).map_err(|_| "out of memory")?;
        blocks.resize(self.blocks(), ZERO_BLOCK);
        output.resize(self.tag_len, 0);

        let lane_len = self.segment_len * 4;
        let mut initial = self.initial_hash(inputs);
        let mut block_bytes = [0; 1024];
        for lane in 0..self.lanes {
            initial[68..].copy_from_slice(&(lane as u32).to_le_bytes());
            for index in 0..2 {
                initial[64..68].copy_from_slice(&(index as u32).to_le_bytes());
                variable_hash(&initial, &mut block_bytes);
                blocks[lane * lane_len + index] = std::array::from_fn(|i| {
                    u64::from_le_bytes(block_bytes[8 * i..8 * i + 8].try_into().unwrap())
                });
            }
        }

        for pass in 0..self.passes {
            for slice in 0..4 {
                for lane in 0..self.lanes {
                    self.fill_segment(&mut blocks, pass, slice, lane);
                }
            }
        }

        let mut final_block = ZERO_BLOCK;
        for lane in 0..self.lanes {
            xor_block(&mut final_block, &blocks[(lane + 1) * lane_len - 1]);
        }
        for (word, bytes) in final_block.iter().zip(block_bytes.chunks_exact_mut(8)) {
            bytes.copy_from_slice(&word.to_le_bytes());
        }
        variable_hash(&block_bytes, &mut output);
        for word in blocks.iter_mut().flatten().chain(final_block.iter_mut()) {
            unsafe { std::ptr::write_volatile(word, 0) };
        }
        for byte in block_bytes.iter_mut().chain(initial.iter_mut()) {
            unsafe { std::ptr::write_volatile(byte, 0) };
        }
        Ok(output)
    }

    fn initial_hash(&self, inputs: [&[u8]; 4]) -> [u8; 72] {
        let mut hash = Blake2b::new(64);
        for param in [self.lanes as u32, self.tag_len as u32, self.memory, self.passes, 0x13, 2] {
            hash.update(&param.to_le_bytes());
        }
        for part in inputs {
            hash.update(&(part.len() as u32).to_le_bytes());
            hash.update(part);
        }
        let mut initial = [0; 72];
        hash.finalize(&mut initial[..64]);
        initial
    }

    fn fill_segment(&self, blocks: &mut [Block], pass: u32, slice: usize, lane: usize) {
        let lane_len = self.segment_len * 4;
        let first_slice = pass == 0 && slice == 0;
        let independent = pass == 0 && slice < 2;
        let start = if first_slice { 2 } else { 0 };
        let mut addresses = ZERO_BLOCK;
        let mut address_input = ZERO_BLOCK;
        address_input[..6].copy_from_slice(&[
            u64::from(pass), lane as u64, slice as u64, self.blocks() as u64, u64::from(self.passes), 2,
        ]);

        for index in start..self.segment_len {
            let position = slice * self.segment_len + index;
            let current = lane * lane_len + position;
            let previous = lane * lane_len + (position + lane_len - 1) % lane_len;
            let random = if independent {
                if index == start || index % 128 == 0 {
                    address_input[6] += 1;
                    addresses = compress(&ZERO_BLOCK, &compress(&ZERO_BLOCK, &address_input));
                }
                addresses[index % 128]
            } else {
                blocks[previous][0]
            };
            let ref_lane = if first_slice { lane } else { (random >> 32) as usize % self.lanes };
            let base = if pass == 0 { slice * self.segment_len } else { lane_len - self.segment_len };
            let area = if ref_lane == lane { base + index - 1 } else { base - usize::from(index == 0) };
            let j1 = u64::from(random as u32);
            let squared = (j1 * j1) >> 32;
            let relative = area - 1 - ((area as u64 * squared) >> 32) as usize;
            let offset = if pass == 0 { 0 } else { (slice + 1) * self.segment_len % lane_len };
            let reference = ref_lane * lane_len + (offset + relative) % lane_len;
            let mut next = compress(&blocks[previous], &blocks[reference]);
            if pass != 0 {
                xor_block(&mut next, &blocks[current]);
            }
            blocks[current] = next;
        }
    }
}
