//! Decoded images in memory (L4 of `docs/dev/image-loading-design.md`):
//! caches of decoded entries that share one [`Budget`] per process.
//!
//! An entry costs what it holds: its pixels, its GPU copies
//! ([`MemoryCache::add_cost`]) and, for a variant (a baked effect, a
//! smaller decode), an entry of its own. A view showing an entry holds a
//! [`Lease`] on it: leased entries are in use, counted and never evicted.
//! The others form one least-recently-used order across every cache of the
//! budget, and go oldest first whenever the budget's total is over its
//! limit, so the images that scrolled away go before anything on screen.
//! An entry larger than the whole budget is still shown while leased, and
//! goes the moment its last lease does.
//!
//! Entries not in use that only closed windows showed can also rest
//! ([`Budget::rest`]): they stay, and a cache that knows how
//! ([`MemoryCache::rest_with`]) lets the system take their memory back when
//! it runs short.
//!
//! Entries are evicted on the thread that pushed the budget over its limit;
//! a cache that must release its values somewhere else (a GPU texture on
//! the render thread) does it from its `on_evict` hook.

use std::{
    collections::{BTreeMap, HashMap, HashSet, hash_map},
    hash::Hash,
    sync::{
        Arc, LazyLock, Mutex, OnceLock, Weak,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
};

use crate::{
    ResizeMode,
    geometry::{Points, Size},
};

/// The byte budget the decoded images of a process share.
pub struct Budget {
    limit: AtomicUsize,
    used: AtomicUsize,
    /// Orders uses across the budget's caches.
    clock: AtomicU64,
    caches: Mutex<Vec<Weak<dyn Evict>>>,
    /// Bytes evicted since the allocator last gave memory back.
    evicted: AtomicUsize,
    /// The windows closed so far ([`Budget::window_closed`]).
    closed: Mutex<HashSet<isize>>,
}

/// Evicted bytes after which the allocator gives freed memory back
/// ([`give_back`]).
const GIVE_BACK_AFTER: usize = 64 << 20;

/// Has the allocator return the memory freed to the system, where it keeps
/// it: glibc holds freed heap pages in resident memory, and Apple's
/// libmalloc retains freed magazine and large-cache pages in `phys_footprint`
/// until pressure relief advises the kernel (`MADV_FREE_REUSABLE`) or unmaps
/// them.
fn give_back() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: `malloc_trim` releases only memory that is free.
    unsafe {
        libc::malloc_trim(0);
    }
    #[cfg(target_vendor = "apple")]
    {
        // libSystem `<malloc/malloc.h>` (macOS 10.7+, iOS 4.3+).
        unsafe extern "C" {
            fn malloc_zone_pressure_relief(zone: *mut std::ffi::c_void, goal: usize) -> usize;
        }
        // SAFETY: Passing a null `zone` asks libSystem to relieve all malloc
        // zones and `goal = 0` requests maximal relief; it only releases free
        // pages and caches and is thread-safe.
        unsafe {
            malloc_zone_pressure_relief(std::ptr::null_mut(), 0);
        }
    }
}

impl std::fmt::Debug for Budget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Budget")
            .field("limit", &self.limit())
            .field("used", &self.used())
            .finish()
    }
}

/// The process's budget, [`default_budget`] bytes.
pub fn budget() -> &'static Arc<Budget> {
    static BUDGET: LazyLock<Arc<Budget>> = LazyLock::new(|| Budget::new(default_budget()));
    &BUDGET
}

/// The budget of decoded images by default: on desktops a sixteenth of the
/// memory, at most 256 MiB; on phones an eighth, at most 128 MiB.
pub fn default_budget() -> usize {
    let (share, cap): (u64, u64) = if cfg!(any(target_os = "ios", target_os = "android")) {
        (8, 128 << 20)
    } else {
        (16, 256 << 20)
    };
    let memory = physical_memory().unwrap_or(cap * share);
    (memory / share).min(cap) as usize
}

/// The machine's memory in bytes, where it can be read.
fn physical_memory() -> Option<u64> {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        let info = std::fs::read_to_string("/proc/meminfo").ok()?;
        let line = info.lines().find(|l| l.starts_with("MemTotal:"))?;
        let kib: u64 = line.split_whitespace().nth(1)?.parse().ok()?;
        Some(kib * 1024)
    }
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    {
        let mut bytes: u64 = 0;
        let mut len = std::mem::size_of::<u64>();
        // SAFETY: `hw.memsize` is a 64-bit integer, written into `bytes`.
        let ok = unsafe {
            libc::sysctlbyname(
                c"hw.memsize".as_ptr(),
                (&raw mut bytes).cast(),
                &raw mut len,
                std::ptr::null_mut(),
                0,
            )
        } == 0;
        ok.then_some(bytes)
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
        // SAFETY: a zeroed MEMORYSTATUSEX is valid; `dwLength` says its size,
        // as the call requires.
        let mut status: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
        status.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
        // SAFETY: `status` is a live MEMORYSTATUSEX of the size it says.
        let ok = unsafe { GlobalMemoryStatusEx(&mut status) } != 0;
        ok.then_some(status.ullTotalPhys)
    }
    #[cfg(not(any(
        target_os = "linux",
        target_os = "android",
        target_os = "macos",
        target_os = "ios",
        windows
    )))]
    {
        None
    }
}

impl Budget {
    /// A budget of `limit` bytes.
    pub fn new(limit: usize) -> Arc<Self> {
        Arc::new(Budget {
            limit: AtomicUsize::new(limit),
            used: AtomicUsize::new(0),
            clock: AtomicU64::new(0),
            caches: Mutex::default(),
            evicted: AtomicUsize::new(0),
            closed: Mutex::default(),
        })
    }

