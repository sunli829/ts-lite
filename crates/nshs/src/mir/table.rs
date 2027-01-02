//! The parts of a compiled program as they are kept: in bytes, those of a
//! file mapped into memory when the program is loaded from one, and decoded
//! where they are used. A large program has tens of thousands of functions,
//! of which one run uses few.

use std::{
    alloc::Layout,
    cell::RefCell,
    fmt,
    ops::{Index, Range},
    sync::{
        atomic::{AtomicPtr, Ordering},
        Arc, Mutex, PoisonError,
    },
};

use serde::{de, de::DeserializeOwned, Deserialize, Deserializer, Serialize, Serializer};

use crate::{
    mem::Zeroed,
    mir::{
        codec::{decode, encode, ALIGNED},
        items::Room,
    },
};

/// Bytes shared by what is kept in them.
#[derive(Clone)]
pub struct Bytes {
    at: *const u8,
    len: usize,
    /// What owns them.
    _owner: Arc<dyn std::any::Any + Send + Sync>,
}

// SAFETY: the bytes are only read, and stay where they are as long as their
// owner, which any thread may hold.
unsafe impl Send for Bytes {}
// SAFETY: as above.
unsafe impl Sync for Bytes {}

impl Bytes {
    /// The bytes that `owner` gives.
    ///
    /// # Safety
    ///
    /// They must stay where and as they are until `owner` is dropped.
    pub unsafe fn of<T: AsRef<[u8]> + Send + Sync + 'static>(owner: T) -> Self {
        let owner = Arc::new(owner);
        let bytes: &[u8] = (*owner).as_ref();
        Self {
            at: bytes.as_ptr(),
            len: bytes.len(),
            _owner: owner,
        }
    }

    /// Those of a part of these.
    pub fn slice(&self, range: Range<usize>) -> Self {
        let part = &self[range];
        Self {
            at: part.as_ptr(),
            len: part.len(),
            _owner: self._owner.clone(),
        }
    }
}

impl From<&[u8]> for Bytes {
    fn from(bytes: &[u8]) -> Self {
        bytes.to_vec().into()
    }
}

impl From<Vec<u8>> for Bytes {
    fn from(bytes: Vec<u8>) -> Self {
        // SAFETY: nothing changes the vector, which its owner keeps.
        unsafe { Self::of(bytes.into_boxed_slice()) }
    }
}

impl std::ops::Deref for Bytes {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        // SAFETY: see `Bytes::of`.
        unsafe { std::slice::from_raw_parts(self.at, self.len) }
    }
}

impl fmt::Debug for Bytes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} bytes", self.len)
    }
}

thread_local! {
    /// The bytes a value is being decoded from ([`decode_shared`]).
    static SOURCE: RefCell<Option<Bytes>> = const { RefCell::new(None) };
}

/// [`decode`] of a value that may keep parts of `input` as they are.
pub fn decode_shared<T: DeserializeOwned>(
    input: &Bytes,
) -> Result<(T, usize), crate::mir::codec::BinError> {
    let before = SOURCE.replace(Some(input.clone()));
    let done = decode(input).map(|(value, rest)| (value, rest.len()));
    SOURCE.set(before);
    done
}

/// `part` of the bytes being decoded, shared if they are.
fn shared(part: &[u8]) -> Bytes {
    SOURCE.with_borrow(|source| {
        if let Some(source) = source {
            let all = source.as_ptr_range();
            let at = part.as_ptr_range();
            if all.start <= at.start && at.end <= all.end {
                let start = at.start as usize - all.start as usize;
                return source.slice(start..start + part.len());
            }
        }
        part.to_vec().into()
    })
}

impl Serialize for Bytes {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_bytes(self)
    }
}

impl<'de> Deserialize<'de> for Bytes {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Visitor;
        impl de::Visitor<'_> for Visitor {
            type Value = Bytes;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("bytes")
            }
            fn visit_bytes<E: de::Error>(self, v: &[u8]) -> Result<Bytes, E> {
                Ok(shared(v))
            }
        }
        d.deserialize_bytes(Visitor)
    }
}

