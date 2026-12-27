//! [`DataTableRows`]: the rows of a table's `data`, read once from JS into
//! columns, so the table draws any cell without calling JS.
//!
//! A row is an object whose fields are the columns' `key`s, or an array
//! indexed by the columns' positions. Numbers, booleans and strings are
//! kept (a date as the milliseconds it is, a number); anything else is a
//! gap. A Rust app gives the same rows a column at a time, each of one
//! type ([`DataTableRows::new`], then [`DataTableRows::texts`],
//! [`DataTableRows::numbers`], [`DataTableRows::bools`]), as the core's
//! `Rows::from_columns` does.
//!
//! Ordinary columns have a place for every row. Past a fixed budget,
//! columns with very few values only store the cells that are present.
//! A new field on every row cannot multiply the number of rows by the
//! number of fields in memory.

use std::{
    cell::RefCell,
    hash::{Hash, Hasher},
    rc::Rc,
    sync::Arc,
};

use nsh_core::element::{
    CallbackHandle, JsHost, JsIn, JsKind, JsOwned, JsPrimitive, JsValue, PropError, SharedString,
    TsTypes,
};
use rustc_hash::{FxHashMap, FxHasher};

/// What a cell holds.
#[derive(Debug, Clone, Default)]
pub(crate) enum Cell {
    #[default]
    Empty,
    Number(f64),
    Bool(bool),
    Text(Arc<str>),
}

/// Numbers compare by their bits, as `hash_cell` hashes them: rows
/// holding the same NaN are equal, so a table given the same data again is
/// unchanged, and equal rows always hash alike.
impl PartialEq for Cell {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Cell::Empty, Cell::Empty) => true,
            (Cell::Number(a), Cell::Number(b)) => a.to_bits() == b.to_bits(),
            (Cell::Bool(a), Cell::Bool(b)) => a == b,
            (Cell::Text(a), Cell::Text(b)) => a == b,
            _ => false,
        }
    }
}

impl Cell {
    /// The text a cell shows: numbers without a trailing `.0`, booleans as
    /// words, a gap as nothing.
    pub(crate) fn text(&self) -> SharedString {
        match self {
            Cell::Empty => SharedString::default(),
            Cell::Number(n) => format_number(*n).into(),
            Cell::Bool(b) => if *b { "true" } else { "false" }.into(),
            Cell::Text(s) => SharedString::from(s.clone()),
        }
    }

    /// Whether it holds a rise (`Some(true)`) or a fall (`Some(false)`).
    pub(crate) fn sign(&self) -> Option<bool> {
        match self {
            Cell::Number(n) if *n > 0.0 => Some(true),
            Cell::Number(n) if *n < 0.0 => Some(false),
            Cell::Text(s) if s.starts_with('+') => Some(true),
            Cell::Text(s) if s.starts_with('-') || s.starts_with('\u{2212}') => Some(false),
            _ => None,
        }
    }

    /// The text for width measuring and export, without making a shared
    /// string.
    pub(crate) fn write_to(&self, out: &mut String) {
        match self {
            Cell::Empty => {}
            Cell::Number(n) => out.push_str(&format_number(*n)),
            Cell::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            Cell::Text(s) => out.push_str(s),
        }
    }

    /// Writes one field of a tab-separated cell range.
    pub(crate) fn write_tsv(&self, out: &mut String) {
        if let Self::Text(text) = self
            && text.contains(['\t', '\r', '\n', '"'])
        {
            out.push('"');
            for ch in text.chars() {
                out.push(ch);
                if ch == '"' {
                    out.push('"');
                }
            }
            out.push('"');
        } else {
            self.write_to(out);
        }
    }
}

fn format_number(n: f64) -> String {
    if n.is_nan() {
        String::new()
    } else if n.fract() == 0.0 && n.abs() < 1e15 {
        format!("{}", n as i64)
    } else {
        format!("{n}")
    }
}

/// Object keys and array positions each get this many places. The
/// position of a field determines whether it fits, independent of which
/// row first supplied it or whether a Rust app later replaces it.
const DENSE_PLACES: usize = 2 << 20;
/// Beyond the budget, each value can cover at most this many rows.
/// A column with a value in every twentieth row still gets a full vector.
const PLACES_PER_CELL: usize = 32;

/// A full column is indexed by row, even with gaps. An unused array
/// position has neither a vector of values nor a sparse list to allocate.
#[derive(Debug, Clone, Default, PartialEq)]
struct Column {
    cells: Vec<Cell>,
    sparse: Option<Box<Sparse>>,
}

impl Column {
    fn fits(index: usize, rows: usize) -> bool {
        rows.saturating_mul(index + 1) <= DENSE_PLACES
    }

    /// A Rust column replaces all its values, including any gaps.
    fn set(&mut self, index: usize, rows: usize, cells: impl Iterator<Item = Cell>) {
        if Self::fits(index, rows) {
            self.cells.clear();
            self.cells.reserve_exact(rows);
            self.cells.extend(cells.take(rows));
            self.cells.resize(rows, Cell::Empty);
        } else {
            *self = Self::default();
            for (row, cell) in cells.take(rows).enumerate() {
                if !matches!(cell, Cell::Empty) {
                    self.put(index, row, || cell, rows);
                }
            }
            self.finish();
        }
    }