    /// Its limit in bytes.
    pub fn limit(&self) -> usize {
        self.limit.load(Ordering::Relaxed)
    }

    /// Sets its limit, evicting what no longer fits.
    pub fn set_limit(&self, limit: usize) {
        self.limit.store(limit, Ordering::Relaxed);
        self.enforce();
    }

    /// What its entries cost now, in bytes (leased ones included).
    pub fn used(&self) -> usize {
        self.used.load(Ordering::Relaxed)
    }

    /// Drops every entry not in use, in all its caches (memory pressure).
    pub fn clear(&self) {
        for cache in self.caches() {
            cache.clear();
        }
        self.evicted.store(0, Ordering::Relaxed);
        give_back();
    }

    /// Notes that `window` ([`Lease::shown_in`]) closed: what only it showed
    /// goes with the next [`Budget::rest`]. The id is not used again.
    #[doc(hidden)]
    pub fn window_closed(&self, window: isize) {
        self.closed().insert(window);
    }

    /// Rests the entries not in use that only windows closed since showed,
    /// in the caches that can ([`MemoryCache::rest_with`]). A cache is locked
    /// for one entry at a time, so a thread that shows an image meanwhile
    /// hardly waits.
    #[doc(hidden)]
    pub fn rest(&self) {
        for cache in self.caches() {
            cache.rest();
        }
    }

    fn all_closed(&self, windows: &[isize]) -> bool {
        let closed = self.closed();
        windows.iter().all(|w| closed.contains(w))
    }

    fn closed(&self) -> std::sync::MutexGuard<'_, HashSet<isize>> {
        self.closed.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn tick(&self) -> u64 {
        self.clock.fetch_add(1, Ordering::Relaxed) + 1
    }

    fn caches(&self) -> Vec<Arc<dyn Evict>> {
        let mut caches = self.caches.lock().unwrap_or_else(|e| e.into_inner());
        caches.retain(|c| c.strong_count() > 0);
        caches.iter().filter_map(Weak::upgrade).collect()
    }

    /// Evicts the oldest entries not in use, across its caches, until its
    /// total is within the limit (or nothing is left to evict).
    fn enforce(&self) {
        if self.used() <= self.limit() {
            return;
        }
        let caches = self.caches();
        let before = self.used();
        while self.used() > self.limit() {
            let oldest = caches
                .iter()
                .filter_map(|c| c.oldest().map(|stamp| (stamp, c)))
                .min_by_key(|(stamp, _)| *stamp);
            let Some((_, cache)) = oldest else { break };
            if !cache.evict_oldest() {
                break;
            }
        }
        self.reclaim(before.saturating_sub(self.used()));
    }

    fn reclaim(&self, freed: usize) {
        if freed > 0 && self.evicted.fetch_add(freed, Ordering::Relaxed) + freed >= GIVE_BACK_AFTER
        {
            self.evicted.store(0, Ordering::Relaxed);
            give_back();
        }
    }
}

/// A cache, as its budget sees it.
trait Evict: Send + Sync {
    /// When its least recently used entry not in use was last used.
    fn oldest(&self) -> Option<u64>;
    /// Evicts that entry; `false` if there was none.
    fn evict_oldest(&self) -> bool;
    /// Evicts every entry not in use.
    fn clear(&self);
    /// Rests the entries not in use that only closed windows showed.
    fn rest(&self);
}

/// A cache of decoded entries by key, counted in a [`Budget`]. Cloning one
/// shares it.
pub struct MemoryCache<K, V> {
    inner: Arc<Inner<K, V>>,
}

impl<K, V> Clone for MemoryCache<K, V> {
    fn clone(&self) -> Self {
        MemoryCache {
            inner: self.inner.clone(),
        }
    }
}

/// Called with an entry the cache dropped.
type OnEvict<K, V> = Box<dyn Fn(&K, &V) + Send + Sync>;

/// How a cache rests its values ([`MemoryCache::rest_with`]).
struct Rest<V> {
    rest: fn(&V) -> bool,
    wake: fn(&V) -> bool,
}

/// Where an entry's contents are.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Contents {
    /// In memory.
    Kept,
    /// In memory unless the system took them back.
    Resting,
    /// Taken back: the entry only waits to be replaced or evicted.
    Lost,
}

struct Inner<K, V> {
    budget: Arc<Budget>,
    state: Mutex<State<K, V>>,
    on_evict: Option<OnEvict<K, V>>,
    rest: OnceLock<Rest<V>>,
}

struct State<K, V> {
    entries: HashMap<K, Entry<V>>,
    /// The entries not in use, by when they were last used.
    unused: BTreeMap<u64, K>,
}

struct Entry<V> {
    value: V,
    cost: usize,
    leases: u32,
    /// Drop immediately when its last lease ends rather than retaining in the LRU.
    transient: bool,
    /// When it was last used (its place in `unused` while not in use).
    stamp: u64,
    contents: Contents,
    /// The windows that showed it ([`Lease::shown_in`]), without those
    /// closed when the last was noted. Empty for one only prefetched.
    shown: Vec<isize>,
}