/// Numbers of 32 bits, read where they are kept (native code reads them
/// there too).
#[derive(Clone)]
pub struct Words(Bytes);

impl Words {
    pub fn new(words: Vec<u32>) -> Self {
        struct Owner(Vec<u32>);
        impl AsRef<[u8]> for Owner {
            fn as_ref(&self) -> &[u8] {
                // SAFETY: any initialized memory is bytes.
                unsafe {
                    std::slice::from_raw_parts(self.0.as_ptr().cast(), size_of_val(&self.0[..]))
                }
            }
        }
        // SAFETY: nothing changes the vector, which its owner keeps.
        Self(unsafe { Bytes::of(Owner(words)) })
    }
}

impl Default for Words {
    fn default() -> Self {
        Self::new(Vec::new())
    }
}

impl std::ops::Deref for Words {
    type Target = [u32];
    #[inline]
    fn deref(&self) -> &[u32] {
        // SAFETY: they are aligned (made of words, or checked when read),
        // and any bytes are words.
        unsafe { std::slice::from_raw_parts(self.0.at.cast(), self.0.len / 4) }
    }
}

impl PartialEq for Words {
    fn eq(&self, other: &Self) -> bool {
        self[..] == other[..]
    }
}

impl fmt::Debug for Words {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self[..].fmt(f)
    }
}

// (As the machine has them: a program is read by the build that wrote it.)
impl Serialize for Words {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_newtype_struct(ALIGNED, &self.0)
    }
}

impl<'de> Deserialize<'de> for Words {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Visitor;
        impl<'de> de::Visitor<'de> for Visitor {
            type Value = Bytes;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("words")
            }
            fn visit_newtype_struct<D: Deserializer<'de>>(self, d: D) -> Result<Bytes, D::Error> {
                Bytes::deserialize(d)
            }
        }
        let bytes = d.deserialize_newtype_struct(ALIGNED, Visitor)?;
        if bytes.len() % 4 != 0 {
            return Err(de::Error::custom("words of odd length"));
        }
        if (bytes.at as usize).is_multiple_of(align_of::<u32>()) {
            return Ok(Self(bytes));
        }
        // (Bytes that were not given at an aligned address.)
        let (words, _) = bytes.as_chunks::<4>();
        Ok(Self::new(
            words.iter().map(|w| u32::from_ne_bytes(*w)).collect(),
        ))
    }
}

/// Lists of numbers, by index.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Lists {
    /// Where each ends in `items` (it starts where the one before it ends).
    ends: Words,
    items: Words,
}

impl Lists {
    pub fn new<L: AsRef<[u32]>>(lists: impl IntoIterator<Item = L>) -> Self {
        let mut ends = Vec::new();
        let mut items = Vec::new();
        for l in lists {
            items.extend_from_slice(l.as_ref());
            ends.push(u32::try_from(items.len()).expect("fewer items"));
        }
        Self {
            ends: Words::new(ends),
            items: Words::new(items),
        }
    }

    pub fn len(&self) -> usize {
        self.ends.len()
    }

    pub fn is_empty(&self) -> bool {
        self.ends.is_empty()
    }

    pub fn get(&self, i: usize) -> Option<&[u32]> {
        (i < self.len()).then(|| &self.items[range(&self.ends, i)])
    }

    pub fn iter(&self) -> impl ExactSizeIterator<Item = &[u32]> + DoubleEndedIterator {
        (0..self.len()).map(|i| &self[i])
    }
}

impl Index<usize> for Lists {
    type Output = [u32];
    fn index(&self, i: usize) -> &[u32] {
        &self.items[range(&self.ends, i)]
    }
}