    /// Rust builders move a cell in. A cached JS row clones it only
    /// once the destination is known.
    #[inline]
    fn put(&mut self, index: usize, row: usize, cell: impl FnOnce() -> Cell, rows: usize) {
        if let Some(place) = self.cells.get_mut(row) {
            *place = cell();
        } else {
            self.put_new_or_sparse(index, row, cell(), rows);
        }
    }

    /// Reaching a high array position creates headers for the positions
    /// in between. Allocate the cells only when the first value arrives.
    #[inline(never)]
    fn put_new_or_sparse(&mut self, index: usize, row: usize, cell: Cell, rows: usize) {
        if Self::fits(index, rows) {
            // Faster than `vec![Cell::Empty; rows]`, which clones each.
            self.cells = (0..rows).map(|_| Cell::Empty).collect();
            self.cells[row] = cell;
            return;
        }
        // Many such fields have just one cell.
        let sparse = self.sparse.get_or_insert_with(|| {
            Box::new(Sparse {
                cells: Vec::with_capacity(1),
                masks: Vec::new(),
            })
        });
        // Rows arrive in order. Two field names in the same row can
        // decode to the same key, so the last value wins and counts once.
        if let Some((r, last)) = sparse.cells.last_mut()
            && *r == row
        {
            *last = cell;
            return;
        }
        sparse.cells.push((row, cell));
        // Switch once, as soon as enough rows have a value. A column
        // that fills up late never holds two full copies.
        if sparse.cells.len() >= rows.div_ceil(PLACES_PER_CELL) {
            let mut full = Vec::with_capacity(rows);
            for (r, value) in std::mem::take(&mut sparse.cells) {
                full.extend((full.len()..r).map(|_| Cell::Empty));
                full.push(value);
            }
            full.extend((full.len()..rows).map(|_| Cell::Empty));
            self.sparse = None;
            self.cells = full;
        }
    }

    fn finish(&mut self) {
        if let Some(sparse) = &mut self.sparse {
            sparse.index();
        }
    }

    #[inline]
    fn get(&self, row: usize) -> Option<&Cell> {
        self.cells
            .get(row)
            .or_else(|| self.sparse.as_ref()?.get(row))
    }

    #[cfg(test)]
    fn places(&self) -> usize {
        self.cells.capacity() + self.sparse.as_ref().map_or(0, |s| s.cells.capacity())
    }

    /// Export in row order without walking the gaps in a sparse column.
    fn iter(&self) -> impl Iterator<Item = (usize, &Cell)> {
        let sparse = self.sparse.iter().flat_map(|c| &c.cells);
        self.cells
            .iter()
            .enumerate()
            .chain(sparse.map(|(r, cell)| (*r, cell)))
    }
}

/// A column past the budget that has too few cells for a full vector.
#[derive(Debug, Clone, PartialEq)]
struct Sparse {
    cells: Vec<(usize, Cell)>,
    masks: Vec<u64>,
}

impl Sparse {
    /// Rule out gaps before looking up a row. Fold long columns onto a
    /// power of two number of words, at most two words per cell. A set
    /// bit is only a hint, so rows that share it still read independently.
    fn index(&mut self) {
        if self.cells.len() <= 1 {
            return;
        }
        let last = self.cells.last().unwrap().0;
        let words = self.cells.len().min(1 + last / 64).next_power_of_two();
        self.masks = vec![0; words];
        for (row, _) in &self.cells {
            self.masks[(row / 64) & (words - 1)] |= 1 << (row % 64);
        }
    }

    #[inline(never)]
    fn get(&self, row: usize) -> Option<&Cell> {
        if !self.masks.is_empty() {
            let mask = self.masks[(row / 64) & (self.masks.len() - 1)];
            if mask & (1 << (row % 64)) == 0 {
                return None;
            }
        }
        let index = self.cells.binary_search_by_key(&row, |(r, _)| *r).ok()?;
        Some(&self.cells[index].1)
    }
}

/// By row, which of `columns` have a sparse cell there; empty for none.
fn row_masks<'a>(rows: usize, columns: impl Iterator<Item = &'a Column> + Clone) -> Vec<u64> {
    let sparse = columns
        .enumerate()
        .filter_map(|(c, column)| Some((c, column.sparse.as_ref()?)));
    let count: usize = sparse.clone().map(|(_, s)| s.cells.len()).sum();
    if count == 0 {
        return Vec::new();
    }
    let words = count.min(rows).next_power_of_two();
    let mut masks = vec![0; words];
    for (c, sparse) in sparse {
        for (r, _) in &sparse.cells {
            masks[r & (words - 1)] |= 1 << (c % 64);
        }
    }
    masks
}

/// The rows of a table: columns of cells by field name and by position.
#[derive(Debug, Clone, Default)]
pub struct DataTableRows {
    len: usize,
    /// Columns by the field of object rows they hold.
    named: Vec<(Arc<str>, Column)>,
    names: FxHashMap<Arc<str>, usize>,
    /// Dense JS columns in the order the map visits them. Rows with
    /// custom cells hash every field, in this order, on each update.
    hash_order: Vec<usize>,
    /// Columns by position of array rows.
    indexed: Vec<Column>,
    /// Array positions with sparse cells, grouped by row. Empty when
    /// the array columns can all be read by index.
    indexed_masks: Vec<u64>,
    /// The same of the named columns.
    named_masks: Vec<u64>,
}

