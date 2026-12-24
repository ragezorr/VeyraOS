//! Fixed-size, local-only menu messages on an inherited private datagram pair.
pub const FD_ENV: &str = "VEYRA_FILES_MENU_FD";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Action {
    NewFolder = 1,
    Rename = 2,
    ShowCopyProgress = 3,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Availability {
    pub generation: u64,
    pub create: bool,
    pub rename: bool,
    pub show_copy_progress: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Request {
    pub generation: u64,
    pub action: Action,
}

fn encode(tag: u8, value: u8, generation: u64) -> [u8; 12] {
    let mut bytes = [b'V', b'F', tag, value, 0, 0, 0, 0, 0, 0, 0, 0];
    bytes[4..].copy_from_slice(&generation.to_le_bytes());
    bytes
}

fn decode(bytes: &[u8], tag: u8) -> Option<(u8, u64)> {
    if bytes.len() != 12 || bytes[..3] != [b'V', b'F', tag] {
        return None;
    }
    let generation = u64::from_le_bytes(bytes[4..].try_into().ok()?);
    (generation != 0).then_some((bytes[3], generation))
}

impl Availability {
    pub fn encode(self) -> [u8; 12] {
        encode(
            1,
            u8::from(self.create)
                | (u8::from(self.rename) << 1)
                | (u8::from(self.show_copy_progress) << 2),
            self.generation,
        )
    }

    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let (value, generation) = decode(bytes, 1)?;
        (value <= 7).then_some(Self {
            generation,
            create: value & 1 != 0,
            rename: value & 2 != 0,
            show_copy_progress: value & 4 != 0,
        })
    }
}

impl Request {
    pub fn encode(self) -> [u8; 12] {
        encode(2, self.action as u8, self.generation)
    }

    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let (value, generation) = decode(bytes, 2)?;
        let action = match value {
            1 => Action::NewFolder,
            2 => Action::Rename,
            3 => Action::ShowCopyProgress,
            _ => return None,
        };
        Some(Self { generation, action })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_typed_packets_reject_cross_direction_truncation_and_unknown_values() {
        let a = Availability {
            generation: 256,
            create: true,
            rename: false,
            show_copy_progress: true,
        };
        let r = Request {
            generation: 256,
            action: Action::Rename,
        };
        assert_eq!(Availability::decode(&a.encode()), Some(a));
        assert_eq!(Request::decode(&r.encode()), Some(r));
        assert_eq!(Availability::decode(&r.encode()), None);
        assert_eq!(Request::decode(&r.encode()[..11]), None);
        assert_eq!(Request::decode(&encode(2, 4, 256)), None);
        assert_eq!(Availability::decode(&encode(1, 8, 256)), None);
        assert_eq!(Request::decode(&encode(2, 1, 0)), None);
    }
}