/// Where item `i` is when each starts where the one before it ends.
fn range(ends: &[u32], i: usize) -> Range<usize> {
    let start = i.checked_sub(1).map_or(0, |before| ends[before]);
    start as usize..ends[i] as usize
}

/// Strings, by index. What is read is what [`Texts::new`] made, as the rest of
/// a program is: it is not checked again (each string of a program is read
/// when it starts).
#[derive(Clone, Serialize, Deserialize)]
pub struct Texts {
    ends: Words,
    bytes: Bytes,
}

impl Texts {
    pub fn new<S: AsRef<str>>(texts: impl IntoIterator<Item = S>) -> Self {
        let mut ends = Vec::new();
        let mut bytes = Vec::new();
        for t in texts {
            bytes.extend_from_slice(t.as_ref().as_bytes());
            ends.push(u32::try_from(bytes.len()).expect("less text"));
        }
        Self {
            ends: Words::new(ends),
            bytes: bytes.into(),
        }
    }

    pub fn len(&self) -> usize {
        self.ends.len()
    }

    pub fn is_empty(&self) -> bool {
        self.ends.is_empty()
    }

    pub fn get(&self, i: usize) -> Option<&str> {
        (i < self.len()).then(|| &self[i])
    }

    pub fn iter(&self) -> impl ExactSizeIterator<Item = &str> {
        (0..self.len()).map(|i| &self[i])
    }
}

impl Default for Texts {
    fn default() -> Self {
        Self::new::<&str>([])
    }
}

impl Index<usize> for Texts {
    type Output = str;
    fn index(&self, i: usize) -> &str {
        let text = &self.bytes[range(&self.ends, i)];
        debug_assert!(std::str::from_utf8(text).is_ok());
        // SAFETY: `new` was given strings, and `ends` are where they end.
        unsafe { std::str::from_utf8_unchecked(text) }
    }
}

impl PartialEq for Texts {
    fn eq(&self, other: &Self) -> bool {
        self.ends == other.ends && self.bytes[..] == other.bytes[..]
    }
}

impl fmt::Debug for Texts {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}

const BLOCK: usize = 64;

type Block<T> = [AtomicPtr<T>; BLOCK];

/// The items a [`Table`] decoded so far, [`BLOCK`] in each block (null: none
/// of them, or not that one). Most items of a program are never used.
struct Decoded<T> {
    blocks: Zeroed<AtomicPtr<Block<T>>>,
    /// Where blocks and items are, with what these have ([`Items`]).
    ///
    /// [`Items`]: crate::mir::items::Items
    room: Mutex<Room>,
}

impl<T> Decoded<T> {
    /// For a table of `n` items.
    fn new(n: usize) -> Self {
        Self {
            blocks: Zeroed::new(n.div_ceil(BLOCK)),
            room: Mutex::default(),
        }
    }

    #[inline]
    fn get(&self, i: usize, block: &AtomicPtr<Block<T>>) -> Option<&T> {
        // SAFETY: the pointers are of a block and an item in the room, both
        // whole when the pointer is there, and dropped by `forget` only.
        unsafe {
            let block = block.load(Ordering::Acquire).as_ref()?;
            block[i % BLOCK].load(Ordering::Acquire).as_ref()
        }
    }

    /// Item `i`, which `make` makes unless another thread was faster.
    fn fill(&self, i: usize, block: &AtomicPtr<Block<T>>, make: impl FnOnce() -> T) -> &T {
        let mut room = self.room.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(item) = self.get(i, block) {
            return item;
        }
        // SAFETY: new memory of the room for each, written before anything
        // sees it; `forget` drops the item before the room.
        unsafe {
            let item = room.within(make);
            let at = room.take(Layout::new::<T>()).cast::<T>();
            at.write(item);
            let mut items = block.load(Ordering::Acquire);
            if items.is_null() {
                items = room.take(Layout::new::<Block<T>>()).cast().as_ptr();
                items.write(std::array::from_fn(|_| AtomicPtr::default()));
                block.store(items, Ordering::Release);
            }
            (*items)[i % BLOCK].store(at.as_ptr(), Ordering::Release);
            at.as_ref()
        }
    }