impl DataTableRows {
    /// `len` rows with no fields yet: [`Self::texts`], [`Self::numbers`]
    /// and [`Self::bools`] give them their columns, by the columns' `key`s.
    pub fn new(len: usize) -> Self {
        Self {
            len,
            ..Default::default()
        }
    }

    /// The field `key` of the rows: `values` in order, a text each (the
    /// rows past them have none; values past the rows are left out).
    /// A text starting with `+` is a rise and one starting with `-` or `−`
    /// a fall, as from JS (the column's `positive_class` / `negative_class`).
    pub fn texts(mut self, key: &str, values: impl IntoIterator<Item = impl AsRef<str>>) -> Self {
        self.set_column(
            key,
            values.into_iter().map(|v| Cell::Text(v.as_ref().into())),
        );
        self
    }

    /// The field `key` of the rows: `values` in order, a number each,
    /// shown as JS shows numbers; a positive one is a rise and a negative
    /// one a fall (the column's `positive_class` / `negative_class`),
    /// `NaN` a gap.
    pub fn numbers(mut self, key: &str, values: impl IntoIterator<Item = f64>) -> Self {
        self.set_column(
            key,
            values.into_iter().map(|n| {
                if n.is_nan() {
                    Cell::Empty
                } else {
                    Cell::Number(n)
                }
            }),
        );
        self
    }

    /// The field `key` of the rows: `values` in order, shown as `true` or
    /// `false`.
    pub fn bools(mut self, key: &str, values: impl IntoIterator<Item = bool>) -> Self {
        self.set_column(key, values.into_iter().map(Cell::Bool));
        self
    }

    /// The column of field `key` made of `cells`, in place of what it held.
    fn set_column(&mut self, key: &str, cells: impl Iterator<Item = Cell>) {
        let index = self.named_column(key);
        self.named[index].1.set(index, self.len, cells);
        // A new key can reorder the map and a replacement can be sparse.
        self.hash_order.clear();
    }

    /// How many rows there are.
    pub fn len(&self) -> usize {
        self.len
    }

    /// Whether there are none.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// The cell of `row` (0-based among the rows given) for a column named
    /// `key` that is at `position` among the columns.
    #[inline(always)]
    pub(crate) fn cell(&self, row: usize, key: &str, position: usize) -> &Cell {
        static EMPTY: Cell = Cell::Empty;
        // A named column can come from another row in a mix of objects and arrays.
        if !self.named.is_empty()
            && let Some(&c) = self.names.get(key)
            && let Some(cell) = self.named[c].1.get(row)
            && (self.indexed.is_empty() || !matches!(cell, Cell::Empty))
        {
            return cell;
        }
        let Some(column) = self.indexed.get(position) else {
            return &EMPTY;
        };
        if self.indexed_masks.is_empty() {
            column.cells.get(row).unwrap_or(&EMPTY)
        } else {
            self.indexed_cell(column, row, position).unwrap_or(&EMPTY)
        }
    }

