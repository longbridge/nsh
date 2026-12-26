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

/// Most cells (`rows × columns`) [`DataTableRows::from_js`] allocates across
/// its dense columns, matching the JS entry budget (`1 << 20`) so a sparse
/// array or wide row cannot multiply a small JS payload into gigabytes on the
/// Rust heap.
const MAX_TABLE_CELLS: usize = 1 << 20;

/// The rows of a table: columns of cells by field name and by position.
#[derive(Debug, Clone, Default)]
pub struct DataTableRows {
    len: usize,
    /// Columns by the field of object rows they hold.
    named: Vec<Vec<Cell>>,
    names: FxHashMap<String, usize>,
    /// Columns by position of array rows.
    indexed: Vec<Vec<Cell>>,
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
        let len = self.len;
        let column = self.named_column(key);
        column.clear();
        column.extend(cells.take(len));
        column.resize(len, Cell::Empty);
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

    #[inline]
    fn fits_cell_budget(&self, total_columns: usize) -> bool {
        total_columns
            .checked_mul(self.len)
            .is_some_and(|n| n <= MAX_TABLE_CELLS)
    }

    fn check_cell_budget(&self, total_columns: usize) -> Result<(), PropError> {
        if !self.fits_cell_budget(total_columns) {
            return Err(PropError(format!(
                "table data exceeds the maximum of {MAX_TABLE_CELLS} cells ({} rows × {total_columns} columns)",
                self.len
            )));
        }
        Ok(())
    }

    fn named_column(&mut self, key: &str) -> &mut Vec<Cell> {
        let at = match self.names.get(key) {
            Some(&at) => at,
            None => {
                self.named.push(vec![Cell::Empty; self.len]);
                self.names.insert(key.to_owned(), self.named.len() - 1);
                self.named.len() - 1
            }
        };
        &mut self.named[at]
    }

    fn try_named_column(&mut self, key: &str) -> Result<&mut Vec<Cell>, PropError> {
        let at = match self.names.get(key) {
            Some(&at) => at,
            None => {
                let total_columns = self
                    .named
                    .len()
                    .checked_add(self.indexed.len())
                    .and_then(|n| n.checked_add(1))
                    .ok_or_else(|| {
                        PropError(format!(
                            "table data exceeds the maximum of {MAX_TABLE_CELLS} cells"
                        ))
                    })?;
                self.check_cell_budget(total_columns)?;
                self.named.push(vec![Cell::Empty; self.len]);
                self.names.insert(key.to_owned(), self.named.len() - 1);
                self.named.len() - 1
            }
        };
        Ok(&mut self.named[at])
    }

    #[cfg(test)]
    fn indexed_column(&mut self, position: usize) -> &mut Vec<Cell> {
        while self.indexed.len() <= position {
            self.indexed.push(vec![Cell::Empty; self.len]);
        }
        &mut self.indexed[position]
    }

    fn try_indexed_column(&mut self, position: usize) -> Result<&mut Vec<Cell>, PropError> {
        if position >= self.indexed.len() {
            let new_indexed = position.checked_add(1).ok_or_else(|| {
                PropError(format!(
                    "table data exceeds the maximum of {MAX_TABLE_CELLS} cells"
                ))
            })?;
            let total_columns = self.named.len().checked_add(new_indexed).ok_or_else(|| {
                PropError(format!(
                    "table data exceeds the maximum of {MAX_TABLE_CELLS} cells"
                ))
            })?;
            self.check_cell_budget(total_columns)?;
            while self.indexed.len() <= position {
                self.indexed.push(vec![Cell::Empty; self.len]);
            }
        }
        Ok(&mut self.indexed[position])
    }