impl<K, V> MemoryCache<K, V>
where
    K: Hash + Eq + Clone + Send + Sync + 'static,
    V: Clone + Send + 'static,
{
    /// A cache counted in `budget`.
    pub fn new(budget: &Arc<Budget>) -> Self {
        Self::make(budget, None)
    }

    /// A cache counted in `budget` that calls `on_evict` with each entry it
    /// drops (to release what the value stands for elsewhere: a GPU
    /// texture), on the thread that drops it.
    pub fn with_on_evict(
        budget: &Arc<Budget>,
        on_evict: impl Fn(&K, &V) + Send + Sync + 'static,
    ) -> Self {
        Self::make(budget, Some(Box::new(on_evict)))
    }

    fn make(budget: &Arc<Budget>, on_evict: Option<OnEvict<K, V>>) -> Self {
        let inner = Arc::new(Inner {
            budget: budget.clone(),
            state: Mutex::new(State {
                entries: HashMap::new(),
                unused: BTreeMap::new(),
            }),
            on_evict,
            rest: OnceLock::new(),
        });
        let weak = Arc::downgrade(&inner) as Weak<dyn Evict>;
        budget
            .caches
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(weak);
        MemoryCache { inner }
    }

    /// Has [`Budget::rest`] rest this cache's entries: `rest` lets the
    /// system take a value's memory back (`false`: it cannot now, the value
    /// stays as it is), and `wake` keeps it again before a use (`false`: its
    /// contents are gone, and the entry with them). Both run with the cache
    /// locked and must not use it.
    #[doc(hidden)]
    pub fn rest_with(&self, rest: fn(&V) -> bool, wake: fn(&V) -> bool) {
        let _ = self.inner.rest.set(Rest { rest, wake });
    }

    /// The entry of `key`, leased for as long as the lease is kept.
    pub fn get(&self, key: &K) -> Option<(V, Lease)> {
        let mut state = self.inner.state();
        let entry = state.entries.get_mut(key)?;
        if entry.contents != Contents::Kept && !self.inner.wake(entry) {
            return None;
        }
        let value = entry.value.clone();
        let stamp = entry.stamp;
        entry.leases += 1;
        let key = if entry.leases > 1 {
            drop(state);
            key.clone()
        } else {
            let listed = state.unused.remove(&stamp);
            drop(state);
            listed.unwrap_or_else(|| key.clone())
        };
        Some((value, self.lease(key, stamp)))
    }

    /// Whether `key` has an entry (not counted as a use).
    pub fn contains(&self, key: &K) -> bool {
        self.inner.state().entries.contains_key(key)
    }

    /// Keeps `value` costing `cost` bytes as `key`'s entry, leased by the
    /// lease returned, and evicts what no longer fits in the budget. An
    /// entry already there is replaced, its leases carried over.
    pub fn insert(&self, key: K, value: V, cost: usize) -> Lease {
        self.insert_with(key, value, cost, false)
    }

    /// Like [`Self::insert`], but drops the entry as soon as its last lease
    /// ends rather than retaining it in the LRU. Used for unique, unrepeatable
    /// sources such as `ImageSrc::rgba` pixel buffers.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub(crate) fn insert_transient(&self, key: K, value: V, cost: usize) -> Lease {
        self.insert_with(key, value, cost, true)
    }

    fn insert_with(&self, key: K, value: V, cost: usize, transient: bool) -> Lease {
        let budget = &self.inner.budget;
        let (old, stamp) = {
            let mut state = self.inner.state();
            let State { entries, unused } = &mut *state;
            let mut new = Entry {
                value,
                cost,
                leases: 1,
                transient,
                stamp: 0,
                contents: Contents::Kept,
                shown: Vec::new(),
            };
            match entries.entry(key.clone()) {
                hash_map::Entry::Occupied(mut slot) => {
                    let old = slot.get_mut();
                    if old.leases == 0 {
                        unused.remove(&old.stamp);
                        new.stamp = budget.tick();
                    } else {
                        new.leases += old.leases;
                        new.stamp = old.stamp;
                    }
                    new.shown = std::mem::take(&mut old.shown);
                    let stamp = new.stamp;
                    (Some(std::mem::replace(old, new)), stamp)
                }
                hash_map::Entry::Vacant(slot) => {
                    new.stamp = budget.tick();
                    let stamp = new.stamp;
                    slot.insert(new);
                    (None, stamp)
                }
            }
        };
        budget.used.fetch_add(cost, Ordering::Relaxed);
        if let Some(old) = old {
            budget.used.fetch_sub(old.cost, Ordering::Relaxed);
            self.inner.evicted(&key, &old.value);
        }
        budget.enforce();
        self.lease(key, stamp)
    }

    /// Adds `delta` bytes to what `key`'s entry costs (a GPU copy made, or
    /// released), evicting what no longer fits.
    pub fn add_cost(&self, key: &K, delta: isize) {
        {
            let mut state = self.inner.state();
            let Some(entry) = state.entries.get_mut(key) else {
                return;
            };
            let cost = entry.cost.saturating_add_signed(delta);
            let budget = &self.inner.budget;
            budget.used.fetch_add(cost, Ordering::Relaxed);
            budget.used.fetch_sub(entry.cost, Ordering::Relaxed);
            entry.cost = cost;
        }
        self.inner.budget.enforce();
    }

    /// Drops `key`'s entry now, leased or not (its leases then release
    /// nothing).
    pub fn remove(&self, key: &K) {
        let entry = {
            let mut state = self.inner.state();
            let entry = state.entries.remove(key);
            if let Some(e) = entry.as_ref().filter(|e| e.leases == 0) {
                state.unused.remove(&e.stamp);
            }
            entry
        };
        if let Some(entry) = entry {
            self.inner
                .budget
                .used
                .fetch_sub(entry.cost, Ordering::Relaxed);
            self.inner.evicted(key, &entry.value);
        }
    }

    /// Drops unleased entries matching `predicate` now, and marks leased ones
    /// transient so they go as soon as their last lease ends.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn retire_where(&self, mut predicate: impl FnMut(&K) -> bool) {
        let mut dropped = Vec::new();
        {
            let mut state = self.inner.state();
            let State { entries, unused } = &mut *state;
            let stale: Vec<K> = entries
                .iter_mut()
                .filter_map(|(k, entry)| {
                    if !predicate(k) {
                        return None;
                    }
                    if entry.leases == 0 {
                        unused.remove(&entry.stamp);
                        Some(k.clone())
                    } else {
                        entry.transient = true;
                        None
                    }
                })
                .collect();
            for key in stale {
                if let Some(entry) = entries.remove(&key) {
                    dropped.push((key, entry));
                }
            }
        }
        let mut freed = 0;
        for (key, entry) in dropped {
            freed += entry.cost;
            self.inner
                .budget
                .used
                .fetch_sub(entry.cost, Ordering::Relaxed);
            self.inner.evicted(&key, &entry.value);
        }
        self.inner.budget.reclaim(freed);
    }

    /// Drops every entry not in use.
    pub fn clear(&self) {
        Evict::clear(&*self.inner);
    }

    /// How many entries it has.
    pub fn len(&self) -> usize {
        self.inner.state().entries.len()
    }

    /// Whether it has no entry.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// What its entries cost, in bytes.
    pub fn cost(&self) -> usize {
        self.inner.state().entries.values().map(|e| e.cost).sum()
    }

    fn lease(&self, key: K, stamp: u64) -> Lease {
        Lease(Some(Box::write(
            Box::new_uninit(),
            Held {
                inner: self.inner.clone(),
                key,
                stamp,
            },
        )))
    }
}

