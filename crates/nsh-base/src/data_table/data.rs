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

/// How many places a column's list may have for each cell it holds.
const PLACES_PER_CELL: usize = 4;

/// The cells of one field, in the room of what they hold rather than of the
/// table's rows: rows may each have fields of their own (objects keyed by an
/// id), and a place per row for every field would grow as rows × fields.
///
/// It is dense or sparse, and once [`Column::finish`]ed the same cells are
/// always held the same way, so columns compare as they are.
#[derive(Debug, Clone, Default, PartialEq)]
struct Column {
    /// The row of the first of `cells`.
    start: usize,
    /// How many of `cells` are filled.
    held: usize,
    /// A dense column's: a place for every row from `start` to the last with
    /// a cell, at most [`PLACES_PER_CELL`] for each filled one.
    cells: Vec<Cell>,
    /// A sparse column's (one with wide gaps): the rows with a cell, in
    /// order. Apart from `cells`, so that reading a dense one asks nothing
    /// more.
    sparse: Vec<(usize, Cell)>,
}

impl Column {
    /// The column of `cells`, one for each row from the first.
    fn from_cells(mut cells: Vec<Cell>) -> Self {
        let end = cells
            .iter()
            .rposition(|c| *c != Cell::Empty)
            .map_or(0, |last| last + 1);
        cells.truncate(end);
        let start = cells.iter().take_while(|c| **c == Cell::Empty).count();
        cells.drain(..start);
        let mut column = Column {
            start,
            held: cells.iter().filter(|c| **c != Cell::Empty).count(),
            cells,
            sparse: Vec::new(),
        };
        if column.cells.len() > column.held * PLACES_PER_CELL {
            column.make_sparse();
        }
        column.finish();
        column
    }

    fn make_sparse(&mut self) {
        let Column { start, cells, .. } = std::mem::take(self);
        self.sparse = (start..)
            .zip(cells)
            .filter(|(_, c)| *c != Cell::Empty)
            .collect();
    }

    /// Puts `cell`, not a gap, in `row` of a table of `rows`: past those put
    /// before, or the last of them again (field names that differ only in lone
    /// surrogates read alike), whose cell it replaces.
    fn put(&mut self, row: usize, cell: Cell, rows: usize) {
        if let Some(last) = self.sparse.last_mut() {
            if last.0 == row {
                last.1 = cell;
            } else {
                self.sparse.push((row, cell));
            }
            return;
        }
        if self.cells.is_empty() {
            // Room for this one alone: it may stay the only one.
            self.start = row;
            self.held = 1;
            self.cells = vec![cell];
            return;
        }
        let at = row - self.start;
        if at < self.cells.len() {
            debug_assert_eq!(at + 1, self.cells.len(), "rows are put in order");
            self.cells[at] = cell;
            return;
        }
        self.held += 1;
        let most = self.held * PLACES_PER_CELL;
        if at >= most {
            self.make_sparse();
            self.sparse.push((row, cell));
            return;
        }
        if at >= self.cells.capacity() {
            // All the room it may have, and at least twice what it had (a cell
            // every few rows fills it just as it grows): it moves few times.
            let places = most.max(self.cells.capacity() * 2);
            let places = places.min(rows - self.start).max(at + 1);
            self.cells.reserve_exact(places - self.cells.len());
        }
        if at > self.cells.len() {
            self.cells.resize(at, Cell::Empty);
        }
        self.cells.push(cell);
    }

    /// Ends the column: no more cells are put. One that was sparse at first
    /// may no longer be, and spare room goes.
    fn finish(&mut self) {
        if let (Some((start, _)), Some((last, _))) = (self.sparse.first(), self.sparse.last()) {
            let (start, held) = (*start, self.sparse.len());
            let places = last - start + 1;
            if places <= held * PLACES_PER_CELL {
                let mut cells = Vec::with_capacity(places);
                for (row, cell) in std::mem::take(&mut self.sparse) {
                    cells.resize(row - start, Cell::Empty);
                    cells.push(cell);
                }
                *self = Column {
                    start,
                    held,
                    cells,
                    sparse: Vec::new(),
                };
            }
        }
        self.cells.shrink_to_fit();
        self.sparse.shrink_to_fit();
    }

    /// The cell of `row`; `None` or [`Cell::Empty`] for a gap.
    #[inline]
    fn get(&self, row: usize) -> Option<&Cell> {
        // A row before `start` wraps past any length.
        match self.cells.get(row.wrapping_sub(self.start)) {
            None if !self.sparse.is_empty() => self.get_sparse(row),
            cell => cell,
        }
    }

