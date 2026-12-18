/// Node index within the flat pre-order node array. The root is always 0.
pub type NodeId = u32;

pub(crate) const NO_KEY: u32 = u32::MAX;

pub(crate) const TEXT_VALIDATED: u8 = 0x01;
pub(crate) const DATA_AUX: u8 = 0x02;
pub(crate) const KEY_AUX: u8 = 0x04;
pub(crate) const RESERVED_FLAGS: u8 = 0xF8;

/// Value kinds stored in memory. `Bool` is a single tag with `data` 0/1.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ValueTag {
    Null = 0,
    Bool = 1,
    Int = 2,
    Dec = 3,
    Text = 4,
    Bin = 5,
    Array = 6,
    Object = 7,
}

impl ValueTag {
    #[inline]
    pub(crate) const fn from_u8(v: u8) -> Option<ValueTag> {
        match v {
            0 => Some(ValueTag::Null),
            1 => Some(ValueTag::Bool),
            2 => Some(ValueTag::Int),
            3 => Some(ValueTag::Dec),
            4 => Some(ValueTag::Text),
            5 => Some(ValueTag::Bin),
            6 => Some(ValueTag::Array),
            7 => Some(ValueTag::Object),
            _ => None,
        }
    }

    #[inline]
    pub(crate) const fn is_container(self) -> bool {
        matches!(self, ValueTag::Array | ValueTag::Object)
    }
}

/// Compact 16-byte node.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub(crate) struct Node {
    pub(crate) data: u64,
    pub(crate) key: u32,
    pub(crate) tag: u8,
    pub(crate) flags: u8,
    pub(crate) _pad: u16,
}

const _: () = assert!(core::mem::size_of::<Node>() == 16);

impl Node {
    #[inline]
    pub(crate) const fn null() -> Node {
        Node {
            data: 0,
            key: NO_KEY,
            tag: ValueTag::Null as u8,
            flags: 0,
            _pad: 0,
        }
    }

    #[inline]
    pub(crate) const fn new_scalar(tag: ValueTag, data: u64, flags: u8) -> Node {
        Node {
            data,
            key: NO_KEY,
            tag: tag as u8,
            flags,
            _pad: 0,
        }
    }

    #[inline]
    pub(crate) const fn bool(v: bool) -> Node {
        Node::new_scalar(ValueTag::Bool, v as u64, 0)
    }

    #[inline]
    pub(crate) const fn int(v: i64) -> Node {
        Node::new_scalar(ValueTag::Int, v as u64, 0)
    }

    #[inline]
    pub(crate) const fn dec(v: f64) -> Node {
        Node::new_scalar(ValueTag::Dec, v.to_bits(), 0)
    }

    #[inline]
    pub(crate) const fn bytes_node(tag: ValueTag, off: u32, len: u32, flags: u8) -> Node {
        Node {
            data: (off as u64) | ((len as u64) << 32),
            key: NO_KEY,
            tag: tag as u8,
            flags,
            _pad: 0,
        }
    }

    #[inline]
    pub(crate) const fn container(tag: ValueTag, child_count: u32, subtree_size: u32) -> Node {
        Node {
            data: (child_count as u64) | ((subtree_size as u64) << 32),
            key: NO_KEY,
            tag: tag as u8,
            flags: 0,
            _pad: 0,
        }
    }

    #[inline(always)]
    pub(crate) fn tag(&self) -> ValueTag {
        ValueTag::from_u8(self.tag).unwrap_or(ValueTag::Null)
    }

    #[inline]
    pub(crate) fn off(&self) -> u32 {
        self.data as u32
    }

    #[inline]
    pub(crate) fn len(&self) -> u32 {
        (self.data >> 32) as u32
    }

    #[inline(always)]
    pub(crate) fn child_count(&self) -> u32 {
        if self.tag >= ValueTag::Array as u8 {
            self.data as u32
        } else {
            0
        }
    }

    #[inline(always)]
    pub(crate) fn subtree_size(&self) -> u32 {
        if self.tag >= ValueTag::Array as u8 {
            (self.data >> 32) as u32
        } else {
            1
        }
    }

    #[inline(always)]
    pub(crate) fn set_subtree_size(&mut self, s: u32) {
        let c = if self.tag >= ValueTag::Array as u8 {
            self.data as u32
        } else {
            0
        };
        self.data = (c as u64) | ((s as u64) << 32);
    }

    #[inline]
    pub(crate) fn set_container_counts(&mut self, c: u32, s: u32) {
        self.data = (c as u64) | ((s as u64) << 32);
    }
}

/// 8-byte key reference into a byte buffer.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct KeyRef {
    pub(crate) off: u32,
    pub(crate) len: u32,
}

const _: () = assert!(core::mem::size_of::<KeyRef>() == 8);

impl KeyRef {
    #[inline]
    pub(crate) const fn new(off: u32, len: u32) -> KeyRef {
        KeyRef { off, len }
    }
}