impl<K, V> Inner<K, V> {
    fn state(&self) -> std::sync::MutexGuard<'_, State<K, V>> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Has a resting entry's contents kept again; whether they still are.
    /// A lost entry is left for the insert that follows to replace: the
    /// caller may hold locks `on_evict` takes.
    #[cold]
    fn wake(&self, entry: &mut Entry<V>) -> bool {
        if entry.contents == Contents::Resting {
            let kept = self.rest.get().is_some_and(|r| (r.wake)(&entry.value));
            entry.contents = if kept { Contents::Kept } else { Contents::Lost };
        }
        entry.contents == Contents::Kept
    }

    fn evicted(&self, key: &K, value: &V) {
        if let Some(f) = &self.on_evict {
            f(key, value);
        }
    }
}

impl<K: Hash + Eq + Clone + Send, V: Send> Inner<K, V> {
    /// A lease of `key`'s entry ended.
    fn release(&self, key: K, stamp: u64) {
        let dropped = {
            let mut state = self.state();
            let Some(entry) = state.entries.get_mut(&key) else {
                return;
            };
            if entry.stamp != stamp {
                return;
            }
            entry.leases -= 1;
            if entry.leases > 0 {
                return;
            }
            if entry.transient || entry.cost > self.budget.limit() {
                // Transient (unique) or larger than the whole budget: goes with its view.
                state.entries.remove(&key).map(|entry| (key, entry))
            } else {
                entry.stamp = self.budget.tick();
                let stamp = entry.stamp;
                state.unused.insert(stamp, key);
                None
            }
        };
        if let Some((key, entry)) = dropped {
            let cost = entry.cost;
            self.budget.used.fetch_sub(cost, Ordering::Relaxed);
            self.evicted(&key, &entry.value);
            drop(entry);
            self.budget.reclaim(cost);
        }
        self.budget.enforce();
    }
}

impl<K: Hash + Eq + Clone + Send, V: Send> Evict for Inner<K, V> {
    fn oldest(&self) -> Option<u64> {
        self.state().unused.keys().next().copied()
    }

    fn evict_oldest(&self) -> bool {
        let (key, entry) = {
            let mut state = self.state();
            let Some((_, key)) = state.unused.pop_first() else {
                return false;
            };
            let Some(entry) = state.entries.remove(&key) else {
                return true;
            };
            (key, entry)
        };
        self.budget.used.fetch_sub(entry.cost, Ordering::Relaxed);
        self.evicted(&key, &entry.value);
        true
    }

    fn rest(&self) {
        let Some(Rest { rest, .. }) = self.rest.get() else {
            return;
        };
        let mut last = 0;
        loop {
            let mut state = self.state();
            let State { entries, unused } = &mut *state;
            let Some((stamp, key)) = unused.range(last + 1..).next() else {
                return;
            };
            last = *stamp;
            if let Some(entry) = entries.get_mut(key)
                && entry.contents == Contents::Kept
                && !entry.shown.is_empty()
                && self.budget.all_closed(&entry.shown)
                && rest(&entry.value)
            {
                entry.contents = Contents::Resting;
            }
        }
    }

    fn clear(&self) {
        let dropped: Vec<(K, Entry<V>)> = {
            let mut state = self.state();
            let unused = std::mem::take(&mut state.unused);
            unused
                .into_values()
                .filter_map(|k| state.entries.remove(&k).map(|e| (k, e)))
                .collect()
        };
        for (key, entry) in dropped {
            self.budget.used.fetch_sub(entry.cost, Ordering::Relaxed);
            self.evicted(&key, &entry.value);
        }
    }
}