    /// Called only when the table has sparse array positions.
    #[inline(always)]
    fn indexed_cell<'a>(&self, column: &'a Column, row: usize, c: usize) -> Option<&'a Cell> {
        if let Some(cell) = column.cells.get(row) {
            return Some(cell);
        }
        let mask = self.indexed_masks[row & (self.indexed_masks.len() - 1)];
        if mask & (1 << (c % 64)) != 0 {
            column.sparse.as_ref()?.get(row)
        } else {
            None
        }
    }

    /// A hash of every field of `row` (0-based among the rows given): the
    /// same while none of them changes.
    pub(crate) fn row_hash(&self, row: usize) -> u64 {
        if self.hash_order.len() != self.named.len() {
            return self.row_hash_by_field(row);
        }
        if !self.indexed_masks.is_empty() || !self.named_masks.is_empty() {
            return self.row_hash_past_full(row);
        }
        let mut h = FxHasher::default();
        for &c in &self.hash_order {
            let (key, col) = &self.named[c];
            key.hash(&mut h);
            hash_cell(col.cells.get(row), &mut h);
        }
        for column in &self.indexed {
            hash_cell(column.cells.get(row), &mut h);
        }
        h.finish()
    }

    /// Of a table read from JS with sparse columns: only those with a cell
    /// in the row are searched.
    #[inline(never)]
    fn row_hash_past_full(&self, row: usize) -> u64 {
        let mask = |masks: &[u64]| match masks.len() {
            0 => 0,
            len => masks[row & (len - 1)],
        };
        let get = |column: &'_ Column, c: usize, mask: u64, h: &mut FxHasher| {
            if let Some(cell) = column.cells.get(row) {
                hash_cell(Some(cell), h);
            } else if mask & (1 << (c % 64)) != 0 {
                hash_cell(column.get(row), h);
            } else {
                hash_cell(None, h);
            }
        };
        let mut h = FxHasher::default();
        let named = mask(&self.named_masks);
        for &c in &self.hash_order {
            let (key, column) = &self.named[c];
            key.hash(&mut h);
            get(column, c, named, &mut h);
        }
        let indexed = mask(&self.indexed_masks);
        for (c, column) in self.indexed.iter().enumerate() {
            get(column, c, indexed, &mut h);
        }
        h.finish()
    }

    /// Rust builders can add more fields at any time: they use the map
    /// order directly.
    #[cold]
    fn row_hash_by_field(&self, row: usize) -> u64 {
        let mut h = FxHasher::default();
        for (key, &c) in &self.names {
            key.hash(&mut h);
            hash_cell(self.named[c].1.get(row), &mut h);
        }
        for column in &self.indexed {
            hash_cell(column.get(row), &mut h);
        }
        h.finish()
    }

    fn named_column(&mut self, key: &str) -> usize {
        match self.names.get(key) {
            Some(&index) => index,
            None => self.add_named(key),
        }
    }

    #[cold]
    fn add_named(&mut self, key: &str) -> usize {
        let index = self.named.len();
        let key: Arc<str> = key.into();
        self.named.push((key.clone(), Column::default()));
        self.names.insert(key, index);
        index
    }

    /// Build the lookup indices once all JS rows have arrived.
    fn finish(&mut self) {
        // Reading an array row can rule out gaps in 64 columns with
        // one word. Rows and positions may share a bit. A hit still
        // checks the exact row in the column. As with named fields,
        // the index costs at most two words per sparse cell.
        self.indexed_masks = row_masks(self.len, self.indexed.iter());
        self.named_masks = row_masks(self.len, self.named.iter().map(|(_, c)| c));
        self.hash_order = self.names.values().copied().collect();
        for (_, column) in &mut self.named {
            column.finish();
        }
    }

    /// Rows made of `rows`, each a list of cells by position.
    #[cfg(test)]
    pub(crate) fn from_arrays(rows: Vec<Vec<Cell>>) -> DataTableRows {
        let mut data = DataTableRows {
            len: rows.len(),
            ..Default::default()
        };
        for (r, row) in rows.into_iter().enumerate() {
            let cells = row.into_iter().enumerate();
            data.put(
                r,
                &RowCells::Array(cells.filter(|(_, c)| *c != Cell::Empty).collect()),
            );
        }
        data.finish();
        data
    }

    /// Rows made of `rows`, each a list of (field, cell).
    #[cfg(test)]
    pub(crate) fn from_objects(rows: Vec<Vec<(&str, Cell)>>) -> DataTableRows {
        let mut data = DataTableRows {
            len: rows.len(),
            ..Default::default()
        };
        for (r, row) in rows.into_iter().enumerate() {
            let cells = row.into_iter().map(|(key, cell)| (key.to_owned(), cell));
            data.put(
                r,
                &RowCells::Object(cells.filter(|(_, c)| *c != Cell::Empty).collect()),
            );
        }
        data.finish();
        data
    }
}

impl PartialEq for DataTableRows {
    fn eq(&self, other: &Self) -> bool {
        self.len == other.len && self.named == other.named && self.indexed == other.indexed
    }
}

fn hash_cell(cell: Option<&Cell>, h: &mut FxHasher) {
    match cell {
        None | Some(Cell::Empty) => 0u8.hash(h),
        Some(Cell::Number(n)) => (1u8, n.to_bits()).hash(h),
        Some(Cell::Bool(b)) => (2u8, b).hash(h),
        Some(Cell::Text(s)) => (3u8, s).hash(h),
    }
}

fn cell_of(value: JsPrimitive) -> Cell {
    match value {
        JsPrimitive::Number(n) | JsPrimitive::Date(n) => Cell::Number(n),
        JsPrimitive::Bool(b) => Cell::Bool(b),
        JsPrimitive::String(s) => Cell::Text(s.into()),
        _ => Cell::Empty,
    }
}

/// The cells of one JS row, as read: by position for an array row, by
/// field for an object row (gaps left out).
#[derive(Debug)]
enum RowCells {
    Array(Vec<(usize, Cell)>),
    Object(Vec<(String, Cell)>),
}

impl RowCells {
    fn read(row: JsIn<'_>) -> Result<Self, PropError> {
        // A row's cells are read in one call: a page of a wide table holds
        // thousands, and the browser crosses into JS per call.
        Ok(if row.kind() == JsKind::Array {
            RowCells::Array(
                row.primitives()?
                    .unwrap_or_default()
                    .into_iter()
                    .map(cell_of)
                    .enumerate()
                    .filter(|(_, c)| *c != Cell::Empty)
                    .collect(),
            )
        } else {
            RowCells::Object(
                row.primitive_entries()?
                    .into_iter()
                    .map(|(k, v)| (k, cell_of(v)))
                    .filter(|(_, c)| *c != Cell::Empty)
                    .collect(),
            )
        })
    }
}

impl DataTableRows {
    /// Puts `cells` in row `r`, one past those put before.
    fn put(&mut self, r: usize, cells: &RowCells) {
        let rows = self.len;
        match cells {
            RowCells::Array(cells) => {
                if let Some((last, _)) = cells.last()
                    && *last >= self.indexed.len()
                {
                    self.indexed.resize_with(last + 1, Column::default);
                }
                for (c, cell) in cells {
                    self.indexed[*c].put(*c, r, || cell.clone(), rows);
                }
            }
            RowCells::Object(cells) => {
                // Objects often repeat the same keys in the same order.
                // Check each name before reusing its index. A different
                // order, missing field or duplicate falls back to the map.
                let mut in_order = self.named.len() == cells.len();
                for (i, (key, cell)) in cells.iter().enumerate() {
                    let c = if in_order && self.named[i].0.as_ref() == key {
                        i
                    } else {
                        in_order = false;
                        self.named_column(key)
                    };
                    self.named[c].1.put(c, r, || cell.clone(), rows);
                }
            }
        }
    }
}

