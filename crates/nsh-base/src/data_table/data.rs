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
    hash::{BuildHasher, Hash, Hasher},
    rc::Rc,
    sync::{Arc, OnceLock},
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

static EMPTY: Cell = Cell::Empty;

impl Cell {
    /// Puts a clone of the cell in `place`, which must be empty: what it holds
    /// is neither read nor dropped. Each kind is written on its own:
    /// `*place = self.clone()` builds the cell on the stack first, in parts
    /// that are then loaded as one, which waits for them.
    #[inline(always)]
    fn clone_to_empty(&self, place: &mut Cell) {
        debug_assert!(matches!(place, Cell::Empty));
        let mut put = |cell| std::mem::forget(std::mem::replace(place, cell));
        match self {
            Cell::Empty => {}
            Cell::Number(n) => put(Cell::Number(*n)),
            Cell::Bool(b) => put(Cell::Bool(*b)),
            Cell::Text(text) => put(Cell::Text(text.clone())),
        }
    }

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
            Cell::Number(n) => write_number(*n, out),
            Cell::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            Cell::Text(s) => out.push_str(s),
        }
    }

    /// Writes one field of a tab-separated cell range.
    pub(crate) fn write_tsv(&self, out: &mut String) {
        if let Self::Text(text) = self
            && text
                .bytes()
                .any(|b| matches!(b, b'\t' | b'\r' | b'\n' | b'"'))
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

    /// Writes one field of a tab-separated cell range and, while `html.len()`
    /// stays within `limit`, its clipboard HTML `<td>` in a single pass.
    /// Returns `false` as soon as the cell's HTML would exceed `limit`,
    /// leaving TSV written in full. Callers wrap the table in
    /// `<table style="white-space: pre-wrap;">`.
    pub(crate) fn write_tsv_and_html(
        &self,
        tsv: &mut String,
        html: &mut String,
        limit: usize,
    ) -> bool {
        match self {
            Cell::Empty => push_within(html, "<td></td>", limit),
            Cell::Number(n) if n.is_nan() => push_within(html, "<td></td>", limit),
            Cell::Number(n) => {
                let start = tsv.len();
                write_number(*n, tsv);
                let num = &tsv[start..];
                if "<td></td>".len().saturating_add(num.len()) > limit.saturating_sub(html.len()) {
                    return false;
                }
                html.push_str("<td>");
                html.push_str(num);
                html.push_str("</td>");
                true
            }
            Cell::Bool(b) => {
                let word = if *b { "true" } else { "false" };
                tsv.push_str(word);
                push_within(
                    html,
                    if *b {
                        "<td>true</td>"
                    } else {
                        "<td>false</td>"
                    },
                    limit,
                )
            }
            Cell::Text(text) if text.is_empty() => push_within(html, "<td></td>", limit),
            Cell::Text(text) => {
                self.write_tsv(tsv);
                // Every input byte emits at least one HTML byte, so bail before
                // scanning large cells that already exceed the remaining budget.
                if text.len().saturating_add("<td></td>".len()) > limit.saturating_sub(html.len()) {
                    return false;
                }
                let bytes = text.as_bytes();
                let (open, close, breaks) = if bytes.iter().any(|&b| matches!(b, b'\r' | b'\n')) {
                    // Wrap in <p><span> so leading whitespace-only lines enter
                    // inline context with OPT_PRESERVE_WS and trailing <br>
                    // stays inside INLINE_PARENTS during clipboard parsing.
                    ("<td><p><span>", "</span></p></td>", true)
                } else if bytes.iter().all(|&b| matches!(b, b' ' | b'\t' | b'\x0c')) {
                    // Wrap in <p> so tableCell's isEmptyCellElement rule does
                    // not collapse whitespace-only text to an empty paragraph.
                    ("<td><p>", "</p></td>", false)
                } else {
                    ("<td>", "</td>", false)
                };
                if text.len().saturating_add(open.len() + close.len())
                    > limit.saturating_sub(html.len())
                {
                    return false;
                }
                html.push_str(open);
                if !write_html_escaped(text, breaks, html, limit - close.len()) {
                    return false;
                }
                html.push_str(close);
                true
            }
        }
    }
}

fn write_number(n: f64, out: &mut String) {
    use std::fmt::Write as _;
    if n.is_nan() {
        return;
    }
    if n.fract() == 0.0 && n.abs() < 1e15 {
        let _ = write!(out, "{}", n as i64);
    } else if n.is_infinite() {
        // Rust writes "inf".
        out.push_str(if n > 0.0 { "Infinity" } else { "-Infinity" });
    } else {
        let _ = write!(out, "{n}");
    }
}

fn push_within(out: &mut String, s: &str, limit: usize) -> bool {
    if s.len() > limit.saturating_sub(out.len()) {
        return false;
    }
    out.push_str(s);
    true
}

const HTML_BREAK: &str = r#"<br style="mso-data-placement:same-cell">"#;