/// A view's hold on a cache entry ([`MemoryCache::get`],
/// [`MemoryCache::insert`]): while one is kept, the entry is in use and
/// never evicted. Cloning one leases the entry again.
#[derive(Default)]
pub struct Lease(Option<Box<dyn Release>>);

impl Lease {
    /// A lease of nothing (an image that is not cached).
    pub fn none() -> Self {
        Lease(None)
    }

    /// Notes that the window `window` shows the entry: an entry only closed
    /// windows showed may rest ([`Budget::rest`]), one another window showed
    /// stays as it is.
    #[doc(hidden)]
    pub fn shown_in(&self, window: isize) {
        if let Some(held) = &self.0 {
            held.shown_in(window);
        }
    }
}

impl Clone for Lease {
    fn clone(&self) -> Self {
        Lease(self.0.as_ref().map(|r| r.again()))
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        if let Some(held) = self.0.take() {
            held.release();
        }
    }
}

impl std::fmt::Debug for Lease {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(if self.0.is_some() {
            "Lease"
        } else {
            "Lease(none)"
        })
    }
}

trait Release: Send + Sync {
    fn release(self: Box<Self>);
    fn again(&self) -> Box<dyn Release>;
    fn shown_in(&self, window: isize);
}

struct Held<K, V> {
    inner: Arc<Inner<K, V>>,
    key: K,
    stamp: u64,
}

impl<K, V> Release for Held<K, V>
where
    K: Hash + Eq + Clone + Send + Sync + 'static,
    V: Send + 'static,
{
    fn release(self: Box<Self>) {
        let Held { inner, key, stamp } = *self;
        inner.release(key, stamp);
    }

    fn shown_in(&self, window: isize) {
        let mut state = self.inner.state();
        let Some(entry) = state.entries.get_mut(&self.key) else {
            return;
        };
        if entry.stamp != self.stamp {
            return;
        }
        for &w in &entry.shown {
            if w == window {
                return;
            }
        }
        if !entry.shown.is_empty() {
            let closed = self.inner.budget.closed();
            entry.shown.retain(|w| !closed.contains(w));
        }
        entry.shown.push(window);
    }

    fn again(&self) -> Box<dyn Release> {
        let (inner, key, stamp) = (&self.inner, &self.key, self.stamp);
        {
            let mut state = inner.state();
            match state.entries.get_mut(key) {
                Some(entry) if entry.stamp == stamp => entry.leases += 1,
                _ => {}
            }
        }
        let key = key.clone();
        Box::write(
            Box::new_uninit(),
            Held {
                inner: inner.clone(),
                key,
                stamp,
            },
        )
    }
}

/// The longest side, in pixels, an image is decoded at for a view that
/// needs `wanted` pixels: the smallest power of √2 (rounded) that covers
/// it, so views of similar sizes share a decode and one that grows asks for
/// the next bucket. Never more than `natural` (the image's own longest
/// side), which is the bucket of everything at least as large; `0` asks for
/// the natural size.
pub fn bucket(natural: u32, wanted: u32) -> u32 {
    if wanted == 0 || wanted >= natural {
        return natural;
    }
    let mut size = 1.0_f64;
    while (size.round() as u32) < wanted {
        size *= std::f64::consts::SQRT_2;
    }
    (size.round() as u32).min(natural)
}