    fn forget(&mut self) {
        for block in self.blocks.iter_mut() {
            let block = std::mem::replace(block.get_mut(), std::ptr::null_mut());
            // SAFETY: see `Decoded::get`; nothing else has them.
            let Some(items) = (unsafe { block.as_mut() }) else {
                continue;
            };
            for item in items {
                let item = *item.get_mut();
                if !item.is_null() {
                    // SAFETY: as above.
                    unsafe { item.drop_in_place() };
                }
            }
        }
        *self.room.get_mut().unwrap_or_else(PoisonError::into_inner) = Room::default();
    }
}

/// Items kept encoded: each is decoded when it is first used, and kept.
#[derive(Serialize)]
#[serde(bound = "")]
pub struct Table<T> {
    ends: Words,
    bytes: Bytes,
    #[serde(skip)]
    decoded: Decoded<T>,
}

// SAFETY: items are made and dropped by any thread, and shared by all.
unsafe impl<T: Send + Sync> Send for Table<T> {}
// SAFETY: as above.
unsafe impl<T: Send + Sync> Sync for Table<T> {}

impl<T: Serialize> Table<T> {
    pub fn new(items: &[T]) -> Self
    where
        T: Sync,
    {
        let parts = crate::mir::par::map(items, |_, item| {
            let mut bytes = Vec::new();
            encode(item, &mut bytes).expect("an item is encoded");
            bytes
        });
        let mut ends = Vec::with_capacity(parts.len());
        let mut bytes = Vec::with_capacity(parts.iter().map(Vec::len).sum());
        for part in parts {
            bytes.extend(part);
            ends.push(u32::try_from(bytes.len()).expect("a smaller program"));
        }
        Self::of(Words::new(ends), bytes.into())
    }
}

impl<T> Table<T> {
    fn of(ends: Words, bytes: Bytes) -> Self {
        let decoded = Decoded::new(ends.len());
        Self {
            ends,
            bytes,
            decoded,
        }
    }

    pub fn len(&self) -> usize {
        self.ends.len()
    }

    pub fn is_empty(&self) -> bool {
        self.ends.is_empty()
    }

    /// Whether something is decoded.
    #[cfg(test)]
    pub fn has_decoded(&self) -> bool {
        let block = |b: &AtomicPtr<Block<T>>| !b.load(Ordering::Acquire).is_null();
        self.decoded.blocks.iter().any(block)
    }

    /// Drops what was decoded: the items used again are decoded again.
    pub fn forget(&mut self) {
        self.decoded.forget();
    }
}

impl<T: DeserializeOwned> Table<T> {
    /// Decodes item `i`, which is not kept.
    pub fn unpack(&self, i: usize) -> T {
        let bytes = &self.bytes[range(&self.ends, i)];
        decode(bytes).expect("an encoded item").0
    }

    /// Decodes every item; none is kept.
    pub fn unpack_all(&self) -> impl ExactSizeIterator<Item = T> + '_ {
        (0..self.len()).map(|i| self.unpack(i))
    }

    #[inline]
    pub fn get(&self, i: usize) -> Option<&T> {
        (i < self.len()).then(|| &self[i])
    }

    /// Item `i`.
    ///
    /// # Safety
    ///
    /// There must be one.
    #[inline]
    pub unsafe fn get_unchecked(&self, i: usize) -> &T {
        // SAFETY: guaranteed by the caller.
        self.item(i, unsafe { self.decoded.blocks.get_unchecked(i / BLOCK) })
    }

    #[inline]
    fn item<'t>(&'t self, i: usize, block: &'t AtomicPtr<Block<T>>) -> &'t T {
        match self.decoded.get(i, block) {
            Some(item) => item,
            None => self.decode(i, block),
        }
    }

    #[cold]
    fn decode<'t>(&'t self, i: usize, block: &'t AtomicPtr<Block<T>>) -> &'t T {
        self.decoded.fill(i, block, || self.unpack(i))
    }
}

