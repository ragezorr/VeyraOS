// Rehearsal-only entry; never part of Choices, Plan, logs or worker.
// No Clone/Debug, fixed bounded storage (technical input capacity only).
use std::sync::atomic::{Ordering, compiler_fence};
pub struct Secret {
    bytes: [u8; 256],
    len: usize,
}
impl Default for Secret {
    fn default() -> Self {
        Self {
            bytes: [0; 256],
            len: 0,
        }
    }
}
pub fn wipe(bytes: &mut [u8]) {
    for b in bytes {
        unsafe { std::ptr::write_volatile(b, 0) }
    }
    compiler_fence(Ordering::SeqCst);
}
impl Secret {
    fn text(&self) -> &str {
        std::str::from_utf8(&self.bytes[..self.len]).expect("validated UTF-8")
    }
    pub fn bytes(&self) -> &[u8] { &self.bytes[..self.len] }
    pub fn count(&self) -> usize {
        self.text().chars().count()
    }
    pub fn matches(&self, other:&Self)->bool{let mut difference=self.len^other.len;for i in 0..self.bytes.len(){difference|=usize::from(self.bytes[i]^other.bytes[i]);}difference==0}
    pub fn clear(&mut self) {
        wipe(&mut self.bytes);
        self.len = 0;
    }
    pub fn push(&mut self, value: &str) -> bool {
        if value.is_empty()
            || value.chars().any(char::is_control)
            || self.len + value.len() > self.bytes.len()
        {
            return false;
        }
        let end = self.len + value.len();
        self.bytes[self.len..end].copy_from_slice(value.as_bytes());
        self.len = end;
        true
    }
    pub fn pop(&mut self) {
        if let Some((i, _)) = self.text().char_indices().next_back() {
            wipe(&mut self.bytes[i..self.len]);
            self.len = i;
        }
    }
    // Advisory score, not a password acceptance policy or claim of entropy.
    pub fn strength(&self) -> u8 {
        let n = self.count();
        if n == 0 {
            return 0;
        }
        let mut categories = 0u8;
        let mut count = 0usize;
        for (index, c) in self.text().char_indices() {
            categories |= if c.is_lowercase() {
                1
            } else if c.is_uppercase() {
                2
            } else if c.is_numeric() {
                4
            } else {
                8
            };
            if !self.text()[..index].chars().any(|old| old == c) {
                count += 1;
            }
        }
        if n < 6 || count <= 2 {
            1
        } else if n >= 12 && count >= 8 && categories.count_ones() >= 3 {
            3
        } else if n >= 8 && count >= 5 {
            2
        } else {
            1
        }
    }
}
impl Drop for Secret {
    fn drop(&mut self) {
        self.clear();
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn optional_and_strength_is_advisory() {
        let mut p = Secret::default();
        assert_eq!(p.strength(), 0);
        assert!(p.push("a"));
        assert_eq!(p.strength(), 1);
        p.clear();
        assert!(p.push("abcdefgh"));
        assert_eq!(p.strength(), 2);
        p.clear();
        assert!(p.push("Example-62!Xyz"));
        assert_eq!(p.strength(), 3);
        p.clear();
        assert!(p.bytes.iter().all(|b| *b == 0));
    }
    #[test]
    fn bounded_unicode() {
        let mut s = Secret::default();
        assert!(s.push("ї😊"));
        assert_eq!(s.count(), 2);
        s.pop();
        assert_eq!(s.count(), 1);
        assert!(!s.push("\n"));
        assert!(s.push(&"a".repeat(254)));
        assert!(!s.push("z"));
        s.clear();
        assert!(s.push("x"));
    }
}