fn write_html_escaped(text: &str, breaks: bool, out: &mut String, limit: usize) -> bool {
    let bytes = text.as_bytes();
    if bytes.len() > limit.saturating_sub(out.len()) {
        return false;
    }
    let mut start = 0;
    let mut i = 0;
    while i < bytes.len() {
        let (replacement, step) = match bytes[i] {
            b'&' => ("&amp;", 1),
            b'<' => ("&lt;", 1),
            b'>' => ("&gt;", 1),
            b'"' => ("&quot;", 1),
            b'\r' if breaks => (
                HTML_BREAK,
                if bytes.get(i + 1) == Some(&b'\n') {
                    2
                } else {
                    1
                },
            ),
            b'\n' if breaks => (HTML_BREAK, 1),
            _ => {
                i += 1;
                continue;
            }
        };
        let next_i = i + step;
        let min_needed = (i - start)
            .saturating_add(replacement.len())
            .saturating_add(bytes.len() - next_i);
        if min_needed > limit.saturating_sub(out.len()) {
            return false;
        }
        out.push_str(&text[start..i]);
        out.push_str(replacement);
        i = next_i;
        start = i;
    }
    let tail = &text[start..];
    if tail.len() > limit.saturating_sub(out.len()) {
        return false;
    }
    out.push_str(tail);
    true
}

fn format_number(n: f64) -> String {
    let mut out = String::new();
    write_number(n, &mut out);
    out
}

/// The rows of a table: columns of cells by field name and by position.
#[derive(Debug, Clone, Default)]
pub struct DataTableRows {
    len: usize,
    /// Columns by the field of object rows they hold.
    named: Vec<Vec<Cell>>,
    names: FxHashMap<String, usize>,
    /// Columns by position of array rows.
    indexed: Vec<Vec<Cell>>,
    /// The cells of the columns above that are left without places, as JS
    /// rows with many rare fields leave them ([`Filling`]).
    loose: Option<Box<LooseCells>>,
}

/// A cell of a column without places.
#[derive(Debug, Clone, PartialEq)]
struct LooseCell {
    row: u32,
    column: ColumnId,
    cell: Cell,
}

/// A column of either kind: its index in `named` or `indexed`, and which.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct ColumnId(u32);

impl ColumnId {
    fn named(at: usize) -> Self {
        Self((at as u32) << 1)
    }

    fn indexed(at: usize) -> Self {
        Self((at as u32) << 1 | 1)
    }
}

/// Cells in the order of their rows, then of their columns.
#[derive(Debug, Clone)]
struct LooseCells {
    cells: Vec<LooseCell>,
    /// Where each row's cells start, and the end of the last.
    starts: Vec<u32>,
    /// Only custom cells ask for row hashes. Native cells pay no indexing cost.
    hash_columns: OnceLock<HashColumns>,
}

impl PartialEq for LooseCells {
    fn eq(&self, other: &Self) -> bool {
        self.cells == other.cells && self.starts == other.starts
    }
}

/// Column ids depend on which row first brought each field. Keep them
/// for lookup only, so changing another row cannot renumber this row's
/// fields in its hash.
#[derive(Debug, Clone)]
struct HashColumns {
    names: Vec<u64>,
    dense: Vec<ColumnId>,
}

impl HashColumns {
    fn new(rows: &DataTableRows) -> Self {
        let mut names = vec![0; rows.named.len()];
        let mut dense = Vec::new();
        for (name, &i) in &rows.names {
            names[i] = rows.names.hasher().hash_one(name);
            if !rows.named[i].is_empty() {
                dense.push(ColumnId::named(i));
            }
        }
        for (i, column) in rows.indexed.iter().enumerate() {
            if !column.is_empty() {
                dense.push(ColumnId::indexed(i));
            }
        }
        Self { names, dense }
    }

    fn field(&self, id: ColumnId, cell: &Cell) -> u64 {
        // Mix the key and its value together before combining fields.
        // Swapping two values in the same row must change its hash.
        let mut h = FxHasher::default();
        hash_cell(Some(cell), &mut h);
        let at = (id.0 >> 1) as usize;
        let key = if id.0 & 1 == 0 {
            self.names[at]
        } else {
            mix(!(at as u64))
        };
        mix(h.finish() ^ key)
    }
}

/// Spreads every bit of `x` over the whole number. [`FxHasher`] alone is
/// close to linear, and sums of it would hide values that trade places.
fn mix(mut x: u64) -> u64 {
    const K: u64 = 0xd6e8_feb8_6659_fd93;
    x = (x ^ (x >> 32)).wrapping_mul(K);
    x = (x ^ (x >> 32)).wrapping_mul(K);
    x ^ (x >> 32)
}

impl LooseCells {
    fn row(&self, row: usize) -> &[LooseCell] {
        match (self.starts.get(row), self.starts.get(row + 1)) {
            (Some(&start), Some(&end)) => &self.cells[start as usize..end as usize],
            _ => &[],
        }
    }
}

