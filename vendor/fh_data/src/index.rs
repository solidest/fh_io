use crate::doc::View;
use crate::node::{NodeId, ValueTag, NO_KEY};

const EMPTY_SLOT: u32 = u32::MAX;
const FNV_OFFSET: u64 = 0xcbf29ce484222325;
const FNV_PRIME: u64 = 0x100000001b3;

#[inline]
fn fnv_key(bytes: &[u8]) -> u64 {
    let mut h = FNV_OFFSET;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(FNV_PRIME);
    }
    h
}

#[derive(Clone, Copy)]
struct Slot {
    hash: u64,
    node: u32,
}

/// Open-addressing FNV-1a hash index over an object's members.
pub struct ObjectIndex<'d> {
    view: View<'d>,
    slots: Vec<Slot>,
    mask: usize,
    members: usize,
}

impl<'d> ObjectIndex<'d> {
    fn build(view: View<'d>, object_id: NodeId) -> Option<ObjectIndex<'d>> {
        let object = *view.get_node(object_id)?;
        if object.tag() != ValueTag::Object {
            return None;
        }
        let members = object.child_count() as usize;
        if members == 0 {
            return Some(ObjectIndex {
                view,
                slots: Vec::new(),
                mask: 0,
                members: 0,
            });
        }
        let cap = members.saturating_mul(2).next_power_of_two().max(4);
        let mut slots = vec![
            Slot {
                hash: 0,
                node: EMPTY_SLOT
            };
            cap
        ];
        let mask = cap - 1;
        let mut c = object_id.checked_add(1)?;
        for _ in 0..members {
            let node = *view.get_node(c)?;
            let key = view.node_key_bytes(node).unwrap_or(&[]);
            let hash = fnv_key(key);
            let mut pos = (hash as usize) & mask;
            loop {
                if slots[pos].node == EMPTY_SLOT {
                    slots[pos] = Slot { hash, node: c };
                    break;
                }
                pos = (pos + 1) & mask;
            }
            c = c.checked_add(node.subtree_size())?;
        }
        Some(ObjectIndex {
            view,
            slots,
            mask,
            members,
        })
    }

    #[inline]
    pub fn get(&self, key: impl AsRef<[u8]>) -> Option<NodeId> {
        let key = key.as_ref();
        if self.slots.is_empty() {
            return None;
        }
        let hash = fnv_key(key);
        let mut pos = (hash as usize) & self.mask;
        loop {
            let slot = self.slots[pos];
            if slot.node == EMPTY_SLOT {
                return None;
            }
            if slot.hash == hash {
                let node = *self.view.get_node(slot.node)?;
                if let Some(k) = self.view.node_key_bytes(node) {
                    if k.len() == key.len() && k == key {
                        return Some(slot.node);
                    }
                }
            }
            pos = (pos + 1) & self.mask;
        }
    }

    #[inline]
    pub fn contains(&self, key: impl AsRef<[u8]>) -> bool {
        self.get(key).is_some()
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.members
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.members == 0
    }
}

/// Batch of object indexes for objects with at least `min_members` members.
pub struct ObjectIndexes<'d> {
    view: View<'d>,
    entries: Vec<(NodeId, ObjectIndex<'d>)>,
}

impl<'d> ObjectIndexes<'d> {
    pub(crate) fn build(view: View<'d>, min_members: usize) -> ObjectIndexes<'d> {
        let mut entries = Vec::new();
        let count = view.nodes.len();
        for id in 0..count {
            let node = view.nodes[id];
            if node.tag() == ValueTag::Object && node.child_count() as usize >= min_members {
                if let Some(idx) = ObjectIndex::build(view, id as NodeId) {
                    entries.push((id as NodeId, idx));
                }
            }
        }
        entries.sort_unstable_by_key(|(id, _)| *id);
        ObjectIndexes { view, entries }
    }

    /// Looks up `key` in `object`, using an index if one was built and falling
    /// back to linear search otherwise.
    pub fn get(&self, object: NodeId, key: impl AsRef<[u8]>) -> Option<NodeId> {
        let key = key.as_ref();
        if let Ok(pos) = self.entries.binary_search_by_key(&object, |(id, _)| *id) {
            return self.entries[pos].1.get(key);
        }
        self.view.find_key(object, key)
    }
}

pub(crate) fn build_object_index<'d>(view: View<'d>, node: NodeId) -> Option<ObjectIndex<'d>> {
    ObjectIndex::build(view, node)
}

// Keep NO_KEY referenced in this module's assertions.
const _: () = assert!(NO_KEY == u32::MAX);