/// Tables with more rows than this read every row each time: keeping a JS
/// row alive per row costs more than it saves there.
const CACHED_ROWS_MAX: usize = 20_000;
/// How many reads of any table's `data` a row stays cached without being
/// given again: a few, so tables updating in turn keep theirs.
const CACHED_READS: u64 = 4;

/// Rows read lately by the JS object they came from: a table given a new
/// array where most rows are the same objects (`next[i] = {...row}` on a
/// copy) reads only the new ones, as lists compare rows by identity
/// (`===`). A row changed in place is not read again: give it as a new
/// object.
#[derive(Default)]
struct RowCache {
    rows: rustc_hash::FxHashMap<[u64; 2], CachedRow>,
    generation: u64,
}

struct CachedRow {
    /// Keeps the row object alive, so its value names it alone.
    keep: Rc<dyn CallbackHandle>,
    cells: Rc<RowCells>,
    read: u64,
}

nsh_core::pooled_thread_local! {
    static ROWS: RefCell<RowCache> = RefCell::default();
}

impl RowCache {
    /// The cells of `row`: kept ones when it is the same object as a row
    /// read lately, else read (and kept when the host can keep it).
    fn row(&mut self, row: JsIn<'_>) -> Result<Rc<RowCells>, PropError> {
        let host = row.host();
        let key = row.raw().0;
        if let Some(cached) = self.rows.get_mut(&key) {
            // The raw value is only a hint (a host may reuse it for
            // another object): the kept object must be this one.
            let same = cached.keep.value(host).is_some_and(|kept| {
                let same = host.same_value(kept, row.raw());
                host.free(kept);
                same
            });
            if same {
                cached.read = self.generation;
                return Ok(cached.cells.clone());
            }
            self.rows.remove(&key);
        }
        let cells = Rc::new(RowCells::read(row)?);
        if let Some(keep) = host.retain(row.raw()) {
            self.rows.insert(
                key,
                CachedRow {
                    keep,
                    cells: cells.clone(),
                    read: self.generation,
                },
            );
        }
        Ok(cells)
    }

    /// Lets go of rows no table was given in the last few reads.
    fn evict(&mut self) {
        let oldest = self.generation.saturating_sub(CACHED_READS);
        self.rows.retain(|_, row| row.read > oldest);
    }
}

impl JsValue for DataTableRows {
    fn ts_type(_types: &mut TsTypes) -> String {
        "T[]".into()
    }

    fn from_js(value: JsIn<'_>) -> Result<Self, PropError> {
        let len = value
            .array_len()?
            .ok_or_else(|| value.expected("an array of rows"))?;
        let mut data = DataTableRows {
            len,
            ..Default::default()
        };
        ROWS.with(|cache| {
            // A row's getter running JS that reads another table's `data`
            // finds the cache busy: that read goes without it.
            let mut cache = cache
                .try_borrow_mut()
                .ok()
                .filter(|_| len <= CACHED_ROWS_MAX);
            if let Some(cache) = &mut cache {
                cache.generation += 1;
            }
            for r in 0..len {
                let row = value.index(r)?;
                let row = row.get();
                let cells = match (row.kind(), &mut cache) {
                    (JsKind::Array | JsKind::Object, Some(cache)) => cache.row(row)?,
                    (JsKind::Array | JsKind::Object, None) => Rc::new(RowCells::read(row)?),
                    _ => continue,
                };
                data.put(r, &cells);
            }
            if let Some(cache) = &mut cache {
                cache.evict();
            }
            data.finish();
            Ok(data)
        })
    }

