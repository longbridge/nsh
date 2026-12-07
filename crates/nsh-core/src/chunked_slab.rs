//! A slab stored in fixed-size chunks.
//!
//! The core keeps a record per node in a slab. A `Vec`-backed slab doubles
//! when it is full, so a tree of 33,000 nodes held 65,536 slots, half of
//! them empty, and each record is hundreds of bytes. This one grows a
//! chunk at a time: at most one partly used chunk, and nothing moves when
//! it grows. Keys and the order they are reused in are a `slab::Slab`'s:
//! the last removed key is the next one handed out.

const SHIFT: usize = 8;
const CHUNK: usize = 1 << SHIFT;
const MASK: usize = CHUNK - 1;

enum Entry<T> {
    Vacant(usize),
    Occupied(T),
}

pub(crate) struct Slab<T> {
    chunks: Vec<Box<[Entry<T>]>>,
    /// Slots handed out so far, occupied or vacant: the rest of the last
    /// chunk is not initialized as entries yet.
    used: usize,
    len: usize,
    /// The first vacant slot, or `used` when none is.
    next: usize,
}

impl<T> Default for Slab<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> Slab<T> {
    pub(crate) const fn new() -> Self {
        Slab {
            chunks: Vec::new(),
            used: 0,
            len: 0,
            next: 0,
        }
    }

    /// Like [`Slab::new`]: chunks are allocated as entries are inserted.
    pub(crate) fn with_capacity(_capacity: usize) -> Self {
        Self::new()
    }

    pub(crate) fn len(&self) -> usize {
        self.len
    }

    /// Slots allocated: a multiple of the chunk size.
    #[cfg(test)]
    pub(crate) fn capacity(&self) -> usize {
        self.chunks.len() * CHUNK
    }

    fn entry(&self, key: usize) -> Option<&Entry<T>> {
        if key >= self.used {
            return None;
        }
        Some(&self.chunks[key >> SHIFT][key & MASK])
    }

    fn entry_mut(&mut self, key: usize) -> Option<&mut Entry<T>> {
        if key >= self.used {
            return None;
        }
        Some(&mut self.chunks[key >> SHIFT][key & MASK])
    }

    pub(crate) fn get(&self, key: usize) -> Option<&T> {
        match self.entry(key) {
            Some(Entry::Occupied(value)) => Some(value),
            _ => None,
        }
    }

    pub(crate) fn get_mut(&mut self, key: usize) -> Option<&mut T> {
        match self.entry_mut(key) {
            Some(Entry::Occupied(value)) => Some(value),
            _ => None,
        }
    }

    pub(crate) fn contains(&self, key: usize) -> bool {
        self.get(key).is_some()
    }

    /// The key the next [`Slab::insert`] returns.
    #[cfg(test)]
    pub(crate) fn vacant_key(&self) -> usize {
        self.next
    }

    pub(crate) fn insert(&mut self, value: T) -> usize {
        let key = self.next;
        if key == self.used {
            if key >> SHIFT == self.chunks.len() {
                let mut chunk = Vec::with_capacity(CHUNK);
                // Entries are made as slots are handed out; the chunk is
                // filled with vacant ones so it is a boxed slice of its size.
                chunk.resize_with(CHUNK, || Entry::Vacant(usize::MAX));
                self.chunks.push(chunk.into_boxed_slice());
            }
            self.chunks[key >> SHIFT][key & MASK] = Entry::Occupied(value);
            self.used += 1;
            self.next = self.used;
        } else {
            let slot = &mut self.chunks[key >> SHIFT][key & MASK];
            let Entry::Vacant(next) = *slot else {
                unreachable!("a vacant slot");
            };
            *slot = Entry::Occupied(value);
            self.next = next;
        }
        self.len += 1;
        key
    }

    pub(crate) fn try_remove(&mut self, key: usize) -> Option<T> {
        let next = self.next;
        let slot = self.entry_mut(key)?;
        if !matches!(slot, Entry::Occupied(_)) {
            return None;
        }
        let Entry::Occupied(value) = std::mem::replace(slot, Entry::Vacant(next)) else {
            unreachable!()
        };
        self.next = key;
        self.len -= 1;
        Some(value)
    }

    pub(crate) fn remove(&mut self, key: usize) -> T {
        self.try_remove(key).expect("invalid key")
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = (usize, &T)> {
        self.chunks
            .iter()
            .flat_map(|chunk| chunk.iter())
            .take(self.used)
            .enumerate()
            .filter_map(|(key, entry)| match entry {
                Entry::Occupied(value) => Some((key, value)),
                Entry::Vacant(_) => None,
            })
    }

    pub(crate) fn iter_mut(&mut self) -> impl Iterator<Item = (usize, &mut T)> {
        let used = self.used;
        self.chunks
            .iter_mut()
            .flat_map(|chunk| chunk.iter_mut())
            .take(used)
            .enumerate()
            .filter_map(|(key, entry)| match entry {
                Entry::Occupied(value) => Some((key, value)),
                Entry::Vacant(_) => None,
            })
    }
}

impl<T> std::ops::Index<usize> for Slab<T> {
    type Output = T;

    fn index(&self, key: usize) -> &T {
        self.get(key).expect("invalid key")
    }
}

impl<T> std::ops::IndexMut<usize> for Slab<T> {
    fn index_mut(&mut self, key: usize) -> &mut T {
        self.get_mut(key).expect("invalid key")
    }
}

#[cfg(test)]
mod tests {
    use super::Slab;

    #[test]
    fn reuses_keys_like_slab() {
        let mut ours = Slab::new();
        let mut theirs = slab::Slab::new();
        let mut keys = Vec::new();
        for i in 0..1000usize {
            let a = ours.insert(i);
            assert_eq!(a, theirs.insert(i));
            keys.push(a);
            if i % 3 == 0 {
                let k = keys.remove(keys.len() / 2);
                assert_eq!(ours.remove(k), theirs.remove(k));
            }
            assert_eq!(ours.len(), theirs.len());
            assert_eq!(ours.vacant_key(), theirs.vacant_key());
        }
        let a: Vec<_> = ours.iter().map(|(k, v)| (k, *v)).collect();
        let b: Vec<_> = theirs.iter().map(|(k, v)| (k, *v)).collect();
        assert_eq!(a, b);
        assert!(ours.get(5000).is_none());
        assert!(ours.try_remove(keys[0]).is_some());
        assert!(ours.try_remove(keys[0]).is_none());
    }
}