/// The longest side of an image of `natural` size drawn in a box of `size`
/// by `mode` ([`ResizeMode::fit`]), in the box's units; `0` (its natural
/// size) when the box is empty. A box sized on one side only (the other
/// follows the image's aspect ratio once it is known) scales it by that
/// side.
pub fn wanted(natural: Size<Points>, size: Size<Points>, mode: ResizeMode) -> u32 {
    let (nw, nh) = (natural.width.0, natural.height.0);
    if nw <= 0.0 || nh <= 0.0 {
        return 0;
    }
    let (w, h) = (size.width.0, size.height.0);
    let scale = match (w > 0.0, h > 0.0) {
        (true, true) => {
            let shown = mode.fit(natural, size, Default::default()).size;
            (shown.width.0 / nw).max(shown.height.0 / nh)
        }
        (true, false) => w / nw,
        (false, true) => h / nh,
        (false, false) => return 0,
    };
    (nw.max(nh) * scale).ceil().max(1.0) as u32
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::{Points, size};

    const MB: usize = 1 << 20;

    #[test]
    fn unused_entries_go_oldest_first() {
        let budget = Budget::new(3 * MB);
        let cache = MemoryCache::new(&budget);
        drop(cache.insert("a", 1, MB));
        drop(cache.insert("b", 2, MB));
        drop(cache.insert("c", 3, MB));
        // A use makes `a` the most recent.
        drop(cache.get(&"a"));
        drop(cache.insert("d", 4, MB));
        assert!(!cache.contains(&"b"), "b was the oldest");
        assert!(cache.contains(&"a") && cache.contains(&"c") && cache.contains(&"d"));
        assert_eq!(budget.used(), 3 * MB);
    }

    #[test]
    fn entries_only_closed_windows_showed_rest_until_they_are_used() {
        use std::sync::atomic::AtomicU8;

        const KEPT: u8 = 0;
        const RESTING: u8 = 1;
        const TAKEN: u8 = 2;
        type Value = Arc<AtomicU8>;
        let state = |v: &Value| v.load(Ordering::Relaxed);

        let budget = Budget::new(10 * MB);
        let cache = MemoryCache::<_, Value>::new(&budget);
        cache.rest_with(
            |v| {
                v.store(RESTING, Ordering::Relaxed);
                true
            },
            |v| v.swap(KEPT, Ordering::Relaxed) == RESTING,
        );
        let plain = MemoryCache::new(&budget);
        drop(plain.insert("plain", 1, MB));
        let (shown, away, taken) = (Value::default(), Value::default(), Value::default());
        let (main, viewer, again) = (1, 2, 3);
        let show = |key: &'static str, value: &Value, windows: &[isize]| {
            let lease = cache.insert(key, value.clone(), MB);
            windows.iter().for_each(|w| lease.shown_in(*w));
            lease
        };
        let lease = show("shown", &shown, &[viewer]);
        drop(show("away", &away, &[viewer]));
        drop(show("taken", &taken, &[viewer]));
        // Another window showed these too, or alone, or nothing did.
        let others = [Value::default(), Value::default(), Value::default()];
        drop(show("both", &others[0], &[viewer, main]));
        drop(show("main", &others[1], &[main]));
        drop(show("prefetched", &others[2], &[]));
        budget.rest();
        assert_eq!(state(&away), KEPT, "no window closed");
        budget.window_closed(viewer);
        budget.rest();
        assert_eq!(others.each_ref().map(state), [KEPT; 3]);
        assert_eq!([&shown, &away, &taken].map(state), [KEPT, RESTING, RESTING]);
        assert_eq!(budget.used(), 7 * MB, "a resting entry still counts");
        assert!(plain.get(&"plain").is_some());

        // Used again, it is kept, until the window that shows it now closes.
        let (_, used) = cache.get(&"away").unwrap();
        used.shown_in(again);
        drop(used);
        budget.rest();
        assert_eq!(state(&away), KEPT);
        budget.window_closed(again);
        budget.rest();
        assert_eq!(state(&away), RESTING);

        // Two windows showed it at once: it rests when both have closed.
        let (_, used) = cache.get(&"away").unwrap();
        used.shown_in(4);
        used.shown_in(5);
        drop(used);
        budget.window_closed(5);
        budget.rest();
        assert_eq!(state(&away), KEPT);
        budget.window_closed(4);
        budget.rest();
        assert_eq!(state(&away), RESTING);

        // The system took this one back: it is not handed out, however often
        // it is asked for, and the next decode replaces it.
        taken.store(TAKEN, Ordering::Relaxed);
        assert!(cache.get(&"taken").is_none());
        assert!(cache.get(&"taken").is_none());
        drop(cache.insert("taken", Value::default(), MB));
        assert!(cache.get(&"taken").is_some());
        assert_eq!(budget.used(), 7 * MB);
        drop(lease);
        budget.clear();
        assert_eq!(budget.used(), 0);
    }

    #[test]
    fn leased_entries_are_never_evicted() {
        let budget = Budget::new(2 * MB);
        let cache = MemoryCache::new(&budget);
        let a = cache.insert("a", 1, MB);
        let b = cache.insert("b", 2, MB);
        let c = cache.insert("c", 3, MB);
        // Over the budget, but everything is on screen.
        assert_eq!(cache.len(), 3);
        assert_eq!(budget.used(), 3 * MB);
        drop(b);
        // `b` scrolled away: it goes, the leased ones stay.
        assert!(!cache.contains(&"b"));
        assert_eq!(budget.used(), 2 * MB);
        // A clone is a lease of its own.
        let a2 = a.clone();
        drop(a);
        drop(cache.insert("d", 4, MB));
        assert!(cache.contains(&"a") && cache.contains(&"c"));
        assert!(!cache.contains(&"d"), "the only unleased entry went");
        drop((a2, c));
        assert_eq!(budget.used(), 2 * MB);
    }

    #[test]
    fn an_entry_larger_than_the_budget_goes_with_its_last_lease() {
        let budget = Budget::new(MB);
        let cache = MemoryCache::new(&budget);
        let lease = cache.insert("huge", 1, 4 * MB);
        assert!(cache.contains(&"huge"));
        let (_, again) = cache.get(&"huge").unwrap();
        drop(lease);
        assert!(cache.contains(&"huge"));
        drop(again);
        assert!(!cache.contains(&"huge"));
        assert_eq!(budget.used(), 0);
    }

    #[test]
    fn one_budget_counts_every_cache_and_cost() {
        let budget = Budget::new(10 * MB);
        let evicted = Arc::new(Mutex::new(Vec::new()));
        let log = evicted.clone();
        let images = MemoryCache::with_on_evict(&budget, move |k: &(&str, u32), _: &u8| {
            log.lock().unwrap().push(*k);
        });
        let drawings = MemoryCache::new(&budget);
        // An image, a smaller decode of it and a baked effect (variants)
        // are entries of their own, all in the one budget.
        drop(images.insert(("a", 4000), 0, 4 * MB));
        drop(images.insert(("a", 1024), 0, MB));
        drop(images.insert(("a-blur", 1024), 0, MB));
        drop(drawings.insert("icon", 0u8, MB));
        assert_eq!(budget.used(), 7 * MB);
        // A GPU copy counts too.
        images.add_cost(&("a", 1024), MB as isize);
        assert_eq!(images.cost(), 7 * MB);
        assert_eq!(budget.used(), 8 * MB);
        // Over the budget: the oldest unleased entry of any cache goes,
        // through the cache's hook.
        drop(drawings.insert("logo", 0u8, 3 * MB));
        assert_eq!(*evicted.lock().unwrap(), [("a", 4000)]);
        assert_eq!(budget.used(), 7 * MB);
        budget.set_limit(3 * MB);
        assert_eq!(budget.used(), 3 * MB);
        assert!(drawings.contains(&"logo"));
        budget.clear();
        assert_eq!(budget.used(), 0);
        assert!(images.is_empty() && drawings.is_empty());
    }

    #[test]
    fn replacing_an_entry_keeps_its_leases_and_count() {
        let budget = Budget::new(10 * MB);
        let cache = MemoryCache::new(&budget);
        let first = cache.insert("a", 1, MB);
        let second = cache.insert("a", 2, 2 * MB);
        assert_eq!(budget.used(), 2 * MB);
        drop(first);
        drop(second);
        assert_eq!(cache.get(&"a").map(|(v, _)| v), Some(2));
        cache.remove(&"a");
        assert_eq!(budget.used(), 0);
    }

    #[test]
    fn buckets_are_powers_of_root_two_up_to_the_natural_size() {
        assert_eq!(bucket(4000, 100), 128);
        assert_eq!(bucket(4000, 128), 128);
        assert_eq!(bucket(4000, 129), 181);
        assert_eq!(bucket(4000, 300), 362);
        assert_eq!(bucket(4000, 3000), 4000);
        // Never above the natural size; 0 asks for it.
        assert_eq!(bucket(4000, 6000), 4000);
        assert_eq!(bucket(4000, 0), 4000);
        assert_eq!(bucket(100, 99), 100);
        // Views of similar sizes share a bucket.
        let shared: Vec<u32> = (182..=362).map(|w| bucket(4000, w)).collect();
        assert!(shared.iter().all(|b| *b == 256 || *b == 362));
    }

    #[test]
    fn wanted_sizes_follow_the_resize_mode() {
        let photo = size(Points(4000.0), Points(3000.0));
        let thumb = size(Points(200.0), Points(200.0));
        // Covering a square shows the short side at 200 px.
        assert_eq!(wanted(photo, thumb, ResizeMode::Cover), 267);
        assert_eq!(wanted(photo, thumb, ResizeMode::Contain), 200);
        // Stretched, the image keeps its aspect ratio until it is drawn.
        assert_eq!(wanted(photo, thumb, ResizeMode::Stretch), 267);
        assert_eq!(wanted(photo, thumb, ResizeMode::Center), 4000);
        assert_eq!(
            wanted(photo, size(Points(0.0), Points(0.0)), ResizeMode::Cover),
            0
        );
        // A width alone (an auto height follows the image).
        assert_eq!(
            wanted(photo, size(Points(300.0), Points(0.0)), ResizeMode::Cover),
            300
        );
    }

    #[test]
    fn transient_entries_release_only_after_the_last_display_lease() {
        let budget = Budget::new(4 * MB);
        let evicted = Arc::new(Mutex::new(Vec::new()));
        let log = evicted.clone();
        let cache = MemoryCache::with_on_evict(&budget, move |k: &&str, _: &u8| {
            log.lock().unwrap().push(*k);
        });
        let first = cache.insert_transient("frame-1", 1_u8, MB);
        let second = first.clone();
        assert!(cache.contains(&"frame-1"));
        assert_eq!(budget.used(), MB);

        drop(first);
        assert!(cache.contains(&"frame-1"));
        assert_eq!(budget.used(), MB);
        assert!(evicted.lock().unwrap().is_empty());

        drop(second);
        assert!(!cache.contains(&"frame-1"));
        assert_eq!(budget.used(), 0);
        assert_eq!(*evicted.lock().unwrap(), vec!["frame-1"]);
    }

    #[test]
    fn transient_stream_preserves_cached_static_entries() {
        let budget = Budget::new(32 * MB);
        let cache = MemoryCache::new(&budget);
        for i in 0..8 {
            drop(cache.insert(format!("static-{i}"), i, MB));
        }
        assert_eq!(budget.used(), 8 * MB);

        // Streaming 60 transient 4 MiB frames (240 MiB total) must never evict
        // the unleased static entries or leave dead frame bytes behind.
        let mut current: Option<Lease> = None;
        for i in 0..60 {
            let next = cache.insert_transient(format!("frame-{i}"), i, 4 * MB);
            current = Some(next);
        }
        assert_eq!(budget.used(), 12 * MB);
        drop(current);
        assert_eq!(budget.used(), 8 * MB);
        for i in 0..8 {
            assert!(
                cache.contains(&format!("static-{i}")),
                "static-{i} should remain cached"
            );
        }
    }

    #[test]
    fn clear_and_eviction_threshold_invoke_give_back() {
        let budget = Budget::new(32 * MB);
        let cache = MemoryCache::new(&budget);

        // Two 32 MiB evictions reach `GIVE_BACK_AFTER` (64 MiB), invoking
        // `give_back()` and resetting the counter.
        drop(cache.insert("a", vec![0u8; 4096], 32 * MB));
        drop(cache.insert("b", vec![0u8; 4096], 32 * MB));
        assert_eq!(budget.evicted.load(Ordering::Relaxed), 32 * MB);
        drop(cache.insert("c", vec![0u8; 4096], 32 * MB));
        assert_eq!(budget.evicted.load(Ordering::Relaxed), 0);

        // `Budget::clear()` drops unleased entries, keeps leased ones, and
        // invokes `give_back()` safely even from a worker thread.
        let pinned = cache.insert("pinned", vec![0u8; 4096], 16 * MB);
        drop(cache.insert("unleased", vec![0u8; 4096], 16 * MB));
        #[cfg(not(target_arch = "wasm32"))]
        {
            let worker_budget = budget.clone();
            std::thread::spawn(move || worker_budget.clear())
                .join()
                .unwrap();
        }
        #[cfg(target_arch = "wasm32")]
        budget.clear();

        assert!(cache.contains(&"pinned"));
        assert!(!cache.contains(&"unleased"));
        assert_eq!(budget.used(), 16 * MB);
        assert_eq!(budget.evicted.load(Ordering::Relaxed), 0);
        drop(pinned);
    }

    #[test]
    fn stale_lease_after_remove_does_not_release_or_underflow_reinserted_entry() {
        let budget = Budget::new(MB);
        let cache = MemoryCache::new(&budget);

        // Transient entry: dropping a stale lease must not evict the reinserted
        // entry, and dropping the live lease must not underflow.
        let stale = cache.insert_transient("transient", 1, MB);
        cache.remove(&"transient");
        let live = cache.insert_transient("transient", 2, MB);
        drop(stale);
        assert!(cache.contains(&"transient"));
        assert_eq!(budget.used(), MB);
        assert_eq!(cache.get(&"transient").map(|(v, _)| v), Some(2));
        assert!(cache.contains(&"transient"));
        drop(live);
        assert!(!cache.contains(&"transient"));
        assert_eq!(budget.used(), 0);

        // Oversized entry: dropping a stale lease must not drop the live entry
        // early or cause underflow when the live lease drops.
        let stale = cache.insert("huge", 1, 2 * MB);
        cache.remove(&"huge");
        let live = cache.insert("huge", 2, 2 * MB);
        drop(stale);
        assert!(cache.contains(&"huge"));
        assert_eq!(budget.used(), 2 * MB);
        drop(live);
        assert!(!cache.contains(&"huge"));
        assert_eq!(budget.used(), 0);

        // Normal cached entry: stale drop must not move the live entry into
        // `unused` (where budget pressure would evict it) or cause underflow.
        let stale = cache.insert("cached", 1, MB);
        cache.remove(&"cached");
        let live = cache.insert("cached", 2, MB);
        drop(stale);
        drop(cache.insert("pressure", 3, MB));
        assert!(cache.contains(&"cached"));
        assert!(!cache.contains(&"pressure"));
        drop(live);
        assert!(cache.contains(&"cached"));
        assert_eq!(budget.used(), MB);
        budget.clear();
        assert_eq!(budget.used(), 0);
    }

    #[test]
    fn stale_lease_clone_does_not_bump_or_release_reinserted_entry() {
        let budget = Budget::new(2 * MB);
        let cache = MemoryCache::new(&budget);

        // Cloning a stale lease must not bump the live entry's lease count.
        let stale = cache.insert_transient("live", 1, MB);
        cache.remove(&"live");
        let live = cache.insert_transient("live", 2, MB);
        let stale_clone = stale.clone();
        drop(live);
        assert!(!cache.contains(&"live"));
        assert_eq!(budget.used(), 0);
        drop((stale, stale_clone));
        assert_eq!(budget.used(), 0);

        // Cloning a stale lease while the reinserted entry is unleased must
        // leave the entry unleased and must not desync `unused` or underflow.
        let stale = cache.insert("unused", 1, MB);
        cache.remove(&"unused");
        drop(cache.insert("unused", 2, MB));
        let stale_clone = stale.clone();
        let stale_clone2 = stale_clone.clone();
        drop((stale, stale_clone, stale_clone2));
        assert!(cache.contains(&"unused"));
        budget.clear();
        assert!(!cache.contains(&"unused"));
        assert_eq!(budget.used(), 0);
    }

    #[test]
    fn stale_lease_shown_in_does_not_mark_reinserted_entry() {
        use std::sync::atomic::AtomicU8;

        const KEPT: u8 = 0;
        const RESTING: u8 = 1;
        type Value = Arc<AtomicU8>;

        let budget = Budget::new(4 * MB);
        let cache = MemoryCache::<_, Value>::new(&budget);
        cache.rest_with(
            |v| {
                v.store(RESTING, Ordering::Relaxed);
                true
            },
            |v| v.swap(KEPT, Ordering::Relaxed) == RESTING,
        );

        let stale = cache.insert("a", Value::default(), MB);
        cache.remove(&"a");
        let fresh = Value::default();
        let live = cache.insert("a", fresh.clone(), MB);

        // Stale `shown_in` must not record a closed window on the new entry.
        stale.shown_in(1);
        drop(live);
        budget.window_closed(1);
        budget.rest();
        assert_eq!(fresh.load(Ordering::Relaxed), KEPT);

        // Stale `shown_in` must not record an open window that prevents resting.
        let (_, live2) = cache.get(&"a").unwrap();
        live2.shown_in(2);
        stale.shown_in(3);
        drop(live2);
        budget.window_closed(2);
        budget.rest();
        assert_eq!(fresh.load(Ordering::Relaxed), RESTING);

        drop(stale);
    }

    #[test]
    fn replacing_a_leased_entry_keeps_its_stamp_for_existing_leases() {
        let budget = Budget::new(2 * MB);
        let cache = MemoryCache::new(&budget);

        let first = cache.insert_transient("a", 1, MB);
        let second = cache.insert_transient("a", 2, 2 * MB);
        assert_eq!(budget.used(), 2 * MB);

        drop(second);
        assert!(cache.contains(&"a"));
        assert_eq!(budget.used(), 2 * MB);

        let carried = first.clone();
        drop(first);
        assert!(cache.contains(&"a"));

        drop(carried);
        assert!(!cache.contains(&"a"));
        assert_eq!(budget.used(), 0);
    }
}