    fn to_js<'a>(&self, host: &'a dyn JsHost) -> Result<JsOwned<'a>, PropError> {
        // Rows as objects of their named fields (array rows by position), a
        // column at a time: only the cells there are.
        let rows = (0..self.len)
            .map(|_| Ok(JsOwned::new(host, host.new_object()?)))
            .collect::<Result<Vec<_>, PropError>>()?;
        let named = self
            .names
            .iter()
            .map(|(k, &c)| (k.to_string(), &self.named[c].1));
        let indexed = self
            .indexed
            .iter()
            .enumerate()
            .map(|(i, c)| (i.to_string(), c));
        for (key, column) in named.chain(indexed) {
            for (r, cell) in column.iter() {
                let raw = match cell {
                    Cell::Empty => continue,
                    Cell::Number(n) => host.new_number(*n),
                    Cell::Bool(b) => host.new_bool(*b),
                    Cell::Text(s) => host.new_string(s)?,
                };
                host.set_field(rows[r].get().raw(), &key, raw)?;
            }
        }
        let raws = rows.into_iter().map(JsOwned::into_raw).collect();
        Ok(JsOwned::new(host, host.new_array(raws)?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rows_hash_follows_every_field_of_it_alone() {
        let rows = |b: &str| {
            DataTableRows::from_objects(vec![
                vec![("a", Cell::Text("1".into())), ("b", Cell::Text(b.into()))],
                vec![("a", Cell::Text("2".into())), ("b", Cell::Text("z".into()))],
            ])
        };
        let (x, y) = (rows("x"), rows("y"));
        assert_eq!(x.row_hash(0), rows("x").row_hash(0));
        assert_ne!(x.row_hash(0), y.row_hash(0));
        assert_eq!(x.row_hash(1), y.row_hash(1));
    }

    #[test]
    fn cells_holding_nan_are_equal() {
        assert_eq!(Cell::Number(f64::NAN), Cell::Number(f64::NAN));
        assert_ne!(Cell::Number(f64::NAN), Cell::Empty);
        assert_ne!(Cell::Number(1.0), Cell::Number(2.0));
        let rows = || DataTableRows::new(2).numbers("change", [f64::NAN, 1.5]);
        assert_eq!(rows(), rows(), "the same data with a NaN is unchanged");
        assert_eq!(rows().row_hash(0), rows().row_hash(0));
    }

    #[test]
    fn numbers_print_like_js() {
        assert_eq!(Cell::Number(3.0).text(), "3");
        assert_eq!(Cell::Number(-0.5).text(), "-0.5");
        assert_eq!(Cell::Number(f64::NAN).text(), "");
        assert_eq!(Cell::Bool(true).text(), "true");
        assert_eq!(Cell::Empty.text(), "");
    }

    #[test]
    fn rust_columns_fill_their_rows() {
        let rows = DataTableRows::new(3)
            .texts("symbol", ["AAPL", "MSFT", "NVDA", "past the rows"])
            .numbers("change", [1.2, -0.4, f64::NAN])
            .bools("open", [true])
            .numbers("change", [0.5]);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows.cell(2, "symbol", 0).text(), "NVDA");
        assert_eq!(
            rows.cell(0, "change", 0),
            &Cell::Number(0.5),
            "given again: replaced"
        );
        assert_eq!(rows.cell(1, "change", 0), &Cell::Empty);
        assert_eq!(rows.cell(0, "open", 0).text(), "true");
        assert_eq!(rows.cell(2, "open", 0), &Cell::Empty);
        assert_eq!(rows.cell(0, "missing", 5), &Cell::Empty);
        let signs = DataTableRows::new(2).numbers("change", [1.2, -0.4]);
        assert_eq!(signs.cell(0, "change", 0).sign(), Some(true));
        assert_eq!(signs.cell(1, "change", 0).sign(), Some(false));
        let owned = ["+1.2%".to_owned(), "\u{2212}0.4%".to_owned()];
        let borrowed = DataTableRows::new(2).texts("change", owned.iter().map(String::as_str));
        assert_eq!(borrowed.cell(0, "change", 0).text(), "+1.2%");
        assert_eq!(borrowed.cell(0, "change", 0).sign(), Some(true));
        assert_eq!(borrowed.cell(1, "change", 0).sign(), Some(false));
    }

    #[test]
    fn cells_are_found_by_key_or_position() {
        let objects = DataTableRows::from_objects(vec![
            vec![("a", Cell::Number(1.0)), ("b", Cell::Text("x".into()))],
            vec![("b", Cell::Text("y".into()))],
        ]);
        assert_eq!(objects.len(), 2);
        assert_eq!(objects.cell(0, "a", 7), &Cell::Number(1.0));
        assert_eq!(objects.cell(1, "a", 0), &Cell::Empty);
        assert_eq!(objects.cell(1, "b", 0).text(), "y");
        assert_eq!(objects.cell(9, "b", 0), &Cell::Empty);
        let arrays = DataTableRows::from_arrays(vec![
            vec![Cell::Number(1.0), Cell::Text("x".into())],
            vec![Cell::Number(2.0)],
        ]);
        assert_eq!(arrays.cell(1, "anything", 0), &Cell::Number(2.0));
        assert_eq!(arrays.cell(0, "anything", 1).text(), "x");
        assert_eq!(arrays.cell(1, "anything", 1), &Cell::Empty);
    }

    #[test]
    fn mixed_object_and_array_rows_keep_each_rows_cells() {
        let mut mixed = DataTableRows {
            len: 3,
            ..Default::default()
        };
        mixed.put(0, &RowCells::Array(vec![(0, Cell::Text("Fig".into()))]));
        mixed.put(
            1,
            &RowCells::Object(vec![
                ("name".into(), Cell::Text("Apple".into())),
                ("price".into(), Cell::Number(1.0)),
            ]),
        );
        mixed.put(
            2,
            &RowCells::Object(vec![("price".into(), Cell::Number(2.0))]),
        );

        assert_eq!(mixed.cell(0, "name", 0).text(), "Fig");
        assert_eq!(mixed.cell(0, "price", 1), &Cell::Empty);
        assert_eq!(mixed.cell(0, "missing", 0).text(), "Fig");
        assert_eq!(mixed.cell(1, "name", 0).text(), "Apple");
        assert_eq!(mixed.cell(1, "price", 1), &Cell::Number(1.0));
        assert_eq!(mixed.cell(2, "name", 0), &Cell::Empty);
        assert_eq!(mixed.cell(2, "price", 1), &Cell::Number(2.0));
        assert_eq!(mixed.cell(2, "missing", 0), &Cell::Empty);
    }

    #[test]
    fn rows_with_fields_of_their_own_stay_bounded_during_and_after_the_read() {
        const ROWS: usize = 20_000;
        let mut rows = DataTableRows::new(ROWS);
        for r in 0..ROWS {
            let cell = Cell::Number(r as f64);
            rows.put(r, &RowCells::Object(vec![(format!("id{r}"), cell)]));
        }
        let places =
            |rows: &DataTableRows| rows.named.iter().map(|(_, c)| c.places()).sum::<usize>();
        assert!(places(&rows) <= DENSE_PLACES + ROWS);
        rows.finish();
        assert!(places(&rows) <= DENSE_PLACES + ROWS);
        assert_eq!(rows.cell(0, "id0", 0), &Cell::Number(0.0));
        assert_eq!(rows.cell(19_999, "id19999", 0), &Cell::Number(19_999.0));
        assert_eq!(rows.cell(19_998, "id19999", 0), &Cell::Empty);
    }

    #[test]
    fn one_wide_row_and_a_high_array_position_leave_the_other_rows_empty() {
        let mut rows = DataTableRows::new(1_000_000);
        let wide = (0..4_096).map(|i| (format!("c{i}"), Cell::Bool(true)));
        rows.put(0, &RowCells::Object(wide.collect()));
        rows.put(999_999, &RowCells::Array(vec![(4_095, Cell::Bool(true))]));
        rows.finish();
        assert!(rows.named.iter().map(|(_, c)| c.places()).sum::<usize>() <= DENSE_PLACES + 4_096);
        assert_eq!(rows.indexed.iter().map(Column::places).sum::<usize>(), 1);
        assert_eq!(rows.cell(0, "c4095", 0), &Cell::Bool(true));
        assert_eq!(rows.cell(1, "c4095", 4_095), &Cell::Empty);
        assert_eq!(rows.cell(999_999, "c4095", 4_095), &Cell::Bool(true));
    }

    #[test]
    fn optional_fields_and_late_starts_within_budget_use_full_columns() {
        let mut rows = DataTableRows::new(20_000);
        for r in 0..60 {
            rows.put(r, &RowCells::Array(vec![(r, Cell::Bool(true))]));
        }
        rows.put(19_999, &RowCells::Array(vec![(0, Cell::Bool(false))]));
        rows.finish();
        assert!(rows.indexed_masks.is_empty());
        assert!(rows.indexed.iter().all(|c| c.cells.len() == rows.len()));
        assert_eq!(rows.cell(0, "", 59), &Cell::Empty);
        assert_eq!(rows.cell(59, "", 59), &Cell::Bool(true));
        assert_eq!(rows.cell(19_999, "", 0), &Cell::Bool(false));
    }

    #[test]
    fn columns_with_any_gaps_read_compare_and_export_as_they_were_put() {
        const ROWS: usize = 1_024;
        let patterns: [fn(usize) -> bool; 8] = [
            |_| true,
            |r| r >= 700,
            |r| r == 0 || r >= 100,
            |r| r % 97 == 5,
            |r| r < 50 || r % 200 == 0,
            |r| r % PLACES_PER_CELL == 0,
            |r| r % (PLACES_PER_CELL + 1) == 0,
            |_| false,
        ];
        for (p, filled) in patterns.into_iter().enumerate() {
            let cell = |r: usize| match filled(r) {
                true => Cell::Number(r as f64),
                false => Cell::Empty,
            };
            let c = DENSE_PLACES / ROWS;
            let mut put = Column::default();
            for r in (0..ROWS).filter(|&r| filled(r)) {
                put.put(c, r, || cell(r), ROWS);
            }
            put.finish();
            for r in 0..=ROWS {
                let expected = if r < ROWS { cell(r) } else { Cell::Empty };
                assert_eq!(
                    put.get(r).cloned().unwrap_or_default(),
                    expected,
                    "{p}: {r}"
                );
            }
            let held = (0..ROWS).filter(|&r| filled(r)).count();
            assert!(put.places() <= held * PLACES_PER_CELL, "pattern {p}");
            let mut set = Column::default();
            set.set(c, ROWS, (0..ROWS).map(cell));
            assert_eq!(put, set, "pattern {p}");
            let mut there = put.iter().filter(|(_, c)| **c != Cell::Empty);
            assert!(
                (0..ROWS)
                    .filter(|&r| filled(r))
                    .all(|r| there.next() == Some((r, &cell(r))))
            );
            assert!(there.next().is_none());
        }
    }

    #[test]
    fn duplicate_keys_count_once_and_promotion_finishes_during_the_read() {
        const ROWS: usize = 1_001;
        let c = DENSE_PLACES / ROWS;
        let mut column = Column::default();
        let count = ROWS.div_ceil(PLACES_PER_CELL);
        for row in 0..count - 1 {
            column.put(c, row, || Cell::Number(1.), ROWS);
            column.put(c, row, || Cell::Number(2.), ROWS);
        }
        assert!(column.cells.is_empty());
        assert_eq!(column.sparse.as_ref().unwrap().cells.len(), count - 1);
        column.put(c, ROWS - 1, || Cell::Number(3.), ROWS);
        assert_eq!(column.cells.len(), ROWS);
        assert_eq!(column.places(), ROWS);
        column.put(c, ROWS - 1, || Cell::Number(4.), ROWS);
        column.finish();
        assert!(column.sparse.is_none());
        assert_eq!(column.get(0), Some(&Cell::Number(2.)));
        assert_eq!(column.get(ROWS - 1), Some(&Cell::Number(4.)));
        column.set(c, ROWS, [Cell::Bool(true)].into_iter());
        assert_eq!(column.places(), 1);
        assert_eq!(column.get(ROWS - 1), None);
        column.set(c, ROWS, std::iter::repeat(Cell::Bool(false)));
        assert_eq!(column.places(), ROWS);
        assert_eq!(column.get(ROWS - 1), Some(&Cell::Bool(false)));
    }

    #[test]
    fn sparse_rows_that_share_a_bit_still_read_and_hash_independently() {
        let make = |last: bool| {
            let mut rows = DataTableRows::new(DENSE_PLACES + 1);
            rows.put(0, &RowCells::Object(vec![("a".into(), Cell::Bool(true))]));
            rows.put(128, &RowCells::Array(vec![(0, Cell::Bool(false))]));
            rows.put(256, &RowCells::Object(vec![("a".into(), Cell::Bool(last))]));
            rows.finish();
            rows
        };
        let rows = make(true);
        let other = make(false);
        assert_eq!(rows.cell(128, "a", 0), &Cell::Bool(false));
        assert_eq!(rows.cell(256, "a", 0), &Cell::Bool(true));
        assert_eq!(rows.cell(384, "a", 0), &Cell::Empty);
        assert_eq!(rows.cell(usize::MAX, "a", 0), &Cell::Empty);
        assert_eq!(rows.row_hash(128), other.row_hash(128));
        assert_ne!(rows.row_hash(256), other.row_hash(256));
        assert_ne!(rows, other);
        assert_eq!(rows.clone().bools("a", [false]), other.bools("a", [false]));
        assert_eq!(
            DataTableRows::new(usize::MAX)
                .bools("a", [true])
                .cell(0, "a", 0),
            &Cell::Bool(true)
        );
    }

    #[test]
    fn a_reordered_missing_or_repeated_field_still_goes_by_name() {
        let n = Cell::Number;
        let rows = DataTableRows::from_objects(vec![
            vec![("a", n(1.)), ("b", n(2.))],
            vec![("a", n(3.)), ("b", n(4.))],
            vec![("b", n(6.)), ("a", n(5.))],
            vec![("a", n(7.)), ("a", n(8.))],
            vec![("a", n(9.)), ("c", n(10.))],
        ]);
        let by_column = DataTableRows::new(5)
            .numbers("a", [1., 3., 5., 8., 9.])
            .numbers("b", [2., 4., 6.])
            .numbers("c", [f64::NAN, f64::NAN, f64::NAN, f64::NAN, 10.]);
        assert_eq!(rows, by_column);
        for row in 0..rows.len() {
            assert_eq!(rows.row_hash(row), by_column.row_hash(row));
        }
        let extend = |rows: DataTableRows| rows.bools("d", [true]).numbers("a", [11.]);
        let changed = extend(rows);
        let expected = extend(by_column);
        assert_eq!(changed, expected);
        assert_eq!(changed.row_hash(0), expected.row_hash(0));
    }

    #[test]
    fn a_column_at_its_bound_moves_few_times() {
        const ROWS: usize = 100_000;
        let mut column = Column::default();
        let (mut moves, mut room) = (0, 0);
        for row in (0..ROWS).step_by(PLACES_PER_CELL) {
            column.put(DENSE_PLACES / ROWS, row, || Cell::Bool(true), ROWS);
            moves += usize::from(column.places() != room);
            room = column.places();
        }
        assert!(moves < 20, "{moves}");
        assert_eq!(room, ROWS);
    }

    #[test]
    fn sparse_array_cells_keep_their_positions_on_export() {
        const ROWS: usize = 2_048;
        let position = DENSE_PLACES / ROWS;
        let mut data = vec![serde_json::Value::Null; ROWS];
        let mut wide = vec![serde_json::Value::Null; position];
        wide.push(serde_json::json!("last"));
        data[ROWS - 1] = serde_json::Value::Array(wide);
        let rows: DataTableRows =
            nsh_core::element::from_json(&serde_json::Value::Array(data)).unwrap();
        assert!(rows.indexed[position].sparse.is_some());
        let exported = nsh_core::element::to_json(&rows).unwrap();
        assert_eq!(exported[0], serde_json::json!({}));
        assert_eq!(
            exported[ROWS - 1],
            serde_json::json!({(position.to_string()): "last"})
        );
    }

    #[test]
    fn sparse_array_positions_can_share_a_bit() {
        let mut rows = DataTableRows::new(DENSE_PLACES + 1);
        rows.put(0, &RowCells::Array(vec![(0, Cell::Bool(true))]));
        rows.put(2, &RowCells::Array(vec![(64, Cell::Bool(false))]));
        rows.finish();
        assert_eq!(rows.cell(0, "", 0), &Cell::Bool(true));
        assert_eq!(rows.cell(2, "", 64), &Cell::Bool(false));
        assert_eq!(rows.cell(0, "", 64), &Cell::Empty);
        assert_eq!(rows.cell(2, "", 0), &Cell::Empty);
        assert_eq!(rows.cell(usize::MAX, "", 0), &Cell::Empty);
        assert_ne!(rows.row_hash(0), rows.row_hash(2));
    }

    #[test]
    fn rows_go_to_json_and_back() {
        let json = serde_json::json!([{ "a": 1, "b": "x" }, {}, { "c": true }]);
        let rows: DataTableRows = nsh_core::element::from_json(&json).unwrap();
        assert_eq!(nsh_core::element::to_json(&rows).unwrap(), json);
    }
}