    /// Rows made of `rows`, each a list of cells by position.
    #[cfg(test)]
    pub(crate) fn from_arrays(rows: Vec<Vec<Cell>>) -> DataTableRows {
        let mut data = DataTableRows {
            len: rows.len(),
            ..Default::default()
        };
        for (r, row) in rows.into_iter().enumerate() {
            for (c, cell) in row.into_iter().enumerate() {
                data.indexed_column(c)[r] = cell;
            }
        }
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
            for (key, cell) in row {
                data.named_column(key)[r] = cell;
            }
        }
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
    /// Puts `cells` in row `r`, refusing dense allocations past [`MAX_TABLE_CELLS`].
    fn try_put(&mut self, r: usize, cells: &RowCells) -> Result<(), PropError> {
        match cells {
            RowCells::Array(cells) => {
                if let Some(max_col) = cells.iter().map(|(c, _)| *c).max()
                    && max_col >= self.indexed.len()
                {
                    let new_indexed = max_col.checked_add(1).ok_or_else(|| {
                        PropError(format!(
                            "table data exceeds the maximum of {MAX_TABLE_CELLS} cells"
                        ))
                    })?;
                    let total_columns =
                        self.named.len().checked_add(new_indexed).ok_or_else(|| {
                            PropError(format!(
                                "table data exceeds the maximum of {MAX_TABLE_CELLS} cells"
                            ))
                        })?;
                    self.check_cell_budget(total_columns)?;
                }
                for (c, cell) in cells {
                    self.try_indexed_column(*c)?[r] = cell.clone();
                }
            }
            RowCells::Object(cells) => {
                // Fast path: if treating every field in this row as a new
                // column still fits within the cell budget, skip the pre-scan
                // so ordinary updates hash each field name only once.
                let upper_bound_cols = self
                    .named
                    .len()
                    .saturating_add(self.indexed.len())
                    .saturating_add(cells.len());
                if !self.fits_cell_budget(upper_bound_cols) {
                    // Pre-check all newly introduced columns before allocating
                    // any dense column vector, so a wide row on a large sparse
                    // array allocates zero column buffers before failing.
                    let new_cols = cells
                        .iter()
                        .filter(|(key, _)| !self.names.contains_key(key.as_str()))
                        .count();
                    if new_cols > 0 {
                        let total_columns = self
                            .named
                            .len()
                            .checked_add(self.indexed.len())
                            .and_then(|n| n.checked_add(new_cols))
                            .ok_or_else(|| {
                                PropError(format!(
                                    "table data exceeds the maximum of {MAX_TABLE_CELLS} cells"
                                ))
                            })?;
                        self.check_cell_budget(total_columns)?;
                    }
                }
                for (key, cell) in cells {
                    self.try_named_column(key)?[r] = cell.clone();
                }
            }
        }
        Ok(())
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
    /// Returns cached cells if `row` is the same object as a row read lately,
    /// bumping its generation, or `None` on a miss.
    fn get(&mut self, row: JsIn<'_>) -> Option<Rc<RowCells>> {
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
                return Some(cached.cells.clone());
            }
            self.rows.remove(&key);
        }
        None
    }

    /// Retains `row` and its decoded `cells` when the host supports retention,
    /// returning its cache key so a rejected table read can roll back newly
    /// retained entries.
    fn insert(&mut self, row: JsIn<'_>, cells: &Rc<RowCells>) -> Option<[u64; 2]> {
        let keep = row.host().retain(row.raw())?;
        let key = row.raw().0;
        self.rows.insert(
            key,
            CachedRow {
                keep,
                cells: cells.clone(),
                read: self.generation,
            },
        );
        Some(key)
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
            let mut newly_inserted = Vec::new();
            let result = (|| {
                for r in 0..len {
                    let row = value.index(r)?;
                    let row = row.get();
                    if !matches!(row.kind(), JsKind::Array | JsKind::Object) {
                        continue;
                    }
                    if let Some(cache) = &mut cache
                        && let Some(cells) = cache.get(row)
                    {
                        data.try_put(r, &cells)?;
                        continue;
                    }
                    let cells = Rc::new(RowCells::read(row)?);
                    data.try_put(r, &cells)?;
                    if let Some(cache) = &mut cache
                        && let Some(key) = cache.insert(row, &cells)
                    {
                        newly_inserted.push(key);
                    }
                }
                Ok(data)
            })();
            if let Some(cache) = &mut cache {
                if result.is_err() {
                    for key in newly_inserted {
                        cache.rows.remove(&key);
                    }
                }
                cache.evict();
            }
            result
        })
    }

    fn to_js<'a>(&self, host: &'a dyn JsHost) -> Result<JsOwned<'a>, PropError> {
        // Rows as objects of their named fields (array rows by position).
        let mut rows = Vec::with_capacity(self.len);
        for r in 0..self.len {
            let row = JsOwned::new(host, host.new_object()?);
            let named = self.names.iter().map(|(k, &c)| (k.clone(), &self.named[c]));
            let indexed = self
                .indexed
                .iter()
                .enumerate()
                .map(|(i, c)| (i.to_string(), c));
            for (key, column) in named.chain(indexed) {
                let raw = match &column[r] {
                    Cell::Empty => continue,
                    Cell::Number(n) => host.new_number(*n),
                    Cell::Bool(b) => host.new_bool(*b),
                    Cell::Text(s) => host.new_string(s)?,
                };
                host.set_field(row.get().raw(), &key, raw)?;
            }
            rows.push(row);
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
        mixed
            .try_put(0, &RowCells::Array(vec![(0, Cell::Text("Fig".into()))]))
            .unwrap();
        mixed
            .try_put(
                1,
                &RowCells::Object(vec![
                    ("name".into(), Cell::Text("Apple".into())),
                    ("price".into(), Cell::Number(1.0)),
                ]),
            )
            .unwrap();
        mixed
            .try_put(
                2,
                &RowCells::Object(vec![("price".into(), Cell::Number(2.0))]),
            )
            .unwrap();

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
    fn sparse_wide_rows_are_rejected_before_allocating_past_cell_cap() {
        // Repro from #8140: 400 keys on row 0 of a 10,000-row sparse array (4M cells > cap).
        let mut data = DataTableRows {
            len: 10_000,
            ..Default::default()
        };
        let wide_obj = RowCells::Object(
            (0..400)
                .map(|i| (format!("c{i}"), Cell::Number(1.0)))
                .collect(),
        );
        let err = data.try_put(0, &wide_obj).unwrap_err();
        assert!(err.0.contains("maximum"), "{err}");
        assert!(
            data.named.is_empty(),
            "must reject before allocating columns"
        );

        // Huge sparse array with a single populated wide row (500,000 × 4,096 would be ~45.8 GiB).
        let mut huge = DataTableRows {
            len: 500_000,
            ..Default::default()
        };
        let huge_obj = RowCells::Object(
            (0..4_096)
                .map(|i| (format!("k{i}"), Cell::Number(1.0)))
                .collect(),
        );
        assert!(huge.try_put(0, &huge_obj).is_err());
        assert!(huge.named.is_empty());

        // Sparse array row with a high column index (10,000 × 201 > cap).
        let mut sparse_arr = DataTableRows {
            len: 10_000,
            ..Default::default()
        };
        assert!(
            sparse_arr
                .try_put(0, &RowCells::Array(vec![(200, Cell::Number(1.0))]))
                .is_err()
        );
        assert!(sparse_arr.indexed.is_empty());

        // Overflowing row count × column count must not wrap or panic.
        let mut overflow = DataTableRows {
            len: usize::MAX,
            ..Default::default()
        };
        assert!(
            overflow
                .try_put(0, &RowCells::Object(vec![("a".into(), Cell::Number(1.0))]))
                .is_err()
        );
        assert!(
            overflow
                .try_put(0, &RowCells::Array(vec![(0, Cell::Number(1.0))]))
                .is_err()
        );

        // Exact cap (1,024 × 1,024 = 1,048,576) succeeds; adding 1 more column fails.
        let mut at_cap = DataTableRows {
            len: 1_024,
            ..Default::default()
        };
        let cap_obj = RowCells::Object(
            (0..1_024)
                .map(|i| (format!("c{i}"), Cell::Number(1.0)))
                .collect(),
        );
        at_cap.try_put(0, &cap_obj).unwrap();
        assert_eq!(at_cap.named.len(), 1_024);
        assert!(
            at_cap
                .try_put(
                    0,
                    &RowCells::Object(vec![("extra".into(), Cell::Number(1.0))]),
                )
                .is_err()
        );
        assert!(
            at_cap
                .try_put(0, &RowCells::Array(vec![(0, Cell::Number(1.0))]))
                .is_err()
        );
    }

    #[test]
    fn rejected_over_budget_reads_do_not_retain_or_block_row_cache_eviction() {
        use nsh_core::{
            JsonValue,
            element::{ClassInstance, JsCall, JsRaw},
        };

        enum TestVal {
            Undefined,
            Number(f64),
            SparseArray {
                len: usize,
                items: Vec<(usize, JsRaw)>,
            },
            Object(Vec<(String, JsRaw)>),
        }

        struct Kept(JsRaw);

        impl CallbackHandle for Kept {
            fn call_now(&self, _call: JsCall) {}
            fn post(&self, _call: JsCall) {}
            fn value(&self, _host: &dyn JsHost) -> Option<JsRaw> {
                Some(self.0)
            }
        }

        #[derive(Default)]
        struct TestHost {
            values: RefCell<Vec<TestVal>>,
        }

        impl TestHost {
            fn put(&self, v: TestVal) -> JsRaw {
                let mut values = self.values.borrow_mut();
                let id = values.len() as u64;
                values.push(v);
                JsRaw([id, 0])
            }

            fn object(&self, fields: usize) -> JsRaw {
                let entries = (0..fields)
                    .map(|i| (format!("c{i}"), self.put(TestVal::Number(i as f64))))
                    .collect();
                self.put(TestVal::Object(entries))
            }

            fn sparse_array(&self, len: usize, items: Vec<(usize, JsRaw)>) -> JsRaw {
                self.put(TestVal::SparseArray { len, items })
            }
        }

        impl JsHost for TestHost {
            fn kind(&self, v: JsRaw) -> JsKind {
                match &self.values.borrow()[v.0[0] as usize] {
                    TestVal::Undefined => JsKind::Undefined,
                    TestVal::Number(_) => JsKind::Number,
                    TestVal::SparseArray { .. } => JsKind::Array,
                    TestVal::Object(_) => JsKind::Object,
                }
            }
            fn bool(&self, _v: JsRaw) -> Option<bool> {
                None
            }
            fn number(&self, v: JsRaw) -> Option<f64> {
                match self.values.borrow()[v.0[0] as usize] {
                    TestVal::Number(n) => Some(n),
                    _ => None,
                }
            }
            fn string(&self, _v: JsRaw) -> Option<String> {
                None
            }
            fn bytes(&self, _v: JsRaw) -> Option<Vec<u8>> {
                None
            }
            fn len(&self, v: JsRaw) -> Result<Option<usize>, PropError> {
                Ok(match self.values.borrow()[v.0[0] as usize] {
                    TestVal::SparseArray { len, .. } => Some(len),
                    _ => None,
                })
            }
            fn index(&self, v: JsRaw, i: usize) -> Result<JsRaw, PropError> {
                let found = match &self.values.borrow()[v.0[0] as usize] {
                    TestVal::SparseArray { items, .. } => {
                        items.iter().find(|(idx, _)| *idx == i).map(|(_, raw)| *raw)
                    }
                    _ => None,
                };
                Ok(found.unwrap_or_else(|| self.put(TestVal::Undefined)))
            }
            fn field(&self, v: JsRaw, key: &str) -> Result<JsRaw, PropError> {
                let found = match &self.values.borrow()[v.0[0] as usize] {
                    TestVal::Object(entries) => {
                        entries.iter().find(|(k, _)| k == key).map(|(_, raw)| *raw)
                    }
                    _ => None,
                };
                Ok(found.unwrap_or_else(|| self.put(TestVal::Undefined)))
            }
            fn keys(&self, v: JsRaw) -> Result<Vec<String>, PropError> {
                Ok(match &self.values.borrow()[v.0[0] as usize] {
                    TestVal::Object(entries) => entries.iter().map(|(k, _)| k.clone()).collect(),
                    _ => Vec::new(),
                })
            }
            fn date(&self, _v: JsRaw) -> Option<f64> {
                None
            }
            fn to_json(&self, _v: JsRaw) -> Result<JsonValue, PropError> {
                Ok(JsonValue::Null)
            }
            fn describe(&self, _v: JsRaw) -> String {
                "test".into()
            }
            fn style(&self, _v: JsRaw) -> Result<nsh_core::StylePatch, PropError> {
                Ok(Default::default())
            }
            fn node(&self, _v: JsRaw) -> Option<nsh_core::NodeId> {
                None
            }
            fn node_value(&self, _id: nsh_core::NodeId) -> JsRaw {
                self.null()
            }
            fn instance(&self, _v: JsRaw) -> Option<Rc<dyn ClassInstance>> {
                None
            }
            fn callback(&self, _v: JsRaw) -> Option<Rc<dyn CallbackHandle>> {
                None
            }
            fn retain(&self, v: JsRaw) -> Option<Rc<dyn CallbackHandle>> {
                Some(Rc::new(Kept(v)))
            }
            fn same_value(&self, a: JsRaw, b: JsRaw) -> bool {
                a.0 == b.0
            }
            fn free(&self, _v: JsRaw) {}
            fn undefined(&self) -> JsRaw {
                self.put(TestVal::Undefined)
            }
            fn null(&self) -> JsRaw {
                self.put(TestVal::Undefined)
            }
            fn new_bool(&self, _b: bool) -> JsRaw {
                self.put(TestVal::Undefined)
            }
            fn new_number(&self, n: f64) -> JsRaw {
                self.put(TestVal::Number(n))
            }
            fn new_string(&self, _s: &str) -> Result<JsRaw, PropError> {
                Ok(self.put(TestVal::Undefined))
            }
            fn new_bytes(&self, _bytes: &[u8]) -> Result<JsRaw, PropError> {
                Err(PropError("unused".into()))
            }
            fn new_date(&self, _millis: f64) -> Result<JsRaw, PropError> {
                Err(PropError("unused".into()))
            }
            fn new_array(&self, _items: Vec<JsRaw>) -> Result<JsRaw, PropError> {
                Err(PropError("unused".into()))
            }
            fn new_object(&self) -> Result<JsRaw, PropError> {
                Err(PropError("unused".into()))
            }
            fn set_field(
                &self,
                _object: JsRaw,
                _key: &str,
                _value: JsRaw,
            ) -> Result<(), PropError> {
                Err(PropError("unused".into()))
            }
            fn json(&self, _value: &JsonValue) -> Result<JsRaw, PropError> {
                Err(PropError("unused".into()))
            }
            fn wrap(&self, _instance: Rc<dyn ClassInstance>) -> Result<JsRaw, PropError> {
                Err(PropError("unused".into()))
            }
            fn arg(&self, _index: usize) -> JsRaw {
                self.put(TestVal::Undefined)
            }
            fn this(&self) -> JsRaw {
                self.put(TestVal::Undefined)
            }
            fn construct(&self, _instance: Rc<dyn ClassInstance>) -> Result<JsRaw, PropError> {
                Err(PropError("unused".into()))
            }
        }

        ROWS.with(|c| {
            let mut c = c.borrow_mut();
            c.rows.clear();
            c.generation = 0;
        });

        let host = TestHost::default();
        // Seed the row cache with one valid row so we also verify eviction runs on failures.
        let valid_row = host.object(2);
        let valid_table = host.sparse_array(1, vec![(0, valid_row)]);
        DataTableRows::from_js(JsIn::new(&host, valid_table)).unwrap();
        assert_eq!(ROWS.with(|c| c.borrow().rows.len()), 1);

        // Consecutive rejected tables (<= CACHED_ROWS_MAX rows, with a small
        // row 0 that succeeds before row 1 pushes columns over MAX_TABLE_CELLS)
        // must neither retain newly read rows nor block eviction of older ones.
        for _ in 0..=CACHED_READS {
            let ok_first_row = host.object(1);
            let wide_second_row = host.object(200);
            let over_budget =
                host.sparse_array(10_000, vec![(0, ok_first_row), (1, wide_second_row)]);
            assert!(DataTableRows::from_js(JsIn::new(&host, over_budget)).is_err());
        }
        assert_eq!(
            ROWS.with(|c| c.borrow().rows.len()),
            0,
            "rejected over-budget reads must roll back newly cached rows and still evict stale entries"
        );
    }
}