    fn get_sparse(&self, row: usize) -> Option<&Cell> {
        let at = self.sparse.binary_search_by_key(&row, |(r, _)| *r).ok()?;
        Some(&self.sparse[at].1)
    }

    /// Its cells and their rows, in order (gaps of a dense one too).
    fn iter(&self) -> impl Iterator<Item = (usize, &Cell)> {
        (self.start..)
            .zip(&self.cells)
            .chain(self.sparse.iter().map(|(row, cell)| (*row, cell)))
    }

    /// How many places it has room for.
    #[cfg(test)]
    fn places(&self) -> usize {
        self.cells.capacity() + self.sparse.capacity()
    }
}

/// The rows of a table: columns of cells by field name and by position.
#[derive(Debug, Clone, Default)]
pub struct DataTableRows {
    len: usize,
    /// Columns by the field of object rows they hold.
    named: Vec<Column>,
    names: FxHashMap<String, usize>,
    /// Columns by position of array rows.
    indexed: Vec<Column>,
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
        let cells = cells.take(self.len).collect();
        *self.named_column(key) = Column::from_cells(cells);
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
    pub(crate) fn cell(&self, row: usize, key: &str, position: usize) -> &Cell {
        static EMPTY: Cell = Cell::Empty;
        // A named column can come from another row in a mix of objects and arrays.
        if !self.named.is_empty()
            && let Some(&c) = self.names.get(key)
            && let Some(cell) = self.named[c].get(row)
            && !matches!(cell, Cell::Empty)
        {
            return cell;
        }
        self.indexed
            .get(position)
            .and_then(|column| column.get(row))
            .unwrap_or(&EMPTY)
    }

    /// A hash of every field of `row` (0-based among the rows given): the
    /// same while none of them changes.
    pub(crate) fn row_hash(&self, row: usize) -> u64 {
        let mut h = FxHasher::default();
        for (key, &c) in &self.names {
            key.hash(&mut h);
            hash_cell(self.named[c].get(row), &mut h);
        }
        for column in &self.indexed {
            hash_cell(column.get(row), &mut h);
        }
        h.finish()
    }

    fn named_column(&mut self, key: &str) -> &mut Column {
        let at = match self.names.get(key) {
            Some(&at) => at,
            None => {
                self.named.push(Column::default());
                self.names.insert(key.to_owned(), self.named.len() - 1);
                self.named.len() - 1
            }
        };
        &mut self.named[at]
    }

    fn indexed_column(&mut self, position: usize) -> &mut Column {
        while self.indexed.len() <= position {
            self.indexed.push(Column::default());
        }
        &mut self.indexed[position]
    }

