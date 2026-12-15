//! Compact binary files: unsigned LEB128 varints, sorted id lists as gaps.

pub struct W(pub Vec<u8>);
impl W {
    pub fn new(magic: &[u8; 4]) -> W {
        W(magic.to_vec())
    }
    pub fn u(&mut self, mut v: u64) {
        loop {
            let b = (v & 0x7f) as u8;
            v >>= 7;
            if v == 0 {
                self.0.push(b);
                return;
            }
            self.0.push(b | 0x80);
        }
    }
    pub fn s(&mut self, s: &str) {
        self.u(s.len() as u64);
        self.0.extend_from_slice(s.as_bytes());
    }
    pub fn byte(&mut self, b: u8) {
        self.0.push(b);
    }
    /// strictly increasing list: length, first value, then gaps
    pub fn sorted(&mut self, v: &[u32]) {
        self.u(v.len() as u64);
        let mut prev = 0u32;
        for (i, &x) in v.iter().enumerate() {
            self.u(if i == 0 { x } else { x - prev - 1 } as u64);
            prev = x;
        }
    }
}

pub struct R<'a> {
    b: &'a [u8],
    pub p: usize,
}
impl<'a> R<'a> {
    pub fn new(b: &'a [u8], magic: &[u8; 4]) -> R<'a> {
        assert_eq!(&b[..4], magic, "wrong file type");
        R { b, p: 4 }
    }
    pub fn u(&mut self) -> u64 {
        let (mut v, mut sh) = (0u64, 0);
        loop {
            let c = self.b[self.p];
            self.p += 1;
            v |= ((c & 0x7f) as u64) << sh;
            if c & 0x80 == 0 {
                return v;
            }
            sh += 7;
        }
    }
    pub fn s(&mut self) -> &'a str {
        let n = self.u() as usize;
        let s = std::str::from_utf8(&self.b[self.p..self.p + n]).unwrap();
        self.p += n;
        s
    }
    pub fn byte(&mut self) -> u8 {
        self.p += 1;
        self.b[self.p - 1]
    }
    pub fn sorted(&mut self) -> Vec<u32> {
        let n = self.u() as usize;
        let mut v = Vec::with_capacity(n);
        let mut prev = 0u32;
        for i in 0..n {
            let g = self.u() as u32;
            prev = if i == 0 { g } else { prev + g + 1 };
            v.push(prev);
        }
        v
    }
}