impl<T: DeserializeOwned> Index<usize> for Table<T> {
    type Output = T;
    #[inline]
    fn index(&self, i: usize) -> &T {
        assert!(i < self.len(), "no item {i} of {}", self.len());
        self.item(i, &self.decoded.blocks[i / BLOCK])
    }
}

impl<T> Drop for Table<T> {
    fn drop(&mut self) {
        self.forget();
    }
}

impl<'de, T> Deserialize<'de> for Table<T> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let (ends, bytes) = <(Words, Bytes)>::deserialize(d)?;
        Ok(Self::of(ends, bytes))
    }
}

impl<T> Clone for Table<T> {
    fn clone(&self) -> Self {
        Self::of(self.ends.clone(), self.bytes.clone())
    }
}

impl<T> Default for Table<T> {
    fn default() -> Self {
        Self::of(Words::default(), Vec::new().into())
    }
}

impl<T> PartialEq for Table<T> {
    fn eq(&self, other: &Self) -> bool {
        self.ends == other.ends && self.bytes[..] == other.bytes[..]
    }
}

impl<T: DeserializeOwned + fmt::Debug> fmt::Debug for Table<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.unpack_all()).finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type All = (u8, Table<(String, u32)>, Words, Lists, Texts);

    fn all() -> All {
        let items: Vec<_> = (0..300u32).map(|i| (format!("item {i}"), i * 7)).collect();
        (
            1,
            Table::new(&items),
            Words::new(vec![1, u32::MAX, 3]),
            Lists::new([&[1, 2][..], &[], &[3]]),
            Texts::new(["a", "", "\u{e9}t\u{e9}"]),
        )
    }

    fn check(all: &All) {
        assert_eq!(all.1.len(), 300);
        assert_eq!(all.1[299], ("item 299".to_string(), 299 * 7));
        assert!(std::ptr::eq(&all.1[5], &all.1[5]));
        assert_eq!(all.1.unpack_all().filter(|i| i.1 % 2 == 0).count(), 150);
        assert_eq!(all.2[..], [1, u32::MAX, 3]);
        assert_eq!(all.3.iter().collect::<Vec<_>>(), [&[1, 2][..], &[], &[3]]);
        assert_eq!(all.3.get(3), None);
        assert_eq!(all.4.iter().collect::<Vec<_>>(), ["a", "", "\u{e9}t\u{e9}"]);
    }

    #[test]
    fn what_was_forgotten_is_decoded_again() {
        let mut table = all().1;
        let before = table[7].clone();
        table.forget();
        assert_eq!(table[7], before);
        assert_eq!(table.get(300), None);
        table.forget();
        table.forget();
        assert_eq!(table[299].1, 299 * 7);
    }

    #[test]
    fn reads_what_was_written_wherever_it_is() {
        let made = all();
        check(&made);
        let mut bytes = Vec::new();
        encode(&made, &mut bytes).unwrap();
        for shift in 0..5 {
            let mut moved = vec![0; shift];
            moved.extend(&bytes);
            let moved = Bytes::from(moved);
            let (read, rest) = decode_shared::<All>(&moved.slice(shift..moved.len())).unwrap();
            assert_eq!(rest, 0);
            assert_eq!(read, made);
            check(&read);
            // (Bytes are shared, and words where they are aligned.)
            let within = |at: *const u8| moved.as_ptr_range().contains(&at);
            assert!(within(read.1.bytes.as_ptr()));
            assert_eq!(within(read.2.as_ptr().cast()), shift % 4 == 0);
            drop(moved);
            check(&read);
        }
        let (read, _) = decode::<All>(&bytes).unwrap();
        assert_eq!(read, made);
    }
}