    /// Ends the columns: every row was put.
    fn finish(&mut self) {
        for column in self.named.iter_mut().chain(&mut self.indexed) {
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
        self.len == other.len
            && self.named == other.named
            && self.indexed == other.indexed
            && self.names == other.names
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
                for (c, cell) in cells {
                    self.indexed_column(*c).put(r, cell.clone(), rows);
                }
            }
            RowCells::Object(cells) => {
                for (key, cell) in cells {
                    self.named_column(key).put(r, cell.clone(), rows);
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
        let named = self.names.iter().map(|(k, &c)| (k.clone(), &self.named[c]));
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

    /// The places the columns of `rows` have room for.
    fn places(rows: &DataTableRows) -> usize {
        rows.named
            .iter()
            .chain(&rows.indexed)
            .map(Column::places)
            .sum()
    }

    /// Rows keyed by an id of their own (JSON of `{ [id]: value }`) hold a
    /// cell each, not a place for every row in every field.
    #[test]
    fn rows_with_fields_of_their_own_take_the_room_of_their_cells() {
        const ROWS: usize = 20_000;
        let mut rows = DataTableRows::new(ROWS);
        for r in 0..ROWS {
            let cell = Cell::Number(r as f64);
            rows.put(r, &RowCells::Object(vec![(format!("id{r}"), cell)]));
        }
        assert_eq!(places(&rows), ROWS, "before the end of the read too");
        rows.finish();
        assert_eq!(places(&rows), ROWS);
        assert_eq!(rows.cell(0, "id0", 0), &Cell::Number(0.0));
        assert_eq!(rows.cell(19_999, "id19999", 0), &Cell::Number(19_999.0));
        assert_eq!(rows.cell(19_998, "id19999", 0), &Cell::Empty);
    }

    /// One row of many fields among many rows, as an object or an array.
    #[test]
    fn a_wide_row_takes_the_room_of_its_cells() {
        let mut rows = DataTableRows::new(1_000_000);
        let wide = (0..4_096).map(|i| (format!("c{i}"), Cell::Bool(true)));
        rows.put(0, &RowCells::Object(wide.collect()));
        rows.put(999_999, &RowCells::Array(vec![(4_095, Cell::Bool(true))]));
        rows.finish();
        assert_eq!(places(&rows), 4_097);
        assert_eq!(rows.cell(0, "c4095", 0), &Cell::Bool(true));
        assert_eq!(rows.cell(999_999, "", 4_095), &Cell::Bool(true));
    }

    /// Whatever the gaps, a column reads as the rows put in it, in bounded
    /// room, and the same rows make equal columns however they were made.
    #[test]
    fn columns_with_any_gaps_read_as_they_were_put() {
        // Gap patterns by row: dense, a late start, a wide gap filled in
        // later, sparse, dense then sparse.
        let patterns: [fn(usize) -> bool; 7] = [
            |_| true,
            |r| r >= 700,
            |r| r == 0 || r >= 100,
            |r| r % 97 == 5,
            |r| r < 50 || r % 200 == 0,
            |r| r % 4 == 0,
            |_| false,
        ];
        for (p, filled) in patterns.into_iter().enumerate() {
            let cell = |r: usize| match filled(r) {
                true => Cell::Number(r as f64),
                false => Cell::Empty,
            };
            let mut put = Column::default();
            for r in (0..1_000).filter(|&r| filled(r)) {
                put.put(r, cell(r), 1_000);
                assert_eq!(put.get(r), Some(&cell(r)), "pattern {p}");
            }
            put.finish();
            for r in 0..1_002 {
                let expected = if r < 1_000 { cell(r) } else { Cell::Empty };
                assert_eq!(
                    put.get(r).cloned().unwrap_or_default(),
                    expected,
                    "{p}: {r}"
                );
            }
            let held = (0..1_000).filter(|&r| filled(r)).count();
            assert!(put.places() <= held * PLACES_PER_CELL, "pattern {p}");
            assert_eq!(
                put,
                Column::from_cells((0..1_000).map(cell).collect()),
                "{p}"
            );
            let mut there = put.iter().filter(|(_, c)| **c != Cell::Empty);
            assert!(
                (0..1_000)
                    .filter(|&r| filled(r))
                    .all(|r| there.next() == Some((r, &cell(r))))
            );
            assert!(there.next().is_none());
        }
        let mostly = Column::from_cells((0..1_000).map(|r| Cell::Bool(r > 0)).collect());
        assert!(mostly.sparse.is_empty());
    }

    /// A host may read two field names of a row alike: the last one counts.
    #[test]
    fn a_field_given_twice_in_a_row_keeps_the_last() {
        let number = |r: usize| Cell::Number(r as f64);
        // The first cell of a column, one of a dense column and of a sparse one.
        for before in [vec![], vec![4], vec![0]] {
            let (mut twice, mut once) = (Column::default(), Column::default());
            for row in before {
                twice.put(row, number(row), 1_000);
                once.put(row, number(row), 1_000);
            }
            twice.put(8, Cell::Bool(true), 1_000);
            twice.put(8, number(8), 1_000);
            once.put(8, number(8), 1_000);
            for column in [&mut twice, &mut once] {
                column.put(9, number(9), 1_000);
                column.finish();
            }
            assert_eq!(twice, once);
            assert_eq!(twice.get(8), Some(&number(8)));
            assert_eq!(twice.get(9), Some(&number(9)));
        }
    }

    /// A cell every few rows keeps a dense column at its bound: it still
    /// grows by doubling, not a few places at every cell.
    #[test]
    fn a_column_at_its_bound_moves_few_times() {
        const ROWS: usize = 100_000;
        let mut column = Column::default();
        let (mut moves, mut room) = (0, 0);
        for row in (0..ROWS).step_by(PLACES_PER_CELL) {
            column.put(row, Cell::Bool(true), ROWS);
            assert!(column.sparse.is_empty());
            moves += usize::from(column.places() != room);
            room = column.places();
        }
        assert!(moves < 20, "{moves}");
        assert!(room <= ROWS);
    }

    #[test]
    fn rows_go_to_json_and_back() {
        let json = serde_json::json!([{ "a": 1, "b": "x" }, {}, { "c": true }]);
        let rows: DataTableRows = nsh_core::element::from_json(&json).unwrap();
        assert_eq!(nsh_core::element::to_json(&rows).unwrap(), json);
    }
}