fn find_loose(row: &[LooseCell], column: ColumnId) -> Option<&Cell> {
    let at = row.binary_search_by_key(&column, |c| c.column).ok()?;
    Some(&row[at].cell)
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
        if let Some(loose) = &mut self.loose {
            loose.hash_columns.take();
        }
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
    // Its callers draw a table, a call per cell: left to the compiler, it is
    // a call in each of them.
    #[inline(always)]
    pub(crate) fn cell(&self, row: usize, key: &str, position: usize) -> &Cell {
        // A named column can come from another row in a mix of objects and arrays.
        if !self.named.is_empty()
            && let Some(&c) = self.names.get(key)
        {
            match self.named[c].get(row) {
                Some(Cell::Empty) => {}
                Some(cell) => return cell,
                None => return self.loose_named(row, c, position),
            }
        }
        let Some(column) = self.indexed.get(position) else {
            return &EMPTY;
        };
        if row >= column.len() {
            return self.loose_indexed(row, position);
        }
        &column[row]
    }

    // The rest of `cell` once it met a column without places. Two functions
    // rather than one, and never inlined: the common reads stay as short as
    // they are without loose cells.

    /// From the column `named`, which has no places.
    #[cold]
    #[inline(never)]
    fn loose_named(&self, row: usize, named: usize, position: usize) -> &Cell {
        if let Some(cell) = find_loose(self.loose_row(row), ColumnId::named(named)) {
            return cell;
        }
        match self.indexed.get(position) {
            Some(column) => column
                .get(row)
                .unwrap_or_else(|| self.loose_indexed(row, position)),
            None => &EMPTY,
        }
    }

    /// From the column at `position`, which has no places.
    #[cold]
    #[inline(never)]
    fn loose_indexed(&self, row: usize, position: usize) -> &Cell {
        find_loose(self.loose_row(row), ColumnId::indexed(position)).unwrap_or(&EMPTY)
    }

    fn loose_row(&self, row: usize) -> &[LooseCell] {
        self.loose.as_ref().map_or(&[], |loose| loose.row(row))
    }

    /// A hash of every field of `row` (0-based among the rows given): the
    /// same while none of them changes.
    pub(crate) fn row_hash(&self, row: usize) -> u64 {
        if let Some(loose) = &self.loose {
            return self.loose_row_hash(row, loose);
        }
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

    /// Add the hashes of the fields present, in any order. A field can
    /// move between dense and loose storage when other rows change.
    #[cold]
    #[inline(never)]
    fn loose_row_hash(&self, row: usize, loose: &LooseCells) -> u64 {
        let columns = loose.hash_columns.get_or_init(|| HashColumns::new(self));
        let mut hash = 0u64;
        for &id in &columns.dense {
            let at = (id.0 >> 1) as usize;
            let column = if id.0 & 1 == 0 {
                &self.named[at]
            } else {
                &self.indexed[at]
            };
            if let Some(cell) = column.get(row)
                && !matches!(cell, Cell::Empty)
            {
                hash = hash.wrapping_add(columns.field(id, cell));
            }
        }
        for cell in loose.row(row) {
            // A Rust builder can replace a formerly loose named field.
            let id = cell.column;
            if id.0 & 1 == 0 && !self.named[(id.0 >> 1) as usize].is_empty() {
                continue;
            }
            hash = hash.wrapping_add(columns.field(id, &cell.cell));
        }
        hash
    }

    /// The cells of `row` by field.
    fn row_named(&self, row: usize) -> impl Iterator<Item = (&String, Option<&Cell>)> {
        let loose = self.loose_row(row);
        self.names.iter().map(move |(key, &c)| {
            let cell = self.named[c].get(row);
            (key, cell.or_else(|| find_loose(loose, ColumnId::named(c))))
        })
    }

    /// The cells of `row` by position.
    fn row_indexed(&self, row: usize) -> impl Iterator<Item = Option<&Cell>> {
        let loose = self.loose_row(row);
        self.indexed.iter().enumerate().map(move |(c, column)| {
            let cell = column.get(row);
            cell.or_else(|| find_loose(loose, ColumnId::indexed(c)))
        })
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

    /// Rows made of `rows`, each a list of cells by position.
    #[cfg(test)]
    pub(crate) fn from_arrays(rows: Vec<Vec<Cell>>) -> DataTableRows {
        let mut data = Filling::new(rows.len());
        for (r, row) in rows.into_iter().enumerate() {
            data.put(r, &RowCells::Array(row.into_iter().enumerate().collect()));
        }
        data.finish()
    }

    /// Rows made of `rows`, each a list of (field, cell).
    #[cfg(test)]
    pub(crate) fn from_objects(rows: Vec<Vec<(&str, Cell)>>) -> DataTableRows {
        let mut data = Filling::new(rows.len());
        for (r, row) in rows.into_iter().enumerate() {
            let cells = row.into_iter().map(|(key, cell)| (key.to_owned(), cell));
            data.put(r, &RowCells::Object(cells.collect()));
        }
        data.finish()
    }
}

impl PartialEq for DataTableRows {
    fn eq(&self, other: &Self) -> bool {
        self.len == other.len
            && self.named == other.named
            && self.indexed == other.indexed
            && self.loose == other.loose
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

/// The places the columns of JS rows get before their cells ask for them:
/// at least 48 MB of them, and this many columns of any table, up to 384 MB.
const PLACES: usize = 2 << 20;
const COLUMNS: usize = 64;
const PLACES_MAX: usize = 16 << 20;
/// Past those, a column gets a place per row once one in this many of
/// the rows has a cell in it.
const ROWS_PER_CELL: usize = 32;

fn add_places(column: &mut Vec<Cell>, places: usize) {
    column.reserve_exact(places);
    column.extend(std::iter::repeat_with(|| Cell::Empty).take(places));
}

/// Rows being filled from JS, one after the other.
///
/// A column has a place for every row, so that a cell is read by its index.
/// Rows that each bring fields of their own would then take the square of
/// what they hold, so once `places` are used up a new column starts without
/// any and its cells wait in `loose`. It is due its places once they are worth
/// it, and gets them with the others due when most of `loose` is theirs;
/// the columns never due stay loose.
struct Filling {
    data: DataTableRows,
    /// How many more places columns get on their first cell.
    places: usize,
    loose: Vec<LooseCell>,
    /// How many cells each column put in `loose`.
    counts: FxHashMap<ColumnId, u32>,
    due: Vec<ColumnId>,
    /// How many cells of `loose` are of the columns due.
    moving: usize,
}

impl Filling {
    fn new(len: usize) -> Self {
        Filling {
            data: DataTableRows::new(len),
            places: len.saturating_mul(COLUMNS).clamp(PLACES, PLACES_MAX),
            loose: Vec::new(),
            counts: FxHashMap::default(),
            due: Vec::new(),
            moving: 0,
        }
    }

    /// Puts `cells` in row `r`.
    fn put(&mut self, r: usize, cells: &RowCells) {
        match cells {
            RowCells::Array(cells) => {
                for (c, cell) in cells {
                    if *c >= self.data.indexed.len() {
                        self.add_indexed(*c);
                    }
                    match self.data.indexed[*c].get_mut(r) {
                        // A row has one cell for each position.
                        Some(place) => cell.clone_to_empty(place),
                        None => self.put_loose(r, ColumnId::indexed(*c), cell.clone()),
                    }
                }
            }
            RowCells::Object(cells) => {
                for (key, cell) in cells {
                    let c = match self.data.names.get(key) {
                        Some(&c) => c,
                        None => self.add_named(key),
                    };
                    // Two names of one row can read as the same field, so the
                    // place may hold a cell. Cloning before the place is found
                    // is faster than checking it for `clone_to_empty`.
                    let cell = cell.clone();
                    match self.data.named[c].get_mut(r) {
                        Some(place) => *place = cell,
                        None => self.put_loose(r, ColumnId::named(c), cell),
                    }
                }
            }
        }
    }

    #[cold]
    #[inline(never)]
    fn add_indexed(&mut self, position: usize) {
        while self.data.indexed.len() <= position {
            let column = self.new_column();
            self.data.indexed.push(column);
        }
    }

    #[cold]
    #[inline(never)]
    fn add_named(&mut self, key: &str) -> usize {
        let column = self.new_column();
        let c = self.data.named.len();
        self.data.named.push(column);
        self.data.names.insert(key.to_owned(), c);
        c
    }

    #[inline(never)]
    fn new_column(&mut self) -> Vec<Cell> {
        let len = self.data.len;
        if len > self.places {
            return Vec::new();
        }
        self.places -= len;
        vec![Cell::Empty; len]
    }

    #[inline(never)]
    fn put_loose(&mut self, r: usize, column: ColumnId, cell: Cell) {
        self.loose.push(LooseCell {
            row: r as u32,
            column,
            cell,
        });
        let count = self.counts.entry(column).or_default();
        *count += 1;
        let (count, worth) = (*count as usize, self.data.len.div_ceil(ROWS_PER_CELL));
        if count == worth {
            self.due.push(column);
            self.moving += count;
        } else if count > worth {
            self.moving += 1;
        }
        if self.moving * 2 > self.loose.len() {
            self.give_places(r + 1);
        }
    }

    fn column(data: &mut DataTableRows, column: ColumnId) -> &mut Vec<Cell> {
        let at = (column.0 >> 1) as usize;
        if column.0 & 1 == 0 {
            &mut data.named[at]
        } else {
            &mut data.indexed[at]
        }
    }

    /// Gives the columns due their places, with cells in the first `rows`
    /// rows so far.
    #[cold]
    #[inline(never)]
    fn give_places(&mut self, rows: usize) {
        // The places of the rows to come wait until the loose cells are
        // gone, so that a table never takes the room of both.
        let due = std::mem::take(&mut self.due);
        for &id in &due {
            add_places(Self::column(&mut self.data, id), rows);
        }
        let data = &mut self.data;
        self.loose.retain_mut(|loose| {
            match Self::column(data, loose.column).get_mut(loose.row as usize) {
                Some(place) => {
                    *place = std::mem::take(&mut loose.cell);
                    false
                }
                None => true,
            }
        });
        self.loose.shrink_to_fit();
        self.moving = 0;
        for &id in &due {
            let len = self.data.len;
            add_places(Self::column(&mut self.data, id), len - rows);
        }
    }

    fn finish(mut self) -> DataTableRows {
        if !self.due.is_empty() {
            self.give_places(self.data.len);
        }
        let mut cells = self.loose;
        if !cells.is_empty() {
            cells.sort_by_key(|c| (c.row, c.column));
            // Two names of one row can read as the same field, when they
            // differ only in lone surrogates: the last cell wins.
            cells.dedup_by(|next, kept| {
                let same = (next.row, next.column) == (kept.row, kept.column);
                if same {
                    std::mem::swap(&mut kept.cell, &mut next.cell);
                }
                same
            });
            let mut starts = Vec::with_capacity(self.data.len + 1);
            let mut at = 0;
            for row in 0..=self.data.len {
                while cells.get(at).is_some_and(|c| (c.row as usize) < row) {
                    at += 1;
                }
                starts.push(at as u32);
            }
            self.data.loose = Some(Box::new(LooseCells {
                cells,
                starts,
                hash_columns: OnceLock::new(),
            }));
        }
        self.data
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
        let mut data = Filling::new(len);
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
            Ok(data.finish())
        })
    }

    fn to_js<'a>(&self, host: &'a dyn JsHost) -> Result<JsOwned<'a>, PropError> {
        // Rows as objects of their named fields (array rows by position).
        let mut rows = Vec::with_capacity(self.len);
        for r in 0..self.len {
            let row = JsOwned::new(host, host.new_object()?);
            let named = self.row_named(r).map(|(key, cell)| (key.clone(), cell));
            let indexed = self.row_indexed(r).enumerate();
            let indexed = indexed.map(|(i, cell)| (i.to_string(), cell));
            for (key, cell) in named.chain(indexed) {
                let raw = match cell {
                    None | Some(Cell::Empty) => continue,
                    Some(Cell::Number(n)) => host.new_number(*n),
                    Some(Cell::Bool(b)) => host.new_bool(*b),
                    Some(Cell::Text(s)) => host.new_string(s)?,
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
    fn tsv_quotes_the_texts_that_would_break_it() {
        let tsv = |text: &str| {
            let mut out = String::new();
            Cell::Text(text.into()).write_tsv(&mut out);
            out
        };
        for plain in [
            "",
            "plain",
            "l\u{ed}nea \u{4e2d}\u{6587} \u{2212}1",
            "a 'b', c",
        ] {
            assert_eq!(tsv(plain), plain);
        }
        assert_eq!(tsv("a\tb"), "\"a\tb\"");
        assert_eq!(tsv("a\nb"), "\"a\nb\"");
        assert_eq!(tsv("a\rb"), "\"a\rb\"");
        assert_eq!(tsv("\u{4e2d}\"b\""), "\"\u{4e2d}\"\"b\"\"\"");
    }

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
        assert_eq!(Cell::Number(f64::INFINITY).text(), "Infinity");
        assert_eq!(Cell::Number(f64::NEG_INFINITY).text(), "-Infinity");
        assert_eq!(Cell::Bool(true).text(), "true");
        assert_eq!(Cell::Empty.text(), "");
    }

    #[test]
    fn copied_numbers_append_the_same_text_as_the_cell() {
        for value in [
            42.0,
            -0.0,
            -0.125,
            1e15 - 1.0,
            1e15,
            f64::NAN,
            f64::INFINITY,
            f64::NEG_INFINITY,
        ] {
            let cell = Cell::Number(value);
            let mut out = String::from("first\t");
            cell.write_tsv(&mut out);
            assert_eq!(out, format!("first\t{}", cell.text()));
        }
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
        let mut mixed = Filling::new(3);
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
        let mixed = mixed.finish();

        assert_eq!(mixed.cell(0, "name", 0).text(), "Fig");
        assert_eq!(mixed.cell(0, "price", 1), &Cell::Empty);
        assert_eq!(mixed.cell(0, "missing", 0).text(), "Fig");
        assert_eq!(mixed.cell(1, "name", 0).text(), "Apple");
        assert_eq!(mixed.cell(1, "price", 1), &Cell::Number(1.0));
        assert_eq!(mixed.cell(2, "name", 0), &Cell::Empty);
        assert_eq!(mixed.cell(2, "price", 1), &Cell::Number(2.0));
        assert_eq!(mixed.cell(2, "missing", 0), &Cell::Empty);
    }

    /// The places and loose cells `rows` keeps.
    fn kept(rows: &DataTableRows) -> (usize, usize) {
        let columns = rows.named.iter().chain(&rows.indexed);
        let loose = rows.loose.as_ref().map_or(0, |loose| loose.cells.len());
        (columns.map(Vec::capacity).sum(), loose)
    }

    /// `rows` rows where only the first column gets places on its first cell.
    fn one_column(rows: usize) -> Filling {
        Filling {
            places: rows,
            ..Filling::new(rows)
        }
    }

    /// Fills `rows` × `columns` where `filled`, by field or by position,
    /// and checks the cells of one row in 11.
    fn check(
        rows: usize,
        columns: usize,
        array: bool,
        filled: impl Fn(usize, usize) -> bool,
    ) -> DataTableRows {
        let value = |r: usize, c: usize| Cell::Number((r * columns + c) as f64);
        let build = || {
            let mut data = Filling::new(rows);
            for r in 0..rows {
                let cells = (0..columns).filter(|&c| filled(r, c));
                data.put(
                    r,
                    &if array {
                        RowCells::Array(cells.map(|c| (c, value(r, c))).collect())
                    } else {
                        RowCells::Object(cells.map(|c| (c.to_string(), value(r, c))).collect())
                    },
                );
            }
            data.finish()
        };
        let data = build();
        let keys: Vec<_> = (0..columns).map(|c| c.to_string()).collect();
        for r in (0..rows).step_by(11) {
            for (c, key) in keys.iter().enumerate() {
                let expected = if filled(r, c) {
                    value(r, c)
                } else {
                    Cell::Empty
                };
                assert_eq!(data.cell(r, key, c), &expected, "row {r}, column {c}");
            }
        }
        assert_eq!(data.cell(rows, "0", 0), &Cell::Empty);
        assert_eq!(data, build());
        data
    }

    #[test]
    fn rows_with_a_field_of_their_own_take_the_room_of_their_cells() {
        let rows = 20_000;
        let mut data = Filling::new(rows);
        for r in 0..rows {
            data.put(
                r,
                &RowCells::Object(vec![
                    (format!("id{r}"), Cell::Number(r as f64)),
                    ("name".into(), Cell::Bool(true)),
                ]),
            );
        }
        let data = data.finish();
        let (places, loose) = kept(&data);
        // One place per row and field would be 400 million.
        assert!(places <= PLACES + rows, "{places} places");
        assert!(loose <= rows);
        for r in (0..rows).step_by(7).chain([rows - 1]) {
            assert_eq!(data.cell(r, &format!("id{r}"), 0), &Cell::Number(r as f64));
            assert_eq!(data.cell(r, "id3", 0) != &Cell::Empty, r == 3);
            assert_eq!(data.cell(r, "name", 1), &Cell::Bool(true));
        }
    }

    #[test]
    fn one_wide_row_does_not_reserve_the_others() {
        for array in [false, true] {
            let data = check(10_000, 400, array, |r, _| r == 0);
            assert_eq!(kept(&data), (PLACES / 10_000 * 10_000, 400 - 209));
        }
    }

    #[test]
    fn a_large_table_gives_filled_columns_their_places() {
        let (rows, columns) = (50_000, 80);
        for array in [false, true] {
            let full = |_, _| true;
            let late = |r, _| r == 0 || r >= 40_000;
            let every_30th = |r, c| (r + c) % 30 == 0;
            for data in [
                check(rows, columns, array, full),
                check(rows, columns, array, late),
                check(rows, columns, array, every_30th),
            ] {
                assert_eq!(kept(&data), (rows * columns, 0));
            }
            // Full columns after rare ones that took all the places.
            let data = check(rows, columns, array, |r, c| c >= 70 || r % 100 == 0);
            assert_eq!(kept(&data), (rows * (COLUMNS + 10), 500 * (70 - COLUMNS)));
        }
    }

    #[test]
    fn loose_cells_count_in_a_rows_hash() {
        let table = |change: Option<(usize, &str, f64)>| {
            let mut data = one_column(100);
            for r in 0..3 {
                let cells = ["a", "b", "c"].map(|key| match change {
                    Some((at, k, n)) if at == r && k == key => (key.into(), Cell::Number(n)),
                    _ => (key.into(), Cell::Number(1.0)),
                });
                data.put(r, &RowCells::Object(cells.into()));
            }
            data.finish()
        };
        let before = table(None);
        assert_eq!(kept(&before), (100, 6));
        for key in ["a", "b", "c"] {
            let after = table(Some((1, key, 2.0)));
            assert_ne!(before, after);
            assert_eq!(before.row_hash(0), after.row_hash(0));
            assert_ne!(before.row_hash(1), after.row_hash(1));
            assert_eq!(before.row_hash(2), after.row_hash(2));
        }
    }

    #[test]
    fn trading_fields_keeps_unchanged_sparse_rows_hashes() {
        let build = |first: &str, second: &str| {
            let mut data = one_column(128);
            for (r, key) in [first, second].into_iter().enumerate() {
                data.put(
                    r,
                    &RowCells::Object(vec![
                        ("shown".into(), Cell::Bool(true)),
                        (key.into(), Cell::Number(1.0)),
                    ]),
                );
            }
            for (r, a, b) in [(2, 1.0, 2.0), (3, 2.0, 1.0)] {
                data.put(
                    r,
                    &RowCells::Object(vec![
                        ("a".into(), Cell::Number(a)),
                        ("b".into(), Cell::Number(b)),
                    ]),
                );
            }
            data.finish()
        };
        let before = build("a", "b");
        let after = build("b", "a");
        assert_eq!(kept(&before), (128, 6));
        assert_eq!(before.row_hash(2), after.row_hash(2));
        assert_eq!(before.row_hash(3), after.row_hash(3));
        assert_eq!(before.row_hash(4), after.row_hash(4));
        assert_ne!(before.row_hash(0), after.row_hash(0));
        assert_ne!(before.row_hash(2), before.row_hash(3));
    }

    #[test]
    fn sparse_hashes_follow_the_field_and_position_even_when_storage_changes() {
        let build = |places, name: &str, position| {
            let mut data = one_column(128);
            data.places = places;
            data.put(
                0,
                &RowCells::Object(vec![
                    ("shown".into(), Cell::Bool(true)),
                    (name.to_owned(), Cell::Number(1.0)),
                    ("last".into(), Cell::Number(2.0)),
                ]),
            );
            data.put(
                1,
                &RowCells::Array(vec![(position, Cell::Number(3.0)), (4, Cell::Bool(true))]),
            );
            // One more column always stays loose.
            data.put(
                2,
                &RowCells::Object(vec![("rare".into(), Cell::Bool(false))]),
            );
            data.finish()
        };
        let rows = build(128, "hidden", 1);
        let more_places = build(5 * 128, "hidden", 1);
        let moved = build(128, "hidden", 2);
        assert_ne!(kept(&rows), kept(&more_places));
        assert!(rows.loose.as_ref().unwrap().hash_columns.get().is_none());
        for r in 0..rows.len() {
            assert_eq!(rows.row_hash(r), more_places.row_hash(r));
            assert_eq!(rows.row_hash(r) != moved.row_hash(r), r == 1);
        }
        assert_ne!(rows.row_hash(0), build(128, "renamed", 1).row_hash(0));
        // Reading a hash must not make equal data look changed.
        assert_eq!(rows, build(128, "hidden", 1));
    }

    #[test]
    fn replacing_a_loose_field_refreshes_the_columns_used_for_hashing() {
        let mut data = one_column(128);
        data.put(
            0,
            &RowCells::Object(vec![
                ("shown".into(), Cell::Bool(true)),
                ("hidden".into(), Cell::Number(1.0)),
            ]),
        );
        let rows = data.finish();
        let before = rows.row_hash(0);
        let changed = rows.clone().numbers("hidden", [2.0]);
        assert_ne!(before, changed.row_hash(0));
        assert_eq!(before, rows.numbers("hidden", [1.0]).row_hash(0));
    }

    #[test]
    fn mixed_rows_keep_their_loose_cells_apart() {
        let mut mixed = one_column(100);
        let named = |n| ("x".to_owned(), Cell::Number(n));
        mixed.put(
            0,
            &RowCells::Object(vec![("full".into(), Cell::Bool(true))]),
        );
        mixed.put(
            1,
            &RowCells::Array(vec![(0, Cell::Number(1.0)), (1, Cell::Number(2.0))]),
        );
        mixed.put(2, &RowCells::Object(vec![named(3.0)]));
        let mixed = mixed.finish();
        assert_eq!(kept(&mixed), (100, 3));
        assert_eq!(mixed.cell(1, "x", 0), &Cell::Number(1.0));
        assert_eq!(mixed.cell(1, "x", 1), &Cell::Number(2.0));
        assert_eq!(mixed.cell(1, "full", 7), &Cell::Empty);
        assert_eq!(mixed.cell(2, "x", 0), &Cell::Number(3.0));
        assert_eq!(mixed.cell(2, "full", 0), &Cell::Empty);
        assert_eq!(mixed.cell(0, "full", 0), &Cell::Bool(true));
    }

    #[test]
    fn every_cell_of_a_small_table_reads_back() {
        // The columns get their places at different rows, some of them never.
        let (rows, columns) = (100, 90);
        let filled = |r: usize, c: usize| match c % 3 {
            0 => (r * 7 + c * 5).is_multiple_of(40),
            1 => (r + c).is_multiple_of(9),
            _ => r > c && (r * c) % 4 == 1,
        };
        let value = |r: usize, c: usize| Cell::Number((r * columns + c) as f64);
        for array in [false, true] {
            let mut data = one_column(rows);
            for r in 0..rows {
                let cells = (0..columns).filter(|&c| filled(r, c));
                data.put(
                    r,
                    &if array {
                        RowCells::Array(cells.map(|c| (c, value(r, c))).collect())
                    } else {
                        RowCells::Object(cells.map(|c| (c.to_string(), value(r, c))).collect())
                    },
                );
            }
            let data = data.finish();
            let (places, loose) = kept(&data);
            assert!(places > rows && loose > 0, "{places} places, {loose} loose");
            for r in 0..rows {
                for c in 0..columns {
                    let expected = if filled(r, c) {
                        value(r, c)
                    } else {
                        Cell::Empty
                    };
                    let cell = data.cell(r, &c.to_string(), c);
                    assert_eq!(cell, &expected, "row {r}, column {c}");
                }
            }
        }
    }

    #[test]
    fn the_last_cell_of_a_field_read_twice_in_a_row_wins() {
        let mut data = one_column(100);
        let cells = [
            ("full", 1.0),
            ("a", 2.0),
            ("b", 3.0),
            ("full", 4.0),
            ("a", 5.0),
        ];
        let cells = cells.map(|(key, n)| (key.to_owned(), Cell::Number(n)));
        data.put(0, &RowCells::Object(cells.into()));
        let data = data.finish();
        assert_eq!(kept(&data), (100, 2));
        assert_eq!(data.cell(0, "full", 0), &Cell::Number(4.0));
        assert_eq!(data.cell(0, "a", 0), &Cell::Number(5.0));
        assert_eq!(data.cell(0, "b", 0), &Cell::Number(3.0));
    }

    #[test]
    fn write_tsv_and_html_encodes_values_whitespace_and_breaks() {
        let encode = |cell: Cell| {
            let (mut tsv, mut html) = (String::new(), String::new());
            assert!(cell.write_tsv_and_html(&mut tsv, &mut html, usize::MAX));
            (tsv, html)
        };
        assert_eq!(encode(Cell::Empty), ("".into(), "<td></td>".into()));
        assert_eq!(
            encode(Cell::Number(f64::NAN)),
            ("".into(), "<td></td>".into())
        );
        assert_eq!(encode(Cell::Number(3.0)), ("3".into(), "<td>3</td>".into()));
        assert_eq!(
            encode(Cell::Number(-0.5)),
            ("-0.5".into(), "<td>-0.5</td>".into())
        );
        assert_eq!(
            encode(Cell::Bool(true)),
            ("true".into(), "<td>true</td>".into())
        );
        assert_eq!(
            encode(Cell::Bool(false)),
            ("false".into(), "<td>false</td>".into())
        );
        assert_eq!(
            encode(Cell::Text("".into())),
            ("".into(), "<td></td>".into())
        );
        assert_eq!(
            encode(Cell::Text("  a  b  ".into())),
            ("  a  b  ".into(), "<td>  a  b  </td>".into())
        );
        assert_eq!(
            encode(Cell::Text("   ".into())),
            ("   ".into(), "<td><p>   </p></td>".into())
        );
        assert_eq!(
            encode(Cell::Text("\t".into())),
            ("\"\t\"".into(), "<td><p>\t</p></td>".into())
        );
        assert_eq!(
            encode(Cell::Text("a\tb".into())),
            ("\"a\tb\"".into(), "<td>a\tb</td>".into())
        );
        assert_eq!(
            encode(Cell::Text("<a & \"b\">".into())),
            (
                "\"<a & \"\"b\"\">\"".into(),
                "<td>&lt;a &amp; &quot;b&quot;&gt;</td>".into()
            )
        );
        assert_eq!(
            encode(Cell::Text("a\r\nb\rc\n".into())),
            (
                "\"a\r\nb\rc\n\"".into(),
                concat!(
                    "<td><p><span>",
                    r#"a<br style="mso-data-placement:same-cell">"#,
                    r#"b<br style="mso-data-placement:same-cell">"#,
                    r#"c<br style="mso-data-placement:same-cell">"#,
                    "</span></p></td>",
                )
                .into()
            )
        );
        assert_eq!(
            encode(Cell::Text("\n".into())),
            (
                "\"\n\"".into(),
                r#"<td><p><span><br style="mso-data-placement:same-cell"></span></p></td>"#.into()
            )
        );
        assert_eq!(
            encode(Cell::Text("   \n   ".into())),
            (
                "\"   \n   \"".into(),
                r#"<td><p><span>   <br style="mso-data-placement:same-cell">   </span></p></td>"#
                    .into()
            )
        );
        assert_eq!(
            encode(Cell::Text("中文 & 🎉".into())),
            ("中文 & 🎉".into(), "<td>中文 &amp; 🎉</td>".into())
        );
    }

    #[test]
    fn write_tsv_and_html_stops_at_byte_limit_inside_a_cell() {
        let cases = [
            (Cell::Empty, "", "<td></td>"),
            (Cell::Number(f64::NAN), "", "<td></td>"),
            (Cell::Number(1234.5), "1234.5", "<td>1234.5</td>"),
            (Cell::Bool(true), "true", "<td>true</td>"),
            (Cell::Bool(false), "false", "<td>false</td>"),
            (Cell::Text("".into()), "", "<td></td>"),
            (Cell::Text("plain".into()), "plain", "<td>plain</td>"),
            (
                Cell::Text("<a&b>".into()),
                "<a&b>",
                "<td>&lt;a&amp;b&gt;</td>",
            ),
            (
                Cell::Text("x\ny".into()),
                "\"x\ny\"",
                r#"<td><p><span>x<br style="mso-data-placement:same-cell">y</span></p></td>"#,
            ),
        ];
        for (cell, expected_tsv, expected_html) in cases {
            let (mut tsv, mut html) = (String::new(), String::new());
            assert!(cell.write_tsv_and_html(&mut tsv, &mut html, expected_html.len()));
            assert_eq!(tsv, expected_tsv);
            assert_eq!(html, expected_html);

            let (mut tsv, mut html) = (String::new(), String::new());
            assert!(!cell.write_tsv_and_html(&mut tsv, &mut html, expected_html.len() - 1));
            assert_eq!(tsv, expected_tsv);
            assert!(html.len() < expected_html.len());
        }

        // A 5 MB cell bails before writing any HTML bytes.
        let huge = Cell::Text("abcd\n".repeat(1_040_000).into());
        let (mut tsv, mut html) = (String::new(), String::new());
        assert!(!huge.write_tsv_and_html(&mut tsv, &mut html, 1 << 20));
        assert!(html.is_empty());
        assert_eq!(tsv.len(), 5_200_002);

        // 500 KB of line breaks (< 1 MiB raw) stops before expanding past 1 MiB.
        let breaks = Cell::Text("\n".repeat(500_000).into());
        let (mut tsv, mut html) = (String::new(), String::new());
        assert!(!breaks.write_tsv_and_html(&mut tsv, &mut html, 1 << 20));
        assert!(html.len() <= 1 << 20);
        assert_eq!(tsv.len(), 500_002);
    }
}
